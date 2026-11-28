use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::blocking::{Client, RequestBuilder, Response, multipart};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::net::{SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

#[path = "api/world_creation.rs"]
pub mod world_creation;

const IO_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_SAVE: u64 = 512 * 1024 * 1024;

#[derive(Debug)]
pub struct TransportFailure {
    function: String,
    pub pin_mismatch: bool,
}

impl std::fmt::Display for TransportFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let problem = if self.pin_mismatch {
            "certificate differs from its pin"
        } else {
            "HTTPS unavailable"
        };
        write!(f, "{}: {problem}", self.function)
    }
}

impl std::error::Error for TransportFailure {}

#[derive(Debug)]
struct PinVerifier {
    expected: Option<String>,
    observed: Mutex<Option<String>>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, Error> {
        let found = format!("{:x}", Sha256::digest(cert.as_ref()));
        if self.expected.as_ref() == Some(&found) {
            Ok(ServerCertVerified::assertion())
        } else {
            if self.expected.is_none() {
                *self.observed.lock().unwrap() = Some(found);
            }
            Err(Error::General("Untrusted server certificate".into()))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms).or_else(|error| {
            self.verify_legacy_game_cert(message, cert, dss, false)
                .ok_or(error)
        })
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms).or_else(|error| {
            self.verify_legacy_game_cert(message, cert, dss, true)
                .ok_or(error)
        })
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

impl PinVerifier {
    fn verify_legacy_game_cert(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
        tls13: bool,
    ) -> Option<HandshakeSignatureValid> {
        // FactoryServer's self-signed v1 leaf lacks the v3 extension block expected by
        // WebPKI. An exact already-approved pin is required, and the TLS handshake
        // signature must still verify using the public key in that same leaf.
        if self.expected.as_deref()? != format!("{:x}", Sha256::digest(certificate.as_ref())) {
            return None;
        }
        let key = legacy_subject_key(certificate.as_ref())?;
        let spki = rustls::pki_types::SubjectPublicKeyInfoDer::from(key);
        if tls13 {
            return rustls::crypto::verify_tls13_signature_with_raw_key(
                message,
                &spki,
                signed,
                &self.algorithms,
            )
            .ok();
        }
        let key = webpki::RawPublicKeyEntity::try_from(&spki).ok()?;
        let (_, algorithms) = self
            .algorithms
            .mapping
            .iter()
            .find(|(scheme, _)| *scheme == signed.scheme)?;
        algorithms
            .iter()
            .any(|algorithm| {
                key.verify_signature(*algorithm, message, signed.signature())
                    .is_ok()
            })
            .then(HandshakeSignatureValid::assertion)
    }
}

fn der_one<'a>(input: &mut &'a [u8], tag: u8) -> Option<(&'a [u8], &'a [u8])> {
    let all = *input;
    if all.first().copied()? != tag {
        return None;
    }
    let first = *all.get(1)?;
    let (header, len) = if first < 128 {
        (2, usize::from(first))
    } else {
        let count = usize::from(first & 0x7f);
        if !(1..=4).contains(&count) || all.get(2).copied()? == 0 {
            return None;
        }
        let len = all.get(2..2 + count)?.iter().try_fold(0usize, |num, &b| {
            num.checked_mul(256)?.checked_add(usize::from(b))
        })?;
        if len < 128 {
            return None;
        }
        (2 + count, len)
    };
    let end = header.checked_add(len)?;
    let item = all.get(..end)?;
    *input = all.get(end..)?;
    Some((item, item.get(header..)?))
}

fn legacy_subject_key(mut certificate: &[u8]) -> Option<&[u8]> {
    let (_, mut fields) = der_one(&mut certificate, 0x30)?;
    if !certificate.is_empty() {
        return None;
    }
    let (_, mut signed) = der_one(&mut fields, 0x30)?;
    der_one(&mut fields, 0x30)?; // issuer signature algorithm
    der_one(&mut fields, 0x03)?; // issuer signature
    if !fields.is_empty() {
        return None;
    }
    if signed.first() == Some(&0xa0) {
        let (_, mut version) = der_one(&mut signed, 0xa0)?;
        let (_, number) = der_one(&mut version, 0x02)?;
        if number != [0] || !version.is_empty() {
            return None;
        } // v1 only
    }
    der_one(&mut signed, 0x02)?; // serial
    for _ in 0..4 {
        der_one(&mut signed, 0x30)?; // algorithm, issuer, validity and subject
    }
    let (key, _) = der_one(&mut signed, 0x30)?;
    // A v1 certificate has no optional IDs or extensions after the key.
    signed.is_empty().then_some(key)
}

fn tls_config(pin: Option<String>) -> Result<(Arc<PinVerifier>, ClientConfig)> {
    let provider = rustls::crypto::ring::default_provider();
    let verifier = Arc::new(PinVerifier {
        expected: pin,
        observed: Mutex::new(None),
        algorithms: provider.signature_verification_algorithms,
    });
    let mut tls = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone())
        .with_no_client_auth();
    tls.enable_early_data = false;
    tls.resumption = rustls::client::Resumption::disabled();
    Ok((verifier, tls))
}

pub fn probe_fingerprint(address: SocketAddrV4) -> Result<String> {
    let (verifier, tls) = tls_config(None)?;
    let addr = SocketAddr::V4(address);
    let socket =
        TcpStream::connect_timeout(&addr, IO_TIMEOUT).context("Connect to local HTTPS listener")?;
    socket.set_read_timeout(Some(IO_TIMEOUT))?;
    socket.set_write_timeout(Some(IO_TIMEOUT))?;
    let conn = ClientConnection::new(Arc::new(tls), ServerName::IpAddress((*address.ip()).into()))?;
    let mut stream = StreamOwned::new(conn, socket);
    // The verifier records the leaf and rejects the handshake. No HTTP is sent.
    let _ = stream.read(&mut [0u8; 1]);
    verifier
        .observed
        .lock()
        .unwrap()
        .clone()
        .context("The server did not present a TLS certificate")
}

#[path = "api/credentials.rs"]
pub mod credentials;

pub fn application_token(response: &str) -> Option<&str> {
    response
        .split(|c: char| !(c.is_ascii_alphanumeric() || "+/_=-.".contains(c)))
        .map(|entry| entry.trim_matches('.'))
        .find(|entry| {
            let Some((payload, fingerprint)) = entry.split_once('.') else {
                return false;
            };
            payload.len() >= 12
                && (32..=256).contains(&fingerprint.len())
                && fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
                && credentials::valid_token(entry)
        })
}

#[derive(Clone, Copy)]
pub enum TokenPrivilege {
    Administrator,
    Application,
}

#[derive(Debug)]
struct AccessFailure {
    function: String,
    status: reqwest::StatusCode,
}

impl std::fmt::Display for AccessFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: API token missing, rejected or not permitted (HTTP {})",
            self.function, self.status
        )
    }
}

impl std::error::Error for AccessFailure {}

#[derive(Debug)]
struct GameFailure {
    function: String,
    code: String,
}

impl std::fmt::Display for GameFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: game rejected the request ({})",
            self.function, self.code
        )
    }
}

impl std::error::Error for GameFailure {}

pub fn game_error(error: &anyhow::Error, code: &str) -> bool {
    error
        .downcast_ref::<GameFailure>()
        .is_some_and(|failure| failure.code == code)
}

pub fn admin_password_rejection(error: &anyhow::Error) -> Option<&'static str> {
    if game_error(error, "password_in_use") {
        Some("Choose an administrator password different from the player join password.")
    } else if game_error(error, "server_not_claimed") {
        Some("This server is not claimed. Set it up before changing its administrator password.")
    } else if game_error(error, "cannot_reset_admin_password") {
        Some("The game rejected an empty administrator password.")
    } else if error.downcast_ref::<AccessFailure>().is_some() {
        Some(
            "The game no longer accepts this administrator session. No password change was confirmed.",
        )
    } else {
        None
    }
}

pub fn credential_role(token: &str) -> Result<String> {
    use base64::{Engine as _, engine::general_purpose};
    let (payload, _) = application_token(token)
        .and_then(|token| token.split_once('.'))
        .context("The server did not issue a recognizable credential")?;
    let decoded = [
        &general_purpose::STANDARD,
        &general_purpose::STANDARD_NO_PAD,
        &general_purpose::URL_SAFE,
        &general_purpose::URL_SAFE_NO_PAD,
    ]
    .iter()
    .find_map(|engine| engine.decode(payload).ok())
    .context("The game credential contains an invalid role section")?;
    let claims: Value =
        serde_json::from_slice(&decoded).context("Read the claimed game credential role")?;
    claims["pl"]
        .as_str()
        .map(str::to_owned)
        .context("The game credential has no role")
}

pub struct Api {
    client: Client,
    url: String,
}

impl Api {
    pub fn new(address: SocketAddrV4, pin: &str) -> Result<Self> {
        ensure!(
            pin.len() == 64 && pin.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Invalid certificate fingerprint"
        );
        let (_, tls) = tls_config(Some(pin.to_ascii_lowercase()))?;
        Ok(Self {
            client: Client::builder()
                .use_preconfigured_tls(tls)
                .https_only(true)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(IO_TIMEOUT)
                .timeout(Duration::from_secs(6))
                .pool_max_idle_per_host(0)
                .build()?,
            url: format!("https://{address}/api/v1"),
        })
    }

    fn request(&self, token: Option<&str>) -> RequestBuilder {
        let request = self.client.post(&self.url);
        match token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    pub fn call(&self, token: Option<&str>, function: &str, data: Option<Value>) -> Result<Value> {
        let request = self.request(token);
        let request = match function {
            "CreateNewGame" | "LoadGame" | "SaveGame" | "Shutdown" => {
                request.timeout(Duration::from_secs(65))
            }
            _ => request,
        };
        let reply = request
            .json(&envelope(function, data))
            .send()
            .map_err(|error| {
                #[cfg(debug_assertions)]
                if std::env::var_os("SATISHOST_QA_DETAIL").is_some() {
                    use std::error::Error;
                    eprintln!("{function}: {error}");
                    let mut cause = error.source();
                    while let Some(next) = cause {
                        eprintln!("  {next}");
                        cause = next.source();
                    }
                }
                let causes =
                    std::iter::successors(Some(&error as &dyn std::error::Error), |cause| {
                        cause.source()
                    });
                TransportFailure {
                    function: function.into(),
                    pin_mismatch: causes
                        .into_iter()
                        .any(|cause| cause.to_string().contains("Untrusted server certificate")),
                }
            })?;
        decode_json(reply, function)
    }

    /// The 1.2 FactoryServer controller requires both named arguments even
    /// though the prose shipped with the game describes this as a no-data call.
    pub fn verify_token(&self, token: &str, expected: TokenPrivilege) -> Result<()> {
        let role = match expected {
            TokenPrivilege::Administrator => "Administrator",
            TokenPrivilege::Application => "APIToken",
        };
        let rejected = match self.call(
            Some(token),
            "VerifyAuthenticationToken",
            Some(json!({
                "AuthenticationToken": token,
                "PrivilegeLevel": role
            })),
        ) {
            Ok(_) => return Ok(()),
            Err(error)
                if error
                    .downcast_ref::<AccessFailure>()
                    .is_some_and(|failure| failure.status == reqwest::StatusCode::UNAUTHORIZED) =>
            {
                error
            }
            Err(error) => return Err(error),
        };

        // CL 520140 refuses valid credentials in VerifyAuthenticationToken itself.
        // Keep authorization fail-closed: require the correct signed role, confirm
        // the same pinned server refuses anonymous options reads, then prove it
        // authenticates this very token and returns a real options object.
        ensure!(
            credential_role(token)? == role,
            "The game credential has the wrong role"
        );
        match self.call(None, "GetServerOptions", None) {
            Err(error) if error.downcast_ref::<AccessFailure>().is_some() => {}
            _ => return Err(rejected).context("The supported credential check did not confirm that the endpoint rejects anonymous access"),
        }
        let reply = self.call(Some(token), "GetServerOptions", None)?;
        let actual: ServerOptions = serde_json::from_value(reply)
            .context("The authenticated game did not return server options")?;
        ensure!(
            !actual.server_options.is_empty(),
            "The authenticated options response was empty"
        );
        Ok(())
    }

    pub fn upload(&self, token: &str, name: &str, path: &Path) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sav")),
            "Choose a .sav file"
        );
        let file = File::open(path).context("Open save file")?;
        let len = file.metadata()?.len();
        ensure!(
            (1..=MAX_SAVE).contains(&len),
            "Save size must be between 1 byte and 512 MiB"
        );
        let data = envelope(
            "UploadSaveGame",
            Some(json!({
                "SaveName": name, "LoadSaveGame": false, "EnableAdvancedGameSettings": false
            })),
        );
        let form = multipart::Form::new()
            .text("_charset_", "UTF-8")
            .part(
                "data",
                multipart::Part::text(data.to_string()).mime_str("application/json")?,
            )
            .part(
                "saveGameFile",
                multipart::Part::reader_with_length(file, len)
                    .file_name(format!("{name}.sav"))
                    .mime_str("application/octet-stream")?,
            );
        let response = self
            .request(Some(token))
            .timeout(Duration::from_secs(180))
            .timeout(Duration::from_secs(180))
            .multipart(form)
            .send()
            .map_err(|_| {
                anyhow!("Upload connection interrupted. Refresh saves before retrying.")
            })?;
        decode_json(response, "UploadSaveGame")?;
        Ok(())
    }

    pub fn download(&self, token: &str, name: &str, path: &Path) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sav")),
            "Choose a .sav destination"
        );
        ensure!(!path.exists(), "Choose a destination that does not exist");
        let response = self
            .request(Some(token))
            .timeout(Duration::from_secs(180))
            .json(&envelope(
                "DownloadSaveGame",
                Some(json!({"SaveName":name})),
            ))
            .send()
            .map_err(|_| anyhow!("Download connection interrupted"))?;
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !response.status().is_success()
            || content_type
                .to_ascii_lowercase()
                .starts_with("application/json")
        {
            decode_json(response, "DownloadSaveGame")?;
            bail!("The server did not return a save file");
        }
        ensure!(
            response
                .headers()
                .contains_key(reqwest::header::CONTENT_DISPOSITION)
                || content_type
                    .to_ascii_lowercase()
                    .starts_with("application/octet-stream"),
            "The server did not return a save attachment"
        );
        ensure!(
            response.content_length().is_none_or(|n| n <= MAX_SAVE),
            "Save exceeds 512 MiB"
        );
        let parent = path.parent().context("Choose a destination directory")?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        let bytes = std::io::copy(&mut response.take(MAX_SAVE + 1), temp.as_file_mut())?;
        ensure!((1..=MAX_SAVE).contains(&bytes), "Invalid save size");
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path)?;
        Ok(())
    }
}

fn envelope(function: &str, data: Option<Value>) -> Value {
    match data {
        Some(data) => json!({"function": function, "data": data}),
        None => json!({"function": function, "data": {}}),
    }
}

fn decode_json(response: Response, function: &str) -> Result<Value> {
    let status = response.status();
    let denied = status.as_u16() == 401 || status.as_u16() == 403;
    let auth_handshake = matches!(
        function,
        "PasswordlessLogin"
            | "PasswordLogin"
            | "ClaimServer"
            | "SetClientPassword"
            | "SetAdminPassword"
    );
    let denied_error = || AccessFailure {
        function: function.into(),
        status,
    };
    if denied && !auth_handshake {
        return Err(denied_error().into());
    }
    let mut bytes = Vec::new();
    response
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("{function}: incomplete response"))?;
    ensure!(
        bytes.len() <= 16 * 1024 * 1024,
        "{function}: response exceeds 16 MiB"
    );
    if bytes.is_empty() {
        if denied {
            return Err(denied_error().into());
        }
        ensure!(status.is_success(), "{function}: HTTP {status}");
        return Ok(Value::Null);
    }
    let mut value: Value = serde_json::from_slice(&bytes).map_err(|_| {
        if denied {
            denied_error().into()
        } else {
            anyhow!("{function}: unexpected response (HTTP {status})")
        }
    })?;
    if let Some(error) = value["errorCode"]
        .as_str()
        .or_else(|| value["ErrorCode"].as_str())
    {
        let code: String = error
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
            .take(80)
            .collect();
        return Err(GameFailure {
            function: function.into(),
            code,
        }
        .into());
    }
    if denied {
        return Err(denied_error().into());
    }
    ensure!(status.is_success(), "{function}: HTTP {status}");
    let mut data = value["data"].take();
    if data.is_null() {
        data = value["Data"].take();
    }
    Ok(data)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub state: u8,
    pub changelist: u32,
    pub modded: bool,
    pub name: String,
}

pub fn query(address: SocketAddrV4) -> Result<Query> {
    let socket = UdpSocket::bind((*address.ip(), 0))?;
    socket.connect(address)?;
    socket.set_read_timeout(Some(Duration::from_millis(240)))?;
    let cookie = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos() as u64;
    let mut bytes = [0u8; 13];
    bytes[..4].copy_from_slice(&[0xd5, 0xf6, 0, 1]);
    bytes[4..12].copy_from_slice(&cookie.to_le_bytes());
    bytes[12] = 1;
    socket.send(&bytes)?;
    let mut response = [0u8; 4096];
    let size = socket.recv(&mut response)?;
    parse_query(&response[..size], cookie)
}

fn parse_query(bytes: &[u8], cookie: u64) -> Result<Query> {
    ensure!(
        bytes.len() >= 29 && bytes[..4] == [0xd5, 0xf6, 1, 1] && bytes.last() == Some(&1),
        "Invalid server query envelope"
    );
    ensure!(
        bytes[4..12] == cookie.to_le_bytes(),
        "Server query cookie mismatch"
    );
    let state = bytes[12];
    let changelist = u32::from_le_bytes(bytes[13..17].try_into()?);
    let flags = u64::from_le_bytes(bytes[17..25].try_into()?);
    let offset = 26 + 3 * usize::from(bytes[25]);
    let name_length = usize::from(u16::from_le_bytes(
        bytes
            .get(offset..offset + 2)
            .context("Truncated query response")?
            .try_into()?,
    ));
    ensure!(
        offset + 2 + name_length + 1 == bytes.len(),
        "Invalid server name length"
    );
    let name = String::from_utf8_lossy(&bytes[offset + 2..bytes.len() - 1])
        .chars()
        .filter(|ch| !ch.is_control())
        .take(120)
        .collect();
    Ok(Query {
        state,
        changelist,
        modded: flags & 1 != 0,
        name,
    })
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameState {
    #[serde(alias = "ActiveSessionName", default)]
    pub active_session_name: String,
    #[serde(alias = "AutoLoadSessionName", default)]
    pub auto_load_session_name: String,
    #[serde(alias = "NumConnectedPlayers")]
    pub num_connected_players: Option<u32>,
    #[serde(alias = "PlayerLimit")]
    pub player_limit: Option<u32>,
    #[serde(alias = "AverageTickRate")]
    pub average_tick_rate: Option<f32>,
    #[serde(
        alias = "IsGameRunning",
        alias = "bIsGameRunning",
        alias = "bIsgameRunning"
    )]
    pub is_game_running: Option<bool>,
    #[serde(alias = "IsGamePaused", alias = "bIsGamePaused")]
    pub is_game_paused: Option<bool>,
}

/// Commands exposed by the diagnostic console. Keep privilege changes,
/// stateful server administration and shell-like input out of this path.
pub(crate) const DIAGNOSTIC_COMMANDS: [&str; 8] = [
    "stat fps", "stat unit", "stat net", "stat none",
    "stat levels", "stat game", "stat memory", "stat help",
];

pub(crate) fn diagnostic_index(command: &str) -> Option<usize> {
    let command = command.trim();
    DIAGNOSTIC_COMMANDS
        .iter()
        .position(|allowed| allowed.eq_ignore_ascii_case(command))
}

pub(crate) fn diagnostic_accepted(response: &Value) -> Result<bool> {
    response
        .get("returnValue")
        .or_else(|| response.get("ReturnValue"))
        .and_then(Value::as_bool)
        .context("The server did not report whether it accepted the diagnostic command")
}

pub fn game_state(api: &Api, token: &str) -> Result<GameState> {
    let value = api.call(Some(token), "QueryServerState", None)?;
    let inner = value
        .get("serverGameState")
        .or_else(|| value.get("ServerGameState"))
        .context("Missing game state")?;
    match inner {
        Value::String(value) => serde_json::from_str(value).context("Decode serialized game state"),
        _ => serde_json::from_value(inner.clone()).context("Decode game state"),
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerOptions {
    #[serde(alias = "ServerOptions")]
    pub server_options: BTreeMap<String, String>,
    #[serde(alias = "PendingServerOptions", default)]
    pub pending_server_options: BTreeMap<String, String>,
}

/// Never expose arbitrary CVars as writable merely because the game reports them.
pub fn validate_server_option_patch(changes: &BTreeMap<String, String>) -> Result<()> {
    ensure!(!changes.is_empty(), "Edit an option before applying");
    for (key, value) in changes {
        match key.as_str() {
            "FG.DSAutoPause"
            | "FG.DSAutoSaveOnDisconnect"
            | "FG.EnableSeasonalEvents"
            | "FG.DisableSeasonalEvents"
            | "FG.SendGameplayData"
            | "FG.AgreeToCrashUpload" => {
                ensure!(
                    value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false"),
                    "Use On or Off for a toggle"
                );
            }
            "FG.AutosaveInterval" => ensure!(
                value
                    .parse::<f64>()
                    .is_ok_and(|v| v.is_finite() && (0.0..=7200.0).contains(&v)),
                "Enter an autosave interval from 0 to 7200 seconds. Zero disables autosave."
            ),
            "FG.ServerRestartTimeSlot" => ensure!(
                value
                    .parse::<f64>()
                    .is_ok_and(|v| v.fract() == 0.0 && (0.0..=1440.0).contains(&v)),
                "Enter a daily restart time from 0 to 1440 minutes after midnight"
            ),
            "FG.NetworkQuality" => ensure!(
                matches!(value.as_str(), "0" | "1" | "2" | "3"),
                "Choose a known network quality level"
            ),
            _ => bail!("Unrecognized or read-only server option"),
        }
    }
    Ok(())
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveHeader {
    #[serde(alias = "SaveName")]
    pub save_name: String,
    #[serde(default, alias = "MapName")]
    pub map_name: String,
    #[serde(default, alias = "BuildVersion")]
    pub build_version: Option<u32>,
    #[serde(default, alias = "SaveDateTime")]
    pub save_date_time: String,
    #[serde(default, alias = "PlayDurationSeconds")]
    pub play_duration_seconds: Option<u32>,
    #[serde(default, alias = "IsModdedSave", alias = "bIsModdedSave")]
    pub is_modded_save: Option<bool>,
    #[serde(
        default,
        alias = "IsCreativeModeEnabled",
        alias = "bIsCreativeModeEnabled"
    )]
    pub is_creative_mode_enabled: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    #[serde(alias = "SessionName")]
    pub session_name: String,
    #[serde(alias = "SaveHeaders", default)]
    pub save_headers: Vec<SaveHeader>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sessions {
    #[serde(alias = "Sessions")]
    pub sessions: Vec<Session>,
}

/// Locate an exact save from the selected server's configured save roots.
pub fn local_save_location(roots: &[&Path], name: &str) -> Result<std::path::PathBuf> {
    let stem = name.rsplit_once('.')
        .filter(|(_, ext)| ext.eq_ignore_ascii_case("sav"))
        .map_or(name, |(stem, _)| stem);
    let filename = format!("{}.sav", crate::files::save_name(stem)?);
    ensure!(!filename.to_ascii_lowercase().starts_with("serversettings."), "Server profile is not a world save");
    let mut matches: Vec<std::path::PathBuf> = Vec::new();
    for root in roots {
        for folder in [root.join("SaveGames/server"), root.join("SaveGames")] {
            let file = folder.join(&filename);
            if !fs::symlink_metadata(&file).is_ok_and(|meta| meta.file_type().is_file()) {
                continue;
            }
            let canonical = file.canonicalize()?;
            let root = root.canonicalize()?;
            ensure!(canonical.starts_with(root), "Save location is outside its configured root");
            if !matches.iter().any(|previous| crate::files::same_path(previous, &file)) {
                matches.push(file);
            }
        }
    }
    ensure!(matches.len() == 1, "Expected one local file for this save; found {}", matches.len());
    Ok(matches.remove(0))
}

pub fn local_save_files(root: &Path) -> Result<Vec<(String, u64)>> {
    let mut result = Vec::new();
    for dir in [root.join("SaveGames/server"), root.join("SaveGames")] {
        match fs::read_dir(dir) {
            Ok(files) => {
                for file in files {
                    let file = file?;
                    let path = file.path();
                    if file.file_type()?.is_file()
                        && path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("sav"))
                    {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        if !name.to_ascii_lowercase().starts_with("serversettings.") {
                            result.push((name.into_owned(), file.metadata()?.len()));
                        }
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    result.sort();
    Ok(result)
}

#[cfg(test)]
mod tests {
    #[test]
    fn local_world_location_rejects_profiles_and_ambiguous_matches() {
        use std::fs;
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("A");
        let b = temp.path().join("B");
        let sa = a.join("SaveGames/server");
        let sb = b.join("SaveGames");
        fs::create_dir_all(&sa).unwrap();
        fs::create_dir_all(&sb).unwrap();
        let target = sa.join("Copper Coast.sav");
        fs::write(&target, b"save").unwrap();
        assert_eq!(super::local_save_location(&[&a, &a, &b], "Copper Coast").unwrap(), target);
        assert!(super::local_save_location(&[&a], "../Copper Coast").is_err());
        assert!(super::local_save_location(&[&a], "ServerSettings.7777.sav").is_err());
        fs::write(sb.join("Copper Coast.sav"), b"another save").unwrap();
        assert!(super::local_save_location(&[&a, &b], "Copper Coast.sav").is_err());
        assert_eq!(fs::read(target).unwrap(), b"save");
    }

    #[test]
    fn diagnostic_console_validates_typed_commands_and_reported_success() {
        for (i, command) in super::DIAGNOSTIC_COMMANDS.into_iter().enumerate() {
            assert_eq!(super::diagnostic_index(command), Some(i));
        }
        assert_eq!(super::diagnostic_index(" STAT LEVELS "), Some(4));
        for command in ["stat fps; quit", "stat fps\nquit", "quit", "server.GenerateAPIToken", "server.SaveGame a"] {
            assert_eq!(super::diagnostic_index(command), None);
        }
        assert_eq!(super::diagnostic_accepted(&serde_json::json!({"returnValue":false})).unwrap(), false);
        assert!(super::diagnostic_accepted(&serde_json::json!({"ReturnValue":true})).unwrap());
        assert!(super::diagnostic_accepted(&serde_json::json!({"commandResult":""})).is_err());
    }

    #[test]
    fn live_options_validate_ranges_and_do_not_write_unknown_or_weather() {
        let patch = |key: &str, value: &str| {
            super::validate_server_option_patch(&std::collections::BTreeMap::from([(
                key.to_owned(),
                value.to_owned(),
            )]))
        };
        assert!(patch("FG.AutosaveInterval", "0").is_ok());
        assert!(patch("FG.AutosaveInterval", "7200.0").is_ok());
        assert!(patch("FG.AutosaveInterval", "7201").is_err());
        assert!(patch("FG.ServerRestartTimeSlot", "1440.0").is_ok());
        assert!(patch("FG.ServerRestartTimeSlot", "45.5").is_err());
        assert!(patch("FG.ServerRestartTimeSlot", "NaN").is_err());
        assert!(patch("FG.ServerRestartTimeSlot", "1441").is_err());
        assert!(patch("FG.WeatherPreset", "5").is_err());
        assert!(patch("FG.NetworkQuality", "4").is_err());
        assert!(patch("FG.DSAutoPause", "False").is_ok());
        assert!(patch("FG.DSAutoPause", "not-a-toggle").is_err());
        assert!(patch("arbitrary.option", "1").is_err());
    }

    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{Ipv4Addr, TcpListener};

    #[test]
    fn parses_loading_state_and_rejects_wrong_cookie_and_truncation() -> Result<()> {
        let mut packet = vec![0xd5, 0xf6, 1, 1];
        packet.extend(42u64.to_le_bytes());
        packet.push(2);
        packet.extend(385279u32.to_le_bytes());
        packet.extend(1u64.to_le_bytes());
        packet.extend([1, 3, 4, 0, 4, 0]);
        packet.extend(b"Test");
        packet.push(1);
        assert_eq!(
            parse_query(&packet, 42)?,
            Query {
                state: 2,
                changelist: 385279,
                modded: true,
                name: "Test".into()
            }
        );
        assert!(parse_query(&packet, 41).is_err());
        assert!(parse_query(&packet[..packet.len() - 3], 42).is_err());
        Ok(())
    }

    #[test]
    fn tls_probe_rejects_mismatch_and_pinned_request_handles_204() -> Result<()> {
        let pair = rcgen::generate_simple_self_signed(vec!["fixture.invalid".into()])?;
        let cert = pair.cert.der().clone();
        let fingerprint = format!("{:x}", Sha256::digest(cert.as_ref()));
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(pair.key_pair.serialize_der());
        let config = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![cert], key.into())?,
        );
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, listener.local_addr()?.port());
        let mock = std::thread::spawn(move || -> Result<usize> {
            let mut authenticated = 0;
            for _ in 0..3 {
                let (connection, _) = listener.accept()?;
                connection.set_read_timeout(Some(IO_TIMEOUT))?;
                let socket =
                    StreamOwned::new(rustls::ServerConnection::new(config.clone())?, connection);
                let mut reader = BufReader::new(socket);
                let mut header = String::new();
                let mut length = 0;
                let mut authorized = false;
                loop {
                    header.clear();
                    match reader.read_line(&mut header) {
                        Err(_) | Ok(0) => break,
                        Ok(_) if header == "\r\n" => {
                            let mut body = vec![0u8; length];
                            reader.read_exact(&mut body)?;
                            assert_eq!(
                                serde_json::from_slice::<Value>(&body)?["function"],
                                "Shutdown"
                            );
                            assert!(authorized);
                            reader.get_mut().write_all(
                                b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n",
                            )?;
                            reader.get_mut().flush()?;
                            authenticated += 1;
                            break;
                        }
                        Ok(_) => {
                            let lower = header.to_ascii_lowercase();
                            if let Some(value) = lower.strip_prefix("content-length:") {
                                length = value.trim().parse()?;
                            }
                            authorized |= lower.trim() == "authorization: bearer fixture-token";
                        }
                    }
                }
            }
            Ok(authenticated)
        });
        assert_eq!(probe_fingerprint(address)?, fingerprint);
        let refused = Api::new(address, &"0".repeat(64))?
            .call(Some("fixture-token"), "Shutdown", None)
            .unwrap_err();
        assert!(
            refused
                .downcast_ref::<TransportFailure>()
                .is_some_and(|error| error.pin_mismatch)
        );
        assert!(
            Api::new(address, &fingerprint)?
                .call(Some("fixture-token"), "Shutdown", None)?
                .is_null()
        );
        assert_eq!(mock.join().unwrap()?, 1);
        Ok(())
    }

    #[test]
    fn password_error_codes_are_not_confused_with_generic_access_failures() -> Result<()> {
        fn decode(status: &str, body: &str, function: &str) -> Result<Value> {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            let address = listener.local_addr()?;
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let mock = std::thread::spawn(move || -> Result<()> {
                let (socket, _) = listener.accept()?;
                socket.set_read_timeout(Some(IO_TIMEOUT))?;
                let mut reader = BufReader::new(socket);
                let mut header = String::new();
                loop {
                    header.clear();
                    if reader.read_line(&mut header)? == 0 || header == "\r\n" {
                        break;
                    }
                }
                reader.get_mut().write_all(response.as_bytes())?;
                Ok(())
            });
            let response = Client::builder()
                .no_proxy()
                .timeout(IO_TIMEOUT)
                .build()?
                .get(format!("http://{address}/"))
                .send()?;
            mock.join().unwrap()?;
            decode_json(response, function)
        }

        let error = decode(
            "403 Forbidden",
            r#"{"errorCode":"passwordless_login_not_possible"}"#,
            "PasswordlessLogin",
        )
        .unwrap_err();
        assert!(game_error(&error, "passwordless_login_not_possible"));
        let error = decode(
            "401 Unauthorized",
            r#"{"ErrorCode":"wrong_password"}"#,
            "PasswordLogin",
        )
        .unwrap_err();
        assert!(game_error(&error, "wrong_password"));
        let error = decode(
            "429 Too Many Requests",
            r#"{"errorCode":"busy"}"#,
            "PasswordlessLogin",
        )
        .unwrap_err();
        assert!(!game_error(&error, "passwordless_login_not_possible"));
        let error = decode(
            "401 Unauthorized",
            r#"{"errorCode":"wrong_password"}"#,
            "VerifyAuthenticationToken",
        )
        .unwrap_err();
        assert!(error.downcast_ref::<AccessFailure>().is_some());
        Ok(())
    }
}

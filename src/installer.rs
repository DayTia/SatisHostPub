#[cfg(windows)]
#[path = "installer/windows.rs"]
mod windows;

#[cfg(windows)]
#[allow(dead_code)] // The native fixture compiles installer.rs independently.
pub(crate) fn verify_microsoft_redist(
    path: &std::path::Path,
    file: &std::fs::File,
) -> anyhow::Result<()> {
    let signer = windows::signer_for(path, file).map_err(|err| anyhow::anyhow!("{err}"))?;
    anyhow::ensure!(
        signer.common_name == "Microsoft Corporation"
            && signer.organization == "Microsoft Corporation",
        "Windows did not verify Microsoft Corporation as the prerequisite's publisher."
    );
    Ok(())
}
use crate::files::{self, Config};
use crate::steam;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const URL: &str = "https://steamcdn-a.akamaihd.net/client/installer/steamcmd.zip";
const ROOT: &str = "steamcmd-managed";
const EXE: &str = "steamcmd.exe";
const ZIP_LIMIT: usize = 8 * 1024 * 1024;
const EXE_LIMIT: u64 = 16 * 1024 * 1024;
const FREE_SPACE: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Network,
    Tls,
    Http,
    Package,
    Signature,
    Publisher,
    Permission,
    Disk,
    Bootstrap,
    Timeout,
    Busy,
    Cancelled,
    Storage,
}

#[derive(Clone, Debug)]
pub struct Error {
    pub kind: ErrorKind,
    detail: String,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    fn io(error: std::io::Error, operation: &str) -> Self {
        Self::io_ref(&error, operation)
    }

    fn io_ref(error: &std::io::Error, operation: &str) -> Self {
        let kind = match (error.kind(), error.raw_os_error()) {
            (std::io::ErrorKind::PermissionDenied, _) => ErrorKind::Permission,
            (std::io::ErrorKind::StorageFull, _) | (_, Some(39 | 112)) => ErrorKind::Disk,
            (_, Some(32 | 33 | 183)) => ErrorKind::Busy,
            _ => ErrorKind::Storage,
        };
        Self::new(kind, format!("{operation} ({error})"))
    }

    fn storage(error: anyhow::Error) -> Self {
        for cause in error.chain() {
            if let Some(io) = cause.downcast_ref::<std::io::Error>() {
                return Self::io_ref(io, "Check the writable SatisHost data folder");
            }
            if let Some(persist) = cause.downcast_ref::<tempfile::PersistError>() {
                return Self::io_ref(
                    &persist.error,
                    "Commit the SteamCMD selection or setup record",
                );
            }
        }
        Self::new(ErrorKind::Storage, error.to_string())
    }

    pub fn advice(&self) -> &'static str {
        match self.kind {
            ErrorKind::Network | ErrorKind::Tls | ErrorKind::Http => {
                "Check connectivity to Valve and try again. HTTPS trust and the vendor URL are required."
            }
            ErrorKind::Package | ErrorKind::Signature | ErrorKind::Publisher => {
                "Retry from Valve or use Browse to select a separately verified SteamCMD copy."
            }
            ErrorKind::Permission | ErrorKind::Storage => {
                "Check the SatisHost data folder and its permissions. Setup uses per-user storage."
            }
            ErrorKind::Disk => "Free space on the SatisHost data drive and retry.",
            ErrorKind::Bootstrap | ErrorKind::Timeout => {
                "Check Valve connectivity and try again, or browse for a working copy."
            }
            ErrorKind::Busy => "Wait for the current operation or review a new setup plan.",
            ErrorKind::Cancelled => "Review the setup plan again to retry.",
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Intent {
    Install,
    Repair,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: String,
    pub intent: Intent,
    pub previous_override: Option<PathBuf>,
    pub previous_selection: Option<PathBuf>,
}

impl Plan {
    pub fn new(
        intent: Intent,
        config: &Config,
        selection: Option<&steam::Executable>,
    ) -> Result<Self> {
        let millis = steam::timestamp().map_err(Error::storage)?;
        let id = format!("copy-{millis}-{}", std::process::id());
        let plan = Self {
            id,
            intent,
            previous_override: config.steam.clone(),
            previous_selection: selection.map(|exe| exe.path.clone()),
        };
        plan.check_selection(config, selection)?;
        Ok(plan)
    }

    pub fn check_selection(
        &self,
        config: &Config,
        selection: Option<&steam::Executable>,
    ) -> Result<()> {
        if config.steam != self.previous_override
            || selection.map(|exe| &exe.path) != self.previous_selection.as_ref()
            || (self.intent == Intent::Install && selection.is_some_and(|exe| exe.file.is_ok()))
        {
            return Err(Error::new(
                ErrorKind::Busy,
                "The SteamCMD selection changed. Review a new setup plan.",
            ));
        }
        Ok(())
    }

    pub fn destination(&self, data: &Path) -> PathBuf {
        data.join(ROOT).join("versions").join(&self.id).join(EXE)
    }

    fn valid(&self) -> bool {
        self.id.strip_prefix("copy-").is_some_and(|id| {
            id.split_once('-').is_some_and(|(time, pid)| {
                !time.is_empty()
                    && time.len() <= 20
                    && time.bytes().all(|b| b.is_ascii_digit())
                    && !pid.is_empty()
                    && pid.len() <= 10
                    && pid.bytes().all(|b| b.is_ascii_digit())
            })
        }) && self
            .previous_override
            .iter()
            .chain(&self.previous_selection)
            .all(|path| path.is_absolute())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Preparing,
    Downloading(Option<u8>),
    Extracting,
    VerifyBootstrap,
    Bootstrap,
    RuntimeDownload(u8),
    RuntimeInstalling,
    RuntimeChecking,
    VerifyInstalled,
    HealthCheck,
    Publish,
    Activate,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Preparing => "Preparing SteamCMD setup",
            Self::Downloading(_) => "Downloading Valve SteamCMD",
            Self::Extracting => "Extracting the SteamCMD executable",
            Self::VerifyBootstrap => "Verifying the Valve bootstrap signature",
            Self::Bootstrap => "Setting up SteamCMD",
            Self::RuntimeDownload(_) => "Downloading the SteamCMD runtime update",
            Self::RuntimeInstalling => "Installing the SteamCMD runtime update",
            Self::RuntimeChecking => "Checking the SteamCMD runtime",
            Self::VerifyInstalled => "Verifying the installed executable",
            Self::HealthCheck => "Checking SteamCMD startup",
            Self::Publish => "Saving the verified SteamCMD copy",
            Self::Activate => "Selecting the new SteamCMD copy",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub enum Status {
    #[default]
    Idle,
    Review(Plan),
    Interrupted(Plan),
    Running {
        plan: Plan,
        phase: Phase,
        cancelling: bool,
    },
    Failed {
        plan: Plan,
        error: Error,
    },
    Cancelled(Plan),
    Ready(PathBuf),
}

impl Status {
    pub fn running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Signer {
    common_name: String,
    organization: String,
}

fn valve(signer: Signer) -> Result<Signer> {
    match (signer.common_name.as_str(), signer.organization.as_str()) {
        ("Valve", "Valve") | ("Valve Corp.", "Valve Corp.") => Ok(signer),
        ("", _) | (_, "") => Err(Error::new(
            ErrorKind::Signature,
            "The trusted signer is missing a publisher attribute.",
        )),
        _ => Err(Error::new(
            ErrorKind::Publisher,
            "Windows trusts the signature, but its publisher is outside the supported Valve identities.",
        )),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Provenance {
    plan: Plan,
    source: String,
    zip_sha256: String,
    exe_sha256: String,
    bootstrap_signer: Signer,
    installed_signer: Signer,
}

#[derive(Clone, Debug)]
pub struct Restore {
    pub current: PathBuf,
    pub previous_override: Option<PathBuf>,
    pub previous_selection: Option<PathBuf>,
}

pub struct Store {
    data: PathBuf,
}

impl Store {
    pub fn open(data: &Path, config: &Config) -> Result<Self> {
        if !data.is_absolute() || !files::ensure_plain(data).map_err(Error::storage)?.is_dir() {
            return Err(Error::new(
                ErrorKind::Storage,
                "Choose an absolute, ordinary SatisHost data folder.",
            ));
        }
        let data_path = resolved_path(data);
        for path in [
            &config.server,
            &config.saved,
            &Config::default().server,
            &Config::default().saved,
        ] {
            let protected = resolved_path(path);
            if overlaps(&data_path, &protected) {
                return Err(Error::new(
                    ErrorKind::Storage,
                    "SteamCMD setup requires app data separate from the game and saved data.",
                ));
            }
        }
        let store = Self {
            data: data.to_path_buf(),
        };
        for dir in [store.root(), store.versions()] {
            if let Some(meta) = plain_entry(&dir)?
                && !meta.is_dir()
            {
                return Err(Error::new(
                    ErrorKind::Storage,
                    "SteamCMD storage must be an ordinary folder.",
                ));
            }
        }
        Ok(store)
    }

    fn root(&self) -> PathBuf {
        self.data.join(ROOT)
    }

    fn versions(&self) -> PathBuf {
        self.root().join("versions")
    }

    fn read_json<T: serde::de::DeserializeOwned>(&self, path: &Path) -> Result<Option<T>> {
        let Some(meta) = plain_entry(path)? else {
            return Ok(None);
        };
        if !meta.is_file() || meta.len() > 64 * 1024 {
            return Err(Error::new(
                ErrorKind::Storage,
                "Invalid SteamCMD setup record.",
            ));
        }
        let bytes =
            fs::read(path).map_err(|err| Error::io(err, "Read the SteamCMD setup record"))?;
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| Error::new(ErrorKind::Storage, "Invalid SteamCMD setup record."))
    }

    pub fn pending(&self) -> Result<Option<Plan>> {
        let plan: Option<Plan> = self.read_json(&self.root().join("pending.json"))?;
        if plan.as_ref().is_some_and(|plan| !plan.valid()) {
            return Err(Error::new(
                ErrorKind::Storage,
                "Invalid pending SteamCMD setup plan.",
            ));
        }
        Ok(plan)
    }

    pub fn clear_pending(&self, plan: &Plan) -> Result<()> {
        if self.pending()?.as_ref() == Some(plan) {
            fs::remove_file(self.root().join("pending.json"))
                .map_err(|err| Error::io(err, "Clear the SteamCMD setup journal"))?;
        }
        Ok(())
    }

    fn provenance(&self, folder: &Path) -> Result<Option<Provenance>> {
        if let Some(meta) = plain_entry(folder)?
            && meta.is_dir()
        {
            return self.read_json(&folder.join("provenance.json"));
        }
        Ok(None)
    }

    pub fn activate(
        &self,
        plan: &Plan,
        config: &Config,
        selection: Option<&steam::Executable>,
        path: &Path,
    ) -> Result<Config> {
        plan.check_selection(config, selection)?;
        if !plan.valid() || path != plan.destination(&self.data) {
            return Err(Error::new(
                ErrorKind::Storage,
                "The prepared path does not match the confirmed SteamCMD copy.",
            ));
        }
        let entry = self
            .provenance(path.parent().unwrap())?
            .filter(|entry| entry.plan == *plan && entry.source == URL)
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Storage,
                    "The prepared SteamCMD provenance is missing.",
                )
            })?;
        if !plain_entry(path)?.is_some_and(|meta| meta.is_file())
            || exe_hash(path)? != entry.exe_sha256
        {
            return Err(Error::new(
                ErrorKind::Signature,
                "The prepared file changed before selection.",
            ));
        }
        self.save_selection(config, Some(path.to_path_buf()))
    }

    pub fn restore_selection(&self, config: &Config, current: &Path) -> Result<Config> {
        if config.steam.as_deref() != Some(current) {
            return Err(Error::new(
                ErrorKind::Busy,
                "The active SteamCMD selection changed. Review the action again.",
            ));
        }
        let entry = self.restore(current).ok_or_else(|| {
            Error::new(
                ErrorKind::Storage,
                "No previous SteamCMD selection is available for this copy.",
            )
        })?;
        self.save_selection(config, entry.previous_override)
    }

    fn save_selection(&self, config: &Config, override_path: Option<PathBuf>) -> Result<Config> {
        let mut next = config.clone();
        next.steam = override_path;
        next.validate().map_err(Error::storage)?;
        files::atomic_json(&self.data.join("settings.json"), &next).map_err(Error::storage)?;
        Ok(next)
    }

    pub fn restore(&self, current: &Path) -> Option<Restore> {
        let folder = current.parent()?;
        if folder.parent()? != self.versions() || current.file_name()? != EXE {
            return None;
        }
        let entry = self.provenance(folder).ok()??;
        if !entry.plan.valid()
            || entry.source != URL
            || entry.plan.destination(&self.data) != current
            || entry.plan.previous_override.as_deref() == Some(current)
        {
            return None;
        }
        Some(Restore {
            current: current.to_path_buf(),
            previous_override: entry.plan.previous_override,
            previous_selection: entry.plan.previous_selection,
        })
    }
}

fn plain_entry(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(_) => files::ensure_plain(path).map(Some).map_err(Error::storage),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::io(error, "Inspect SteamCMD setup storage")),
    }
}

fn resolved_path(path: &Path) -> String {
    // Resolve an existing ancestor too, so a missing child of an aliased directory is checked.
    let resolved = path
        .ancestors()
        .find_map(|parent| {
            let canonical = parent.canonicalize().ok()?;
            let suffix = path.strip_prefix(parent).ok()?;
            Some(canonical.join(suffix))
        })
        .unwrap_or_else(|| path.to_path_buf());
    resolved
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn overlaps(a: &str, b: &str) -> bool {
    fn contains(parent: &str, child: &str) -> bool {
        parent == child
            || child
                .strip_prefix(parent)
                .is_some_and(|tail| tail.starts_with('\\'))
    }
    contains(a, b) || contains(b, a)
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(Error::new(
            ErrorKind::Cancelled,
            "SteamCMD setup was cancelled.",
        ))
    } else {
        Ok(())
    }
}

trait Services {
    fn download(&self, cancel: &AtomicBool, progress: &mut dyn FnMut(u8)) -> Result<Vec<u8>>;
    fn signer(&self, path: &Path) -> Result<Signer>;
    fn quit(
        &self,
        path: &Path,
        timeout: Duration,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Phase),
    ) -> Result<u32>;
}

struct Valve;

impl Services for Valve {
    fn download(&self, cancel: &AtomicBool, progress: &mut dyn FnMut(u8)) -> Result<Vec<u8>> {
        let client = reqwest::blocking::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(45))
            .build()
            .map_err(download_error)?;
        check_cancel(cancel)?;
        let mut response = client.get(URL).send().map_err(download_error)?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(Error::new(
                ErrorKind::Http,
                format!(
                    "Valve returned HTTP {}. Redirects are refused.",
                    response.status().as_u16()
                ),
            ));
        }
        let total = response.content_length();
        if total.is_some_and(|len| len > ZIP_LIMIT as u64) {
            return Err(Error::new(
                ErrorKind::Package,
                "Valve's SteamCMD ZIP exceeds the 8 MiB limit.",
            ));
        }
        let mut bytes = Vec::new();
        let mut last_percent = download_percent(0, total);
        if let Some(percent) = last_percent {
            progress(percent);
        }
        let mut buf = [0u8; 32 * 1024];
        loop {
            check_cancel(cancel)?;
            let read = response.read(&mut buf).map_err(|error| {
                if let Some(request) = error
                    .get_ref()
                    .and_then(|cause| cause.downcast_ref::<reqwest::Error>())
                {
                    download_error_ref(request)
                } else {
                    Error::new(ErrorKind::Network, "The SteamCMD download was interrupted.")
                }
            })?;
            if read == 0 {
                break;
            }
            if bytes.len() + read > ZIP_LIMIT {
                return Err(Error::new(
                    ErrorKind::Package,
                    "Valve's SteamCMD ZIP exceeds the 8 MiB limit.",
                ));
            }
            bytes.extend_from_slice(&buf[..read]);
            if let Some(percent) = download_percent(bytes.len() as u64, total)
                && last_percent != Some(percent)
            {
                last_percent = Some(percent);
                progress(percent);
            }
        }
        Ok(bytes)
    }

    fn signer(&self, path: &Path) -> Result<Signer> {
        #[cfg(windows)]
        {
            windows::signer(path)
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            Err(Error::new(
                ErrorKind::Signature,
                "SteamCMD setup requires Windows Authenticode.",
            ))
        }
    }

    fn quit(
        &self,
        path: &Path,
        timeout: Duration,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Phase),
    ) -> Result<u32> {
        #[cfg(windows)]
        {
            windows::quit(path, timeout, cancel, progress)
        }
        #[cfg(not(windows))]
        {
            let _ = (path, timeout, cancel, progress);
            Err(Error::new(
                ErrorKind::Bootstrap,
                "Windows is required to run SteamCMD.",
            ))
        }
    }
}

fn download_percent(received: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|&size| size > 0 && received <= size)?;
    Some((u128::from(received) * 100 / u128::from(total)) as u8)
}

// Valve's signed updater writes e.g. "Downloading update (4,348 of 28,610 KB)..."
// to its own bootstrap_log.txt. These are per-download counters, not a percent
// of all setup; in particular the bootstrap can relaunch and fetch another set.
#[cfg(any(windows, test))]
mod runtime_progress {
    use super::*;
    use std::io::{Seek, SeekFrom};

    fn counter(value: &str) -> Option<u64> {
        let mut groups = value.split(',');
        let first = groups.next()?;
        if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if value.contains(',') && first.len() > 3 {
            return None;
        }
        let mut number = first.parse::<u64>().ok()?;
        for g in groups {
            if g.len() != 3 || !g.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            number = number
                .checked_mul(1000)?
                .checked_add(g.parse::<u64>().ok()?)?;
        }
        Some(number)
    }

    pub(super) fn measured_phase(line: &str) -> Option<Phase> {
        let (_, message) = line.trim_end().strip_prefix('[')?.split_once("] ")?;
        match message {
            "Applying update..."
            | "Extracting package..."
            | "Installing update..."
            | "Download Complete." => Some(Phase::RuntimeInstalling),
            "Checking for update on startup"
            | "Checking for available update..."
            | "Checking for available updates..."
            | "Verifying installation..."
            | "Verifying all executable checksums" => Some(Phase::RuntimeChecking),
            _ => {
                let amounts = message
                    .strip_prefix("Downloading update (")?
                    .strip_suffix(" KB)...")?;
                let (done, total) = amounts.split_once(" of ")?;
                download_percent(counter(done)?, Some(counter(total)?)).map(Phase::RuntimeDownload)
            }
        }
    }

    pub(super) struct Log {
        path: PathBuf,
        offset: u64,
        partial: Vec<u8>,
        skip_line: bool,
        last: Option<Phase>,
    }

    impl Log {
        // A second health check must not redisplay counters from the first run.
        pub(super) fn from_current_end(stage: &Path) -> Self {
            let path = stage.join("logs").join("bootstrap_log.txt");
            let offset = Self::len(&path).unwrap_or(0);
            Self {
                path,
                offset,
                partial: Vec::new(),
                skip_line: false,
                last: None,
            }
        }

        fn len(path: &Path) -> Option<u64> {
            let parent = files::ensure_plain(path.parent()?).ok()?;
            if !parent.is_dir() {
                return None;
            }
            let file = files::ensure_plain(path).ok()?;
            file.is_file().then(|| file.len())
        }

        // Optional telemetry. A missing, locked or unrecognized log must never
        // delay cancellation or turn a successful, verified installation into a failure.
        pub(super) fn poll(&mut self, emit: &mut dyn FnMut(Phase)) {
            let Some(len) = Self::len(&self.path) else {
                return;
            };
            if len < self.offset {
                self.offset = 0;
                self.partial.clear();
                self.skip_line = false;
            }
            if len == self.offset {
                return;
            }
            if len - self.offset > 32 * 1024 {
                self.offset = len - 32 * 1024;
                self.partial.clear();
                self.skip_line = true;
            }
            let Ok(mut file) = fs::File::open(&self.path) else {
                return;
            };
            if file.seek(SeekFrom::Start(self.offset)).is_err() {
                return;
            }
            let mut bytes = Vec::new();
            if file
                .take(len - self.offset)
                .read_to_end(&mut bytes)
                .is_err()
            {
                return;
            }
            self.offset += bytes.len() as u64;
            for byte in bytes {
                if byte == b'\n' {
                    if !self.skip_line
                        && let Ok(line) = std::str::from_utf8(&self.partial)
                        && let Some(next) = measured_phase(line)
                        && self.last != Some(next)
                    {
                        self.last = Some(next);
                        emit(next);
                    }
                    self.partial.clear();
                    self.skip_line = false;
                } else if self.partial.len() >= 1024 {
                    self.partial.clear();
                    self.skip_line = true;
                } else if !self.skip_line {
                    self.partial.push(byte);
                }
            }
        }
    }
}

fn download_error(error: reqwest::Error) -> Error {
    download_error_ref(&error)
}

fn download_error_ref(error: &reqwest::Error) -> Error {
    if error.is_timeout() {
        return Error::new(ErrorKind::Timeout, "The Valve SteamCMD download timed out.");
    }
    let tls = std::iter::successors(Some(error as &dyn std::error::Error), |cause| {
        cause.source()
    })
    .any(|cause| cause.downcast_ref::<rustls::Error>().is_some());
    if tls {
        Error::new(
            ErrorKind::Tls,
            "The HTTPS connection to Valve failed TLS validation or negotiation.",
        )
    } else {
        Error::new(
            ErrorKind::Network,
            "Could not download SteamCMD from Valve.",
        )
    }
}

fn contains_one_central_entry(bytes: &[u8]) -> bool {
    // The Valve package is a single-file, single-disk ZIP32 with no ZIP comment.
    // Check the directory count before ZipArchive indexes entries by name.
    let Some(end) = bytes.last_chunk::<22>() else {
        return false;
    };
    if &end[..12] != b"PK\x05\x06\0\0\0\0\x01\0\x01\0" || end[20..] != [0, 0] {
        return false;
    }
    let size = u32::from_le_bytes(end[12..16].try_into().unwrap()) as usize;
    let start = u32::from_le_bytes(end[16..20].try_into().unwrap()) as usize;
    let Some(directory) = bytes.get(start..bytes.len() - 22) else {
        return false;
    };
    let Some(header) = directory.first_chunk::<46>() else {
        return false;
    };
    if &header[..4] != b"PK\x01\x02" || header[42..46] != [0; 4] {
        return false;
    }
    let variable_fields: usize = header[28..34]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|value| usize::from(u16::from_le_bytes(*value)))
        .sum();
    size == directory.len() && size == header.len() + variable_fields
}

fn extract(bytes: &[u8], path: &Path, cancel: &AtomicBool) -> Result<()> {
    let package = || {
        Error::new(
            ErrorKind::Package,
            "Expected a ZIP containing only a regular steamcmd.exe.",
        )
    };
    if bytes.len() > ZIP_LIMIT || !contains_one_central_entry(bytes) {
        return Err(package());
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| package())?;
    if zip.len() != 1 {
        return Err(package());
    }
    let mut entry = zip.by_index(0).map_err(|_| package())?;
    if entry.name_raw() != EXE.as_bytes()
        || !entry.is_file()
        || entry.is_symlink()
        || entry.encrypted()
        || entry
            .unix_mode()
            .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000))
        || !matches!(
            entry.compression(),
            zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
        )
        || entry.size() == 0
        || entry.size() > EXE_LIMIT
    {
        return Err(package());
    }
    let expected = entry.size();
    let mut output = fs::File::options()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|err| Error::io(err, "Create the staged SteamCMD executable"))?;
    let mut total = 0;
    let mut buf = [0u8; 32 * 1024];
    loop {
        check_cancel(cancel)?;
        let n = entry.read(&mut buf).map_err(|_| package())?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > expected {
            return Err(package());
        }
        output
            .write_all(&buf[..n])
            .map_err(|err| Error::io(err, "Write the staged SteamCMD executable"))?;
    }
    if total != expected {
        return Err(package());
    }
    output
        .sync_all()
        .map_err(|err| Error::io(err, "Flush the staged SteamCMD executable"))
}

fn verify(path: &Path, services: &impl Services) -> Result<Signer> {
    if !plain_entry(path)?
        .is_some_and(|meta| meta.is_file() && (1..=EXE_LIMIT).contains(&meta.len()))
    {
        return Err(Error::new(
            ErrorKind::Signature,
            "The staged SteamCMD executable is missing or is not an ordinary file.",
        ));
    }
    valve(services.signer(path)?)
}

fn quit_error(code: u32) -> Error {
    Error::new(
        ErrorKind::Bootstrap,
        format!("SteamCMD +quit exited with Windows status 0x{code:08X}."),
    )
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn exe_hash(path: &Path) -> Result<String> {
    let file =
        fs::File::open(path).map_err(|err| Error::io(err, "Read SteamCMD for provenance"))?;
    let mut bytes = Vec::new();
    file.take(EXE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| Error::io(err, "Read SteamCMD for provenance"))?;
    if bytes.len() as u64 > EXE_LIMIT {
        return Err(Error::new(
            ErrorKind::Signature,
            "The SteamCMD executable exceeds the verification limit.",
        ));
    }
    Ok(sha256(&bytes))
}

fn mkdir(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(Error::io(error, "Create the SteamCMD storage folder")),
    }
    if !plain_entry(path)?.is_some_and(|meta| meta.is_dir()) {
        return Err(Error::new(
            ErrorKind::Storage,
            "SteamCMD storage must be an ordinary folder.",
        ));
    }
    Ok(())
}

pub fn setup(
    store: &Store,
    plan: &Plan,
    cancel: &AtomicBool,
    progress: impl FnMut(Phase),
) -> Result<PathBuf> {
    prepare(store, plan, cancel, &Valve, progress)
}

fn prepare(
    store: &Store,
    plan: &Plan,
    cancel: &AtomicBool,
    services: &impl Services,
    mut progress: impl FnMut(Phase),
) -> Result<PathBuf> {
    if !plan.valid() {
        return Err(Error::new(
            ErrorKind::Storage,
            "Invalid SteamCMD setup plan.",
        ));
    }
    check_cancel(cancel)?;
    progress(Phase::Preparing);
    mkdir(&store.root())?;
    mkdir(&store.versions())?;
    let destination = plan.destination(&store.data);
    let folder = destination.parent().unwrap();
    if plain_entry(folder)?.is_some() {
        progress(Phase::VerifyInstalled);
        let entry = store
            .provenance(folder)?
            .filter(|entry| entry.plan == *plan && entry.source == URL)
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Storage,
                    "This destination already exists. Review a new setup plan.",
                )
            })?;
        if verify(&destination, services)? != entry.installed_signer
            || exe_hash(&destination)? != entry.exe_sha256
        {
            return Err(Error::new(
                ErrorKind::Signature,
                "The prepared SteamCMD copy changed. Review a new setup plan.",
            ));
        }
        check_cancel(cancel)?;
        return Ok(destination);
    }
    if fs2::available_space(store.root())
        .map_err(|err| Error::io(err, "Check available SteamCMD staging space"))?
        < FREE_SPACE
    {
        return Err(Error::new(
            ErrorKind::Disk,
            "SteamCMD setup needs 256 MiB free on the app data drive.",
        ));
    }

    files::atomic_json(&store.root().join("pending.json"), plan).map_err(Error::storage)?;
    let stage = tempfile::Builder::new()
        .prefix("stage-")
        .tempdir_in(store.root())
        .map_err(|err| Error::io(err, "Create the disposable SteamCMD stage"))?;
    let path = stage.path().join(EXE);
    progress(Phase::Downloading(None));
    let archive = services.download(cancel, &mut |percent| {
        progress(Phase::Downloading(Some(percent)));
    })?;
    progress(Phase::Extracting);
    extract(&archive, &path, cancel)?;
    check_cancel(cancel)?;
    progress(Phase::VerifyBootstrap);
    let bootstrap_signer = verify(&path, services)?;
    let original_hash = exe_hash(&path)?;
    check_cancel(cancel)?;
    progress(Phase::Bootstrap);
    let bootstrap_exit = services.quit(&path, Duration::from_secs(180), cancel, &mut progress)?;
    check_cancel(cancel)?;
    // Valve bootstrap was observed to exit 7 or Windows -2 after replacing itself.
    // Require different bytes, a trusted replacement and a separate zero-exit startup.
    if bootstrap_exit != 0
        && (!matches!(bootstrap_exit, 7 | 0xFFFF_FFFE) || exe_hash(&path)? == original_hash)
    {
        return Err(quit_error(bootstrap_exit));
    }
    // SteamCMD may download another update during its next start. A bounded
    // retry does not accept a nonzero exit and never runs an unverified image.
    let mut health_exit = 0u32;
    for attempt in 0..3 {
        progress(Phase::VerifyInstalled);
        verify(&path, services)?;
        check_cancel(cancel)?;
        progress(Phase::HealthCheck);
        health_exit = services.quit(&path, Duration::from_secs(60), cancel, &mut progress)?;
        if health_exit == 0 {
            break;
        }
        if !matches!(health_exit, 7 | 0xFFFF_FFFE) {
            break;
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(650));
        }
    }
    if health_exit != 0 {
        return Err(Error::new(
            ErrorKind::Bootstrap,
            format!(
                "The signed SteamCMD update was unpacked, but its clean startup check returned 0x{health_exit:08X}."
            ),
        ));
    }
    check_cancel(cancel)?;
    let installed_signer = verify(&path, services)?;
    let entry = Provenance {
        plan: plan.clone(),
        source: URL.into(),
        zip_sha256: sha256(&archive),
        exe_sha256: exe_hash(&path)?,
        bootstrap_signer,
        installed_signer,
    };
    files::atomic_json(&stage.path().join("provenance.json"), &entry).map_err(Error::storage)?;
    check_cancel(cancel)?;
    progress(Phase::Publish);
    fs::rename(stage.path(), folder)
        .map_err(|err| Error::io(err, "Publish the verified SteamCMD copy"))?;
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn archive(name: &str, symlink: bool, contents: &[u8]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        if symlink {
            writer.add_symlink(name, "../target.exe", options).unwrap();
        } else {
            writer.start_file(name, options).unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn valid_signer() -> Signer {
        Signer {
            common_name: "Valve".into(),
            organization: "Valve".into(),
        }
    }

    #[derive(Clone)]
    enum Signing {
        Valid,
        Missing,
        Untrusted,
        WrongPublisher,
        Replaced,
    }

    #[test]
    fn archive_percent_requires_a_known_nonzero_total() {
        assert_eq!(download_percent(512, None), None);
        assert_eq!(download_percent(0, Some(0)), None);
        assert_eq!(download_percent(1001, Some(1000)), None);
        assert_eq!(download_percent(0, Some(1000)), Some(0));
        assert_eq!(download_percent(429, Some(1000)), Some(42));
        assert_eq!(download_percent(1000, Some(1000)), Some(100));
    }

    #[test]
    fn real_valve_runtime_counters_are_per_download_not_whole_setup() {
        use runtime_progress::measured_phase as parse;
        let runtime = |message: &str| parse(&format!("[2026-11-27 01:00:49] {message}"));
        // Observed on the isolated 32-bit bootstrap, followed by the 64-bit update.
        assert_eq!(
            runtime("Downloading update (4,348 of 28,610 KB)..."),
            Some(Phase::RuntimeDownload(15))
        );
        assert_eq!(
            runtime("Downloading update (28,610 of 28,610 KB)..."),
            Some(Phase::RuntimeDownload(100))
        );
        assert_eq!(
            runtime("Extracting package..."),
            Some(Phase::RuntimeInstalling)
        );
        assert_eq!(
            runtime("Downloading update (58 of 30,203 KB)..."),
            Some(Phase::RuntimeDownload(0))
        );
        assert_eq!(
            runtime("Verifying installation..."),
            Some(Phase::RuntimeChecking)
        );
        for invalid in [
            "Downloading update (4,3 of 20 KB)...",
            "Downloading update (21 of 20 KB)...",
            "Downloading update (0 of 0 KB)...",
            "Downloading update (9 of ? KB)...",
            "Downloading update (18446744073709551616 of 5 KB)...",
            "Manifest download: finished",
        ] {
            assert_eq!(runtime(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn runtime_log_skips_previous_launch_and_only_emits_complete_new_lines() {
        let temp = tempfile::tempdir().unwrap();
        let logs = temp.path().join("logs");
        fs::create_dir(&logs).unwrap();
        let path = logs.join("bootstrap_log.txt");
        fs::write(&path, "[time] Downloading update (90 of 100 KB)...\n").unwrap();
        let mut log = runtime_progress::Log::from_current_end(temp.path());
        let mut events = Vec::new();
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        write!(file, "[time] Downloading update (2,600").unwrap();
        log.poll(&mut |p| events.push(p));
        assert!(events.is_empty());
        write!(
            file,
            " of 10,000 KB)...\r\n[time] Downloading update (2,650 of 10,000 KB)...\n"
        )
        .unwrap();
        log.poll(&mut |p| events.push(p));
        assert_eq!(events, [Phase::RuntimeDownload(26)]);
        // Never treat a suffix of an oversized line as a fresh update event.
        write!(
            file,
            "{}[time] Downloading update (99 of 100 KB)...\n[time] Extracting package...\n",
            "x".repeat(40_000)
        )
        .unwrap();
        log.poll(&mut |p| events.push(p));
        assert_eq!(
            events,
            [Phase::RuntimeDownload(26), Phase::RuntimeInstalling]
        );
        drop(file);
        fs::write(&path, "[time] Verifying installation...\n").unwrap();
        log.poll(&mut |p| events.push(p));
        assert_eq!(events.last(), Some(&Phase::RuntimeChecking));
    }

    struct Fixtures {
        signing: Signing,
        download_count: Cell<u32>,
        quit_count: Cell<u32>,
        fail_first_quit: bool,
        first_exit: u32,
        replace_on_first_quit: bool,
    }

    impl Fixtures {
        fn new(signing: Signing) -> Self {
            Self {
                signing,
                download_count: Cell::new(0),
                quit_count: Cell::new(0),
                fail_first_quit: false,
                first_exit: 0,
                replace_on_first_quit: false,
            }
        }
    }

    impl Services for Fixtures {
        fn download(&self, _cancel: &AtomicBool, progress: &mut dyn FnMut(u8)) -> Result<Vec<u8>> {
            self.download_count.set(self.download_count.get() + 1);
            progress(42);
            progress(100);
            Ok(archive(EXE, false, b"fixture stub"))
        }

        fn signer(&self, _path: &Path) -> Result<Signer> {
            match self.signing {
                Signing::Valid => Ok(valid_signer()),
                Signing::Missing => Ok(Signer {
                    common_name: String::new(),
                    organization: "Valve".into(),
                }),
                Signing::Untrusted => Err(Error::new(ErrorKind::Signature, "untrusted fixture")),
                Signing::WrongPublisher => Ok(Signer {
                    common_name: "Valve".into(),
                    organization: "Valve Utilities".into(),
                }),
                Signing::Replaced if self.quit_count.get() != 0 => Err(Error::new(
                    ErrorKind::Signature,
                    "updated executable failed trust",
                )),
                Signing::Replaced => Ok(valid_signer()),
            }
        }

        fn quit(
            &self,
            path: &Path,
            _timeout: Duration,
            cancel: &AtomicBool,
            _progress: &mut dyn FnMut(Phase),
        ) -> Result<u32> {
            check_cancel(cancel)?;
            let count = self.quit_count.get() + 1;
            self.quit_count.set(count);
            if count == 1 {
                if self.fail_first_quit {
                    return Err(Error::new(
                        ErrorKind::Bootstrap,
                        "fixture bootstrap did not exit cleanly",
                    ));
                }
                if self.replace_on_first_quit {
                    fs::write(path, b"updated fixture")
                        .map_err(|err| Error::io(err, "Update the fixture"))?;
                }
                return Ok(self.first_exit);
            }
            Ok(0)
        }
    }

    fn config(root: &Path) -> Config {
        Config {
            server: root.join("game"),
            saved: root.join("saved"),
            ..Config::default()
        }
    }

    #[test]
    fn extracts_only_expected_regular_file_with_bounded_resources() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join(EXE);
        let cancel = AtomicBool::new(false);
        for data in [
            b"garbage data".to_vec(),
            archive("../steamcmd.exe", false, b"x"),
            archive("C:/steamcmd.exe", false, b"x"),
            archive(EXE, true, b"x"),
            archive(EXE, false, &vec![0; EXE_LIMIT as usize + 1]),
        ] {
            assert_eq!(
                extract(&data, &file, &cancel).unwrap_err().kind,
                ErrorKind::Package
            );
            assert!(!file.exists());
        }
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in [EXE, "othercmd.exe"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())?;
            zip.write_all(b"x")?;
        }
        let mut two = zip.finish()?.into_inner();
        assert_eq!(
            extract(&two, &file, &cancel).unwrap_err().kind,
            ErrorKind::Package
        );
        let second = b"othercmd.exe";
        let indices: Vec<_> = two
            .windows(second.len())
            .enumerate()
            .filter_map(|(i, bytes)| (bytes == second).then_some(i))
            .collect();
        assert_eq!(indices.len(), 2);
        for start in indices {
            two[start..start + second.len()].copy_from_slice(EXE.as_bytes());
        }
        assert_eq!(
            extract(&two, &file, &cancel).unwrap_err().kind,
            ErrorKind::Package
        );
        extract(&archive(EXE, false, b"hello"), &file, &cancel)?;
        assert_eq!(fs::read(file)?, b"hello");
        Ok(())
    }

    #[test]
    fn only_exact_trusted_valve_identity_can_reach_each_launch() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let data = temp.path().join("app");
        fs::create_dir(&data)?;
        let config = config(temp.path());
        let store = Store::open(&data, &config)?;
        let plan = Plan::new(Intent::Install, &config, None)?;
        let cancel = AtomicBool::new(false);
        for (signing, kind, runs) in [
            (Signing::Missing, ErrorKind::Signature, 0),
            (Signing::Untrusted, ErrorKind::Signature, 0),
            (Signing::WrongPublisher, ErrorKind::Publisher, 0),
            (Signing::Replaced, ErrorKind::Signature, 1),
        ] {
            let mock = Fixtures::new(signing);
            assert_eq!(
                prepare(&store, &plan, &cancel, &mock, |_| {})
                    .unwrap_err()
                    .kind,
                kind
            );
            assert_eq!(mock.quit_count.get(), runs);
            assert!(!plan.destination(&data).exists());
            assert!(!data.join("settings.json").exists());
        }
        assert!(
            valve(Signer {
                common_name: "Valve Corp.".into(),
                organization: "Valve Corp".into()
            })
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn cancelled_or_failed_setup_preserves_manual_override_and_supports_retry_and_restore()
    -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let data = temp.path().join("app");
        fs::create_dir(&data)?;
        let mut config = config(temp.path());
        let old = temp.path().join("operator.exe");
        // Minimal ordinary PE header with a valid image type for baseline discovery.
        let mut header = [0u8; 112];
        header[..2].copy_from_slice(b"MZ");
        header[60..64].copy_from_slice(&64u32.to_le_bytes());
        header[64..68].copy_from_slice(b"PE\0\0");
        header[84..86].copy_from_slice(&24u16.to_le_bytes());
        header[86..88].copy_from_slice(&2u16.to_le_bytes());
        header[88..90].copy_from_slice(&0x10bu16.to_le_bytes());
        fs::write(&old, header)?;
        config.steam = Some(old.clone());
        let settings = data.join("settings.json");
        files::atomic_json(&settings, &config)?;
        let previous_settings = fs::read(&settings)?;
        let current = steam::discover(&data, Some(&old)).unwrap();
        assert!(current.file.is_ok());
        assert_eq!(
            Plan::new(Intent::Install, &config, Some(&current))
                .unwrap_err()
                .kind,
            ErrorKind::Busy
        );
        let plan = Plan::new(Intent::Repair, &config, Some(&current))?;
        let store = Store::open(&data, &config)?;
        let cancel = AtomicBool::new(false);
        let mut mock = Fixtures::new(Signing::Valid);
        mock.fail_first_quit = true;
        assert_eq!(
            prepare(&store, &plan, &cancel, &mock, |_| {})
                .unwrap_err()
                .kind,
            ErrorKind::Bootstrap
        );
        assert_eq!(store.pending()?, Some(plan.clone()));
        assert_eq!(fs::read(&settings)?, previous_settings);
        cancel.store(true, Ordering::Release);
        assert_eq!(
            prepare(&store, &plan, &cancel, &mock, |_| {})
                .unwrap_err()
                .kind,
            ErrorKind::Cancelled
        );
        cancel.store(false, Ordering::Release);

        let reopened = Store::open(&data, &config)?;
        let path = prepare(&reopened, &plan, &cancel, &mock, |_| {})?;
        assert_eq!(mock.download_count.get(), 2);
        assert_eq!(mock.quit_count.get(), 3);
        assert_eq!(fs::read(&settings)?, previous_settings);
        assert_eq!(prepare(&reopened, &plan, &cancel, &mock, |_| {})?, path);
        assert_eq!(mock.download_count.get(), 2);
        assert_eq!(mock.quit_count.get(), 3);
        let mut changed = config.clone();
        changed.steam = None;
        assert_eq!(
            reopened
                .activate(&plan, &changed, None, &path)
                .unwrap_err()
                .kind,
            ErrorKind::Busy
        );
        assert_eq!(fs::read(&settings)?, previous_settings);
        assert!(path.is_file());

        let active = reopened.activate(&plan, &config, Some(&current), &path)?;
        assert_eq!(active.steam.as_ref(), Some(&path));
        assert_eq!(Config::load(&data, None)?.steam.as_ref(), Some(&path));
        assert_eq!(fs::read(&old)?, header);
        reopened.clear_pending(&plan)?;
        assert!(reopened.pending()?.is_none());
        let restored = reopened.restore_selection(&active, &path)?;
        assert_eq!(restored.steam, Some(old));
        assert!(path.is_file());
        Ok(())
    }

    #[test]
    fn protects_game_and_saved_folders_and_does_not_auto_select_managed_versions()
    -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let config = config(temp.path());
        fs::create_dir(&config.server)?;
        fs::create_dir(&config.saved)?;
        assert!(Store::open(&config.server, &config).is_err());
        assert!(Store::open(&config.saved, &config).is_err());
        let data = temp.path().join("app");
        fs::create_dir(&data)?;
        let before = steam::discover(&data, None);
        let store = Store::open(&data, &config)?;
        let plan = Plan::new(Intent::Install, &config, None)?;
        let path = prepare(
            &store,
            &plan,
            &AtomicBool::new(false),
            &Fixtures::new(Signing::Valid),
            |_| {},
        )?;
        assert_eq!(before, steam::discover(&data, None));
        let active = store.activate(&plan, &config, None, &path)?;
        assert_eq!(store.restore_selection(&active, &path)?.steam, None);
        assert!(path.is_file());
        Ok(())
    }

    #[test]
    fn bootstrap_relaunch_requires_a_changed_verified_executable_and_clean_health_exit()
    -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let data = temp.path().join("app");
        fs::create_dir(&data)?;
        let config = config(temp.path());
        let store = Store::open(&data, &config)?;
        let plan = Plan::new(Intent::Install, &config, None)?;
        let mut mock = Fixtures::new(Signing::Valid);
        mock.first_exit = 7;
        let cancel = AtomicBool::new(false);
        assert_eq!(
            prepare(&store, &plan, &cancel, &mock, |_| {})
                .unwrap_err()
                .kind,
            ErrorKind::Bootstrap
        );
        mock.quit_count.set(0);
        mock.replace_on_first_quit = true;
        let path = prepare(&store, &plan, &cancel, &mock, |_| {})?;
        assert_eq!(mock.quit_count.get(), 2);
        assert_eq!(fs::read(path)?, b"updated fixture");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Downloads the official Valve tool and runs +quit twice in disposable app data"]
    fn vendor_bootstrap_and_health_check_in_disposable_app_data() -> anyhow::Result<()> {
        let temp = tempfile::Builder::new()
            .prefix("vendor-steamcmd-smoke-")
            .tempdir()?;
        let data = temp.path().join("app");
        fs::create_dir(&data)?;
        let config = config(temp.path());
        let store = Store::open(&data, &config)?;
        let plan = Plan::new(Intent::Install, &config, None)?;
        let path = setup(&store, &plan, &AtomicBool::new(false), |phase| {
            eprintln!("{}", phase.label())
        })?;
        let info = store.provenance(path.parent().unwrap())?.unwrap();
        eprintln!(
            "Verified bootstrap signer {} and installed signer {}",
            info.bootstrap_signer.common_name, info.installed_signer.common_name
        );
        assert!(!config.server.exists());
        assert!(!config.saved.exists());
        assert_eq!(
            store.activate(&plan, &config, None, &path)?.steam,
            Some(path)
        );
        Ok(())
    }
}

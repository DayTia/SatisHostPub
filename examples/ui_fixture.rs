//! Disposable local peer for exercising the native hub through its normal entry point.
//! Copy the compiled example to a fixture install as FactoryServer.exe. The hub passes
//! the launch port. The marker in that folder prevents an accidental standalone run.
use anyhow::{Context, Result, ensure};
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() -> Result<()> {
    ensure!(
        Path::new("satishost-qa.fixture").is_file(),
        "Missing fixture marker"
    );
    if std::env::args().any(|arg| arg == "+app_info_print") {
        if Path::new("check-failure.fixture").is_file() {
            std::process::exit(0xc00000fd_u32 as i32);
        }
        println!("\"1690800\"\n{{\n\"depots\"\n{{\n\"branches\"\n{{");
        for (i, branch) in ["public", "experimental", "preview", "previous", "locked"]
            .iter()
            .enumerate()
        {
            let lock = if *branch == "locked" {
                r#" "pwdrequired" "1" "#
            } else {
                ""
            };
            println!(r#""{branch}" {{ "buildid" "{}" {lock} }}"#, 26120200 + i);
        }
        println!("}}\n}}\n}}");
        return Ok(());
    }
    let port: u16 = std::env::args()
        .find_map(|s| s.strip_prefix("-Port=").map(str::to_owned))
        .context("Missing fixture port")?
        .parse()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    // A failed test may leave a hub-supervised process alive by design.
    std::thread::spawn(|| {
        let end = Instant::now() + Duration::from_secs(300);
        while Instant::now() < end && !Path::new("finish.fixture").exists() {
            std::thread::sleep(Duration::from_millis(150));
        }
        std::process::exit(0);
    });
    let pair = rcgen::generate_simple_self_signed(vec!["satishost-fixture.invalid".into()])?;
    let key = PrivatePkcs8KeyDer::from(pair.key_pair.serialize_der());
    let config = Arc::new(
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![pair.cert.der().clone()], key.into())?,
    );
    let start = Instant::now();
    let mut loading_until = start;
    println!("Copper Works QA fixture listening on loopback port {port}");
    for socket in listener.incoming() {
        let socket = socket?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
        let stream = StreamOwned::new(ServerConnection::new(config.clone())?, socket);
        // The fingerprint probe deliberately aborts its handshake.
        if handle(stream, start, &mut loading_until).unwrap_or(false) {
            break;
        }
    }
    Ok(())
}

fn handle(
    stream: StreamOwned<ServerConnection, TcpStream>,
    start: Instant,
    loading_until: &mut Instant,
) -> Result<bool> {
    let mut reader = BufReader::new(stream);
    let mut length = None;
    let mut authorized = false;
    let mut line = String::new();
    let mut budget = 8192_u64;
    loop {
        line.clear();
        let n = reader.by_ref().take(budget).read_line(&mut line)? as u64;
        ensure!(n > 0 && n < budget, "Invalid fixture request");
        budget -= n;
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse::<usize>()?);
            }
            if name.eq_ignore_ascii_case("authorization") {
                authorized = value.trim() == "Bearer fixture";
            }
        }
    }
    let length = length.context("Missing request length")?;
    ensure!(length <= 16384, "Request too large for fixture");
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let request: Value = serde_json::from_slice(&body)?;
    let function = request["function"].as_str().context("Missing function")?;
    let (status, data) = if function == "HealthCheck" {
        if Instant::now() < *loading_until {
            ("503 Service Unavailable", json!({}))
        } else {
            ("200 OK", json!({"health":"healthy"}))
        }
    } else if !authorized {
        ("403 Forbidden", json!({}))
    } else {
        match function {
            "VerifyAuthenticationToken" | "Shutdown" => ("200 OK", json!({})),
            "LoadGame" => {
                *loading_until = Instant::now() + Duration::from_secs(2);
                ("200 OK", json!({}))
            }
            "QueryServerState" => (
                "200 OK",
                json!({"serverGameState":{
                    "activeSessionName":"Copper Works","autoLoadSessionName":"Copper Works","numConnectedPlayers":3,"playerLimit":8,
                    "averageTickRate":29.0 + (start.elapsed().as_secs_f32()/8.0).sin(),"isGameRunning":true,"isGamePaused":false
                }}),
            ),
            "EnumerateSessions" => (
                "200 OK",
                json!({"sessions":[{"sessionName":"Copper Works","saveHeaders":[{
                    "saveName":"CopperWorks_autosave","mapName":"Persistent_Level","buildVersion":483012,"playDurationSeconds":85320,"isModdedSave":false
                }]}]}),
            ),
            "GetServerOptions" => (
                "200 OK",
                json!({"serverOptions":{"FG.DSAutoPause":"True","FG.AutosaveInterval":"300","FG.NetworkQuality":"1"},"pendingServerOptions":{}}),
            ),
            "RunCommand" => {
                std::thread::sleep(Duration::from_millis(1900));
                (
                    "200 OK",
                    json!({"commandResult":"Diagnostic received by the local QA fixture."}),
                )
            }
            _ => ("501 Not Implemented", json!({})),
        }
    };
    let reply = json!({"data":data}).to_string();
    let mut stream = reader.into_inner();
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    )?;
    stream.flush()?;
    if function != "QueryServerState" && function != "HealthCheck" {
        println!("Fixture request {function} · {status}");
    }
    Ok(authorized && function == "Shutdown")
}

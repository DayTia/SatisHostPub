use super::*;
use crate::{api::GameState, process::Log};
use std::sync::{Arc, Mutex, mpsc};

pub(super) fn preview_view() -> View {
    let mut v = View {
        config: Config {
            server: PathBuf::from("Copper Works · Preview"),
            ..Default::default()
        },
        install: files::Install {
            present: true,
            build: Some("26110418".into()),
            // Synthetic 1.2 fixture for the isolated UI review; never used for live discovery.
            changelist: Some(crate::api::world_creation::GAME_MODE_MIN_CL),
            branch: Some("public".into()),
            ..Default::default()
        },
        link: Link::Offline,
        observed_at: Some(Instant::now()),
        local_saves_read: true,
        local_saves: vec![("Copper Works_autosave_0.sav".into(), 2_416_800)],
        net_tuning: Some(crate::network_tuning::Snapshot {
            revision: "demo-only".into(),
            tick_rate: Some(60),
            internet_rate: None,
            lan_rate: None,
            initial_timeout: None,
            connected_timeout: None,
            rotating_autosaves: Some(3),
            mixed: false,
        }),
        branches: std::collections::BTreeMap::from([
            (
                "public".into(),
                crate::steam::Branch {
                    build: "26110419".into(),
                    password_required: false,
                },
            ),
            (
                "experimental".into(),
                crate::steam::Branch {
                    build: "26110420".into(),
                    password_required: false,
                },
            ),
        ]),
        ..Default::default()
    };
    mod_browser::preview_inventory(&mut v);
    v
}

pub(super) fn world(v: &mut View, online: bool) {
    v.owned = online;
    // This instance is only visible to the in-memory preview actor; its id is
    // deliberately non-actionable in the OS and never reaches a real worker.
    v.force_targets = if online {
        vec![crate::process::Instance { pid: 0, started: 0 }]
    } else {
        vec![]
    };
    v.link = if online {
        Link::Connected
    } else {
        Link::Offline
    };
    v.game = online.then(|| GameState {
        active_session_name: "Copper Works".to_owned(),
        num_connected_players: Some(0),
        player_limit: Some(6),
        average_tick_rate: Some(59.2),
        is_game_running: Some(true),
        ..Default::default()
    });
    if online && v.options.is_none() {
        v.options = Some(ServerOptions {
            server_options: [
                ("FG.DSAutoPause", "true"),
                ("FG.DSAutoSaveOnDisconnect", "true"),
                ("FG.AutosaveInterval", "300"),
                ("FG.EnableSeasonalEvents", "true"),
                ("FG.SendGameplayData", "false"),
                ("FG.AgreeToCrashUpload", "false"),
                ("FG.WeatherPreset", "Default"),
                ("FG.ServerRestartTimeSlot", "180"),
                ("FG.NetworkQuality", "2"),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
            pending_server_options: Default::default(),
        });
    }
    v.sessions = online.then(|| crate::api::Sessions {
        sessions: vec![crate::api::Session {
            session_name: "Copper Works".into(),
            save_headers: (0..8).map(|i| crate::api::SaveHeader {
                save_name: format!("Copper Works_autosave_{i}"),
                map_name: "Grass Fields".into(),
                build_version: Some(415_558),
                save_date_time: format!("2026-11-27T18:{:02}:00Z", 42 - 5 * i),
                play_duration_seconds: Some(15_300),
                is_modded_save: Some(false),
                is_creative_mode_enabled: Some(false),
            }).collect(),
        }],
    });
    v.error = false;
    let ip = std::net::Ipv4Addr::new(192, 0, 2, 24);
    use crate::process::listeners::{Binding, Protocol};
    v.local_ipv4 = if online { vec![ip] } else { Vec::new() };
    v.network_bindings = online.then(|| {
        [Protocol::Tcp, Protocol::Udp]
            .into_iter()
            .map(|protocol| Binding {
                protocol,
                address: ip.into(),
                port: v.config.port,
                pid: 0,
            })
            .collect()
    });
}

fn preview_changes(v: &mut View, action: Action) -> &'static str {
    use crate::mod_staging::control::Change;
    match action {
        Action::ApplyOptions(changes, _) if v.options.is_some() => {
            if crate::api::validate_server_option_patch(&changes).is_ok() {
                v.options.as_mut().unwrap().server_options.extend(changes);
                return "Preview: sample options changed; no files written";
            }
        }
        Action::ReadOptions | Action::ReadNetworkTuning | Action::Worlds | Action::Refresh => {
            return "Preview: sample data refreshed";
        }
        Action::ChangeMods(change, revision) if matches!(v.link, Link::Offline) => {
            if let Some(state) = v.mod_controls.as_mut().filter(|s| s.revision == revision) {
                match change {
                    Change::Toggle { id, enable } => {
                        let (from, to) = if enable {
                            (&mut state.disabled, &mut v.inventory.mods)
                        } else {
                            (&mut v.inventory.mods, &mut state.disabled)
                        };
                        if let Some(i) = from.iter().position(|m| m.id == id && !m.sml) {
                            to.push(from.remove(i));
                        }
                    }
                    Change::EnableSet(ids) => {
                        for id in ids {
                            if let Some(i) =
                                state.disabled.iter().position(|m| m.id == id && !m.sml)
                            {
                                v.inventory.mods.push(state.disabled.remove(i));
                            }
                        }
                    }
                    Change::DisableAll => {
                        let mut i = v.inventory.mods.len();
                        while i > 0 {
                            i -= 1;
                            if !v.inventory.mods[i].sml {
                                state.disabled.push(v.inventory.mods.remove(i));
                            }
                        }
                    }
                    Change::Restore | Change::Resume => {
                        return "Preview: no real package repair was performed";
                    }
                }
                state.revision = format!("mod-preview-{}", v.completed + 1);
                return "Preview: sample mod selection changed; no packages moved";
            }
        }
        _ => {}
    }
    "Preview only: no files or real server were changed"
}

fn quick_preview_action(
    action: &Action,
    published: &Mutex<Arc<View>>,
    repaint: &egui::Context,
    log: &Log,
) -> bool {
    use crate::worker::SetupState;
    let transition = |apply: &dyn Fn(&mut View)| {
        let mut state = published.lock().unwrap();
        apply(Arc::make_mut(&mut state));
        repaint.request_repaint();
    };
    // These fixtures never consult a filesystem, query a server, manipulate
    // firewall rules, persist passwords or launch a process.
    let notice = match action {
        Action::InstallServerFirstRun => {
            transition(&|v| {
                v.first_installing = true;
                v.busy = true;
                v.notice = "Preparing a staged install (preview only)".into();
            });
            for percent in [9, 32, 60, 91] {
                log.add(
                    "STEAM OUT",
                    format!("Update state (0x61) downloading, progress: {percent}.00"),
                );
                repaint.request_repaint();
                std::thread::sleep(Duration::from_millis(435));
            }
            transition(&|v| {
                v.install.present = true;
                v.install.state_flags = Some(4);
                v.first_installing = false;
                v.link = Link::Offline;
            });
            "Demo server files are ready. Nothing was installed."
        }
        Action::Configure(config) => {
            transition(&|v| v.config.access_mode = config.access_mode);
            "Demo connection preference updated in memory."
        }
        Action::Start(_) => {
            transition(&|v| {
                v.link = Link::Starting;
                v.busy = true;
            });
            std::thread::sleep(Duration::from_millis(650));
            transition(&|v| {
                v.link = Link::NeedsPin;
                v.can_setup_connection = true;
                v.setup_state = SetupState::Unknown;
            });
            "Demo server ready to connect. No server process was started."
        }
        Action::CheckLocalSetup => {
            transition(&|v| v.setup_state = SetupState::New);
            "Demo server has no administrator yet."
        }
        Action::SetupLocalApi { .. } => {
            transition(&|v| {
                world(v, true);
                v.game.as_mut().unwrap().is_game_running = Some(false);
                v.sessions = Some(crate::api::Sessions::default());
            });
            "Demo management connected. No password was saved."
        }
        Action::Upload { name, .. } => {
            transition(&|v| {
                let header: crate::api::SaveHeader =
                    serde_json::from_value(serde_json::json!({"saveName":name}))
                        .expect("valid preview header");
                v.sessions
                    .get_or_insert_with(Default::default)
                    .sessions
                    .push(crate::api::Session {
                        session_name: name.to_owned(),
                        save_headers: vec![header],
                    });
            });
            "Demo upload acknowledged. No file was read."
        }
        Action::Create { name, .. } | Action::Load { name, .. } => {
            transition(&|v| {
                v.link = Link::Loading;
                v.busy = true;
            });
            std::thread::sleep(Duration::from_millis(850));
            transition(&|v| {
                world(v, true);
                v.game.as_mut().unwrap().active_session_name = name.to_owned();
            });
            "Demo world is online. Nothing was written."
        }
        _ => return false,
    };
    transition(&|v| {
        v.busy = false;
        v.completed += 1;
        v.notice = notice.into();
    });
    log.add("HUB", notice);
    true
}

fn updates_preview_action(
    action: &Action,
    published: &Mutex<Arc<View>>,
    repaint: &egui::Context,
    log: &Log,
    rx: &mpsc::Receiver<Action>,
) -> bool {
    use crate::installer::{Phase, Plan, Status};
    let transition = |apply: &dyn Fn(&mut View)| {
        apply(Arc::make_mut(&mut published.lock().unwrap()));
        repaint.request_repaint();
    };
    let finish = |notice: &str| {
        transition(&|v| {
            v.server_updating = false;
            v.busy = false;
            v.notice = notice.into();
            v.completed += 1;
        });
        log.add("HUB", notice);
    };
    match action {
        Action::Update { idle: false } => {
            const BEGIN: &str = "Preparing a staged install (preview only)";
            log.add("HUB", BEGIN);
            transition(&|v| {
                v.server_updating = true;
                v.busy = true;
                v.notice = BEGIN.into();
            });
            for (phase, code, samples) in [
                ("downloading", "61", &[2, 15, 32, 47, 61, 82, 95, 100][..]),
                ("verifying", "81", &[20, 55, 80, 100][..]),
            ] {
                for percent in samples {
                    log.add(
                        "STEAM OUT",
                        format!("Update state (0x{code}) {phase}, progress: {percent}.00"),
                    );
                    repaint.request_repaint();
                    std::thread::sleep(Duration::from_millis(740));
                }
            }
            log.add("HUB", "Checking the downloaded server files");
            repaint.request_repaint();
            std::thread::sleep(Duration::from_millis(620));
            // Leave the demo build available so the test can be repeated.
            finish("Demo update completed. No server files were touched.");
        }
        Action::Save(name) => {
            transition(&|v| {
                v.busy = true;
                v.notice = "Saving the demo world".into();
            });
            std::thread::sleep(Duration::from_millis(1_250));
            transition(&|v| {
                if let Some(session) = v.sessions.as_mut().and_then(|sessions| sessions.sessions.first_mut())
                    && let Some(mut header) = session.save_headers.first().cloned()
                {
                    header.save_name = name.to_owned();
                    session.save_headers.insert(0, header);
                }
            });
            finish(&format!("Saved {name} in the demo. No real file was written."));
        }
        Action::ReviewSteamCmd(intent) => {
            transition(&|v| {
                v.steam_setup = Status::Review(Plan {
                    id: "preview-steamcmd".into(),
                    intent: *intent,
                    previous_override: None,
                    previous_selection: v.steam.as_ref().map(|exe| exe.path.clone()),
                });
            });
            finish("Demo SteamCMD setup is ready to review.");
        }
        Action::CancelSteamCmd => {
            transition(&|v| v.steam_setup = Status::Idle);
            finish("Demo SteamCMD setup cancelled.");
        }
        Action::InstallSteamCmd(id) if id == "preview-steamcmd" => {
            let plan = match &published.lock().unwrap().steam_setup {
                Status::Review(plan) => plan.clone(),
                _ => Plan {
                    id: id.to_owned(),
                    intent: crate::installer::Intent::Repair,
                    previous_override: None,
                    previous_selection: None,
                },
            };
            let phases = [
                Phase::Downloading(None),
                Phase::Downloading(Some(4)),
                Phase::Downloading(Some(23)),
                Phase::Downloading(Some(48)),
                Phase::Downloading(Some(72)),
                Phase::Downloading(Some(100)),
                Phase::Extracting,
                Phase::Bootstrap,
                Phase::RuntimeDownload(15),
                Phase::RuntimeDownload(44),
                Phase::RuntimeDownload(86),
                Phase::RuntimeInstalling,
                Phase::HealthCheck,
            ];
            for (step, phase) in phases.into_iter().enumerate() {
                transition(&|v| {
                    v.steam_setup = Status::Running {
                        plan: plan.clone(),
                        phase,
                        cancelling: false,
                    };
                    if step == 0 {
                        // Production allows cancel after acknowledging the start.
                        v.completed += 1;
                    }
                });
                if matches!(rx.recv_timeout(Duration::from_millis(700)), Ok(Action::CancelSteamCmd)) {
                    transition(&|v| v.steam_setup = Status::Cancelled(plan.clone()));
                    finish("Demo SteamCMD setup cancelled.");
                    return true;
                }
            }
            transition(&|v| {
                v.steam_setup = Status::Ready(crate::steam::Executable::preview().path);
            });
            finish("Demo SteamCMD repair completed. Nothing was downloaded.");
        }
        _ => return false,
    }
    true
}

impl Hub {
    pub fn new_power_preview(cc: &eframe::CreationContext<'_>, quick: bool) -> Self {
        theme(&cc.egui_ctx);
        let (tx, rx) = mpsc::channel();
        let mut view = preview_view();
        if quick {
            view.install.present = false;
            view.install.state_flags = None;
            view.config.server = PathBuf::from(r"C:\SatisHost Preview\Server");
            view.notice = "Demo only. Use a sample password, not a real one.".into();
        } else {
            view.steam = Some(crate::steam::Executable::preview());
            view.steam_check = crate::steam::Check::Verified;
            view.notice = "Preview only. No real server or files are connected.".into();
            if cfg!(feature = "power-preview-only")
                && std::env::args_os().any(|arg| arg == "--save-world-preview" || arg == "--save-library-preview")
            {
                world(&mut view, true);
            }
        }
        let status = Arc::new(Mutex::new(Arc::new(view)));
        let published = Arc::clone(&status);
        let repaint = cc.egui_ctx.clone();
        let log = Log::default();
        log.add("HUB", "Preview mode: server commands are simulated");
        let events = log.clone();
        let _ = std::thread::Builder::new()
            .name("power-preview".into())
            .spawn(move || {
                while let Ok(action) = rx.recv() {
                    if quick && quick_preview_action(&action, &published, &repaint, &events) {
                        continue;
                    }
                    if !quick && updates_preview_action(&action, &published, &repaint, &events, &rx) {
                        continue;
                    }
                    let (label, final_online, transition) = match &action {
                        Action::Start(_) => ("Preview: start", true, Some(Link::Starting)),
                        Action::Stop {
                            restart: Some(_), ..
                        } => ("Preview: restart", true, Some(Link::Starting)),
                        Action::ForceStop(_) => ("Preview: force stop", false, None),
                        Action::Stop { restart: None, .. } => {
                            ("Preview: graceful stop", false, None)
                        }
                        _ => ("Preview: command ignored", false, None),
                    };
                    if label == "Preview: command ignored" {
                        let mut lock = published.lock().unwrap();
                        let v = Arc::make_mut(&mut lock);
                        let message = preview_changes(v, action);
                        v.completed += 1;
                        v.notice = message.into();
                        events.add("HUB", message);
                        repaint.request_repaint();
                        continue;
                    }
                    if matches!(action, Action::Stop { restart: Some(_), .. }) {
                        {
                            let mut state = published.lock().unwrap();
                            let v = Arc::make_mut(&mut state);
                            v.stopping = true;
                            v.busy = true;
                            v.notice = "Demo restart: stopping the server".into();
                        }
                        repaint.request_repaint();
                        std::thread::sleep(Duration::from_millis(750));
                    }
                    {
                        let mut state = published.lock().unwrap();
                        let v = Arc::make_mut(&mut state);
                        v.stopping = !final_online;
                        if let Some(link) = transition {
                            v.link = link;
                            v.booting = true;
                        }
                        v.busy = true;
                        v.observed_at = Some(Instant::now());
                    }
                    repaint.request_repaint();
                    std::thread::sleep(Duration::from_millis(1_650));
                    {
                        let mut state = published.lock().unwrap();
                        let v = Arc::make_mut(&mut state);
                        world(v, final_online);
                        v.notice = label.into();
                        v.stopping = false;
                        v.booting = false;
                        v.busy = false;
                        v.completed += 1;
                        v.observed_at = Some(Instant::now());
                    }
                    events.add("HUB", label);
                    repaint.request_repaint();
                }
            });
        let mut hub = Self::with_worker(Handle {
            tx,
            view: status,
            log,
        });
        hub.quick_setup = Some(false);
        hub.simulated_power = true;
        if !quick && cfg!(feature = "power-preview-only")
            && std::env::args_os().any(|arg| arg == "--save-library-preview")
        {
            hub.go(Page::Worlds);
        }
        if quick {
            hub.open_quick_window();
        }
        hub
    }
}

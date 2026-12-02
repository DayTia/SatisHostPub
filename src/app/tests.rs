use super::*;
use crate::process::Log;
use std::sync::{Arc, Mutex, mpsc};

struct Screen {
    hub: Hub,
    ctx: egui::Context,
    rx: mpsc::Receiver<Action>,
    size: Vec2,
    time: f64,
    labels: Vec<(String, egui::Rect)>,
    settings_cards: Vec<egui::Rect>,
}

impl Screen {
    fn new(v: View, size: Vec2) -> Self {
        Self::new_with_mode(v, size, false)
    }

    fn new_with_mode(v: View, size: Vec2, first_run: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let core = Handle {
            tx,
            view: Arc::new(Mutex::new(Arc::new(v))),
            log: Log::default(),
        };
        let ctx = egui::Context::default();
        theme(&ctx);
        let mut hub = Hub::with_worker(core);
        hub.reduced_motion = true;
        hub.quick_setup = (!first_run).then_some(false);
        let mut screen = Self {
            hub,
            ctx,
            rx,
            size,
            time: 0.0,
            labels: Vec::new(),
            settings_cards: Vec::new(),
        };
        screen.settle();
        screen
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.1;
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, self.size);
        let input = egui::RawInput {
            screen_rect: Some(bounds),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let frame = self.ctx.run(input, |ctx| self.hub.draw(ctx));
        self.settings_cards.clear();
        if self.hub.page == Page::Settings {
            self.settings_cards.extend(frame.shapes.iter().filter_map(|shape| {
                let egui::Shape::Rect(card) = &shape.shape else { return None };
                (card.fill == STEEL && card.corner_radius.nw == 14
                    && card.rect.intersects(shape.clip_rect))
                    .then_some(card.rect)
            }));
        }
        self.labels = frame
            .shapes
            .iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(t) = &shape.shape {
                    let rect = t
                        .visual_bounding_rect()
                        .intersect(shape.clip_rect)
                        .intersect(bounds);
                    if rect.is_positive() {
                        return Some((t.galley.text().to_owned(), rect));
                    }
                }
                None
            })
            .collect();
    }

    fn settle(&mut self) {
        self.frame(vec![]);
        self.frame(vec![]);
    }

    fn has(&self, label: &str) -> bool {
        self.labels.iter().any(|(s, _)| s == label)
    }

    fn click(&mut self, label: &str) {
        if !self.has(label) && matches!(label, "Start server" | "Stop") {
            self.pull_power(label == "Start server", 1.0);
            return;
        }
        let pos = self
            .labels
            .iter()
            .rev()
            .find(|(s, _)| s == label)
            .unwrap_or_else(|| panic!("Missing visible {label:?} in {:?}", self.labels))
            .1
            .center();
        for pressed in [true, false] {
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        self.settle();
    }

    fn click_at(&mut self, pos: egui::Pos2) {
        for pressed in [true, false] {
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        self.settle();
    }

    fn click_mods_menu(&mut self) {
        self.click_at(
            self.hub
                .mod_browser
                .menu_rect
                .expect("visible Mods menu")
                .center(),
        );
    }

    fn pull_power(&mut self, down: bool, fraction: f32) {
        let grip = if self.hub.quick.open { self.hub.quick.breaker.test_drag } else { self.hub.power.test_drag };
        let Some((grip, distance)) = grip else {
            return;
        };
        let origin = grip.center();
        let dest = origin + Vec2::new(0.0, distance * fraction * if down { 1.0 } else { -1.0 });
        let event = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(origin)]);
        self.frame(vec![event(origin, true)]);
        self.frame(vec![egui::Event::PointerMoved(dest)]);
        self.frame(vec![event(dest, false)]);
        self.settle();
    }

    fn key(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        self.settle();
    }

    fn choose_setting(&mut self, label: &str) {
        if self.has("All settings") {
            self.click("All settings");
        }
        self.click(label);
    }

    fn change(&mut self, mutate: impl FnOnce(&mut View)) {
        {
            let mut snapshot = self.hub.core.view.lock().unwrap();
            mutate(Arc::make_mut(&mut snapshot));
        }
        self.settle();
    }
}

fn stopped_install() -> View {
    View {
        config: Config {
            server: PathBuf::from("Copper Works"),
            ..Default::default()
        },
        install: files::Install {
            present: true,
            ..Default::default()
        },
        observed_at: Some(Instant::now()),
        link: Link::Offline,
        ..Default::default()
    }
}

#[test]
fn rack_sends_direct_start_and_graceful_stop_and_locks_until_acknowledgment() {
    let mut screen = Screen::new(stopped_install(), Vec2::new(900.0, 540.0));
    screen.change(|v| v.port_taken = true);
    screen.pull_power(true, 1.);
    assert!(screen.rx.try_recv().is_err());
    screen.change(|v| v.port_taken = false);
    screen.pull_power(true, 1.);
    assert!(screen.hub.confirm.is_none());
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::Start(Launch::Vanilla))
    ));
    for _ in 0..12 {
        screen.frame(vec![]);
    }
    screen.pull_power(true, 1.);
    assert!(screen.rx.try_recv().is_err());
    screen.change(|v| {
        v.completed += 1;
        v.owned = true;
        v.link = Link::Connected;
    });
    screen.pull_power(false, 1.);
    assert!(screen.hub.confirm.is_none());
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::Stop {
            external: false,
            restart: None
        })
    ));
}

#[test]
fn external_stop_and_supervised_modded_restart_send_distinct_requests() {
    let mut v = stopped_install();
    v.link = Link::Connected;
    v.processes.exact.push(crate::process::Seen {
        instance: crate::process::Instance {
            pid: 87,
            started: 100,
        },
        parent: None,
    });
    let mut screen = Screen::new(v, Vec2::new(1160.0, 770.0));
    screen.click("Restart");
    assert!(screen.hub.confirm.is_none());
    screen.click("Stop");
    assert!(screen.has("Stop external server?"));
    screen.click("Stop server");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::Stop {
            external: true,
            restart: None
        })
    ));
    // The first action really stops the external process before the second
    // scenario switches to a newly launched, supervised server.
    screen.change(|v| {
        v.completed += 1;
        v.link = Link::Offline;
        v.processes.exact.clear();
    });
    screen.change(|v| {
        v.link = Link::Connected;
        v.owned = true;
        v.inventory.has_entries = true;
    });
    screen.click("Restart");
    screen.click("Restart server");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::Stop {
            external: false,
            restart: Some(Launch::Modded)
        })
    ));
}

#[test]
fn force_stop_without_an_api_connection_requires_a_current_confirmation() {
    use crate::process::{Instance, Seen};
    let id = Instance {
        pid: 87,
        started: 100,
    };
    let mut v = stopped_install();
    v.link = Link::NeedsPin;
    v.processes.exact.push(Seen {
        instance: id,
        parent: None,
    });
    v.force_targets = vec![id];
    v.stopping = true;
    let mut screen = Screen::new(v, Vec2::new(1160.0, 770.0));
    screen.click("Force stop");
    assert!(screen.has("Force stop the server?"));
    screen.click("Cancel");
    assert!(screen.rx.try_recv().is_err());
    screen.click("Force stop");
    screen.change(|v| v.force_targets.clear());
    screen.click("Stop immediately");
    assert!(screen.rx.try_recv().is_err());
    screen.click("Cancel");
    screen.change(|v| v.force_targets = vec![id]);
    screen.click("Force stop");
    screen.click("Stop immediately");
    assert!(matches!(screen.rx.try_recv(), Ok(Action::ForceStop(ids)) if ids == [id]));
}

#[test]
fn player_access_switches_presets_without_router_requests_on_a_small_window() {
    use crate::files::network::AccessMode;
    let mut v = stopped_install();
    let root = tempfile::tempdir().unwrap();
    v.config.server = root.path().join("server");
    v.config.saved = root.path().join("saved");
    for size in [Vec2::new(480.0, 360.0), Vec2::new(690.0, 394.0)] {
        let mut screen = Screen::new(v.clone(), size);
        screen.click("Settings");
        screen.choose_setting("Player access");
        assert!(screen.has("This PC only"));
        assert!(screen.has("Local network (LAN)"));
        screen.click("Internet");
        assert!(
            screen.rx.try_recv().is_err(),
            "Changing the draft must not contact a router"
        );
        assert!(screen.has("Unsaved changes · saved mode: Local network (LAN)"));
        screen.key(egui::Key::ArrowLeft);
        screen.key(egui::Key::Space);
        assert!(!screen.has("Save for next start"));
        screen.click("Internet");
        screen.click("Save for next start");
        let Ok(Action::Configure(config)) = screen.rx.try_recv() else {
            panic!("Saving Internet mode must emit only a configuration update");
        };
        assert_eq!(config.access_mode(), AccessMode::Internet);
        assert!(screen.rx.try_recv().is_err());
    }
}

#[test]
fn compact_navigation_reaches_tools_and_contextual_settings() {
    for size in [Vec2::new(690.0, 394.0), Vec2::new(495.0, 910.0)] {
        let mut screen = Screen::new(stopped_install(), size);
        screen.click("Worlds");
        assert!(screen.has("Save library"));
        screen.click("New world");
        assert!(screen.has("Name your world"));
        screen.click("Save library");
        screen.click("Connection settings");
        assert!(
            screen.has("Certificate trust"),
            "{size:?} {:?}",
            screen.labels
        );
        screen.choose_setting("Display");
        assert!(screen.has("Reduce motion for this session"));
        screen.click("Updates");
        assert!(screen.has("Installed build"));
        screen.click("Mods");
        assert!(screen.has("Server mods"));
        assert!(screen.has("Next start: Vanilla"));
        assert!(screen.has("0 of 0 active"));
        screen.click("Logs");
        assert!(
            screen.has("Activity feed") && screen.has("Diagnostics"),
            "{size:?} {:?}",
            screen.labels
        );
    }
}

#[test]
fn discovery_and_blocked_workspace_hide_placeholder_configuration() {
    let mut screen = Screen::new(View::default(), Vec2::new(640.0, 420.0));
    assert!(screen.has("Checking installation"));
    assert!(!screen.has("Start server"));
    screen.change(|v| {
        v.blocked = true;
        v.error = true;
        v.notice = "Fixture directory locked".into();
    });
    assert!(screen.has("Workspace unavailable"));
    assert!(screen.has("Fixture directory locked"));
    screen.click("Details");
    assert!(screen.has("Operation failed"));
}

#[test]
fn keyboard_traverses_navigation_and_escape_cancels_a_disruptive_action() {
    let mut screen = Screen::new(stopped_install(), Vec2::new(900.0, 620.0));
    screen.key(egui::Key::Tab);
    screen.key(egui::Key::Tab);
    screen.key(egui::Key::Enter);
    assert!(screen.has("Save library"));
    screen.click("Server");
    screen.change(|v| {
        v.owned = true;
        v.link = Link::Connected;
    });
    screen.click("Restart");
    assert!(screen.has("Restart server?"));
    screen.key(egui::Key::Escape);
    assert!(screen.hub.confirm.is_none() && screen.rx.try_recv().is_err());
}

#[test]
fn maintenance_confirms_the_current_target_and_invalidates_missing_snapshots() {
    let mut v = stopped_install();
    // UI eligibility validates a Windows executable header. A test runner can be ELF
    // in cloud CI, so use a synthetic PE header rather than the running test binary.
    let fixture = tempfile::tempdir().unwrap();
    let steam = fixture.path().join("steamcmd.exe");
    let mut header = [0u8; 112];
    header[..2].copy_from_slice(b"MZ");
    header[60..64].copy_from_slice(&64u32.to_le_bytes());
    header[64..68].copy_from_slice(b"PE\0\0");
    header[84..86].copy_from_slice(&24u16.to_le_bytes());
    header[86..88].copy_from_slice(&2u16.to_le_bytes());
    header[88..90].copy_from_slice(&0x10bu16.to_le_bytes());
    std::fs::write(&steam, header).unwrap();
    v.steam = crate::steam::discover(fixture.path(), Some(&steam));
    v.snapshots.push(crate::steam::Snapshot {
        id: "build-old".into(),
        install: files::Install {
            build: Some("123".into()),
            ..Default::default()
        },
    });
    let mut screen = Screen::new(v, Vec2::new(1160.0, 800.0));
    screen.click("Updates");
    screen.click("Restore");
    assert!(screen.has("Restore this local version?"));
    screen.change(|v| v.snapshots.clear());
    screen.click("Restore snapshot");
    assert!(screen.rx.try_recv().is_err());
    screen.click("Cancel");
    screen.click("Update stopped server");
    screen.click("Update stopped server");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::Update { idle: false })
    ));
}

#[test]
fn snapshot_delete_is_confirmed_for_the_exact_build_and_cancels_safely() {
    let mut v = stopped_install();
    v.snapshots.push(crate::steam::Snapshot {
        id: "version-123".into(),
        install: files::Install { build: Some("100".into()), ..Default::default() },
    });
    let mut screen = Screen::new(v, Vec2::new(1160., 800.));
    screen.click("Updates");
    screen.click("Delete snapshot");
    assert!(screen.has("Delete this version snapshot?"));
    assert!(screen.rx.try_recv().is_err());
    screen.change(|v| v.snapshots[0].install.build = Some("101".into()));
    screen.click("Delete snapshot");
    assert!(screen.rx.try_recv().is_err());
    screen.click("Cancel");
    screen.click("Delete snapshot");
    screen.click("Delete snapshot");
    assert!(matches!(screen.rx.try_recv(), Ok(Action::DeleteSnapshot { id, build }) if id == "version-123" && build == "101"));
}

#[test]
fn app_update_warning_uses_the_shared_dialog_and_can_be_cancelled() {
    let mut screen = Screen::new(stopped_install(), Vec2::new(820., 600.));
    screen.hub.app_update_confirm = true;
    screen.settle();
    assert!(screen.has("Restart SatisHost to update?"));
    assert!(screen.has("Update and restart"));
    screen.click("Cancel");
    assert!(!screen.hub.app_update_confirm);
}

#[test]
fn short_channel_list_exposes_other_builds_before_selecting_them() {
    let mut v = stopped_install();
    for (name, number, locked) in [
        ("public", "100", false),
        ("preview", "220", false),
        ("private", "300", true),
    ] {
        v.branches.insert(
            name.into(),
            crate::steam::Branch {
                build: number.into(),
                password_required: locked,
            },
        );
    }
    let mut screen = Screen::new(v, Vec2::new(900.0, 650.0));
    screen.click("Updates");
    // Compact update cards stack and may put the channel selector below the fold.
    // Scroll the real surface rather than requiring off-screen labels to paint.
    for _ in 0..4 {
        if screen.has("preview · build 220")
            && screen.has("private · build 300 · requires a password")
            && screen.has("preview")
        {
            break;
        }
        screen.frame(vec![
            egui::Event::PointerMoved(egui::pos2(590., 390.)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -55.),
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        screen.settle();
    }
    assert!(
        screen.has("preview · build 220")
            && screen.has("private · build 300 · requires a password")
    );
    screen.click("preview");
    assert!(screen.has("Change release channel?"));
    screen.key(egui::Key::Escape);
    assert!(screen.rx.try_recv().is_err());
}

#[test]
fn channel_search_arrows_review_a_change_and_escape_restores_focus() {
    let mut v = stopped_install();
    for name in ["public", "preview", "previous", "experimental", "locked"] {
        v.branches.insert(
            name.into(),
            crate::steam::Branch {
                build: "200".into(),
                password_required: name == "locked",
            },
        );
    }
    let mut screen = Screen::new(v, Vec2::new(900.0, 650.0));
    screen.click("Updates");
    screen.click("Choose release channel");
    screen.frame(vec![egui::Event::Text("prev".into())]);
    screen.key(egui::Key::ArrowDown);
    screen.key(egui::Key::Enter);
    assert!(screen.has("Change release channel?"));
    screen.key(egui::Key::Enter);
    assert!(screen.rx.try_recv().is_err());
    screen.click("Choose release channel");
    screen.key(egui::Key::Escape);
    screen.key(egui::Key::Enter);
    assert!(screen.has("Filter channels"));
}

#[cfg(windows)]
#[test]
#[ignore = "build the ui_fixture example and set SATISHOST_QA_PEER to its executable"]
fn native_controls_operate_a_disposable_pinned_peer() -> anyhow::Result<()> {
    use std::{fs, net::TcpListener, thread};
    fn wait(screen: &mut Screen, label: &str, predicate: impl Fn(&View) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            screen.settle();
            let v = screen.hub.core.view.lock().unwrap().clone();
            if predicate(&v) && !v.busy && screen.hub.pending.is_none() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Waiting for {label}: {:?}, {}",
                v.link,
                v.notice
            );
            thread::sleep(Duration::from_millis(80));
        }
    }
    fn connect(screen: &mut Screen) {
        screen.click("Inspect certificate");
        wait(screen, "certificate", |v| v.pin_candidate.is_some());
        screen.click("Approve fingerprint");
        screen.click("Pin certificate");
        wait(screen, "pinned peer", |v| {
            matches!(v.link, Link::TokenNeeded)
        });
        screen.click("Paste token");
        screen.frame(vec![egui::Event::Text("fixture".into())]);
        screen.click("Connect API");
        wait(screen, "authorized fixture", |v| {
            matches!(v.link, Link::Connected) && v.has_token
        });
    }
    let temp = tempfile::tempdir()?;
    let install = temp.path().join("Copper Works");
    let data = temp.path().join("Hub");
    fs::create_dir_all(&install)?;
    fs::create_dir_all(&data)?;
    fs::create_dir_all(install.join("FactoryGame/Mods/SurveyKit"))?;
    fs::write(install.join("FactoryGame/Mods/SurveyKit/SurveyKit.uplugin"),br#"{"FriendlyName":"Survey Kit","VersionName":"1.4.0","SupportedTargetPlatforms":["Win64"]}"#)?;
    fs::create_dir_all(install.join("steamapps"))?;
    fs::write(
        install.join(files::ACF),
        br#""AppState" { "appid" "1690800" "buildid" "26110418" "StateFlags" "4" }"#,
    )?;
    fs::create_dir_all(install.join(files::SERVER_BIN))?;
    fs::write(
        install
            .join(files::SERVER_BIN)
            .join("FactoryServer-Win64-Shipping.version"),
        br#"{"Changelist":483012}"#,
    )?;
    fs::write(install.join("satishost-qa.fixture"), b"local smoke test")?;
    let peer = std::env::var_os("SATISHOST_QA_PEER")
        .expect("Set SATISHOST_QA_PEER to the built ui_fixture.exe");
    fs::copy(peer, install.join(files::SERVER_EXE))?;
    let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
    let config = Config {
        server: install.clone(),
        saved: temp.path().join("Saved"),
        steam: Some(temp.path().join("unused-steamcmd.exe")),
        port,
        ..Default::default()
    };
    files::atomic_json(&data.join("settings.json"), &config)?;
    let mut screen = Screen::new(View::default(), Vec2::new(1160.0, 900.0));
    screen.hub = Hub::with_worker(Handle::spawn(data, Some(install)));
    screen.hub.quick_setup = Some(false);
    wait(&mut screen, "initial scan", |v| {
        matches!(v.link, Link::Offline)
    });
    screen.click("Start server");
    assert!(screen.hub.confirm.is_none());
    wait(&mut screen, "verified listener", |v| {
        matches!(v.link, Link::NeedsPin) && v.owned
    });
    screen.click("Connection settings");
    connect(&mut screen);
    screen.click("Worlds");
    screen.click("Refresh saves");
    wait(&mut screen, "server sessions", |v| {
        v.sessions.is_some() && v.local_saves_read
    });
    screen.click("CopperWorks_autosave");
    screen.click("Load save");
    assert!(screen.has("Load this save?"));
    screen.click("Cancel");
    screen.click("Load save");
    screen.click("Load save");
    wait(&mut screen, "world change", |v| {
        matches!(v.link, Link::Loading)
    });
    screen.click("Server");
    assert!(screen.has("Loading world"));
    wait(&mut screen, "loaded world", |v| {
        matches!(v.link, Link::Connected)
    });
    screen.click("Logs");
    screen.click("Diagnostics");
    screen.click("Run diagnostic");
    let busy_deadline = Instant::now() + Duration::from_secs(4);
    while !screen.has("Running the diagnostic command") {
        screen.settle();
        assert!(Instant::now() < busy_deadline, "Missing operation progress");
        thread::sleep(Duration::from_millis(15));
    }
    wait(&mut screen, "API console", |v| {
        v.notice == "Server accepted the diagnostic command"
    });
    assert!(
        screen
            .hub
            .core
            .log
            .recent(30)
            .iter()
            .any(|l| l.text.contains("Diagnostic received"))
    );
    screen.click("Server");
    assert!(screen.has("3 / 8") && screen.has("healthy"));
    screen.click("Worlds");
    screen.click("New world");
    assert!(screen.has("Name your world"));
    screen.click("Mods");
    assert!(screen.has("Survey Kit"));
    screen.click("Logs");
    assert!(screen.has("Copy visible output"));
    screen.click("Server");
    screen.click("Restart");
    screen.click("Restart server");
    // The fixture generates a fresh certificate on every launch.
    wait(&mut screen, "rotation on restart", |v| {
        matches!(v.link, Link::Untrusted) && !v.stopping
    });
    screen.click("Connection settings");
    connect(&mut screen);
    screen.click("Server");
    screen.click("Stop");
    screen.click("Stop server");
    wait(&mut screen, "graceful exit", |v| {
        matches!(v.link, Link::Offline) && !v.owned && !v.stopping
    });
    screen.click("Updates");
    screen.click("Rescan and check");
    wait(&mut screen, "missing fixture SteamCMD", |v| {
        v.error && !v.notice.is_empty()
    });
    screen.click("Details");
    assert!(screen.has("Operation failed"));
    Ok(())
}

#[test]
fn clean_install_confirmation_cancels_or_dispatches_only_when_target_is_still_empty() {
    let mut view = stopped_install();
    view.install.present = false;
    let mut screen = Screen::new(view, Vec2::new(950., 710.));
    assert!(screen.has("Set up your first server") && screen.has("Change folder"));
    screen.click("Change folder");
    assert!(screen.has("Dedicated server folder"));
    screen.click("Server");
    screen.click("Install server");
    assert!(screen.has("Install the dedicated server?"));
    screen.click("Cancel");
    assert!(screen.rx.try_recv().is_err());
    screen.click("Install server");
    screen.change(|v| v.install.present = true);
    screen.click("Install server");
    assert!(screen.rx.try_recv().is_err());
    screen.change(|v| v.install.present = false);
    screen.click("Install server");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::InstallServerFirstRun)
    ));
}

#[test]
fn worlds_and_mods_gate_on_detected_server_and_guidance_can_be_skipped() {
    let mut v = stopped_install();
    v.install.present = false;
    let mut screen = Screen::new_with_mode(v, Vec2::new(1150., 850.), true);
    assert!(screen.has("Step 1 of 4 · Install the dedicated server"));
    assert!(!screen.has("Worlds") && !screen.has("Mods"));
    assert!(screen.hub.page == Page::Overview);
    screen.click("Exit Quick Start");
    assert!(!screen.has("Step 1 of 4 · Install the dedicated server"));
    screen.click("Quick Start");
    assert!(screen.has("Step 1 of 4 · Install the dedicated server"));
    screen.change(|v| v.install.present = true);
    assert!(screen.has("Step 2 of 4 · Start the server"));
    screen.click("Exit Quick Start");
    screen.click("Mods");
    assert!(screen.hub.page == Page::Mods);
    screen.change(|v| v.install.present = false);
    assert!(screen.hub.page == Page::Overview);
}

#[test]
fn guided_player_access_has_two_choices_and_saves_before_starting() {
    use crate::files::network::AccessMode;

    for width in [480., 1150.] {
        let mut v = stopped_install();
        v.config.server = std::env::temp_dir().join("satishost-guided-player-access");
        v.config.port = 17777;
        v.config.reliable_port = Some(18888);
        assert_eq!(v.config.access_mode(), AccessMode::Lan);
        let mut screen = Screen::new_with_mode(v, Vec2::new(width, 590.), true);
        assert!(screen.has("Where will players join from?"));
        assert!(screen.has("LAN") && screen.has("Internet"));
        assert!(screen.has("Internet may need separate router setup. Nothing opens automatically."));
        assert!(screen.has("Saved · used on next server start."));
        assert!(screen.has("START") && screen.has("STOP"), "Width {width}, visible: {:?}", screen.labels);
        assert!(!screen.has("Start server"), "only the lever can request startup");
        let rects = |s: &Screen| {
            let at = |name| s.labels.iter().rev().find(|(l, _)| l == name).unwrap().1;
            (at("STOP").center(), at("START").center())
        };
        let (stop, start) = rects(&screen);
        let actual_grip = screen.hub.quick.breaker.test_drag.unwrap().0;
        assert!((actual_grip.center().x - stop.x).abs() <= 2. && (start.x - stop.x).abs() <= 2.);
        if width < 500. {
            assert!((width * 0.5 - start.x).abs() <= 12., "stacked lever remains centered");
        } else {
            assert!(start.x > width * 0.70 && start.x < width - 28.,
                "wide Quick Start gives the lever a separate right lane");
        }
        assert!(stop.y < actual_grip.top() && start.y > actual_grip.bottom());

        assert!(!screen.has("Save for next start"));
        assert!(!screen.has("This PC only") && !screen.has("VLAN"));
        screen.click("LAN");
        assert!(screen.rx.try_recv().is_err());
        screen.click("Internet");
        let Ok(Action::Configure(config)) = screen.rx.try_recv() else {
            panic!("picking Internet must immediately persist the next-start preference");
        };
        assert_eq!(config.access_mode(), AccessMode::Internet);
        assert_eq!((config.port, config.reliable_port), (17777, Some(18888)));
        assert!(screen.has("Saving player access…"));
        assert_eq!(rects(&screen), (stop, start), "pending selection does not move the lever");
        assert!(screen.hub.quick.breaker.test_drag.is_none());
        screen.click_at(actual_grip.center());
        assert!(screen.hub.confirm.is_none());
        assert!(screen.rx.try_recv().is_err());

        screen.change(|v| { v.completed += 1; v.config = *config; });
        screen.pull_power(true, 0.46);
        assert!(screen.hub.confirm.is_none());
        screen.pull_power(true, 1.);
        assert!(matches!(&screen.hub.confirm.as_ref().unwrap().action, Action::Start(_)));
        assert!(screen.rx.try_recv().is_err(), "drag never bypasses the Start confirmation");
        screen.click("Cancel");
        screen.click_at(actual_grip.center());
        assert!(matches!(&screen.hub.confirm.as_ref().unwrap().action, Action::Start(_)));
        screen.click("Cancel");
        screen.key(egui::Key::Space);
        assert!(matches!(&screen.hub.confirm.as_ref().unwrap().action, Action::Start(_)));
        screen.click("Cancel");
        screen.click("LAN");
        let Ok(Action::Configure(config)) = screen.rx.try_recv() else {
            panic!("switching back to LAN must also save immediately");
        };
        assert_eq!(config.access_mode(), AccessMode::Lan);
        assert!(screen.rx.try_recv().is_err(), "never auto-forward or auto-start");
    }
}

#[test]
fn guided_player_access_does_not_overwrite_advanced_only_preset() {
    use crate::files::network::AccessMode;

    let mut v = stopped_install();
    v.config.access_mode = Some(AccessMode::ThisPc);
    let mut screen = Screen::new_with_mode(v, Vec2::new(940.0, 540.0), true);
    assert!(screen.has("Choose how players will join."));
    screen.click("Start server");
    assert!(screen.hub.confirm.is_none());
    assert!(screen.rx.try_recv().is_err());
    screen.click("Exit Quick Start");
    screen.click("Start server");
    assert!(
        matches!(screen.rx.try_recv(), Ok(Action::Start(Launch::Vanilla))),
        "Advanced still supports This PC"
    );
}

#[test]
fn guided_access_stays_in_wizard_through_world_selection_then_returns_to_dashboard() {
    use crate::worker::SetupState;
    let mut v = stopped_install();
    v.install.present = false;
    let mut screen = Screen::new_with_mode(v, Vec2::new(940.0, 760.0), true);
    screen.change(|v| {
        v.install.present = true;
        v.link = Link::NeedsPin;
        v.can_setup_connection = true;
    });
    assert!(screen.has("Step 3 of 4 · Access"));
    assert!(screen.has("Administrator password"));
    assert!(!screen.has("Start server"));
    screen.click("Check server setup");
    assert!(matches!(screen.rx.try_recv(), Ok(Action::CheckLocalSetup)));
    screen.change(|v| {
        v.setup_state = SetupState::New;
        v.completed += 1;
    });
    assert!(screen.has("New administrator password"));
    assert!(screen.has("Confirm administrator password"));
    *screen.hub.claim_password = "example-secret".into();
    *screen.hub.claim_repeat = "example-secret".into();
    screen.settle();
    assert!(!screen.has("example-secret"));
    screen.click("Set password and connect");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::SetupLocalApi { name: Some(_), .. })
    ));
    screen.change(|v| {
        v.completed += 1;
        v.link = Link::Connected;
        v.game = Some(crate::api::GameState {
            is_game_running: Some(false),
            ..Default::default()
        });
    });
    assert!(screen.has("Player join password"));
    assert!(!screen.has("New administrator password"));
    screen.click("Import save");
    assert!(screen.has("Upload a local save"));
    assert!(screen.hub.page == Page::Overview && screen.hub.worlds_tab == WorldsTab::Library);
    screen.click("New world");
    assert!(screen.has("Name your world"));
    assert!(screen.hub.page == Page::Overview && screen.hub.worlds_tab == WorldsTab::Library);
    screen.change(|v| v.link = Link::Loading);
    assert!(screen.has("Starting your world") && screen.hub.quick.open);
    screen.change(|v| {
        v.link = Link::Connected;
        v.game.as_mut().unwrap().is_game_running = Some(true);
    });
    assert!(!screen.hub.quick.open && screen.hub.page == Page::Overview);
    assert!(screen.has("Live overview") && !screen.has("Name your world"));
}

#[test]
fn partial_server_never_shows_power_control_and_signal_history_is_inline_when_ready() {
    let mut v = stopped_install();
    v.install.state_flags = Some(2);
    let mut screen = Screen::new(v, Vec2::new(1150., 850.));
    assert!(!screen.has("Start server"));
    assert!(!screen.has("Signal history"));
    screen.change(|v| v.install.state_flags = Some(4));
    assert!(screen.has("Power control"));
    assert!(screen.hub.power.test_drag.is_some());
    assert!(screen.has("Signal history") && screen.has("Last 2 min"));
    screen.click("10 min");
    assert!(screen.has("Last 10 min"));
    screen.click("30 min");
    assert!(screen.has("Last 30 min"));
    screen.click("2 min");
    assert!(screen.has("Last 2 min"));
}

#[test]
fn server_mods_are_discoverable_and_confirm_bulk_changes() {
    use crate::mod_staging::control::{Change, Snapshot};

    let mut v = stopped_install();
    v.inventory.mods = vec![files::InstalledMod {
        id: "ExampleMod".into(),
        label: "Example mod".into(),
        version: "1.0.0".into(),
        targets: vec!["WindowsServer".into()],
        sml: false,
        thumbnail: None,
    }];
    v.inventory.has_entries = true;
    v.mod_controls = Some(Snapshot {
        revision: "fixture-revision".into(),
        ..Default::default()
    });
    let mut screen = Screen::new(v, Vec2::new(1160., 880.));
    screen.click("Mods");
    assert!(screen.has("Example mod"));
    screen.click_mods_menu();
    screen.click("Disable all");
    assert!(screen.has("Disable all server mods?"));
    assert!(screen.rx.try_recv().is_err());
    screen.click("Cancel");
    assert!(screen.rx.try_recv().is_err());
    screen.click_mods_menu();
    screen.click("Disable all");
    screen.click("Disable all");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::ChangeMods(Change::DisableAll, revision)) if revision == "fixture-revision"
    ));
}

#[test]
fn compact_mod_cards_queue_the_named_change_only_after_confirmation() {
    use crate::mod_staging::control::{Change, Snapshot};
    let mut v = stopped_install();
    v.inventory.has_entries = true;
    v.inventory.mods.push(files::InstalledMod {
        id: "LongModReference".into(),
        label: "Copper recipes".into(),
        version: "1.0.0".into(),
        targets: vec!["WindowsServer".into()],
        sml: false,
        thumbnail: None,
    });
    v.inventory.client_profiles.push(files::ClientProfile {
        name: "My game".into(),
        mods: vec![],
        installed: vec![],
        packages: Default::default(),
    });
    v.mod_controls = Some(Snapshot {
        revision: "first".into(),
        ..Default::default()
    });
    let mut screen = Screen::new(v, Vec2::new(495.0, 640.0));
    screen.click("Mods");
    assert!(screen.has("Installed server packages"));
    assert!(screen.has("Copper recipes"));
    screen.click("Active");
    assert!(screen.has("Disable this server mod?"));
    assert!(
        screen
            .labels
            .iter()
            .any(|(label, _)| label.contains("Copper recipes will stay installed"))
    );
    screen.key(egui::Key::Escape);
    assert!(screen.rx.try_recv().is_err());
    screen.click("Active");
    screen.click("Disable mod");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::ChangeMods(Change::Toggle { id, enable: false }, revision))
            if id == "LongModReference" && revision == "first"
    ));
    screen.change(|v| {
        let state = v.mod_controls.as_mut().unwrap();
        state.disabled = std::mem::take(&mut v.inventory.mods);
        state.can_restore = true;
        state.revision = "second".into();
        v.inventory.has_entries = false;
        v.completed += 1;
    });
    assert!(screen.has("Next start: vanilla · packages retained"));
    assert!(screen.has("Inactive"));
    screen.click_mods_menu();
    screen.click("Restore previous set");
    screen.click("Restore set");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::ChangeMods(Change::Restore, revision)) if revision == "second"
    ));
}

#[test]
fn mod_sources_separate_installed_and_candidate_packages_and_keep_bulk_review() {
    use crate::mod_staging::control::Snapshot;
    let mut v = stopped_install();
    let lock = files::LockMod {
        version: "1.0.0".into(),
        dependencies: None,
        targets: BTreeMap::from([(
            "WindowsServer".into(),
            files::PackageTarget {
                hash: "1".repeat(64),
                link: "https://api.ficsit.app/v1/version/AB123/WindowsServer/download".into(),
            },
        )]),
    };
    v.inventory.client_profiles.push(files::ClientProfile {
        name: "Game".into(),
        mods: vec![
            files::ProfileMod {
                id: "Candidate".into(),
                version: "1.0.0".into(),
                enabled: true,
                windows_server_package: true,
            },
            files::ProfileMod {
                id: "ClientOnly".into(),
                version: "1.0.0".into(),
                enabled: true,
                windows_server_package: false,
            },
        ],
        installed: vec![],
        packages: BTreeMap::from([("SML".into(), lock.clone()), ("Candidate".into(), lock)]),
    });
    v.inventory.mods.push(files::InstalledMod {
        id: "ServerMod".into(),
        label: "Server package".into(),
        version: "1".into(),
        targets: vec![],
        sml: false,
        thumbnail: None,
    });
    v.inventory.has_entries = true;
    v.mod_controls = Some(Snapshot {
        revision: "fixture".into(),
        ..Default::default()
    });
    let mut screen = Screen::new(v, Vec2::new(1150., 850.));
    screen.click("Mods");
    assert!(screen.has("Installed on server") && screen.has("From your game"));
    assert!(screen.has("Server package") && screen.has("Active"));
    assert!(!screen.has("Candidate") && !screen.has("Enable all"));
    screen.click("From your game");
    assert!(screen.has("Candidate") && screen.has("ClientOnly") && !screen.has("Server package"));
    assert!(screen.has("Game only") && screen.has("Add to server"));
    screen.click_mods_menu();
    assert!(screen.has("Enable all") && screen.has("Disable all"));
    screen.click("Enable all");
    assert!(screen.has("Enable all compatible server mods?"));
    assert!(screen.rx.try_recv().is_err());
    screen.click("Enable compatible mods");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::EnableServerMods { profile_ids, ids, packages: Some(plan), revision })
            if ids == ["Candidate"] && profile_ids == ["Candidate"] && plan.packages.len() == 2 && revision == "fixture"
    ));
    screen.change(|v| {
        v.completed += 1;
        v.owned = true;
    });
    screen.click_mods_menu();
    screen.click("Enable all");
    assert!(screen.hub.confirm.is_none());
    screen.key(egui::Key::Escape);
    screen.click("Installed on server");
    screen.click("Active");
    assert!(screen.hub.confirm.is_none());
    screen.change(|v| {
        v.owned = false;
        v.inventory.association.push(files::Association {
            profile: "External owner".into(),
            vanilla: false,
        });
    });
    assert!(screen.has("Satisfactory Mod Manager controls this server. Enable or disable mods in its server profile."));
    screen.click("Active");
    assert!(screen.hub.confirm.is_none() && screen.rx.try_recv().is_err());
}

#[test]
fn bulk_mod_activation_skips_broken_dependency_without_blocking_retained_or_valid_mod() {
    use crate::mod_staging::control::Snapshot;
    let mut v = stopped_install();
    let lock = files::LockMod {
        version: "1.0.0".into(),
        dependencies: None,
        targets: BTreeMap::from([(
            "WindowsServer".into(),
            files::PackageTarget {
                hash: "1".repeat(64),
                link: "https://api.ficsit.app/v1/version/AB123/WindowsServer/download".into(),
            },
        )]),
    };
    let mut broken = lock.clone();
    broken.dependencies = Some(BTreeMap::from([("SharedDependency".into(), "*".into())]));
    v.inventory.client_profiles.push(files::ClientProfile {
        name: "Mixed game profile".into(),
        mods: ["BrokenMod", "ValidMod"]
            .into_iter()
            .map(|id| files::ProfileMod {
                id: id.into(),
                version: "1.0.0".into(),
                enabled: true,
                windows_server_package: true,
            })
            .collect(),
        installed: vec![],
        packages: BTreeMap::from([
            ("SML".into(), lock.clone()),
            ("ValidMod".into(), lock),
            ("BrokenMod".into(), broken),
        ]),
    });
    v.mod_controls = Some(Snapshot {
        revision: "mixed".into(),
        disabled: vec![files::InstalledMod {
            id: "RetainedMod".into(),
            label: "Retained mod".into(),
            version: "1".into(),
            targets: vec![],
            sml: false,
            thumbnail: None,
        }],
        ..Default::default()
    });
    let mut screen = Screen::new(v, Vec2::new(1150., 850.));
    screen.click("Mods");
    screen.click_mods_menu();
    screen.click("Enable all");
    assert!(screen.has("Enable all compatible server mods?"));
    assert!(
        screen.labels.iter().any(
            |(label, _)| label.contains("Skipped: BrokenMod: SharedDependency is not resolved")
        )
    );
    assert!(screen.rx.try_recv().is_err());
    screen.click("Enable compatible mods");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::EnableServerMods { ids, profile_ids, packages: Some(plan), revision })
            if ids.len() == 2 && ids.iter().any(|id| id == "RetainedMod")
                && ids.iter().any(|id| id == "ValidMod")
                && profile_ids == ["ValidMod"]
                && plan.packages.iter().map(|p| p.id.as_str()).eq(["SML", "ValidMod"])
                && revision == "mixed"
    ));
}

#[test]
fn mods_details_and_layout_are_independent_from_change_controls() {
    let mut view = stopped_install();
    mod_browser::preview_inventory(&mut view);
    let mut screen = Screen::new(view, Vec2::new(1240., 810.));
    screen.click("Mods");
    screen.click_at(
        screen
            .hub
            .mod_browser
            .list_rect
            .expect("list view control")
            .center(),
    );
    screen.click("Infinite Nudge");
    assert!(
        screen.has("MOD DETAILS") && screen.has("About this mod"),
        "drawer labels: {:?}",
        screen.labels
    );
    assert!(screen.has("Installation") && screen.has("Package folder could not be verified."));
    assert!(screen.rx.try_recv().is_err());
    screen.key(egui::Key::Escape);
    assert!(!screen.has("MOD DETAILS"));
    assert!(screen.has("Infinite Nudge"));
}

#[test]
fn setup_password_forms_never_treat_an_existing_password_as_a_new_claim() {
    use crate::worker::SetupState;
    let mut view = stopped_install();
    view.can_setup_connection = true;
    view.link = Link::NeedsPin;
    let mut screen = Screen::new(view, Vec2::new(940.0, 760.0));
    assert!(screen.has("Check server setup"));
    assert!(!screen.has("Existing administrator password"));
    screen.click("Check server setup");
    assert!(matches!(screen.rx.try_recv(), Ok(Action::CheckLocalSetup)));

    screen.change(|v| {
        v.completed += 1;
        v.setup_state = SetupState::New;
    });
    assert!(screen.has("New administrator password"));
    assert!(screen.has("Confirm administrator password"));
    *screen.hub.claim_password = "test-secret".into();
    *screen.hub.claim_repeat = "different".into();
    screen.settle();
    screen.click("Set password and connect");
    assert!(screen.rx.try_recv().is_err());
    *screen.hub.claim_repeat = "test-secret".into();
    screen.settle();
    screen.click("Set password and connect");
    assert!(
        matches!(screen.rx.try_recv(), Ok(Action::SetupLocalApi { name: Some(_), password })
        if password.as_str() == "test-secret")
    );
    assert!(screen.hub.claim_password.is_empty() && screen.hub.claim_repeat.is_empty());

    screen.change(|v| {
        v.completed += 1;
        v.setup_state = SetupState::Existing;
    });
    assert!(screen.has("Existing administrator password"));
    assert!(!screen.has("Confirm administrator password"));
    assert!(!screen.has("New administrator password"));
    // Previously configured passwords are not subject to first-claim length rules.
    *screen.hub.claim_password = "old-5".into();
    screen.settle();
    screen.click("Sign in and connect");
    assert!(
        matches!(screen.rx.try_recv(), Ok(Action::SetupLocalApi { name: None, password })
        if password.as_str() == "old-5")
    );
}

#[test]
fn removing_join_password_requires_confirmation_for_exact_server() {
    let mut view = stopped_install();
    view.link = Link::Connected;
    let target = crate::process::listeners::Endpoint {
        instance: crate::process::Instance {
            pid: 1301,
            started: 20,
        },
        socket: "127.0.0.1:7777".parse().unwrap(),
    };
    view.password_target = Some(target);
    let mut screen = Screen::new(view, Vec2::new(940.0, 820.0));
    screen.click("Settings");
    screen.choose_setting("Passwords");
    screen.click("Manage join password");
    *screen.hub.join_admin = "old-5".into();
    screen.settle();
    screen.click("Review password removal");
    assert!(screen.has("Remove player join password?"));
    assert!(screen.rx.try_recv().is_err());
    screen.click("Remove player password");
    assert!(
        matches!(screen.rx.try_recv(), Ok(Action::SetJoinPassword { target: actual, player: None, .. })
        if actual == target)
    );
}

#[test]
fn passwords_tab_distinguishes_admin_and_player_and_gates_admin_change() {
    let mut view = stopped_install();
    view.link = Link::Offline;
    let mut screen = Screen::new(view, Vec2::new(1150., 900.));
    screen.click("Settings");
    screen.choose_setting("Passwords");
    assert!(screen.has("Administrator password") && screen.has("Player join password"));
    assert!(!screen.has("Change administrator password"));
    assert!(screen.has("Open connection setup"));
    screen.change(|v| {
        v.link = Link::Connected;
        v.password_target = Some(crate::process::listeners::Endpoint {
            instance: crate::process::Instance {
                pid: 1010,
                started: 4,
            },
            socket: "127.0.0.1:7777".parse().unwrap(),
        });
    });
    screen.click("Change administrator password");
    assert!(screen.has("Current administrator password"));
    assert!(screen.has("New administrator password"));
    assert!(screen.has("Repeat new administrator password"));
    assert!(screen.rx.try_recv().is_err());
}

#[test]
fn verified_admin_session_only_asks_for_the_new_password_twice() {
    let target = crate::process::listeners::Endpoint {
        instance: crate::process::Instance { pid: 1010, started: 4 },
        socket: "127.0.0.1:7777".parse().unwrap(),
    };
    let mut view = stopped_install();
    view.link = Link::Connected;
    view.password_target = Some(target);
    view.admin_session_until = Some((target, Instant::now() + std::time::Duration::from_secs(60)));
    let mut screen = Screen::new(view, Vec2::new(1150., 980.));
    screen.click("Settings");
    screen.choose_setting("Passwords");
    screen.click("Change administrator password");
    assert!(!screen.has("Current administrator password"));
    assert!(screen.has("New administrator password"));
    assert!(screen.has("Repeat new administrator password"));
    screen.click("Cancel change");
    screen.click("Manage join password");
    assert!(!screen.has("Existing administrator password"));
    assert!(screen.has("New player join password"));
    assert!(screen.has("Repeat new player join password"));
    *screen.hub.join_password = "players-2026".into();
    *screen.hub.join_repeat = "players-2026".into();
    screen.settle();
    screen.click("Review password change");
    assert!(screen.rx.try_recv().is_err());
    screen.click("Set player password");
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::SetJoinPassword { target: endpoint, admin: None, player: Some(player) })
        if endpoint == target && player.as_str() == "players-2026"
    ));
}

#[test]
fn first_run_requests_an_independent_viewport_and_native_close_only_dismisses_it() {
    use std::{cell::Cell, rc::Rc};
    let mut screen = Screen::new(stopped_install(), Vec2::new(960., 700.));
    let close = Rc::new(Cell::new(false));
    let seen = Rc::new(Cell::new(false));
    let (c, s) = (close.clone(), seen.clone());
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut view| {
        assert_eq!(view.ids.parent, egui::ViewportId::ROOT);
        assert_ne!(view.ids.this, view.ids.parent);
        assert_eq!(
            view.builder.title.as_deref(),
            Some("SatisHost | Quick Start")
        );
        s.set(true);
        let mut child = egui::RawInput {
            viewport_id: view.ids.this,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(660., 560.),
            )),
            ..Default::default()
        };
        let info = child.viewports.entry(view.ids.this).or_default();
        info.parent = Some(view.ids.parent);
        if c.get() {
            info.events.push(egui::ViewportEvent::Close);
        }
        let _ = ctx.run(child, |ctx| (view.viewport_ui_cb)(ctx));
    });
    screen.ctx.set_embed_viewports(false);
    screen.click("Quick Start");
    assert!(seen.get() && screen.hub.quick.open && screen.hub.page == Page::Overview);
    close.set(true);
    screen.settle();
    assert!(!screen.hub.quick.open && screen.hub.page == Page::Overview);
    assert!(!screen.hub.close_approved && !screen.hub.close_prompt);
    assert!(screen.rx.try_recv().is_err());
}

#[test]
fn guided_import_requires_upload_acknowledgement_and_confirmed_load() {
    use crate::api::{GameState, Sessions};
    let mut view = stopped_install();
    view.link = Link::Connected;
    view.game = Some(GameState {
        is_game_running: Some(false),
        ..Default::default()
    });
    let mut s = Screen::new_with_mode(view, Vec2::new(760., 830.), true);
    s.click("Import save");
    s.hub.import_path = std::env::temp_dir()
        .join("Copper.sav")
        .display()
        .to_string();
    s.hub.import_name = "Copper".into();
    s.settle();
    s.click("Upload save");
    s.click("Upload save");
    assert!(matches!(s.rx.try_recv(), Ok(Action::Upload {name,..}) if name=="Copper"));
    assert!(!s.has("Start imported world"));
    s.change(|v| {
        v.completed += 1;
        v.sessions = Some(serde_json::from_value::<Sessions>(serde_json::json!({"sessions":[{"sessionName":"Fixture","saveHeaders":[{"saveName":"Copper","isCreativeModeEnabled":true}]}]})).unwrap());
    });
    assert!(s.has("Start imported world"));
    s.click("Start imported world");
    s.click("Start world");
    assert!(matches!(s.rx.try_recv(), Ok(Action::Load {name,advanced:true}) if name=="Copper"));
    assert!(s.hub.page == Page::Overview && s.hub.worlds_tab == WorldsTab::Library);
}

#[test]
fn server_widgets_reflow_without_changing_the_readings() {
    let mut v = stopped_install();
    v.link = Link::Connected;
    v.game = Some(crate::api::GameState {
        active_session_name: "Copper Coast".into(),
        num_connected_players: Some(2),
        player_limit: Some(6),
        average_tick_rate: Some(48.1),
        is_game_running: Some(true),
        ..Default::default()
    });
    let mut screen = Screen::new(v, Vec2::new(1260., 820.));
    let rect = |s: &Screen, text: &str| {
        s.labels
            .iter()
            .rev()
            .find(|(label, _)| label == text)
            .unwrap()
            .1
    };
    assert!(rect(&screen, "2 / 6").left() > rect(&screen, "Server connected").right());
    assert!(rect(&screen, "Copper Coast").left() > rect(&screen, "Join your server").right());
    assert!(screen.has("48.1 TPS") && screen.has("Signal history"));
    screen.size = Vec2::new(640., 950.);
    screen.settle();
    assert!(rect(&screen, "Copper Coast").top() > rect(&screen, "Join your server").bottom());
    assert!(screen.has("48.1 TPS"));
}

#[test]
fn settings_directory_lists_each_destination_on_short_windows_and_pins_navigation_on_wide_ones() {
    let mut screen = Screen::new(stopped_install(), Vec2::new(480., 360.));
    screen.click("Settings");
    screen.click("All settings");
    for name in [
        "Player access",
        "Connection",
        "Passwords",
        "Performance",
        "Save files",
        "Game rules",
        "Maintenance",
        "Paths & launch",
        "Display",
    ] {
        assert!(screen.has(name), "Missing {name}");
    }
    screen.click("Performance");
    assert!(screen.has("Simulation"));
    screen.size = Vec2::new(1300., 805.);
    screen.settle();
    assert!(!screen.has("All settings") && screen.has("Save files"));
    screen.click("Save files");
    assert!(screen.has("Rolling auto-save copies"));
}

#[test]
fn settings_controls_read_left_to_right_and_preserve_the_startup_draft() {
    let mut view = stopped_install();
    view.net_tuning = Some(crate::network_tuning::Snapshot {
        revision: "fixture-config".into(),
        tick_rate: Some(30),
        internet_rate: None,
        lan_rate: None,
        initial_timeout: None,
        connected_timeout: None,
        rotating_autosaves: Some(3),
        mixed: false,
    });
    let mut screen = Screen::new(view, Vec2::new(1240., 810.));
    screen.click("Settings");
    screen.choose_setting("Performance");
    let left = |s: &Screen, label: &str| {
        s.labels
            .iter()
            .find(|(text, _)| text == label)
            .unwrap_or_else(|| panic!("Missing {label} in {:?}", s.labels))
            .1
            .left()
    };
    for (a, b) in [
        ("30 TPS", "45 TPS"),
        ("45 TPS", "60 TPS"),
        ("60 TPS", "Custom"),
    ] {
        assert!(left(&screen, a) < left(&screen, b));
    }
    screen.click("45 TPS");
    screen.click("Network tuning");
    assert!(screen.has("Initial connection timeout"));
    assert!(!screen.has("Custom tick cap"));
    screen.click("Back to Performance");
    screen.click("Review startup changes");
    assert!(screen.has("Save startup changes?"));
    screen.click("Save for next start");
    assert!(
        matches!(screen.rx.try_recv(), Ok(Action::ApplyNetworkTuning(patch, _)) if patch.tick_rate == Some(45))
    );
}

#[test]
fn settings_columns_share_the_first_card_edge_on_wide_viewports() {
    for size in [Vec2::new(1240., 810.), Vec2::new(1060., 455.)] {
        let mut screen = Screen::new(stopped_install(), size);
        screen.click("Settings");
        let mut shared_top: Option<f32> = None;
        for (tab, title, nested) in [
            (SettingsTab::Performance, "Performance", false),
            (SettingsTab::Performance, "Network tuning", true),
            (SettingsTab::Saves, "Save files", false),
            (SettingsTab::Live, "Game rules", false),
            (SettingsTab::PlayerAccess, "Player access", false),
            (SettingsTab::Connection, "Connection", false),
            (SettingsTab::Passwords, "Passwords", false),
            (SettingsTab::Launch, "Paths & launch", false),
            (SettingsTab::Maintenance, "Maintenance", false),
            (SettingsTab::Display, "Display", false),
        ] {
            screen.hub.settings_tab = tab;
            screen.ctx.data_mut(|d| d.insert_temp(egui::Id::new("settings-native-bandwidth-page"), nested));
            screen.settle();
            let first = |find: fn(&egui::Rect) -> bool| {
                screen.settings_cards.iter().find(|r| find(r)).copied()
                    .unwrap_or_else(|| panic!("Missing card for {title} at {size:?}: {:?}", screen.settings_cards))
            };
            let nav = first(|r| (170. ..230.).contains(&r.width()));
            let body = first(|r| r.width() > 380.);
            assert!((nav.top() - body.top()).abs() <= 0.25, "{title} {size:?}: {nav:?} vs {body:?}");
            if let Some(prior) = shared_top { assert!((prior - nav.top()).abs() <= 0.25, "{title}"); }
            shared_top = Some(nav.top());
            let heading = screen.labels.iter().find(|(name, rect)| name == title && rect.left() > body.left())
                .unwrap_or_else(|| panic!("Missing {title} in body title at {size:?}: {:?}", screen.labels)).1;
            assert!(heading.top() - body.top() < 27., "{title} starts below the first card");
        }
    }
}

#[test]
fn settings_presets_keep_click_and_keyboard_targets_at_two_widths() {
    for size in [Vec2::new(480., 605.), Vec2::new(1240., 810.)] {
        let mut view = stopped_install();
        view.net_tuning = Some(crate::network_tuning::Snapshot {
            revision: "preset-keyboard-fixture".into(),
            tick_rate: Some(30),
            internet_rate: None,
            lan_rate: None,
            initial_timeout: None,
            connected_timeout: None,
            rotating_autosaves: Some(3),
            mixed: false,
        });
        let mut screen = Screen::new(view, size);
        screen.click("Settings");
        screen.choose_setting("Performance");
        let rect = |screen: &Screen, label: &str| {
            screen
                .labels
                .iter()
                .find(|(text, _)| text == label)
                .unwrap()
                .1
        };
        let first = rect(&screen, "30 TPS");
        let next = rect(&screen, "45 TPS");
        // Click the filled surface just beyond the type to prove the whole
        // control, not the label alone, accepts mouse input.
        screen.click_at(egui::pos2(first.left() - 6., first.center().y));
        screen.key(egui::Key::ArrowRight);
        screen.key(egui::Key::Space);
        assert_eq!(rect(&screen, "45 TPS"), next);
        screen.click("Review startup changes");
        screen.click("Save for next start");
        assert!(
            matches!(screen.rx.try_recv(), Ok(Action::ApplyNetworkTuning(patch, _)) if patch.tick_rate == Some(45)),
            "Mouse + keyboard navigation must stage the same setting at {size:?}",
        );
    }
}

#[test]
fn overview_breaker_rejects_short_pulls_and_requires_refire_after_a_crash() {
    let mut screen = Screen::new(stopped_install(), Vec2::new(1060.0, 790.0));
    screen.pull_power(true, 0.32);
    assert!(screen.hub.confirm.is_none());
    assert!(screen.rx.try_recv().is_err());
    screen.change(|view| view.crash_sequence = 1);
    assert!(screen.has("Refire"));
    assert!(screen.hub.power.test_drag.is_none());
    screen.click("Refire");
    assert!(screen.hub.power.test_drag.is_some());
    screen.pull_power(true, 0.98);
    assert!(screen.hub.confirm.is_none());
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::Start(Launch::Vanilla))
    ));
}

#[test]
fn power_audio_preference_is_written_atomically() {
    let mut screen = Screen::new(stopped_install(), Vec2::new(1060.0, 790.0));
    let dir = tempfile::tempdir().unwrap();
    screen.hub.data_dir = dir.path().into();
    screen.hub.set_power_audio(false);
    let value: bool =
        serde_json::from_slice(&std::fs::read(dir.path().join("power-audio.json")).unwrap())
            .unwrap();
    assert!(!value);
    assert!(!screen.hub.power_audio);
}

#[test]
fn condensed_power_rack_has_lever_left_and_controls_right_at_both_widths() {
    for width in [600., 1240.] {
        let mut screen = Screen::new(stopped_install(), Vec2::new(width, 810.));
        let (grip, _) = screen.hub.power.test_drag.expect("power grip is visible");
        let rect = |name| {
            screen
                .labels
                .iter()
                .find(|(label, _)| label == name)
                .unwrap()
                .1
        };
        assert!(grip.center().x < rect("Restart").center().x);
        assert!(rect("Restart").center().x < rect("Force stop").center().x);
        assert!(rect("Force stop").center().x < rect("Power control").center().x);
        assert!((grip.center().y - rect("Power control").center().y).abs() < 72.);
        screen.pull_power(true, 1.);
        assert!(screen.hub.confirm.is_none());
        assert!(matches!(
            screen.rx.try_recv(),
            Ok(Action::Start(Launch::Vanilla))
        ));
    }
}

#[test]
fn escaping_full_drag_before_release_never_dispatches() {
    let mut screen = Screen::new(stopped_install(), Vec2::new(1000., 720.));
    let (grip, travel) = screen.hub.power.test_drag.unwrap();
    let origin = grip.center();
    let dest = origin + Vec2::new(0., travel);
    let packet = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    screen.frame(vec![egui::Event::PointerMoved(origin)]);
    screen.frame(vec![packet(origin, true)]);
    screen.frame(vec![egui::Event::PointerMoved(dest)]);
    screen.key(egui::Key::Escape);
    screen.frame(vec![packet(dest, false)]);
    assert!(screen.rx.try_recv().is_err());
    screen.pull_power(true, 1.);
    assert!(matches!(
        screen.rx.try_recv(),
        Ok(Action::Start(Launch::Vanilla))
    ));
}

#[test]
fn rack_and_following_panel_keep_geometry_across_lifecycle_states() {
    for width in [480., 670., 900., 1240.] {
        let mut screen = Screen::new(stopped_install(), Vec2::new(width, 900.));
        let rack = |s: &Screen| {
            s.ctx.data(|d| {
                d.get_temp::<egui::Rect>(egui::Id::new("tested-rack-rect"))
                    .unwrap()
            })
        };
        let join = |s: &Screen| {
            s.labels
                .iter()
                .find(|(name, _)| name == "Join your server")
                .unwrap()
                .1
                .top()
        };
        let original = rack(&screen);
        let below = join(&screen);
        for (link, owned, stopping, crash, retry) in [
            (Link::Starting, false, false, 0, None),
            (Link::Connected, true, false, 0, None),
            (Link::Connected, true, true, 0, None),
            (Link::Offline, false, false, 1, None),
            (Link::Offline, false, false, 2, Some(5)),
            (Link::Offline, false, false, 0, None),
        ] {
            screen.change(|v| {
                v.link = link;
                v.owned = owned;
                v.stopping = stopping;
                v.crash_sequence = crash;
                v.retry = retry;
            });
            assert_eq!(rack(&screen), original, "rack changed at width {width}");
            assert!(
                (join(&screen) - below).abs() < 0.5,
                "card below the rack moved at width {width}"
            );
            assert!(!screen.has("Simulate crash"));
        }
    }
}

#[test]
fn offline_pushbuttons_have_feedback_but_never_dispatch() {
    let mut screen = Screen::new(stopped_install(), Vec2::new(1060., 760.));
    screen.click("Restart");
    assert!(screen.has("Server is offline. Restart was not sent."));
    assert!(screen.hub.confirm.is_none() && screen.rx.try_recv().is_err());
    screen.click("Force stop");
    assert!(screen.has("Server is offline. Nothing to stop."));
    assert!(screen.hub.confirm.is_none() && screen.rx.try_recv().is_err());
}

#[test]
fn server_success_sounds_require_acknowledged_lifecycle_and_play_once() {
    use power::{Control, ResultCue, Sound};
    let mut power = Control::default();
    let mut v = stopped_install();
    v.owned = true;
    v.link = Link::Connected;
    power.watch(ResultCue::Restart, 0, &v);
    v.completed = 1;
    assert_eq!(power.observe_result(&v), None);
    v.link = Link::Starting;
    assert_eq!(power.observe_result(&v), None);
    v.link = Link::Connected;
    assert_eq!(power.observe_result(&v), Some(Sound::Restart));
    assert_eq!(power.observe_result(&v), None);
    power.watch(ResultCue::ForceStop, 1, &v);
    v.owned = false;
    v.link = Link::Offline;
    assert_eq!(power.observe_result(&v), None);
    v.completed = 2;
    assert_eq!(power.observe_result(&v), Some(Sound::Stop));
    power.watch(ResultCue::Start, 2, &v);
    v.completed = 3;
    v.error = true;
    assert_eq!(power.observe_result(&v), None);
}

#[test]
fn sidebar_selection_travels_between_rows_and_honors_reduced_motion() {
    let mut screen = Screen::new(stopped_install(), Vec2::new(1200., 810.));
    let marker = |s: &Screen| {
        s.ctx.data(|d| {
            d.get_temp::<egui::Rect>(egui::Id::new("nav-motion-rect"))
                .unwrap()
        })
    };
    let start = marker(&screen);
    screen.hub.reduced_motion = false;
    screen.hub.go(Page::Settings);
    screen.frame(vec![]);
    screen.frame(vec![]);
    let middle = marker(&screen);
    for _ in 0..5 {
        screen.frame(vec![]);
    }
    let end = marker(&screen);
    assert!(start.top() < middle.top() && middle.top() < end.top());
    assert_eq!(start.width(), end.width());
    screen.hub.reduced_motion = true;
    screen.hub.go(Page::Overview);
    screen.frame(vec![]);
    assert_eq!(start, marker(&screen));
}

// Dumps the real egui renderer's clipped, textured triangles, not a mock layout.
#[test]
fn dialogs_center_actions_and_keep_exit_safe_across_widths() {
    for width in [1240.0, 670.0, 290.0] {
        let mut screen = Screen::new(stopped_install(), Vec2::new(width, 510.0));
        screen.hub.close_prompt = true;
        screen.settle();
        let rect = |label: &str| screen.labels.iter().rev()
            .find(|(text, _)| text == label)
            .unwrap_or_else(|| panic!("Missing {label} at {width}: {:?}", screen.labels)).1;
        let (title, keep, close) = (
            rect("Close SatisHost?"),
            rect("Keep working"),
            rect("Close SatisHost"),
        );
        assert!((title.center().x - width / 2.0).abs() < 4.0);
        assert!((keep.center().x.midpoint(close.center().x) - width / 2.0).abs() < 4.0);
        if width >= 670.0 {
            assert!((keep.center().y - close.center().y).abs() < 2.0);
            assert!(keep.right() < close.left());
        } else {
            assert!((keep.center().x - close.center().x).abs() < 4.0);
            assert!(keep.bottom() < close.top());
        }
        screen.click("Keep working");
        assert!(!screen.hub.close_prompt && !screen.hub.close_approved);
        assert!(screen.rx.try_recv().is_err());

        screen.hub.close_prompt = true;
        screen.settle();
        screen.click("Close SatisHost");
        assert!(screen.hub.close_approved);
        assert!(screen.rx.try_recv().is_err());
    }
}

#[test]
fn quick_new_world_uses_the_same_rules_and_does_not_navigate_the_dashboard() {
    let mut v = stopped_install();
    v.link = Link::Connected;
    v.install.changelist = Some(crate::api::world_creation::GAME_MODE_MIN_CL);
    let mut s = Screen::new_with_mode(v, Vec2::new(960., 1600.), true);
    s.click("New world");
    s.hub.session_name = "Wizard world".into();
    assert!(s.has("Costs") && s.has("Reset to standard rules"));
    s.click("+");
    s.click("Create world");
    assert!(matches!(&s.hub.confirm.as_ref().unwrap().action,
        Action::Create {settings, ..} if settings.power_cost == 200 && !settings.has_creative_rules()));
    assert!(s.hub.quick.open && s.hub.page == Page::Overview);
    s.click("Cancel");
    s.click("Import save");
    assert!(s.has("Upload a local save") && !s.has("World rules"));
}

#[test]
fn quick_status_keeps_the_step_rail_pinned_when_an_error_gets_long() {
    let mut v = stopped_install();
    v.install.present = false;
    let mut screen = Screen::new_with_mode(v, Vec2::new(420., 410.), true);
    let label = |s: &Screen, name: &str| s.labels.iter().rev()
        .find(|(l, _)| l == name).map(|(_, at)| *at).unwrap();
    let stages = ["Install", "Start", "Secure", "World"];
    let initial = stages.map(|name| label(&screen, name));
    assert!(screen.has("Install the server"));
    screen.change(|v| {
        v.error = true;
        v.notice = "A sample error with a lengthy message. ".repeat(40);
    });
    assert_eq!(stages.map(|name| label(&screen, name)), initial);
    assert!(screen.has("Needs attention"));
    screen.click("Details");
    assert!(screen.has("Copy message"));
    assert!(screen.rx.try_recv().is_err());
}

#[test]
fn quick_can_open_when_a_world_is_already_online_and_identity_fits_at_default() {
    use crate::worker::SetupState;
    let mut v = stopped_install();
    power_preview::world(&mut v, true);
    let mut s = Screen::new(v, Vec2::new(780., 690.));
    assert_eq!(s.labels.iter().filter(|(l, _)| l == "Quick Start").count(), 1);
    s.click("Quick Start");
    assert!(s.hub.quick.open && s.has("Exit Quick Start"));
    s.click("Exit Quick Start");
    assert!(!s.hub.quick.open);
    s.change(|v| {
        v.link = Link::NeedsPin;
        v.game = None;
        v.can_setup_connection = true;
        v.setup_state = SetupState::Unknown;
    });
    s.hub.open_quick_window();
    s.settle();
    assert!(s.has("Check server setup"));
    s.change(|v| v.setup_state = SetupState::New);
    assert!(s.has("Set password and connect") && s.has("Confirm administrator password"));
}

// Opt in for visual review on build hosts that have no graphical desktop.
#[test]
#[ignore = "visual QA capture"]
fn capture_graphite_layout() {
    use std::io::Write;
    let output = std::path::PathBuf::from(std::env::var_os("SATIS_CAPTURE_DIR").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let pages: &[(Page, &'static str, u8)] = &[
        (Page::Overview, "server", 0),
        (Page::Overview, "server-offline", 1),
        (Page::Overview, "server-crash", 2),
        (Page::Overview, "dialog-exit", 3),
        (Page::Overview, "dialog-exit-running", 4),
        (Page::Overview, "dialog-confirm", 5),
        (Page::Overview, "dialog-error", 6),
        (Page::Overview, "dialog-blocked", 7),
        (Page::Worlds, "worlds-library", 0),
        (Page::Worlds, "worlds-create", 1),
        (Page::Worlds, "worlds-import", 2),
        (Page::Worlds, "world-rules-costs", 10),
        (Page::Worlds, "world-rules-resources", 11),
        (Page::Worlds, "world-rules-creative", 12),
        (Page::Worlds, "world-rules-offline", 13),
        (Page::Overview, "world-rules-quick-start", 14),
        (Page::Worlds, "world-rules-random-start", 15),
        (Page::Overview, "world-rules-quick-random-start", 16),
        (Page::Overview, "quick-r1-install", 17),
        (Page::Overview, "quick-r1-start", 18),
        (Page::Overview, "quick-r1-admin", 19),
        (Page::Overview, "quick-r1-world-choice", 20),
        (Page::Overview, "quick-r1-download", 21),
        (Page::Steam, "updates", 0),
        (Page::Steam, "steamcmd", 1),
        (Page::Mods, "mods-grid", 0),
        (Page::Mods, "mods-list", 1),
        (Page::Mods, "mods-details", 2),
        (Page::Settings, "settings-performance", 0),
        (Page::Settings, "settings-display", 1),
        (Page::Settings, "settings-connection", 2),
        (Page::Settings, "settings-player-access", 3),
        (Page::Settings, "settings-launch", 4),
        (Page::Settings, "settings-passwords", 5),
        (Page::Settings, "settings-saves", 6),
        (Page::Settings, "settings-maintenance", 7),
        (Page::Settings, "settings-live", 8),
        (Page::Settings, "settings-network-tuning", 9),
        (Page::Console, "logs", 0),
        (Page::Console, "diagnostics", 1),
    ];
    let write =
        |f: &mut std::io::BufWriter<std::fs::File>, v: u32| f.write_all(&v.to_le_bytes()).unwrap();
    let tex = |id| match id {
        egui::TextureId::Managed(i) | egui::TextureId::User(i) => i as u32,
    };
    for (width, height) in [(1240_u32, 810_u32), (670, 520), (420, 415), (290, 490)] {
        for &(page, name, tab) in pages {
            if let Ok(filter) = std::env::var("SATIS_CAPTURE_FILTER")
                && !name.starts_with(&filter) { continue; }
            let rules = name.starts_with("world-rules-");
            let quick = name.starts_with("quick-r1-");
            if quick && width == 290 || rules && width < 670 { continue; }
            if width < 670 && !name.starts_with("dialog-") && !quick {
                continue;
            }
            let ctx = egui::Context::default();
            theme(&ctx);
            let (tx, _rx) = mpsc::channel();
            let log = Log::default();
            for (src, line) in [
                ("HUB", "Preview session loaded"),
                ("SRV", "Dedicated server ready"),
                ("SRV", "World loaded: Copper Works"),
                ("SRV", "Autosave completed"),
            ] {
                log.add(src, line);
            }
            let mut view = power_preview::preview_view();
            power_preview::world(&mut view, page != Page::Overview || [0, 4].contains(&tab));
            if rules {
                view.install.changelist = Some(crate::api::world_creation::GAME_MODE_MIN_CL);
                if tab == 13 { power_preview::world(&mut view, false); }
                if matches!(tab, 14 | 16) {
                    power_preview::world(&mut view, true);
                    view.game.as_mut().unwrap().is_game_running = Some(false);
                }
            }
            if quick {
                match tab {
                    17 | 21 => {
                        view.install.present = false;
                        view.config.server = r"C:\SatisHost\Server".into();
                        if tab == 21 {
                            view.first_installing = true;
                            view.busy = true;
                            view.notice = "Preparing a staged install (preview only)".into();
                            log.add("STEAM OUT", "Update state (0x61) downloading, progress: 64.00");
                        }
                    }
                    19 => {
                        view.link = Link::NeedsPin;
                        view.setup_state = crate::worker::SetupState::New;
                        view.can_setup_connection = true;
                    }
                    20 => {
                        power_preview::world(&mut view, true);
                        view.game.as_mut().unwrap().is_game_running = Some(false);
                    }
                    _ => {}
                }
            }
            if page == Page::Overview && tab == 2 {
                view.crash_sequence = 1;
                view.error = true;
            }
            let mut hub = Hub::with_worker(Handle {
                tx,
                view: Arc::new(Mutex::new(Arc::new(view))),
                log,
            });
            hub.quick_setup = Some(false);
            hub.simulated_power = true;
            hub.reduced_motion = true;
            hub.go(page);
            if page == Page::Overview {
                match tab {
                    3 | 4 => hub.close_prompt = true,
                    5 => hub.ask(
                        "Install dedicated server?",
                        "SatisHost will download the dedicated server through SteamCMD. Keep the app open while installation runs.",
                        "Install server",
                        Action::InstallServerFirstRun,
                    ),
                    6 => {
                        hub.input_error = "The server did not acknowledge the request. Check the connection and try again from the Server screen.".into();
                        hub.feedback_open = true;
                    }
                    7 => hub.close_blocked = true,
                    _ => {}
                }
            }
            if page == Page::Mods {
                mod_browser::capture_mode(&mut hub, tab);
            }
            if page == Page::Settings && tab == 9 {
                ctx.data_mut(|d| {
                    d.insert_temp(egui::Id::new("settings-native-bandwidth-page"), true)
                });
            }
            hub.worlds_tab =
                [WorldsTab::Library, WorldsTab::Create, WorldsTab::Import][tab.min(2) as usize];
            if quick { hub.open_quick_window(); }
            if rules {
                hub.worlds_tab = WorldsTab::Create;
                hub.session_name = "Copper Coast".into();
                if matches!(tab, 14 | 16) { hub.open_quick_window(); }
            }
            hub.steam_setup = tab == 1 && page == Page::Steam;
            hub.diagnostics = tab == 1 && page == Page::Console;
            hub.console_command = if hub.diagnostics { 1 } else { 0 };
            hub.settings_tab = [
                SettingsTab::Performance,
                SettingsTab::Display,
                SettingsTab::Connection,
                SettingsTab::PlayerAccess,
                SettingsTab::Launch,
                SettingsTab::Passwords,
                SettingsTab::Saves,
                SettingsTab::Maintenance,
                SettingsTab::Live,
            ][if tab == 9 { 0 } else { tab.min(8) as usize }];
            let mut textures: BTreeMap<u32, egui::ColorImage> = BTreeMap::new();
            // Drive the production controls, not a parallel preview implementation.
            let clicks: &[&str] = if rules { match tab {
                10 => &["+"],
                11 => &["Resources", "Basic-rich", "Mostly pure"],
                12 => &["Creative", "No power"],
                13 => &[],
                14 => &["New world", "Resources", "Basic-rich"],
                15 => &["Random starting area"],
                _ => &["New world", "Random starting area"],
            }} else { &[] };
            let mut click_index = 0;
            let mut release = None;
            let mut events = Vec::new();
            let pointer = |pos, pressed| egui::Event::PointerButton {pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE};
            let frames = if rules { 65 } else { 4 };
            for frame in 0..frames {
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            Vec2::new(width as f32, height as f32),
                        )),
                        time: Some(frame as f64 * 0.18),
                        events: std::mem::take(&mut events),
                        ..Default::default()
                    },
                    |ctx| hub.draw(ctx),
                );
                for (id, delta) in out.textures_delta.set {
                    let img = match delta.image {
                        egui::ImageData::Color(rgba) => (*rgba).clone(),
                        egui::ImageData::Font(font) => egui::ColorImage {
                            size: font.size,
                            pixels: font.srgba_pixels(None).collect(),
                        },
                    };
                    if let Some([x, y]) = delta.pos {
                        let base = textures.get_mut(&tex(id)).unwrap();
                        let [w, h] = img.size;
                        for iy in 0..h {
                            let start = (y + iy) * base.size[0] + x;
                            base.pixels[start..start + w]
                                .copy_from_slice(&img.pixels[iy * w..(iy + 1) * w]);
                        }
                    } else {
                        textures.insert(tex(id), img);
                    }
                }
                if rules && frame >= 3 {
                    let find = |label: &str| out.shapes.iter().rev().find_map(|s| {
                        let egui::Shape::Text(t) = &s.shape else {return None};
                        let at = t.visual_bounding_rect().center();
                        (t.galley.text() == label && s.clip_rect.contains(at)
                            && at.y > 100. && at.y < height as f32 - 28.).then_some(at)
                    });
                    let mouse = egui::pos2(width as f32 * 0.68, height as f32 * 0.74);
                    let wheel = |delta| egui::Event::MouseWheel {unit: egui::MouseWheelUnit::Point,delta: egui::vec2(0., delta),modifiers:egui::Modifiers::NONE};
                    if let Some(at) = release.take() { events = vec![pointer(at, false)]; click_index+=1; }
                    else if frame % 3 == 0 {
                        if let Some(wanted) = clicks.get(click_index) {
                            if let Some(at) = find(wanted) {
                                events=vec![egui::Event::PointerMoved(at),pointer(at,true)];
                                release=Some(at);
                            } else { events=vec![egui::Event::PointerMoved(mouse),wheel(-95.)]; }
                        } else if tab == 13 || (width < 800 && tab == 12) {
                            if find("Create world").is_none() { events=vec![egui::Event::PointerMoved(mouse),wheel(-95.)]; }
                        } else if tab >= 15 {
                            if let Some(heading) = find("Random starting area")
                                && heading.y > height as f32 - 90. {
                                events=vec![egui::Event::PointerMoved(mouse),wheel(-110.)];
                            }
                        } else if tab < 15 && let Some(heading) = find("World rules") {
                            if heading.y > 185. { events=vec![egui::Event::PointerMoved(mouse),wheel(-83.)]; }
                        }
                    }
                }
                if frame != frames-1 { continue; }
                assert_eq!(click_index, clicks.len(), "QA path did not reach {name}: step {click_index}");
                let mut f = std::io::BufWriter::new(
                    std::fs::File::create(output.join(format!("{name}-{width}.mesh"))).unwrap(),
                );
                write(&mut f, width);
                write(&mut f, height);
                write(&mut f, textures.len() as u32);
                for (id, image) in &textures {
                    write(&mut f, *id);
                    write(&mut f, image.size[0] as u32);
                    write(&mut f, image.size[1] as u32);
                    for c in &image.pixels {
                        f.write_all(&c.to_array()).unwrap();
                    }
                }
                let meshes: Vec<_> = ctx
                    .tessellate(out.shapes, out.pixels_per_point)
                    .into_iter()
                    .filter_map(|e| match e.primitive {
                        egui::epaint::Primitive::Mesh(m) => Some((e.clip_rect, m)),
                        _ => None,
                    })
                    .collect();
                write(&mut f, meshes.len() as u32);
                for (clip, mesh) in meshes {
                    for v in [clip.min.x, clip.min.y, clip.max.x, clip.max.y] {
                        write(&mut f, v.to_bits());
                    }
                    write(&mut f, tex(mesh.texture_id));
                    write(&mut f, mesh.vertices.len() as u32);
                    for v in mesh.vertices {
                        for n in [v.pos.x, v.pos.y, v.uv.x, v.uv.y] {
                            write(&mut f, n.to_bits());
                        }
                        f.write_all(&v.color.to_array()).unwrap();
                    }
                    write(&mut f, mesh.indices.len() as u32);
                    for i in mesh.indices {
                        write(&mut f, i);
                    }
                }
            }
        }
    }
}

#[test]
fn save_world_audio_tracks_press_and_release_once() {
    use power::Sound::{SavePress, SaveRelease};
    let mut screen = Screen::new(stopped_install(), Vec2::new(1200., 800.));
    screen.hub.power_audio = false;
    screen.change(|v| power_preview::world(v, true));
    let pos = screen.labels.iter().find(|(label, _)| label == "Save World").unwrap().1.center();
    let button = |pressed, pos| egui::Event::PointerButton {
        pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
    };
    screen.frame(vec![egui::Event::PointerMoved(pos), button(true, pos)]);
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress]);
    assert!(screen.rx.try_recv().is_err());
    screen.settle();
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress], "holding is silent");
    screen.frame(vec![button(false, pos)]);
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress, SaveRelease]);
    assert!(matches!(screen.rx.try_recv(), Ok(Action::Save(_))));
    screen.settle();
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress, SaveRelease]);

    screen.change(|v| { v.busy = false; v.completed += 1; });
    let pos = screen.labels.iter().find(|(label, _)| label == "Saved").unwrap().1.center();
    let outside = egui::pos2(1160., 690.);
    screen.frame(vec![egui::Event::PointerMoved(pos), button(true, pos)]);
    screen.frame(vec![egui::Event::PointerMoved(outside)]);
    screen.settle();
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress, SaveRelease, SavePress]);
    screen.frame(vec![button(false, outside)]);
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress, SaveRelease, SavePress, SaveRelease]);
    assert!(screen.rx.try_recv().is_err(), "release outside does not save");
}

#[test]
fn save_world_fast_tap_does_not_play_both_cues_in_the_same_frame() {
    use power::Sound::{SavePress, SaveRelease};
    let mut screen = Screen::new(stopped_install(), Vec2::new(1200., 800.));
    screen.hub.power_audio = false;
    screen.change(|v| power_preview::world(v, true));
    let pos = screen.labels.iter().find(|(label, _)| label == "Save World").unwrap().1.center();
    let button = |pressed| egui::Event::PointerButton {
        pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
    };
    screen.frame(vec![egui::Event::PointerMoved(pos), button(true), button(false)]);
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress]);
    assert!(matches!(screen.rx.try_recv(), Ok(Action::Save(_))));
    screen.frame(vec![]);
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress], "at 100 ms the second sound is still queued");
    screen.frame(vec![]);
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress], "allow for Windows cold-start audio latency");
    screen.frame(vec![]);
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress, SaveRelease]);
    screen.settle();
    assert_eq!(screen.hub.power.quick_save.button_cues, [SavePress, SaveRelease]);
}

#[test]
fn dashboard_save_world_sits_under_both_caps_and_waits_for_the_worker() {
    let mut screen = Screen::new(stopped_install(), Vec2::new(1200., 800.));
    let rect = |s: &Screen, name: &str| {
        s.labels.iter().find(|(label, _)| label == name).expect(name).1
    };
    let save = rect(&screen, "Save World");
    let restart = rect(&screen, "Restart");
    let force = rect(&screen, "Force stop");
    assert!(save.top() >= restart.bottom().max(force.bottom()));
    assert!(save.center().x > restart.center().x && save.center().x < force.center().x);
    screen.click("Save World");
    assert!(screen.rx.try_recv().is_err(), "offline must not submit");
    screen.change(|v| power_preview::world(v, true));
    screen.change(|v| v.game.as_mut().unwrap().is_game_running = Some(false));
    screen.click("Save World");
    assert!(screen.rx.try_recv().is_err(), "no active world");
    screen.change(|v| v.game.as_mut().unwrap().is_game_running = Some(true));
    screen.click("Save World");
    let Ok(Action::Save(name)) = screen.rx.try_recv() else { panic!("expected Save action") };
    assert!(name.starts_with("SatisHost_Manual_") && files::save_name(&name).is_ok());
    assert!(screen.has("Saving..."));
    screen.click("Saving...");
    assert!(screen.rx.try_recv().is_err(), "do not duplicate while pending");
    screen.change(|v| v.busy = true);
    assert!(screen.has("Saving..."));
    screen.change(|v| {v.busy = false; v.completed += 1;});
    assert!(screen.has("Saved"));
    screen.click("Saved");
    assert!(matches!(screen.rx.try_recv(), Ok(Action::Save(_))));
    screen.change(|v| {v.completed += 1; v.error = true;});
    assert!(screen.has("Save failed"));
}

#[test]
fn long_save_list_scrolls_as_a_page_while_world_and_update_tabs_stay_pinned() {
    let at = |screen: &Screen, name: &str| {
        screen.labels.iter().find(|(label, _)| label == name).map(|(_, rect)| *rect)
    };
    let scroll = |screen: &mut Screen, delta| {
        screen.frame(vec![
            egui::Event::PointerMoved(egui::pos2(screen.size.x * 0.54, screen.size.y * 0.62)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., delta),
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        screen.settle();
    };
    for width in [650., 1100.] {
        let mut v = power_preview::preview_view();
        power_preview::world(&mut v, true);
        let mut screen = Screen::new(v, Vec2::new(width, 485.));
        screen.hub.simulated_power = true;
        screen.hub.go(Page::Worlds);
        screen.settle();
        let library = at(&screen, "Save library").expect("library tab");
        let import = at(&screen, "Import save").expect("import tab");
        // Multiple distinct save rows, not merely multiple labels in one row.
        let first = at(&screen, "Copper Works_autosave_0").expect("first save row");
        let second = at(&screen, "Copper Works_autosave_1").expect("second save row");
        assert!(second.top() > first.bottom());
        for _ in 0..8 {
            if at(&screen, "Copper Works_autosave_7").is_some() { break; }
            scroll(&mut screen, -170.);
        }
        assert!(at(&screen, "Copper Works_autosave_7").is_some(), "width={width}");
        assert_eq!(at(&screen, "Import save"), Some(import));
        screen.click_at(import.center());
        assert!(screen.hub.worlds_tab == WorldsTab::Import);
        screen.click_at(library.center());
        assert!(screen.hub.worlds_tab == WorldsTab::Library);
        assert!(at(&screen, "Copper Works_autosave_7").is_some(), "library scroll restored");

        screen.hub.go(Page::Steam);
        screen.settle();
        let steam = at(&screen, "SteamCMD setup").expect("SteamCMD tab");
        let app = at(&screen, "SatisHost update").expect("app update tab");
        let body_before = at(&screen, "Dedicated server").expect("game update pane");
        scroll(&mut screen, -330.);
        assert_ne!(at(&screen, "Dedicated server"), Some(body_before));
        assert_eq!(at(&screen, "SteamCMD setup"), Some(steam));
        assert_eq!(at(&screen, "SatisHost update"), Some(app));
        screen.click_at(steam.center());
        assert!(screen.hub.steam_setup);
        screen.click_at(app.center());
        assert!(screen.hub.app_update_tab && !screen.hub.steam_setup);
    }
}

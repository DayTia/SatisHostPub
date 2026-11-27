use super::dashboard_art::{self, Glyph};
use super::*;

pub(super) fn link_status(link: &Link) -> (&'static str, &'static str, Color32) {
    match link {
        Link::Checking => (
            "Checking installation",
            "Reading the local installation and checking the local HTTPS listener.",
            MUTED,
        ),
        Link::Offline => (
            "Server stopped",
            "Start the server from the selected game folder.",
            MUTED,
        ),
        Link::Starting => (
            "Starting server",
            "Waiting for the game process and its HTTPS listener.",
            BLUE,
        ),
        Link::Loading => (
            "Loading world",
            "HTTPS may pause while the game changes worlds. Watch the game log for progress.",
            BLUE,
        ),
        Link::Unreachable => (
            "API unavailable",
            "Check the configured port and game output. A local server process is present.",
            ORANGE,
        ),
        Link::Unverified => (
            "Endpoint unverified",
            "SatisHost could not match the listener to this installation. Check the port and process.",
            RED,
        ),
        Link::NeedsPin => (
            "Certificate approval needed",
            "Inspect the local certificate in Connection settings.",
            ORANGE,
        ),
        Link::Untrusted => (
            "Certificate check failed",
            "Inspect the presented certificate and compare its fingerprint before reconnecting.",
            RED,
        ),
        Link::TokenNeeded => (
            "Token required",
            "The pinned endpoint responded. Enter an application token in Connection settings.",
            ORANGE,
        ),
        Link::TokenRejected => (
            "Game state unavailable",
            "Check the application token and its permissions in Connection settings.",
            RED,
        ),
        Link::Connected => (
            "Server connected",
            "The local server is connected and reporting world activity.",
            GREEN,
        ),
    }
}

fn status(v: &View) -> (&'static str, &'static str, Color32) {
    if v.stopping {
        (
            "Stopping server",
            "Waiting for the process to exit after the shutdown request.",
            ORANGE,
        )
    } else if v.interrupted {
        (
            "Recovery required",
            "Open Updates to inspect the interrupted installation swap.",
            ORANGE,
        )
    } else if matches!(v.link, Link::Offline) && !v.install.present {
        (
            "Installation required",
            "Choose the dedicated server folder in Settings or install it from Updates.",
            ORANGE,
        )
    } else if matches!(v.link, Link::Offline) && v.install.state_flags.is_some_and(|f| f != 4) {
        (
            "Installation incomplete",
            "Steam reports an incomplete installation. Finish maintenance in Updates.",
            ORANGE,
        )
    } else if matches!(v.link, Link::Connected) && !v.owned {
        (
            "Server connected",
            "This external server supports graceful stop. Restart requires a process launched by this hub.",
            GREEN,
        )
    } else {
        link_status(&v.link)
    }
}

pub(super) fn stopped(v: &View) -> bool {
    v.processes.stopped() && !v.owned && !v.port_taken
}

pub(super) fn installation_ready(v: &View) -> bool {
    v.install.ready() && !v.first_installing && !v.interrupted
}

pub(super) fn can_start(v: &View) -> bool {
    stopped(v) && installation_ready(v)
}

pub(super) fn supervision(v: &View) -> &'static str {
    if v.owned {
        "Managed by SatisHost"
    } else if !v.processes.exact.is_empty() {
        "Started outside SatisHost"
    } else if v.processes.inaccessible {
        "Process identity unresolved"
    } else {
        "Local server"
    }
}

pub(super) fn card(ui: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(STEEL)
        .corner_radius(12)
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            draw(ui);
        });
}

fn metric(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(RichText::new(label).size(13.).color(MUTED));
    ui.add(egui::Label::new(display(value, 21.0)).truncate())
        .on_hover_text(value);
}

impl Hub {
    pub(super) fn quick_start_launcher(&mut self, ui: &mut egui::Ui, v: &View) {
        let tip = if self.quick.open {
            "Return to the Quick Start window"
        } else {
            "Open guided setup without changing the running server"
        };
        if controls::header_surface(ui, "Quick Start")
            .on_hover_text(tip)
            .clicked()
        {
            if self.quick.open {
                let id = quick_window::viewport_id();
                ui.ctx()
                    .send_viewport_cmd_to(id, egui::ViewportCommand::Minimized(false));
                ui.ctx()
                    .send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
            } else {
                self.open_quick_window_manually(v);
            }
        }
    }

    pub(super) fn overview(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        if (!v.install.present || v.first_installing) && !v.interrupted && !v.blocked {
            card(ui, |ui| {
                ui.label(
                    RichText::new("FACTORY SETUP")
                        .family(heading_font())
                        .size(11.)
                        .color(ORANGE),
                );
                if ui.available_width() >= 690. {
                    ui.columns(2, |c| {
                        self.install_first(&mut c[0], v, ready);
                        c[1].label(display("What happens next", 17.));
                        muted(&mut c[1], "1   Install the dedicated server.");
                        muted(&mut c[1], "2   Start it and connect as admin.");
                        muted(&mut c[1], "3   Create a world or import a save.");
                    });
                } else {
                    self.install_first(ui, v, ready);
                }
            });
            return;
        }
        if !installation_ready(v) {
            card(ui, |ui| {
                let (title, detail, color) = status(v);
                ui.label(display(title, 24.));
                ui.label(RichText::new(detail).color(color));
                if button(ui, true, "Open Updates") {
                    self.go(Page::Steam);
                }
            });
            return;
        }
        let game = v.game.as_ref();
        let missing = "\u{2014}";
        let session = game
            .map(|g| g.active_session_name.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(missing);
        let players = game
            .and_then(|g| {
                g.num_connected_players.map(|p| {
                    g.player_limit
                        .map_or_else(|| p.to_string(), |l| format!("{p} / {l}"))
                })
            })
            .unwrap_or_else(|| missing.into());
        let tick = game
            .and_then(|g| g.average_tick_rate)
            .map(|hz| format!("{hz:.1} TPS"))
            .unwrap_or_else(|| missing.into());
        let command = |this: &mut Hub, ui: &mut egui::Ui| {
            Frame::new()
                .fill(STEEL)
                .corner_radius(14)
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    this.controls(ui, v, ready);
                });
        };
        let readings = |ui: &mut egui::Ui| {
            card(ui, |ui| {
                if ui.ctx().screen_rect().width() >= 1070. {
                    ui.set_min_height(133.);
                }
                ui.horizontal_wrapped(|ui| {
                    dashboard_art::title(ui, Glyph::metrics, "Live overview", 17.);
                    if let Some(at) = v.observed_at.filter(|_| game.is_some()) {
                        muted(ui, format!("Checked {} s ago", at.elapsed().as_secs()));
                    } else {
                        muted(ui, "Waiting for a server reading");
                    }
                });
                ui.add_space(4.);
                let stats = [
                    ("Players", players.as_str()),
                    ("Tick rate", tick.as_str()),
                    (
                        "Connection",
                        if matches!(v.link, Link::Connected) {
                            "Online"
                        } else {
                            "Offline"
                        },
                    ),
                ];
                ui.columns(3, |cells| {
                    for (cell, (label, value)) in cells.iter_mut().zip(stats) {
                        if label == "Tick rate" && value != missing {
                            cell.label(RichText::new(label).size(13.).color(MUTED));
                            let rate = game.and_then(|g| g.average_tick_rate).unwrap_or_default();
                            let target = v.net_tuning.as_ref().and_then(|t| t.tick_rate);
                            let tint = target.map_or(TEXT, |hz| {
                                if rate < hz as f32 * 0.9 { RED } else { GREEN }
                            });
                            cell.add(egui::Label::new(display(value, 21.).color(tint)).truncate());
                        } else if label == "Connection" {
                            cell.label(RichText::new(label).size(13.).color(MUTED));
                            cell.add(
                                egui::Label::new(display(value, 21.).color(if value == "Online" {
                                    GREEN
                                } else {
                                    MUTED
                                }))
                                .truncate(),
                            );
                        } else {
                            metric(cell, label, value);
                        }
                    }
                });
            });
        };
        let wide = ui.available_width() >= 820.;
        let paired_power = ui.available_width() >= 840.;
        if paired_power {
            let left = (ui.available_width() - ui.spacing().item_spacing.x) * 0.59;
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(left, 0.),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_max_width(left);
                        command(self, ui);
                    },
                );
                ui.vertical(|ui| readings(ui));
            });
        } else {
            command(self, ui);
        }
        ui.add_space(8.);
        let show_world_start = game.is_some_and(|g| g.is_game_running == Some(false))
            && matches!(v.link, Link::Connected);
        let world = |this: &mut Hub, ui: &mut egui::Ui| {
            card(ui, |ui| {
                ui.set_min_height(112.);
                dashboard_art::title(ui, Glyph::worlds, "Current world", 16.);
                if show_world_start {
                    this.next_world(ui, v);
                } else {
                    let label = if session == missing {
                        "No active world reported"
                    } else {
                        session
                    };
                    ui.add(egui::Label::new(display(label, 20.)).truncate())
                        .on_hover_text(label);
                    ui.add_space(4.);
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width(), 30.),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            if button(ui, true, "Open worlds") {
                                this.go(Page::Worlds);
                            }
                        },
                    );
                }
            });
        };
        if ui.available_width() >= 645. {
            ui.columns(2, |cells| {
                self.overview_join(&mut cells[0], v, ready);
                world(self, &mut cells[1]);
            });
        } else {
            self.overview_join(ui, v, ready);
            world(self, ui);
        }
        ui.add_space(4.);
        if !paired_power {
            readings(ui);
        }
        let history = |this: &mut Hub, ui: &mut egui::Ui| {
            card(ui, |ui| {
                ui.set_min_height(142.);
                dashboard_art::title(ui, Glyph::history, "Signal history", 17.);
                this.history.show(ui, Instant::now());
            });
        };
        let activity = |this: &mut Hub, ui: &mut egui::Ui| {
            card(ui, |ui| {
                ui.set_min_height(142.);
                ui.horizontal_wrapped(|ui| {
                    dashboard_art::title(ui, Glyph::feed, "Server log", 17.);
                    if button(ui, true, "Open logs") {
                        this.diagnostics = false;
                        this.console_source = 0;
                        this.go(Page::Console);
                    }
                });
                let lines = this.core.log.recent(4);
                if lines.is_empty() {
                    muted(ui, "Server events will appear here.");
                }
                Frame::new()
                    .fill(WELL)
                    .corner_radius(8)
                    .inner_margin(9)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for line in lines {
                            log_line(ui, &line);
                        }
                    });
            });
        };
        if wide {
            ui.columns(2, |cells| {
                history(self, &mut cells[0]);
                activity(self, &mut cells[1]);
            });
        } else {
            history(self, ui);
            activity(self, ui);
        }
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                dashboard_art::title(ui, Glyph::install, "Installation", 16.);
                if button(ui, ready, "Refresh") {
                    self.send(Action::Refresh);
                }
                if button(ui, true, "Configure") {
                    self.settings_tab = SettingsTab::Launch;
                    self.go(Page::Settings);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(mono(format!(
                    "Build {}",
                    v.install.build.as_deref().unwrap_or("not available")
                )));
                muted(ui, v.install.branch.as_deref().unwrap_or("Unknown branch"));
                if let Some(cl) = v.install.changelist {
                    muted(ui, format!("Game CL {cl}"));
                }
                if v.inventory.has_entries && button(ui, true, "Mod files present") {
                    self.go(Page::Mods);
                }
            });
            disclosure(
                ui,
                "server-install",
                "Installation and query details",
                false,
                |ui| {
                    muted(ui, "CPU and memory usage are not collected.");
                    muted(ui, super::network::management_label(v));
                    connection_facts(ui, v);
                    muted(
                        ui,
                        format!(
                            "Process inspection · {} · port {}",
                            if v.processes.inaccessible {
                                "some identities unavailable"
                            } else {
                                "complete"
                            },
                            if v.port_taken {
                                "in use"
                            } else {
                                "no listener observed"
                            }
                        ),
                    );
                    muted(
                        ui,
                        format!(
                            "Steam manifest state · {}",
                            v.install
                                .state_flags
                                .map_or_else(|| "Not available".into(), |flags| flags.to_string())
                        ),
                    );
                    for process in &v.processes.exact {
                        ui.label(mono(format!(
                            "Process {} · parent {} · started {} (Unix seconds)",
                            process.instance.pid,
                            process
                                .parent
                                .map_or_else(|| "unavailable".into(), |p| p.to_string()),
                            process.instance.started
                        )));
                    }

                    let branch = v.config.beta.as_deref().unwrap_or("public");
                    muted(
                        ui,
                        format!(
                            "Steam target · {branch} · {}",
                            v.branches
                                .get(branch)
                                .map_or("Not yet collected", |b| b.build.as_str())
                        ),
                    );
                    if let Some(g) = &v.game {
                        muted(
                            ui,
                            format!(
                                "Simulation · {} · pause state {}",
                                match g.is_game_running {
                                    Some(true) => "Running",
                                    Some(false) => "Idle",
                                    None => "Unavailable",
                                },
                                match g.is_game_paused {
                                    Some(true) => "Paused",
                                    Some(false) => "Unpaused",
                                    None => "Unavailable",
                                }
                            ),
                        );
                    }
                    ui.add(egui::Label::new(mono(v.config.server.display().to_string())).wrap());
                    if let Some(q) = &v.query {
                        let state = match q.state {
                            1 => "Idle",
                            2 => "Loading",
                            3 => "Playing",
                            _ => "Unknown",
                        };
                        muted(
                            ui,
                            format!(
                                "UDP {state} · {} · CL {} · {} flag",
                                q.name,
                                q.changelist,
                                if q.modded { "Modded" } else { "Vanilla" }
                            ),
                        );
                    } else {
                        muted(ui, "No UDP response in the latest poll.");
                    }
                    if let Some(game) = game {
                        muted(
                            ui,
                            format!(
                                "Startup session · {}",
                                if game.auto_load_session_name.is_empty() {
                                    "Unspecified"
                                } else {
                                    &game.auto_load_session_name
                                }
                            ),
                        );
                        if game.is_game_paused == Some(true) {
                            muted(ui, "Simulation paused");
                        }
                    }
                },
            );
        });
    }

    pub(super) fn start_server_button(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        if primary(ui, ready && can_start(v), "Start server") {
            self.ask_start_server(v);
        }
    }

    pub(super) fn ask_start_server(&mut self, v: &View) {
        let modded = v.inventory.has_entries;
        let mode = if modded {
            Launch::Modded
        } else {
            Launch::Vanilla
        };
        let (title, detail) = if modded {
            (
                "Start with installed mods?",
                "Launch the installed mod packages as they are. Verify the server targets and client versions in your mod manager.",
            )
        } else {
            (
                "Start server?",
                "Launch this installation with the saved port and launch preferences.",
            )
        };
        let detail = format!("{detail}\n\n{}", v.config.server.display());
        self.ask(title, detail, "Start server", Action::Start(mode));
    }

    fn ask_stop_server(&mut self, v: &View) {
        let (title, detail) = if v.owned {
            (
                "Stop server?",
                "Send a graceful shutdown request to the supervised server and wait for exit.",
            )
        } else {
            (
                "Stop external server?",
                "This server was started outside SatisHost. Send a graceful shutdown request to its verified local endpoint.",
            )
        };
        self.ask(
            title,
            detail,
            "Stop server",
            Action::Stop {
                external: !v.owned,
                restart: None,
            },
        );
    }

    fn controls(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        let (title, detail, color) = status(v);
        let tripped = v.crash_sequence > self.power.acknowledged_crash && stopped(v);
        let online = ready && matches!(v.link, Link::Connected);
        let position = if v.stopping {
            power::Position::Stopping
        } else if matches!(v.link, Link::Starting | Link::Loading) {
            power::Position::Starting
        } else if matches!(v.link, Link::Connected) {
            self.power.acknowledged_crash = v.crash_sequence;
            power::Position::On
        } else if tripped {
            power::Position::Tripped
        } else if can_start(v) {
            power::Position::Off
        } else {
            power::Position::Unavailable
        };
        let width = ui.available_width();
        let inline = width >= 430.;
        let rack = |this: &mut Hub, ui: &mut egui::Ui| {
            let enabled =
                this.confirm.is_none() && ((ready && can_start(v) && v.retry.is_none()) || online);
            let gesture = this.power.show_compact(
                ui,
                position,
                enabled,
                this.power_audio,
                this.reduced_motion,
            );
            let intent = match gesture {
                Some(power::Gesture::Start)
                    if enabled && this.pending.is_none() && can_start(v) =>
                {
                    let mode = if v.inventory.has_entries {
                        Launch::Modded
                    } else {
                        Launch::Vanilla
                    };
                    Some(Action::Start(mode))
                }
                Some(power::Gesture::Stop) if online && this.pending.is_none() => {
                    if v.owned {
                        Some(Action::Stop {
                            external: false,
                            restart: None,
                        })
                    } else {
                        this.ask_stop_server(v);
                        None
                    }
                }
                _ => None,
            };
            if let Some(action) = intent {
                this.send_power(v, action);
            }
            ui.add_space(3.);
            let restart_ready =
                online && v.owned && this.confirm.is_none() && this.pending.is_none();
            let touch = this.confirm.is_none() && !this.quick.open;
            let offline = stopped(v) && matches!(v.link, Link::Offline);
            if power::push_button(
                ui,
                power::Push::Restart,
                restart_ready,
                touch,
                this.reduced_motion,
            )
            .on_hover_text(if offline {
                "Server offline. Restart will not send a command."
            } else {
                "Restart the managed server after a graceful shutdown."
            })
            .clicked()
            {
                power::play(this.power_audio, power::Sound::ButtonTap);
                if !restart_ready {
                    this.power.explain(
                        ui.ctx(),
                        if offline {
                            "Server is offline. Restart was not sent."
                        } else {
                            "Restart needs an idle, managed server."
                        },
                    );
                } else {
                    let mode = if v.inventory.has_entries {
                        Launch::Modded
                    } else {
                        Launch::Vanilla
                    };
                    this.ask(
                        "Restart server?",
                        "Shut down the supervised server and relaunch with the saved preferences.",
                        "Restart server",
                        Action::Stop {
                            external: false,
                            restart: Some(mode),
                        },
                    );
                }
            }
            let force_ready = !offline
                && !v.force_targets.is_empty()
                && !v.busy
                && this.pending.is_none()
                && this.confirm.is_none()
                && !v.steam_setup.running();
            if power::push_button(
                ui,
                power::Push::ForceStop,
                force_ready,
                touch,
                this.reduced_motion,
            )
            .on_hover_text(if force_ready {
                "Emergency only: stops without waiting to save."
            } else {
                "Requires a verified running server process."
            })
            .clicked()
            {
                power::play(this.power_audio, power::Sound::ForceTap);
                if !force_ready {
                    this.power.explain(
                        ui.ctx(),
                        if offline {
                            "Server is offline. Nothing to stop."
                        } else {
                            "No verified server can be stopped now."
                        },
                    );
                } else {
                    this.ask("Force stop the server?",
                    "Use this only if a normal Stop does not work. Players will be disconnected, and progress since the last save may be lost. SatisHost will not automatically restart this server.",
                    "Stop immediately", Action::ForceStop(v.force_targets.clone()));
                }
            }
        };
        let facts = |this: &mut Hub, ui: &mut egui::Ui| {
            let w = ui.available_width().max(0.);
            ui.set_width(w);
            let (glyph, _, _, tint) = dashboard_art::status(v, tripped);
            let state = match position {
                power::Position::Off => "Offline",
                power::Position::On => "Online",
                power::Position::Starting => "Starting",
                power::Position::Stopping => "Stopping",
                power::Position::Tripped => "Faulted",
                power::Position::Unavailable => "Unavailable",
            };
            ui.horizontal(|ui| {
                ui.label(display("Power control", 13.).color(MUTED));
                Frame::new()
                    .fill(tint.gamma_multiply(0.14))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        let badge = ui.available_width().min(87.);
                        ui.allocate_ui_with_layout(
                            Vec2::new(badge, 20.),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                let font = FontId::new(12., heading_font());
                                dashboard_art::labelled_icon(
                                    ui,
                                    18.,
                                    font,
                                    state,
                                    tint,
                                    |ui, center| {
                                        glyph.paint(ui.painter(), center, 18., 255);
                                    },
                                );
                            },
                        );
                    });
            });
            ui.add(egui::Label::new(display(title, 22.)).truncate())
                .on_hover_text(detail);
            let hint = this.power.explanation(ui.ctx()).unwrap_or(match position {
                power::Position::Off => "Pull the handle down to start.",
                power::Position::On => "Pull the handle up to stop.",
                power::Position::Tripped => "Reset the handle before starting again.",
                power::Position::Stopping => "Waiting for a graceful shutdown.",
                power::Position::Starting => "Waiting for the server.",
                power::Position::Unavailable => "Power control is not available in this state.",
            });
            ui.add(
                egui::Label::new(RichText::new(supervision(v)).color(color).size(12.)).truncate(),
            )
            .on_hover_text(detail);
            ui.add(egui::Label::new(RichText::new(hint).color(MUTED)).truncate())
                .on_hover_text(hint);
            let (label, action) = if v.retry.is_some() {
                ("Cancel retry", 2)
            } else if tripped {
                ("Refire", 1)
            } else if !matches!(
                v.link,
                Link::Connected | Link::Offline | Link::Starting | Link::Loading
            ) {
                ("Connection settings", 3)
            } else {
                ("", 0)
            };
            // One bounded action slot. Neither its contents nor its presence can
            // change the height of the rack when the server state changes.
            ui.allocate_ui_with_layout(
                Vec2::new(w, 30.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_height(30.);
                    if action != 0 && button(ui, ready || action >= 3, label) {
                        match action {
                            1 => {
                                this.power.acknowledged_crash = v.crash_sequence;
                                power::play(this.power_audio, power::Sound::Reset);
                            }
                            2 => this.send(Action::CancelRetry),
                            3 => {
                                this.settings_tab = SettingsTab::Connection;
                                this.go(Page::Settings);
                            }
                            _ => {}
                        }
                    }
                },
            );
        };
        // Both modes reserve the same layout while Offline, Starting, Online,
        // Stopping, or Faulted. A viewport resize alone changes the mode.
        let response = ui
            .allocate_ui_with_layout(
                Vec2::new(width, if inline { 145. } else { 266. }),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    if inline {
                        ui.horizontal_top(|ui| {
                            rack(self, ui);
                            ui.add_space(6.);
                            ui.vertical(|ui| facts(self, ui));
                        });
                    } else {
                        ui.horizontal_top(|ui| rack(self, ui));
                        ui.add_space(2.);
                        facts(self, ui);
                    }
                },
            )
            .response;
        #[cfg(test)]
        {
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::new("tested-rack-rect"), response.rect));
        }
        #[cfg(not(test))]
        let _ = response;
    }
}

fn connection_facts(ui: &mut egui::Ui, v: &View) {
    let has_pin = v.config.pins.contains_key(&v.config.port);
    for (label, known, detail) in [
        (
            "Certificate",
            has_pin,
            if has_pin { "Pinned" } else { "No pin" },
        ),
        (
            "Token",
            v.has_token,
            if v.has_token { "In memory" } else { "Empty" },
        ),
    ] {
        ui.horizontal(|ui| {
            ui.add_sized(
                [78.0, 20.0],
                egui::Label::new(RichText::new(label).color(MUTED)),
            );
            ui.label(mono(detail).color(if known { TEXT } else { MUTED }));
        });
    }
}

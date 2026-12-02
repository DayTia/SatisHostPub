#[path = "logs_panel.rs"]
mod logs_panel;
use super::*;
use crate::installer::{Intent, Status};
use crate::steam::Check;
use egui::Ui;
#[path = "updates_ui.rs"]
pub(super) mod updates_ui;
use updates_ui::{self as updates, Tone as UpdateTone, UpdateGlyph};

#[path = "settings_native.rs"]
pub(super) mod settings_native;

pub(super) fn steam_usable(v: &View) -> bool {
    v.steam.as_ref().is_some_and(|exe| exe.file.is_ok())
        && !matches!(v.steam_check, Check::Failed(_))
}

fn connected(v: &View, ready: bool) -> bool {
    ready && matches!(v.link, Link::Connected)
}
fn stopped(v: &View, ready: bool) -> bool {
    ready && dashboard::stopped(v)
}

fn valid_save_name(ui: &mut Ui, name: &str) -> bool {
    match files::save_name(name) {
        Ok(_) => true,
        Err(error) => {
            if !name.trim().is_empty() {
                ui.label(RichText::new(error.to_string()).color(ORANGE));
            }
            false
        }
    }
}

#[path = "worlds_screen.rs"]
mod worlds_screen;

// Categories follow the job a host wants to do, not the underlying API.
const SETTINGS_GROUPS: [(&str, &[(SettingsTab, &str)]); 3] = [
    (
        "Server",
        &[
            (SettingsTab::Performance, "Performance"),
            (SettingsTab::Saves, "Save files"),
            (SettingsTab::Live, "Game rules"),
        ],
    ),
    (
        "Access & security",
        &[
            (SettingsTab::PlayerAccess, "Player access"),
            (SettingsTab::Connection, "Connection"),
            (SettingsTab::Passwords, "Passwords"),
        ],
    ),
    (
        "Host & app",
        &[
            (SettingsTab::Launch, "Paths & launch"),
            (SettingsTab::Maintenance, "Maintenance"),
            (SettingsTab::Display, "Display"),
        ],
    ),
];

impl Hub {
    fn steam_executable(&mut self, ui: &mut Ui, v: &View, ready: bool) {
        let usable = v.steam.as_ref().is_some_and(|exe| exe.file.is_ok());
        updates::paired_cards(
            ui,
            self,
            305.,
            0.5,
            |hub, ui, wide, top| {
                let (label, tone) = match (usable, &v.steam_check) {
                    (true, Check::Verified) => ("Verified", UpdateTone::Current),
                    (_, Check::Running) => ("Checking Steam", UpdateTone::Checking),
                    (_, Check::Failed(_)) => ("Check failed", UpdateTone::Failed),
                    (true, Check::Unchecked) => ("Not checked", UpdateTone::Neutral),
                    (false, _) => ("Needs setup", UpdateTone::Available),
                };
                updates::status_head(ui, "SteamCMD", UpdateGlyph::Wrench, label, tone);
                updates::space_to(ui, top, if wide { 60. } else { 50. });
                ui.label(display("Selected executable", 14.));
                ui.add_space(9.);
                let listed = v.steam.as_ref().map(|exe| exe.path.display().to_string());
                updates::field(ui, listed.as_deref().unwrap_or("SteamCMD was not found"));
                ui.add_space(8.);
                if let Some(exe) = &v.steam {
                    let selection = if v.steam_restore.is_some() {
                        "Managed Valve copy"
                    } else if exe.overridden {
                        "Manually selected"
                    } else {
                        "Automatic discovery"
                    };
                    match (&exe.file, &v.steam_check) {
                        (Err(error), _) | (_, Check::Failed(error)) => {
                            ui.add(egui::Label::new(RichText::new(error).color(RED)).wrap());
                        }
                        (_, Check::Verified) => {
                            muted(ui, format!("{selection} · Steam returned build information."));
                        }
                        (_, Check::Running) => muted(ui, "Checking this executable with Steam…"),
                        (_, Check::Unchecked) => muted(ui, format!("{selection} · Check Steam builds to test it.")),
                    }
                } else if let Check::Failed(error) = &v.steam_check {
                    ui.add(egui::Label::new(RichText::new(error).color(RED)).wrap());
                } else {
                    muted(ui, "Install SteamCMD or select an existing Windows executable.");
                }
                updates::space_to(ui, top, if wide { 196. } else { 178. });
                updates::rule(ui);
                ui.add_space(18.);
                let actions = |ui: &mut Ui| {
                    if updates::action(ui, "Browse…", None, 104., ready, false, None).clicked()
                        && let Some(path) = open_dialog("Windows executable", &["exe"])
                    {
                        hub.set_steam_path(v, Some(path));
                    }
                    if updates::action(ui, "Enter path…", None, 112., ready, false, None).clicked() {
                        hub.steam_path_edit = Some(listed.unwrap_or_default());
                    }
                    let check = |hub: &mut Hub, ui: &mut Ui| {
                        let enabled = ready && !matches!(v.steam_check, Check::Running);
                        let title = if usable { "Check Steam builds" } else { "Rescan and check" };
                        if updates::action(ui, title, None, 174., enabled, true, None).clicked() {
                            hub.send(Action::CheckSteam);
                        }
                    };
                    if ui.available_size_before_wrap().x < 180. { ui.end_row(); }
                    check(hub, ui);
                };
                ui.horizontal_wrapped(actions);
                if v.config.steam.is_some() && button(ui, ready, "Use automatic discovery") {
                    hub.set_steam_path(v, None);
                }
                if let Some(edit) = &mut hub.steam_path_edit {
                    singleline(ui, edit, r"C:\path\to\steamcmd.exe");
                    let path = PathBuf::from(edit.trim());
                    ui.horizontal_wrapped(|ui| {
                        if primary(ui, ready && path.is_absolute(), "Use this path") { hub.set_steam_path(v, Some(path)); }
                        if button(ui, true, "Cancel") { hub.steam_path_edit = None; }
                    });
                }
            },
            |hub, ui, wide, top| {
                updates::heading(ui, "Manage SteamCMD", Some(UpdateGlyph::Wrench));
                updates::space_to(ui, top, if wide { 60. } else { 47. });
                ui.add(egui::Label::new(display("Replace only the Steam tool.", 14.)).wrap());
                ui.add_space(8.);
                muted(ui, "The game server, worlds and saves are not changed by SteamCMD repair.");
                updates::space_to(ui, top, if wide { 196. } else { 105. });
                updates::rule(ui);
                ui.add_space(18.);
                hub.steam_setup(ui, v, ready, usable);
                if hub.simulated_power && !v.steam_setup.running() {
                    ui.add_space(10.);
                    if updates::action(ui, "Preview SteamCMD progress", Some(UpdateGlyph::Download), 194., ready, true, None).clicked() {
                        hub.send(Action::InstallSteamCmd("preview-steamcmd".into()));
                    }
                }
            },
        );
        ui.add_space(12.);
        updates::panel(ui, 98., |ui, _| {
            updates::heading(ui, "Manual setup", Some(UpdateGlyph::Log));
            ui.add_space(12.);
            let hint = "Use Valve’s instructions to set up a separate copy, then select its executable here.";
            let guide = |ui: &mut Ui| {
                if updates::link(ui, "Valve SteamCMD guide", None).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab("https://developer.valvesoftware.com/wiki/SteamCMD"));
                }
            };
            if ui.available_width() >= 730. {
                ui.horizontal(|ui| {
                    muted(ui, hint);
                    updates::right(ui, 24., guide);
                });
            } else {
                muted(ui, hint);
                guide(ui);
            }
        });
    }

    pub(super) fn select_branch(&mut self, v: &View, branch: String) {
        let mut cfg = v.config.clone();
        cfg.beta = (branch != "public").then_some(branch);
        self.ask(
            "Change release channel?",
            format!(
                "Future manual updates will use {}. Install an update to change the game build.",
                cfg.beta.as_deref().unwrap_or("public")
            ),
            "Use channel",
            Action::Configure(Box::new(cfg)),
        );
    }

    fn steam_setup(&mut self, ui: &mut Ui, v: &View, ready: bool, usable: bool) {
        match &v.steam_setup {
            Status::Review(plan) => {
                let destination = plan.destination(&self.data_dir);
                ui.label("Install and select this separate SteamCMD copy?");
                updates::path_detail(ui, "Install to", &destination);
                if let Some(path) = &plan.previous_selection {
                    updates::path_detail(ui, "Keep current copy at", path);
                }
                if let Some(path) = &plan.previous_override {
                    updates::path_detail(ui, "Previous override can be restored", path);
                } else {
                    muted(ui, "Automatic discovery is restorable.");
                }
                muted(
                    ui,
                    "Setup downloads and bootstraps the Valve tool in app data. Server installation is a separate action.",
                );
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, ready, "Install and select") {
                        self.ask(
                            "Install SteamCMD?",
                            format!("Download Valve's tool to {} and select it after verification. This will not install or start the game server.", destination.display()),
                            "Install SteamCMD",
                            Action::InstallSteamCmd(plan.id.clone()),
                        );
                    }
                    if button(ui, ready, "Cancel setup") {
                        self.send(Action::CancelSteamCmd);
                    }
                });
                return;
            }
            Status::Running {
                cancelling, ..
            } => {
                let report = crate::install_status::current(v, &[]);
                updates::progress(ui, &report.label, report.percent, self.reduced_motion);
                ui.add_space(10.);
                if button(ui, !*cancelling, "Cancel setup") {
                    self.send(Action::CancelSteamCmd);
                }
                return;
            }
            Status::Interrupted(_) => {
                muted(
                    ui,
                    "An interrupted SteamCMD setup can be reviewed and retried.",
                );
            }
            Status::Cancelled(_) => {
                muted(ui, "SteamCMD setup was cancelled.");
            }
            Status::Failed { error, .. } => {
                ui.label(RichText::new(error.to_string()).color(RED));
                muted(ui, error.advice());
            }
            Status::Ready(path) => {
                updates::path_detail(ui, "SteamCMD setup complete", path);
            }
            Status::Idle => {}
        }
        ui.horizontal_wrapped(|ui| {
            let (label, intent) = if usable {
                ("Repair SteamCMD…", Intent::Repair)
            } else {
                ("Install SteamCMD…", Intent::Install)
            };
            if updates::action(ui, label, None, 180., ready, false, None).clicked() {
                self.send(Action::ReviewSteamCmd(intent));
            }
            if matches!(v.steam_setup, Status::Failed { .. } | Status::Interrupted(_) | Status::Cancelled(_))
                && button(ui, ready, "Review retry…")
            {
                self.send(Action::ReviewSteamCmdRetry);
            }
            if let Some(previous) = &v.steam_restore
                && button(ui, ready, "Restore previous selection…")
            {
                let detail = if let Some(path) = &previous.previous_override {
                    format!("Restore the operator override at {}. The managed copy stays at {}.",
                        path.display(), previous.current.display())
                } else {
                    match &previous.previous_selection {
                        Some(path) => format!("Restore automatic discovery. It previously selected {}. The managed copy stays at {}.",
                            path.display(), previous.current.display()),
                        None => format!("Restore automatic discovery. The managed copy stays at {}.", previous.current.display()),
                    }
                };
                self.ask("Restore previous SteamCMD selection?", detail, "Restore selection",
                    Action::RestoreSteamCmd(previous.current.clone()));
            }
        });
    }

    fn set_steam_path(&mut self, v: &View, path: Option<PathBuf>) {
        let mut config = v.config.clone();
        config.steam = path;
        self.steam_path_edit = None;
        self.send(Action::Configure(Box::new(config)));
    }

    pub(super) fn steam_tabs(&mut self, ui: &mut Ui) {
        updates::tabs(ui, &mut self.steam_setup, &mut self.app_update_tab);
        ui.add_space(10.);
    }

    pub(super) fn steam(&mut self, ui: &mut Ui, v: &View, ready: bool) {
        self.steam_tabs(ui);
        self.steam_body(ui, v, ready);
    }

    pub(super) fn steam_body(&mut self, ui: &mut Ui, v: &View, ready: bool) {
        if self.app_update_tab {
            self.application_updates(ui, v, ready);
            return;
        }
        if self.steam_setup {
            self.steam_executable(ui, v, ready);
            return;
        }
        if (!v.install.present || v.first_installing) && !v.interrupted {
            updates::panel(ui, 0., |ui, _| self.install_first(ui, v, ready));
            return;
        }
        let stopped = stopped(v, ready);
        let selected = v.config.beta.as_deref().unwrap_or("public");
        let current = v.install.build.as_deref();
        let latest = v.branches.get(selected).map(|e| e.build.as_str());
        let found_tool = v.steam.as_ref().is_some_and(|exe| exe.file.is_ok());
        let checked = matches!(v.steam_check, Check::Verified);
        let same = checked && current.is_some() && current == latest;
        let available = checked && current.zip(latest).is_some_and(|(a, b)| a != b);
        let (label, tone) = if v.server_updating {
            ("Updating server", UpdateTone::Checking)
        } else if v.interrupted {
            ("Recover installation", UpdateTone::Failed)
        } else if matches!(v.steam_check, Check::Running) {
            ("Checking Steam", UpdateTone::Checking)
        } else if matches!(v.steam_check, Check::Failed(_)) {
            ("Update check failed", UpdateTone::Failed)
        } else if same {
            ("Up to date", UpdateTone::Current)
        } else if available {
            ("Update available", UpdateTone::Available)
        } else {
            ("Not checked", UpdateTone::Neutral)
        };

        updates::paired_cards(
            ui,
            self,
            249.,
            0.345,
            |hub, ui, wide, top| {
                updates::status_head(ui, "Dedicated server", UpdateGlyph::Server, label, tone);
                updates::space_to(ui, top, if wide { 57. } else { 81. });
                ui.columns(2, |cells| {
                    cells[0].label(RichText::new("Installed build").color(MUTED).size(13.));
                    cells[0].label(display(current.unwrap_or("—"), 24.));
                    if wide {
                        let left = cells[1].cursor().left() - 14.;
                        let y = cells[1].cursor().top();
                        cells[1].painter().vline(left, egui::Rangef::new(y, y + 54.), Stroke::new(1.0_f32, LINE));
                    }
                    let shown = if checked { latest.unwrap_or("—") } else { "—" };
                    cells[1].label(RichText::new("Available build").color(MUTED).size(13.));
                    cells[1].label(display(shown, 24.));
                });
                updates::space_to(ui, top, if wide { 139. } else { 146. });
                if v.interrupted {
                    muted(ui, "A previous version swap was interrupted. Restore a usable installation before updating.");
                    ui.add_space(11.);
                    if updates::action(ui, "Recover swap", Some(UpdateGlyph::Wrench), 139., stopped, true, None).clicked() {
                        hub.ask("Recover version swap?", "Restore the outgoing installation if activation was interrupted, or clear the journal if the swap completed.", "Recover swap", Action::Recover);
                    }
                    return;
                }
                if v.server_updating {
                    let report = crate::install_status::current(v, &hub.core.log.recent(70));
                    updates::progress(ui, &report.label, report.percent, hub.reduced_motion);
                    return;
                }
                let status = match &v.steam_check {
                    Check::Running => "Waiting for SteamCMD to return build information.",
                    Check::Failed(_) => "Steam did not return build information. See the maintenance log.",
                    Check::Verified if same => "Steam reports the same build on the selected channel.",
                    Check::Verified if available && stopped => "Server stopped · saves and config are backed up before the update.",
                    Check::Verified if available => "Stop the server to update, or approve maintenance after an idle shutdown.",
                    Check::Verified if latest.is_none() => "Steam did not list a build for the selected channel.",
                    Check::Verified => "The available build was read from Steam on the last check.",
                    Check::Unchecked if !found_tool => "Set up SteamCMD once to check and install updates.",
                    Check::Unchecked => "Check Steam to see the latest build on this channel.",
                };
                muted(ui, status);
                if v.inventory.has_entries {
                    ui.add(egui::Label::new(RichText::new("Verify mod compatibility with the target build before updating.").color(ORANGE)).wrap());
                }
                updates::space_to(ui, top, if wide { 180. } else { 185. });
                let actions = |ui: &mut Ui| {
                    let check_label = match &v.steam_check {
                        Check::Running => "Checking…",
                        Check::Failed(_) => "Retry Steam check",
                        _ if found_tool => "Check Steam",
                        _ => "Rescan and check",
                    };
                    let can_check = ready && !matches!(v.steam_check, Check::Running);
                    if updates::action(ui, check_label, None, 130., can_check, false, None).clicked() {
                        hub.send(Action::CheckSteam);
                    }
                    if matches!(v.steam_check, Check::Failed(_)) {
                        if !wide && ui.available_size_before_wrap().x < 162. { ui.end_row(); }
                        if updates::action(ui, "Open SteamCMD setup", None, 162., true, false, None).clicked() {
                            hub.steam_setup = true;
                        }
                    }
                    let update = |hub: &mut Hub, ui: &mut Ui| {
                        let update_now = stopped && steam_usable(v) && !same
                            && !matches!(v.steam_check, Check::Running);
                        let word = if v.install.present { "Update stopped server" } else { "Install server" };
                        if updates::action(ui, word, Some(UpdateGlyph::Download), 171., update_now, available, None).clicked() {
                            hub.ask("Run Steam maintenance?", format!("Check channel {selected}, preflight disk space and stage the target build for {}. Existing save and config data will be backed up.", v.config.server.display()), word, Action::Update { idle: false });
                        }
                    };
                    if wide { updates::right(ui, 34., |ui| update(hub, ui)); }
                    else {
                        if ui.available_size_before_wrap().x < 205. { ui.end_row(); }
                        update(hub, ui);
                    }
                };
                if wide { ui.horizontal(actions); } else { ui.horizontal_wrapped(actions); }
                if hub.simulated_power {
                    ui.add_space(8.);
                    if updates::action(ui, "Preview server update", Some(UpdateGlyph::Download), 174., ready, true, None).clicked() {
                        hub.send(Action::Update { idle: false });
                    }
                }
            },
            |hub, ui, wide, top| {
                updates::heading(ui, "Release channel", Some(UpdateGlyph::Channel));
                updates::space_to(ui, top, if wide { 56. } else { 41. });
                ui.add(egui::Label::new(display(if selected == "public" { "Public" } else { selected }, 24.)).wrap());
                ui.add_space(4.);
                muted(ui, if selected == "public" { "Stable releases from Steam." } else { "This channel is supplied by Steam." });
                if v.branches.len() > 1 && v.branches.len() <= 4 {
                    let mut branch = selected.to_owned();
                    ui.add_enabled_ui(ready, |ui| {
                        let mut names = vec![("public".to_owned(), "Public")];
                        names.extend(v.branches.iter()
                            .filter(|(name, b)| name.as_str() != "public" && !b.password_required)
                            .map(|(name, _)| (name.clone(), name.as_str())));
                        choices(ui, "release-channels", &mut branch, &names);
                    });
                    for (name, build) in &v.branches {
                        if build.password_required {
                            muted(ui, format!("{name} · build {} · requires a password", build.build));
                        } else if name != selected {
                            muted(ui, format!("{name} · build {}", build.build));
                        }
                    }
                    if branch != selected { hub.select_branch(v, branch); }
                }
                updates::space_to(ui, top, if wide { 142. } else { 103. });
                updates::rule(ui);
                updates::space_to(ui, top, if wide { 180. } else { 119. });
                if updates::action(ui, "Choose release channel", None, 169., ready && !v.branches.is_empty(), false, None).clicked() {
                    hub.channel_filter = Some(String::new());
                }
            },
        );
        ui.add_space(12.);
        updates::paired_cards(ui, self, 225., 0.345,
            |hub, ui, _, top| {
                updates::heading(ui, "Version snapshots", Some(UpdateGlyph::Snapshots));
                ui.add_space(10.);
                muted(ui, "Restore a previous build without replacing your current saves.");
                updates::space_to(ui, top, 71.);
                updates::rule(ui);
                ui.add_space(13.);
                if v.snapshots.is_empty() {
                    muted(ui, "No local version snapshots found.");
                }
                for snapshot in &v.snapshots {
                    ui.push_id(&snapshot.id, |ui| {
                        let restore = |hub: &mut Hub, ui: &mut Ui| {
                            if updates::action(ui, "Restore", None, 118., stopped && !v.interrupted, false, None).clicked() {
                                hub.ask("Restore this local version?", format!("Activate build {} and archive the currently installed version. Automatic updates will be turned off. Newer saves may require their original game version.", snapshot.install.build.as_deref().unwrap_or("unknown")), "Restore snapshot", Action::Rollback(snapshot.id.clone()));
                            }
                        };
                        let summary = |ui: &mut Ui| {
                            ui.label(display(format!("Build {}", snapshot.install.build.as_deref().unwrap_or("unknown")), 15.));
                            muted(ui, format!("{} · previous installation",
                                snapshot.install.branch.as_deref().map_or("Unknown branch", |b| if b == "public" { "Public" } else { b })));
                        };
                        summary(ui);
                        ui.horizontal_wrapped(|ui| {
                            restore(hub, ui);
                            if let Some(build) = &snapshot.install.build
                                && updates::action(ui, "Delete snapshot", None, 133., stopped && !v.interrupted, false, None)
                                    .on_hover_text("Stop the server before deleting local version snapshots.")
                                    .clicked()
                            {
                                hub.ask("Delete this version snapshot?",
                                    format!("Permanently remove local build {build}. You will no longer be able to roll back to this copy. The active installation and current saves are unaffected; any save or configuration folders inside this snapshot are archived separately."),
                                    "Delete snapshot",
                                    Action::DeleteSnapshot { id: snapshot.id.clone(), build: build.clone() });
                            }
                        });
                        ui.add_space(8.);
                    });
                }
            },
            |hub, ui, _, top| {
                updates::heading(ui, "Maintenance", Some(UpdateGlyph::Wrench));
                ui.add_space(10.);
                muted(ui, "Save a backup or inspect the Steam log.");
                updates::space_to(ui, top, 89.);
                if !v.interrupted && updates::action(ui, "Back up saves & config", Some(UpdateGlyph::Backup), 178., stopped && v.install.present, false, None).clicked() {
                    hub.ask("Back up saved data?", "Copy the configured local save and configuration folders into maintenance storage.", "Create backup", Action::Backup);
                }
                ui.add_space(13.);
                if updates::link(ui, "View maintenance log", Some(UpdateGlyph::Log)).clicked() {
                    hub.console_source = 2;
                    hub.console_filter.clear();
                    hub.diagnostics = false;
                    hub.go(Page::Console);
                }
                if !v.interrupted && (!dashboard::stopped(v) || v.idle_ready) {
                    ui.add_space(7.);
                    if button(ui, ready && v.idle_ready && steam_usable(v), "Update after idle shutdown") {
                        hub.ask("Approve idle shutdown?", "If Steam has a different build and the hub-owned server is still empty, save the world, shut down gracefully and stage the update. The server will stay stopped.", "Approve update", Action::Update { idle: true });
                    }
                    if !v.idle_ready {
                        muted(ui, "Available after 30 seconds with no players on a server started here.");
                    }
                }
            },
        );
    }

    pub(super) fn settings(&mut self, ui: &mut Ui, v: &View, ready: bool) {
        let width = (ui.clip_rect().right() - ui.cursor().left()).min(ui.available_width());
        ui.set_max_width(width);
        let previous = settings_native::motion::Location::read(ui, self.settings_tab);
        if width >= settings_native::WIDE {
            // One top edge for both card columns; each scroll area retains
            // its own scroll offset and can start at that same edge.
            self.settings_directory = false;
            let height = (ui.clip_rect().bottom() - ui.cursor().top() - 5.).max(90.);
            let nav_width = (width * 0.206).clamp(180., 212.);
            let nav_gap = 16.;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = nav_gap;
                ui.allocate_ui_with_layout(
                    egui::vec2(nav_width, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(nav_width);
                        egui::ScrollArea::vertical()
                            .id_salt("settings-native-categories")
                            .max_height(height)
                            .auto_shrink([false, true])
                            .show(ui, |ui| self.setting_directory(ui, false));
                    },
                );
                let width = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(width, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(width);
                        self.setting_detail(ui, v, ready, true, previous);
                    },
                );
            });
        } else if self.settings_directory {
            settings_native::motion::clear(ui.ctx());
            self.setting_directory(ui, true);
            if !self.settings_directory {
                settings_native::motion::compact_enter(ui, previous, self.settings_tab);
            }
        } else {
            if button(ui, true, "All settings") {
                self.settings_directory = true;
            }
            self.setting_detail(ui, v, ready, false, previous);
        }
    }

    fn setting_directory(&mut self, ui: &mut Ui, compact: bool) {
        if compact {
            for (group, tabs) in SETTINGS_GROUPS {
                ui.label(display(group, 13.).color(MUTED));
                ui.horizontal_wrapped(|ui| {
                    for &(tab, label) in tabs {
                        if settings_native::segment(ui, label, tab == self.settings_tab).clicked() {
                            self.choose_settings_tab(ui, tab);
                        }
                    }
                });
            }
        } else {
            Frame::new().fill(STEEL).corner_radius(14).inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 3.;
                let track = ui.painter().add(egui::Shape::Noop);
                let mut rows = Vec::with_capacity(9);
                for (idx, (group, tabs)) in SETTINGS_GROUPS.iter().enumerate() {
                    ui.add_space(if idx == 0 { 11. } else { 17. });
                    ui.horizontal(|ui| {
                        ui.add_space(9.);
                        ui.label(display(*group, 12.).color(MUTED));
                    });
                    ui.add_space(6.);
                    for &(tab, _) in *tabs {
                        let (rect, clicked) = settings_native::navigation(ui, tab, self.settings_tab == tab);
                        rows.push((tab, rect));
                        if clicked {
                            self.choose_settings_tab(ui, tab);
                        }
                    }
                }
                settings_native::motion::selection(ui, track, &rows, self.settings_tab);
                ui.add_space(24.);
            });
        }
    }

    fn choose_settings_tab(&mut self, ui: &Ui, tab: SettingsTab) {
        self.settings_tab = tab;
        self.settings_directory = false;
        ui.ctx().data_mut(|data| data.insert_temp(egui::Id::new(settings_native::ID_BANDWIDTH), false));
    }

    fn setting_detail(&mut self, ui: &mut Ui, v: &View, ready: bool, fixed: bool, previous: settings_native::motion::Location) {
        use settings_native::motion::{Location, Transition};
        let current = Location::read(ui, self.settings_tab);
        // The release frame finishes painting the old section. Keep only its visible paint
        // primitives for the short exit, never a second live set of controls.
        let shown = if self.reduced_motion { current } else { previous };
        let heading = settings_native::PaneHeading::new(shown.tab, shown.nested);
        let transition = Transition::begin(ui, shown);
        transition.content(ui, shown, |ui| {
            if fixed {
                let height = (ui.clip_rect().bottom() - ui.cursor().top() - 5.).max(58.);
                egui::ScrollArea::vertical()
                    .id_salt(("settings-native-body", shown.tab as u8, shown.nested))
                    .auto_shrink([false; 2])
                    .max_height(height)
                    .show(ui, |ui| self.setting_controls(ui, v, ready, shown, Some(heading)));
            } else {
                heading.show(ui, false);
                ui.add_space(4.);
                self.setting_controls(ui, v, ready, shown, None);
            }
        });
        transition.finish(ui, shown, Location::read(ui, self.settings_tab));
    }

    fn setting_controls(&mut self, ui: &mut Ui, v: &View, ready: bool, shown: settings_native::motion::Location, heading: Option<settings_native::PaneHeading>) {
        use settings_native::{Glyph, divider, headed_panel, panel, row};
        let nested = shown.nested;
        match shown.tab {
            SettingsTab::Passwords => self.passwords(ui, v, ready, heading),
            SettingsTab::PlayerAccess => self.player_access(ui, v, ready, heading),
            SettingsTab::Launch => self.launch_settings(ui, v, ready, heading),
            SettingsTab::Performance => {
                self.network_tuning(ui, v, ready, false, nested, heading);
                if !nested {
                    self.live_settings(ui, v, ready, SettingsTab::Performance, None);
                    panel(ui, "Live measurement", None, |ui| {
                        row(ui, Glyph::Chart, "Live tick rate", "Measured by the game. A configured cap is not a speed guarantee.", |ui| {
                            match v.game.as_ref().and_then(|game| game.average_tick_rate) {
                                Some(tps) => { ui.label(display(format!("{tps:.1} TPS"), 16.)); },
                                None => muted(ui, "Not reported"),
                            }
                        });
                    });
                }
            }
            SettingsTab::Saves => {
                self.live_settings(ui, v, ready, SettingsTab::Saves, heading);
                self.network_tuning(ui, v, ready, true, false, None);
                panel(ui, "Local saves and backups", None, |ui| {
                    row(ui, Glyph::Paths, "World saves", "Browse backups and saved worlds without changing the current session.", |ui| {
                        if button(ui, v.install.present, "Save Library") {
                            self.worlds_tab = WorldsTab::Library;
                            self.go(Page::Worlds);
                        }
                    });
                });
            }
            SettingsTab::Maintenance => {
                self.maintenance_settings(ui, v, ready, heading);
                self.live_settings(ui, v, ready, SettingsTab::Maintenance, None);
            }
            SettingsTab::Live => self.live_settings(ui, v, ready, SettingsTab::Live, heading),
            SettingsTab::Display => {
                headed_panel(ui, "Interface", None, heading, |ui| {
                    let short = ui.clip_rect().height() < 430.;
                    let motion = |ui: &mut Ui, value: &mut bool| {
                        row(ui, Glyph::Chart, "Reduce motion for this session", "On Windows the initial setting follows your animation preference.", |ui| {
                            settings_native::toggle(ui, value, "Reduce motion for this session");
                        });
                    };
                    if short {
                        motion(ui, &mut self.reduced_motion);
                        divider(ui);
                    }
                    row(ui, Glyph::Display, "Interface scale", "Resize text and controls independently of the Windows scaling.", |ui| {
                        let old = ui.ctx().zoom_factor();
                        let mut selected = (old * 100.).round() as u32;
                        settings_native::segments(ui, "interface-scale", &mut selected, &[(90, "90%"), (100, "100%"), (110, "110%"), (125, "125%")]);
                        if selected != (old * 100.).round() as u32 {
                            ui.ctx().set_zoom_factor(selected as f32 / 100.);
                        }
                        ui.horizontal_wrapped(|ui| {
                            if button(ui, old > 0.75, "Smaller") { ui.ctx().set_zoom_factor((old - 0.1).max(0.75)); }
                            if button(ui, old < 2.0, "Larger") { ui.ctx().set_zoom_factor((old + 0.1).min(2.0)); }
                            if button(ui, old != 1.0, "Reset") { ui.ctx().set_zoom_factor(1.0); }
                            muted(ui, format!("{:.0}%", old * 100.));
                        });
                    });
                    divider(ui);
                    let mut sound = self.power_audio;
                    row(ui, Glyph::Meter, "Server control sounds", "Play sounds for the breaker, a restart, or an unexpected exit. Saved on this PC.", |ui| {
                        if settings_native::toggle(ui, &mut sound, "Server control sounds") {
                            self.set_power_audio(sound);
                        }
                    });
                    #[cfg(windows)]
                    {
                        divider(ui);
                        let mut close_to_tray = self.close_to_tray;
                        row(ui, Glyph::Meter, "Close to notification area", "Keep SatisHost running when you close its window. Turn this off to use the normal exit confirmation.", |ui| {
                            if settings_native::toggle(ui, &mut close_to_tray, "Close to notification area") {
                                self.set_close_to_tray(close_to_tray);
                            }
                        });
                    }
                    if !short {
                        divider(ui);
                        motion(ui, &mut self.reduced_motion);
                    }
                });
            }
            SettingsTab::Connection => self.connection_settings(ui, v, ready, heading),
        }
    }

    fn connection_settings(&mut self, ui: &mut Ui, v: &View, ready: bool, heading: Option<settings_native::PaneHeading>) {
        use settings_native::{Glyph, divider, headed_panel, row};
        let compact = ui.clip_rect().height() <= 465. || ui.available_width() < 610.;
        if !compact { self.connection_ports(ui, v, ready, heading); }
        headed_panel(ui, "Trust and connection", None, if compact { heading } else { None }, |ui| {
            let pinned = v.config.pins.get(&v.config.port);
            row(ui, Glyph::Shield, "Certificate trust", "Verify the server fingerprint before trusting its certificate.", |ui| {
                ui.horizontal_wrapped(|ui| {
                    if button(ui, ready && !v.processes.exact.is_empty(), "Inspect certificate") {
                        self.send(Action::ObservePin);
                    }
                    if button(ui, ready && pinned.is_some(), "Forget pin") {
                        self.ask("Forget certificate pin?", "The certificate will need approval before the hub can manage this server again.", "Forget pin", Action::ForgetPin);
                    }
                });
            });
            if let Some(pin) = pinned {
                muted(ui, "Saved certificate fingerprint · SHA-256");
                ui.add(egui::Label::new(mono(pin)).wrap());
            }
            if let Some(pin) = &v.pin_candidate {
                ui.label(RichText::new("Presented SHA-256 fingerprint").color(ORANGE));
                ui.add(egui::Label::new(mono(pin)).wrap());
                if primary(ui, ready, "Approve fingerprint") {
                    self.ask("Pin this certificate?", "Windows matched the local HTTPS listener to this installation. Compare the fingerprint with a trusted copy if you have one. Future connections must present the same certificate.", "Pin certificate", Action::TrustPin(pin.clone()));
                }
            }
            divider(ui);
            row(ui, Glyph::Key, "Application token", "Generate one with server.GenerateAPIToken in the authenticated in-game Server Manager console. SatisHost keeps it for this session.", |ui| {
                let width = ui.available_width().min(285.);
                // Inputs remain left to right even when the control region is right aligned.
                ui.allocate_ui_with_layout(egui::vec2(width, 28.), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.add(egui::TextEdit::singleline(&mut *self.token).password(true)
                        .hint_text("Paste token").desired_width(width));
                    ui.horizontal_wrapped(|ui| {
                        if primary(ui, ready && !self.token.trim().is_empty() && pinned.is_some()
                            && matches!(v.link, Link::TokenNeeded | Link::TokenRejected | Link::Connected),
                            "Connect API") {
                            let token = std::mem::take(&mut self.token);
                            self.send(Action::Token(token));
                        }
                        if button(ui, ready && v.has_token, "Clear session token") {
                            self.send(Action::Disconnect);
                        }
                    });
                });
            });
            if button(ui, true, "Open server passwords") {
                self.choose_settings_tab(ui, SettingsTab::Passwords);
            }
        });
        if !self.quick.open && Self::can_show_admin_form(v) {
            self.admin_password_panel(ui, v, ready, false);
        }
        if compact { self.connection_ports(ui, v, ready, None); }
        self.server_name_card(ui, v, ready);
    }

    fn launch_settings(&mut self, ui: &mut Ui, v: &View, ready: bool, heading: Option<settings_native::PaneHeading>) {
        use settings_native::{Glyph, divider, headed_panel, panel, row};
        if self.draft.as_ref().is_none_or(|d| d.origin != v.config) {
            self.draft = Some(Draft::new(&v.config));
        }
        let managed = files::managed_root_for_data(&self.data_dir).is_some();
        let mut open_steam = false;
        let draft = self.draft.as_mut().unwrap();
        headed_panel(ui, "Installation folders", Some("Applies on next start"), heading, |ui| {
            row(ui, Glyph::Paths, "Dedicated server folder", "Where the dedicated server is installed. Use Worlds to import a save.", |ui| {
                if managed {
                    ui.add(egui::Label::new(&draft.server).wrap());
                } else {
                    singleline(ui, &mut draft.server, "Choose a server folder");
                    #[cfg(windows)]
                    if button(ui, ready, "Browse for folder")
                        && let Some(chosen) = rfd::FileDialog::new().set_title("Choose the dedicated server folder").pick_folder()
                    {
                        draft.server = chosen.display().to_string();
                    }
                }
            });
            divider(ui);
            row(ui, Glyph::Storage, "Windows user Saved folder", "Location of local configuration and saves. Backups also include install-local saves.", |ui| {
                singleline(ui, &mut draft.saved, r"%LOCALAPPDATA%\FactoryGame\Saved");
            });
            divider(ui);
            row(ui, Glyph::Maintenance, "SteamCMD", "View or change the updater executable.", |ui| {
                open_steam = button(ui, true, "Manage SteamCMD executable");
            });
        });
        panel(ui, "Launch options", None, |ui| {
            if let Some(config) = &mut draft.config {
                row(ui, Glyph::Network, "Disable packet router on launch", "Leave off to use the game's packet routing. Changes take effect on the next start.", |ui| {
                    settings_native::toggle(ui, &mut config.disable_packet_routing, "Disable packet router on launch");
                });
            }
        });
        if primary(ui, ready, "Save preferences") {
            match draft.read() {
                Ok(config) => self.send(Action::Configure(Box::new(config))),
                Err(error) => self.input_error = error.to_string(),
            }
        }
        if open_steam {
            self.steam_setup = true;
            self.app_update_tab = false;
            self.go(Page::Steam);
        }
    }

    fn maintenance_settings(&mut self, ui: &mut Ui, v: &View, ready: bool, heading: Option<settings_native::PaneHeading>) {
        use settings_native::{Glyph, divider, headed_panel, row};
        headed_panel(ui, "Automatic maintenance", None, heading, |ui| {
            let id = ui.make_persistent_id((
                "maintenance-preferences",
                &v.config.server,
                v.config.auto_restart,
                v.config.auto_update,
            ));
            let (mut restart, mut update) = ui
                .data(|data| data.get_temp::<(bool, bool)>(id))
                .unwrap_or((v.config.auto_restart, v.config.auto_update));
            row(ui, Glyph::Restart, "Recover after a crash", "Retry an unexpected exit with increasing delays. A manual stop does not trigger a restart.", |ui| {
                settings_native::toggle(ui, &mut restart, "Recover after a crash");
            });
            divider(ui);
            row(ui, Glyph::Updates, "Automatic updates", "Install newer public builds while a vanilla server is stopped. Modded installations are not automatically updated.", |ui| {
                settings_native::toggle(ui, &mut update, "Automatic updates");
            });
            if primary(
                ui,
                ready && (restart, update) != (v.config.auto_restart, v.config.auto_update),
                "Save maintenance settings",
            ) {
                let mut config = v.config.clone();
                config.auto_restart = restart;
                config.auto_update = update;
                if update && !v.config.auto_update {
                    self.ask("Enable automatic updates?", "While the server is stopped, SatisHost may stage and activate newer public builds for an eligible vanilla installation.",
                        "Save maintenance settings", Action::Configure(Box::new(config)));
                } else {
                    self.send(Action::Configure(Box::new(config)));
                }
            }
            ui.data_mut(|data| data.insert_temp(id, (restart, update)));
        });
    }

    fn live_settings(&mut self, ui: &mut Ui, v: &View, ready: bool, tab: SettingsTab, heading: Option<settings_native::PaneHeading>) {
        let online = matches!(v.link, Link::Connected);
        let title = match tab {
            SettingsTab::Performance => "Network preset",
            SettingsTab::Saves => "Autosave",
            SettingsTab::Maintenance => "Daily restart",
            _ => "World behavior and reporting",
        };
        settings_native::headed_panel(ui, title, None, heading, |ui| {
            if !online {
                self.queued_game_options(ui, v, ready, tab);
                return;
            }
            if let Some(options) = &v.options {
                if self.live_draft.as_ref().is_none_or(|draft| {
                    draft.server_options != options.server_options
                        || draft.pending_server_options != options.pending_server_options
                }) {
                    self.live_draft = Some(options.clone());
                    self.edits.clear();
                }
                self.option_rows(ui, options, ready, tab);
            } else {
                self.live_draft = None;
                self.edits.clear();
                muted(ui, "Read the options reported by the connected server.");
            }
            if button(ui, ready, "Read live options") {
                self.live_draft = None;
                self.edits.clear();
                self.send(Action::ReadOptions);
            }
        });
        if online && (v.live_queue.is_some() || v.live_queue_issue.is_some()) {
            settings_native::panel(ui, "Queued options", None, |ui| {
                self.queued_game_options(ui, v, ready, tab);
            });
        }
    }

    fn option_rows(&mut self, ui: &mut Ui, options: &ServerOptions, online: bool, tab: SettingsTab) {
        use settings_native::{divider, row};
        let mut unknown = Vec::new();
        let mut count = 0;
        for (key, current) in &options.server_options {
            let (label, kind) = match key.as_str() {
                "FG.DSAutoPause" => ("Pause when nobody is connected", OptionKind::Toggle),
                "FG.DSAutoSaveOnDisconnect" => {
                    ("Save when a player disconnects", OptionKind::Toggle)
                }
                "FG.AutosaveInterval" => ("Autosave interval", OptionKind::AutosaveMinutes),
                "FG.EnableSeasonalEvents" => ("Enable seasonal events", OptionKind::Toggle),
                "FG.DisableSeasonalEvents" => ("Disable seasonal events", OptionKind::Toggle),
                "FG.SendGameplayData" => ("Send gameplay telemetry", OptionKind::Toggle),
                "FG.AgreeToCrashUpload" => ("Upload crash reports", OptionKind::Toggle),
                "FG.WeatherPreset" => ("Weather preset", OptionKind::Weather),
                "FG.ServerRestartTimeSlot" => ("Daily restart time", OptionKind::Schedule),
                "FG.NetworkQuality" => ("Network quality", OptionKind::Quality),
                _ => {
                    unknown.push((key, current));
                    continue;
                }
            };
            if !option_belongs_to(tab, key) { continue; }
            if count > 0 { divider(ui); }
            count += 1;
            let initial = options.pending_server_options.get(key).unwrap_or(current);
            let edit = self
                .edits
                .entry(key.clone())
                .or_insert_with(|| initial.clone());
            ui.push_id(key, |ui| {
                let (glyph, help) = option_cue(key);
                row(ui, glyph, label, help, |ui| {
                ui.add_enabled_ui(online, |ui| match kind {
                    OptionKind::Toggle => match parse_bool(initial) {
                        Some(_) => {
                            let mut value = parse_bool(edit).unwrap_or(false);
                            if settings_native::toggle(ui, &mut value, label) {
                                *edit = if value { "True".into() } else { "False".into() };
                            }
                        }
                        None => {
                            muted(ui, format!("Server value {initial}"));
                        }
                    },
                    OptionKind::AutosaveMinutes => {
                        let id = ui.make_persistent_id(("autosave-minutes", initial));
                        let mut draft = ui.data(|d| d.get_temp::<String>(id))
                            .unwrap_or_else(|| display_autosave_minutes(edit));
                        if ui.add(egui::TextEdit::singleline(&mut draft)
                            .desired_width(84.).char_limit(12).hint_text("Minutes")).changed()
                        {
                            *edit = autosave_seconds(&draft)
                                .unwrap_or_else(|| format!("invalid:{draft}"));
                            ui.data_mut(|d| d.insert_temp(id, draft.clone()));
                        }
                        ui.label("min");
                        if autosave_seconds(&draft).is_none() {
                            muted(ui, "Enter 0 to 120 minutes.");
                        }
                    }
                    OptionKind::Weather => {
                        ui.label(display(if current=="0"{"Game default".into()}else{format!("Preset {current}")},15.));
                    }
                    OptionKind::Schedule => {
                        let key=ui.make_persistent_id(("restart-time",initial));
                        let mut draft=ui.ctx().data(|d|d.get_temp::<String>(key)).unwrap_or_else(||display_clock(initial));
                        if ui.add(egui::TextEdit::singleline(&mut draft).desired_width(90.).hint_text("HH:MM")).changed() {
                            *edit=parse_clock(&draft).map_or_else(||format!("invalid:{draft}"),|minutes| minutes.to_string());
                            ui.ctx().data_mut(|d|d.insert_temp(key,draft.clone()));
                        }
                        if parse_clock(&draft).is_none(){ui.label(RichText::new("Enter a time from 00:00 to 24:00.").color(ORANGE));}
                    }
                    OptionKind::Quality => {
                        ui.horizontal_wrapped(|ui| {
                            let qualities =
                                [("0", "Low"), ("1", "Medium"), ("2", "High"), ("3", "Ultra")];
                            let options = qualities.map(|(v, label)| (v.to_owned(), label));
                            settings_native::segments(ui, "network-quality", edit, &options);
                        });
                    }
                });
                });
                if let Some(pending) = options.pending_server_options.get(key) {
                    muted(ui, format!("Current {current} · pending {pending}"));
                }
            });
        }
        if count == 0 {
            muted(ui, "The game has not reported options for this section.");
        }
        for (key, pending) in &options.pending_server_options {
            if !options.server_options.contains_key(key) {
                unknown.push((key, pending));
            }
        }
        if tab == SettingsTab::Live && !unknown.is_empty() {
            disclosure(ui, "more-settings", "Other reported options", false, |ui| {
                for (key, current) in unknown {
                    let pending = options
                        .pending_server_options
                        .get(key)
                        .filter(|value| *value != current);
                    ui.label(
                        mono(format!(
                            "{key}  =  {current}{}",
                            pending.map_or_else(String::new, |val| format!("   · pending {val}"))
                        ))
                        .color(MUTED),
                    );
                }
            });
        }
        let changes: BTreeMap<_, _> = self
            .edits
            .iter()
            .filter(|(key, value)| {
                option_belongs_to(tab, key) && options
                    .pending_server_options
                    .get(*key)
                    .or_else(|| options.server_options.get(*key))
                    .is_some_and(|initial| match (parse_bool(initial), parse_bool(value)) {
                        (Some(a), Some(b))
                            if initial.eq_ignore_ascii_case("true")
                                || initial.eq_ignore_ascii_case("false") =>
                        {
                            a != b
                        }
                        _ => initial != *value,
                    })
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let validation = if changes.is_empty() {
            None
        } else {
            crate::api::validate_server_option_patch(&changes).err()
        };
        if let Some(error) = &validation {
            ui.label(RichText::new(error.to_string()).color(ORANGE));
        }
        let valid = validation.is_none();
        if primary(
            ui,
            online && valid && !changes.is_empty(),
            "Apply changed options",
        ) {
            self.send(Action::ApplyOptions(changes, options.clone()));
        }
    }


}

enum OptionKind {
    Toggle,
    AutosaveMinutes,
    Quality,
    Weather,
    Schedule,
}

fn display_autosave_minutes(seconds: &str) -> String {
    seconds.parse::<f64>().ok()
        .filter(|value| value.is_finite() && (0.0..=7200.0).contains(value))
        .map(|value| format!("{:.4}", value / 60.0).trim_end_matches('0').trim_end_matches('.').to_owned())
        .unwrap_or_else(|| seconds.to_owned())
}

fn autosave_seconds(minutes: &str) -> Option<String> {
    let value = minutes.trim().replace(',', ".").parse::<f64>().ok()?;
    (value.is_finite() && (0.0..=120.0).contains(&value)).then(|| (value * 60.0).to_string())
}

fn display_clock(raw: &str) -> String {
    raw.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0. && *v <= 1440. && v.fract() == 0.)
        .map_or_else(
            || raw.into(),
            |v| {
                let m = v as u16;
                format!("{:02}:{:02}", m / 60, m % 60)
            },
        )
}
fn parse_clock(raw: &str) -> Option<u16> {
    let (h, m) = raw.trim().split_once(':')?;
    if h.len() > 2
        || h.is_empty()
        || m.len() != 2
        || !h.bytes().chain(m.bytes()).all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
    (h <= 24 && m < 60 && (h != 24 || m == 0)).then_some(h * 60 + m)
}
fn parse_bool(value: &str) -> Option<bool> {
    if value.eq_ignore_ascii_case("true") || value == "1" {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") || value == "0" {
        Some(false)
    } else {
        None
    }
}

#[cfg(windows)]
pub(super) fn open_dialog(label: &str, extensions: &[&str]) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter(label, extensions)
        .pick_file()
}

#[cfg(not(windows))]
pub(super) fn open_dialog(_: &str, _: &[&str]) -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn save_dialog(filename: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Satisfactory save", &["sav"])
        .set_file_name(filename)
        .save_file()
}

#[cfg(not(windows))]
fn save_dialog(_: &str) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod slot_test {
    use super::*;
    #[test]
    fn world_name_field_is_prominent_and_keyboard_editable_at_both_widths() {
        for width in [300.0, 900.0] {
            let ctx = egui::Context::default();
            theme(&ctx);
            let mut name = String::new();
            for typing in [false, true] {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 250.0),
                    )),
                    ..Default::default()
                };
                if typing {
                    input.events.push(egui::Event::Text("Copper Works".into()));
                }
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        card(ui, |ui| {
                            let available = ui.available_width();
                            let field = worlds_screen::world_input(
                                ui, &mut name, "e.g. Copper Coast", available, 46.0,
                            );
                            // TextEdit returns its padded text bounds in rect, but the whole
                            // field, including padding, is the interactive target.
                            assert!(field.interact_rect.height() >= 46.0);
                            assert!((field.interact_rect.width() - available).abs() < 1.0);
                            if !typing {
                                field.request_focus();
                            }
                        });
                    });
                });
            }
            assert_eq!(name, "Copper Works");
        }
    }

    #[test]
    fn roundtrip_all_clock_slots() {
        for m in 0..=1440 {
            assert_eq!(parse_clock(&display_clock(&format!("{m}.0"))), Some(m));
        }
        for m in ["24:01", "12:65", "-1:00", "1:999", "23", "35:24"] {
            assert_eq!(parse_clock(m), None)
        }
    }
}

use crate::worker::live_queue::{Changes, Selection};

const TOGGLES: [(&str, &str); 6] = [
    ("FG.DSAutoPause", "Pause when nobody is connected"),
    ("FG.DSAutoSaveOnDisconnect", "Save on player disconnect"),
    ("FG.DisableSeasonalEvents", "Disable seasonal events"),
    ("FG.EnableSeasonalEvents", "Enable seasonal events"),
    ("FG.SendGameplayData", "Send gameplay telemetry"),
    ("FG.AgreeToCrashUpload", "Upload crash reports"),
];

fn option_belongs_to(tab: SettingsTab, key: &str) -> bool {
    let category = match key {
        "FG.NetworkQuality" => SettingsTab::Performance,
        "FG.DSAutoSaveOnDisconnect" | "FG.AutosaveInterval" => SettingsTab::Saves,
        "FG.ServerRestartTimeSlot" => SettingsTab::Maintenance,
        _ => SettingsTab::Live,
    };
    tab == category
}

fn option_cue(key: &str) -> (settings_native::Glyph, &'static str) {
    use settings_native::Glyph;
    match key {
        "FG.NetworkQuality" => (Glyph::Network, "Applies the game's network preset. It can replace custom limits."),
        "FG.DSAutoSaveOnDisconnect" => (Glyph::Saves, "Save the current world when a player disconnects."),
        "FG.AutosaveInterval" => (Glyph::Clock, "Minutes between automatic saves, up to 120. Enter 0 to turn them off."),
        "FG.ServerRestartTimeSlot" => (Glyph::Clock, "Enter the server's restart time in HH:MM."),
        "FG.DSAutoPause" => (Glyph::Pause, "Pause simulation when no players are connected."),
        "FG.EnableSeasonalEvents" | "FG.DisableSeasonalEvents" => (Glyph::Seasonal, "Control the game's seasonal in-world activities."),
        "FG.SendGameplayData" => (Glyph::Chart, "Allow the game to send gameplay statistics."),
        "FG.AgreeToCrashUpload" => (Glyph::Shield, "Allow the game to send crash reports."),
        "FG.WeatherPreset" => (Glyph::Weather, "Reported by the game build. This value is read-only."),
        _ => (Glyph::Rules, ""),
    }
}

fn queued_option_name(key: &str) -> &str {
    TOGGLES
        .iter()
        .find_map(|(candidate, label)| (*candidate == key).then_some(*label))
        .unwrap_or(match key {
            "FG.AutosaveInterval" => "Autosave interval",
            "FG.ServerRestartTimeSlot" => "Daily restart time",
            "FG.NetworkQuality" => "Network quality",
            _ => key,
        })
}

fn queued_option_value(key: &str, value: &str) -> String {
    match key {
        "FG.ServerRestartTimeSlot" => display_clock(value),
        "FG.AutosaveInterval" => format!("{} min", display_autosave_minutes(value)),
        "FG.NetworkQuality" => match value {
            "0" => "Low".into(),
            "1" => "Medium".into(),
            "2" => "High".into(),
            "3" => "Ultra".into(),
            _ => value.into(),
        },
        _ if value.eq_ignore_ascii_case("true") => "On".into(),
        _ if value.eq_ignore_ascii_case("false") => "Off".into(),
        _ => value.into(),
    }
}

impl Hub {
    fn queued_game_options(&mut self, ui: &mut Ui, v: &View, ready: bool, tab: SettingsTab) {
        use settings_native::row;
        if let Some(issue) = &v.live_queue_issue {
            ui.label(RichText::new(issue).color(ORANGE));
            return;
        }
        if let Some(record) = &v.live_queue {
            if !v.live_queue_matches {
                ui.label(RichText::new("The queue belongs to a different server or certificate. Nothing will be sent.").color(ORANGE));
            } else if record.armed {
                muted(
                    ui,
                    "Saved on this PC. These changes will be checked at the next authenticated connection to this server.",
                );
            } else {
                ui.label(RichText::new("Needs review. The next connection will not automatically retry. Check current and pending values before trying again.").color(ORANGE));
            }
            for (key, value) in &record.changes {
                ui.horizontal_wrapped(|ui| {
                    ui.label(queued_option_name(key));
                    muted(ui, queued_option_value(key, value));
                });
            }
            ui.horizontal_wrapped(|ui| {
                if !record.armed && v.live_queue_matches
                    && primary(ui, ready && !v.interrupted, "Retry queued options") {
                    self.ask(
                        "Retry queued game options?",
                        "SatisHost checks the game for the requested options at the next verified connection. It only sends values that aren't already set or pending.",
                        "Retry at verified connection",
                        Action::RearmLiveOptions(record.clone()),
                    );
                }
                if button(ui, ready, "Discard queued options") {
                    self.ask(
                        "Discard this queue?",
                        "This cancels the saved request. It does not undo changes the game has already accepted.",
                        "Discard queue",
                        Action::DiscardLiveOptions(record.clone()),
                    );
                }
            });
            return;
        }
        if matches!(v.link, Link::Connected) {
            muted(
                ui,
                "This server is connected. You can read and apply game options below.",
            );
            return;
        }
        let Some(selection) = Selection::from_config(&v.config) else {
            muted(
                ui,
                "Connect securely to this server once before saving game options for it. Startup and performance settings can be saved without that connection.",
            );
            return;
        };
        muted(
            ui,
            "Save changes without starting the server. Once SatisHost reconnects securely, it checks that your game build supports the choices. Unchanged fields are left alone.",
        );
        let id = ui.make_persistent_id((
            "queued-game-options",
            &v.config.server,
            v.config.port,
            v.config.pins.get(&v.config.port),
        ));
        let mut draft = ui
            .data_mut(|data| data.get_temp::<Changes>(id))
            .unwrap_or_default();
        ui.add_enabled_ui(ready && v.install.present && !v.interrupted, |ui| {
            for (key, label) in TOGGLES
                .into_iter()
                .filter(|(key, _)| *key != "FG.EnableSeasonalEvents" && option_belongs_to(tab, key))
            {
                let (glyph, help) = option_cue(key);
                row(ui, glyph, label, help, |ui| {
                    settings_native::segments(
                        ui,
                        key,
                        draft.entry(key.into()).or_default(),
                        &[
                            (String::new(), "Leave"),
                            ("True".into(), "On"),
                            ("False".into(), "Off"),
                        ],
                    );
                });
            }
            if tab == SettingsTab::Saves {
            let autosave = draft.entry("FG.AutosaveInterval".into()).or_default();
            let (glyph, help) = option_cue("FG.AutosaveInterval");
            row(ui, glyph, "Autosave interval", help, |ui| {
                ui.add(
                    egui::TextEdit::singleline(autosave)
                        .desired_width(120.0)
                        .hint_text("Leave unchanged")
                        .char_limit(12),
                );
            });
            }
            if tab == SettingsTab::Maintenance {
            let schedule = draft.entry("FG.ServerRestartTimeSlot".into()).or_default();
            let (glyph, help) = option_cue("FG.ServerRestartTimeSlot");
            row(ui, glyph, "Daily restart time", help, |ui| {
                ui.add(
                    egui::TextEdit::singleline(schedule)
                        .desired_width(120.0)
                        .hint_text("Leave unchanged")
                        .char_limit(5),
                );
            });
            }
            if tab == SettingsTab::Performance {
            let (glyph, help) = option_cue("FG.NetworkQuality");
            row(ui, glyph, "Network quality", help, |ui| {
                settings_native::segments(
                    ui,
                    "queued-network-quality",
                    draft.entry("FG.NetworkQuality".into()).or_default(),
                    &[
                        (String::new(), "Leave"),
                        ("0".into(), "Low"),
                        ("1".into(), "Medium"),
                        ("2".into(), "High"),
                        ("3".into(), "Ultra"),
                    ],
                );
            });
            }
            let mut changes: Changes = draft
                .iter()
                .filter(|(key, value)| option_belongs_to(tab, key) && !value.trim().is_empty())
                .map(|(key, value)| (key.clone(), value.trim().into()))
                .collect();
            if let Some(interval) = changes.get_mut("FG.AutosaveInterval") {
                *interval = autosave_seconds(interval).unwrap_or_else(|| "invalid".into());
            }
            let validation = if changes.get("FG.AutosaveInterval").is_some_and(|value| value == "invalid") {
                Some("Enter an autosave interval from 0 to 120 minutes.".into())
            } else if let Some(schedule) = changes.get_mut("FG.ServerRestartTimeSlot") {
                if let Some(minutes) = parse_clock(schedule) {
                    *schedule = minutes.to_string();
                    crate::api::validate_server_option_patch(&changes)
                        .err()
                        .map(|e| e.to_string())
                } else {
                    Some("Enter a time from 00:00 to 24:00.".into())
                }
            } else if changes.is_empty() {
                None
            } else {
                crate::api::validate_server_option_patch(&changes)
                    .err()
                    .map(|e| e.to_string())
            };
            if let Some(error) = &validation {
                ui.label(RichText::new(error).color(ORANGE));
            }
            if primary(
                ui,
                !changes.is_empty() && validation.is_none(),
                "Queue changes for next connection",
            ) {
                self.send(Action::QueueLiveOptions(selection, changes));
                draft.retain(|key, _| !option_belongs_to(tab, key));
            }
        });
        ui.data_mut(|data| data.insert_temp(id, draft));
    }
}

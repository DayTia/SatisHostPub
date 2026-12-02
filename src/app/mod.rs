mod admin_password;
mod art;
mod cards;
#[cfg(windows)]
mod chrome;
mod claim;
mod controls;
mod covers;
mod dashboard;
mod dashboard_art;
mod dialogs;
use controls::{Icon, choices, disclosure, eased, surface};
mod mod_browser;
mod network;
mod onboarding;
mod pages;
mod power;
mod power_preview;
mod quick_window;
mod server_name;
mod telemetry;
mod world_rules_ui;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod tray;

use crate::api::ServerOptions;
use crate::files::{self, Config};
use crate::process::LogLine;
use crate::worker::{Action, Handle, Launch, Link, View};
use dashboard::card;
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin,
    RichText, Stroke, Vec2,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const BASE: Color32 = Color32::from_rgb(23, 23, 23);
const RAIL: Color32 = Color32::from_rgb(29, 29, 29);
const STEEL: Color32 = Color32::from_rgb(36, 36, 36);
const LINE: Color32 = Color32::from_rgb(56, 55, 53);
const WELL: Color32 = Color32::from_rgb(26, 26, 26);
const BLUE: Color32 = Color32::from_rgb(139, 192, 216);
const TEXT: Color32 = Color32::from_rgb(237, 236, 229);
const MUTED: Color32 = Color32::from_rgb(174, 172, 169);
const ORANGE: Color32 = Color32::from_rgb(255, 155, 69);
const GREEN: Color32 = Color32::from_rgb(142, 207, 170);
const RED: Color32 = Color32::from_rgb(255, 144, 124);

fn heading_font() -> FontFamily {
    FontFamily::Name("semibold".into())
}

fn display(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text)
        .family(heading_font())
        .size(size)
        .color(TEXT)
}

fn mono(text: impl Into<String>) -> RichText {
    RichText::new(text).size(13.0)
}

fn muted(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).color(MUTED));
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(display(title, 22.0));
    ui.add_space(5.0);
}

fn primary(ui: &mut egui::Ui, enabled: bool, text: &str) -> bool {
    surface(ui, text, enabled, true, None).clicked()
}

fn button(ui: &mut egui::Ui, enabled: bool, text: &str) -> bool {
    surface(ui, text, enabled, false, None).clicked()
}

fn singleline(ui: &mut egui::Ui, text: &mut String, hint: &str) {
    ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Worlds,
    Steam,
    Mods,
    Settings,
    Console,
}

impl Page {
    const ALL: [Self; 6] = [
        Self::Overview,
        Self::Worlds,
        Self::Steam,
        Self::Mods,
        Self::Settings,
        Self::Console,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Overview => "Server",
            Self::Worlds => "Worlds",
            Self::Steam => "Updates",
            Self::Mods => "Mods",
            Self::Settings => "Settings",
            Self::Console => "Logs",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorldsTab {
    Library,
    Create,
    Import,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Passwords,
    Connection,
    PlayerAccess,
    Launch,
    Performance,
    Saves,
    Maintenance,
    Live,
    Display,
}

struct Confirm {
    title: &'static str,
    detail: String,
    verb: &'static str,
    action: Action,
}

impl Confirm {
    fn available(&self, v: &View) -> bool {
        let online = matches!(v.link, Link::Connected);
        match &self.action {
            Action::InstallServerFirstRun => {
                !v.first_installing && !v.install.present && !v.interrupted && dashboard::stopped(v)
            }
            Action::StageMods(id) => v.mod_stage.as_ref().is_some_and(|p| &p.id == id),
            Action::ActivateStagedMods(id) => {
                v.staged_mod_plan.as_ref().is_some_and(|p| &p.id == id)
                    && mod_browser::can_activate(v)
            }
            Action::EnableServerMods { revision, .. } => {
                mod_browser::can_edit(v)
                    && v.mod_controls
                        .as_ref()
                        .is_some_and(|state| &state.revision == revision && !state.interrupted)
            }
            Action::ChangeMods(change, revision) => {
                mod_browser::can_edit(v)
                    && v.mod_controls.as_ref().is_some_and(|s| {
                        &s.revision == revision
                            && s.interrupted
                                == matches!(change, crate::mod_staging::control::Change::Resume)
                    })
            }
            Action::Start(mode) => {
                dashboard::can_start(v) && matches!(mode, Launch::Modded) == v.inventory.has_entries
            }
            Action::ForceStop(targets) => !targets.is_empty() && targets == &v.force_targets,
            Action::Stop { external, restart } => {
                online && *external != v.owned && (restart.is_none() || v.owned)
            }
            Action::SetJoinPassword { target, admin, .. }
            | Action::ChangeAdminPassword { target, current: admin, .. } => {
                online && v.password_target == Some(*target)
                    && (admin.is_some() || v.has_recent_admin(*target))
            }
            Action::Update { idle: true } => {
                v.idle_ready && !v.interrupted && pages::steam_usable(v)
            }
            Action::Update { idle: false } => {
                dashboard::stopped(v) && !v.interrupted && pages::steam_usable(v)
            }
            Action::Rollback(id) => {
                dashboard::stopped(v) && !v.interrupted && v.snapshots.iter().any(|s| &s.id == id)
            }
            Action::DeleteSnapshot { id, build } => {
                dashboard::stopped(v)
                    && !v.interrupted
                    && v.snapshots.iter().any(|s| &s.id == id && s.install.build.as_ref() == Some(build))
            }
            Action::Recover => dashboard::stopped(v) && v.interrupted,
            Action::Backup => dashboard::stopped(v),
            Action::EnableForwarding(id) => {
                online
                    && v.owned
                    && v.router_status
                        .as_ref()
                        .is_some_and(|status| status.plan_id == *id && status.can_enable)
            }
            Action::ApplyNetworkTuning(_, revision) => {
                dashboard::stopped(v)
                    && !v.interrupted
                    && v.net_tuning
                        .as_ref()
                        .is_some_and(|cfg| &cfg.revision == revision)
            }
            Action::InstallSteamCmd(id) => {
                matches!(&v.steam_setup, crate::installer::Status::Review(plan) if &plan.id == id)
            }
            Action::TrustPin(pin) => {
                v.pin_candidate.as_ref() == Some(pin) && !v.processes.exact.is_empty()
            }
            Action::AutoLoad(_)
            | Action::Load { .. }
            | Action::Create { .. }
            | Action::Upload { .. }
            | Action::Download { .. } => online,
            _ => true,
        }
    }
}

struct Draft {
    origin: Config,
    config: Option<Config>,
    server: String,
    saved: String,
}

impl Draft {
    fn new(config: &Config) -> Self {
        Self {
            origin: config.clone(),
            config: Some(config.clone()),
            server: config.server.display().to_string(),
            saved: config.saved.display().to_string(),
        }
    }

    fn read(&self) -> anyhow::Result<Config> {
        use anyhow::Context;
        let mut config = self.config.clone().context("Settings are loading")?;
        config.server = PathBuf::from(self.server.trim());
        config.saved = PathBuf::from(self.saved.trim());
        config.validate()?;
        Ok(config)
    }
}

mod app_update_ui;

pub struct Hub {
    core: Handle,
    data_dir: PathBuf,
    page: Page,
    confirm: Option<Confirm>,
    close_prompt: bool,
    close_blocked: bool,
    dialog_focus: dialogs::DialogFocus,
    channel_filter: Option<String>,
    diagnostics: bool,
    steam_setup: bool,
    app_update_tab: bool,
    app_updater: crate::app_update::Updater,
    app_update_confirm: bool,
    app_update_error: Option<String>,
    close_approved: bool,
    #[cfg(windows)]
    tray: Option<tray::Tray>,
    #[cfg(windows)]
    close_to_tray: bool,
    #[cfg(windows)]
    tray_notice_seen: bool,
    #[cfg(windows)]
    tray_notice_open: bool,
    pending: Option<u64>,
    history: telemetry::History,
    quick_setup: Option<bool>,
    quick: quick_window::QuickWindow,
    worlds_tab: WorldsTab,
    settings_tab: SettingsTab,
    settings_directory: bool,
    feedback_open: bool,
    reduced_motion: bool,
    power: power::Control,
    power_audio: bool,
    simulated_power: bool,
    power_crash_seen: u64,
    input_error: String,
    draft: Option<Draft>,
    steam_path_edit: Option<String>,
    token: Zeroizing<String>,
    claim_name: String,
    claim_password: Zeroizing<String>,
    claim_repeat: Zeroizing<String>,
    claim_panel_state: crate::worker::SetupState,
    admin_password: admin_password::Draft,
    join_admin: Zeroizing<String>,
    join_password: Zeroizing<String>,
    join_repeat: Zeroizing<String>,
    join_password_open: bool,
    join_target: Option<crate::process::listeners::Endpoint>,

    live_draft: Option<ServerOptions>,
    edits: BTreeMap<String, String>,
    import_name: String,
    import_path: String,
    session_name: String,
    world_draft: world_rules_ui::Draft,
    world_random_region: bool,
    save_name: String,
    region: usize,
    custom_map: bool,
    map: String,
    custom_region: String,
    selected_save: Option<(String, String)>,
    covers: covers::Covers,
    mod_browser: mod_browser::ModBrowser,
    console_filter: String,
    console_source: usize,
    follow: bool,
    console_command: usize,
}

#[cfg(windows)]
pub fn icon_data() -> Option<egui::IconData> {
    tray::icon_data()
}

#[cfg(windows)]
pub fn restore_existing(data: &std::path::Path) -> bool {
    tray::restore_existing(data)
}

#[cfg(windows)]
fn file_bool(data: &std::path::Path, name: &str) -> Option<bool> {
    std::fs::read(data.join(name)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

#[cfg(windows)]
pub fn close_to_tray_enabled(data: &std::path::Path) -> bool {
    file_bool(data, "close-to-tray.json").unwrap_or(true)
}

impl Hub {
    #[cfg(windows)]
    fn save_tray_flag(&mut self, name: &str, enabled: bool) -> bool {
        if self.data_dir.as_os_str().is_empty() {
            return true;
        }
        if let Err(error) = files::validate_managed_storage(&self.data_dir, None)
            .and_then(|_| files::atomic_json(&self.data_dir.join(name), &enabled))
        {
            self.input_error = format!("Cannot save tray preference: {error:#}");
            return false;
        }
        true
    }

    #[cfg(windows)]
    fn set_close_to_tray(&mut self, enabled: bool) {
        if self.save_tray_flag("close-to-tray.json", enabled) {
            self.close_to_tray = enabled;
        }
    }

    #[cfg(windows)]
    fn hide_in_tray(&self, ctx: &egui::Context) -> bool {
        let hidden = self.tray.as_ref().is_some_and(tray::Tray::hide);
        if hidden {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        hidden
    }

    #[cfg(windows)]
    pub fn attach_tray(
        &mut self,
        cc: &eframe::CreationContext<'_>,
        data: &std::path::Path,
        hidden: bool,
    ) {
        self.tray = tray::Tray::new(cc, data, hidden);
        if self.tray.as_ref().is_some_and(tray::Tray::is_hidden) {
            // Apply after the native integration's automatic first show as
            // well, so its internal visibility flag agrees with Windows.
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
    }

    pub fn new(
        cc: &eframe::CreationContext<'_>,
        data: PathBuf,
        server: Option<PathBuf>,
        prepare_steam: bool,
    ) -> Self {
        theme(&cc.egui_ctx);
        let mut hub = Self::with_worker(Handle::spawn(data.clone(), server));
        hub.quick_setup = std::fs::read(data.join("guided-setup.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        hub.power_audio = std::fs::read(data.join("power-audio.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(true);
        #[cfg(windows)]
        {
            hub.close_to_tray = close_to_tray_enabled(&data);
            hub.tray_notice_seen = file_bool(&data, "tray-notice-seen.json").unwrap_or(false);
        }
        hub.data_dir = data;
        hub.app_updater.enable();
        if prepare_steam {
            hub.page = Page::Steam;
            hub.steam_setup = true;
            hub.send(Action::PrepareSteamCmd);
        }
        hub
    }

    fn with_worker(core: Handle) -> Self {
        Self {
            core,
            data_dir: PathBuf::new(),
            page: Page::Overview,
            confirm: None,
            close_prompt: false,
            close_blocked: false,
            dialog_focus: Default::default(),
            channel_filter: None,
            diagnostics: false,
            steam_setup: false,
            app_update_tab: false,
            app_updater: Default::default(),
            app_update_confirm: false,
            app_update_error: None,
            close_approved: false,
            #[cfg(windows)]
            tray: None,
            #[cfg(windows)]
            close_to_tray: true,
            #[cfg(windows)]
            tray_notice_seen: false,
            #[cfg(windows)]
            tray_notice_open: false,
            pending: None,
            history: Default::default(),
            quick_setup: None,
            quick: Default::default(),
            worlds_tab: WorldsTab::Library,
            settings_tab: SettingsTab::Connection,
            settings_directory: false,
            feedback_open: false,
            reduced_motion: system_reduced_motion(),
            power: Default::default(),
            power_audio: true,
            simulated_power: false,
            power_crash_seen: 0,
            input_error: String::new(),
            draft: None,
            steam_path_edit: None,
            token: Zeroizing::new(String::new()),
            claim_name: "My Satisfactory Server".into(),
            claim_password: Zeroizing::new(String::new()),
            claim_repeat: Default::default(),
            claim_panel_state: Default::default(),
            admin_password: Default::default(),
            join_admin: Default::default(),
            join_password: Default::default(),
            join_repeat: Default::default(),
            join_password_open: false,
            join_target: None,

            live_draft: None,
            edits: BTreeMap::new(),
            import_name: String::new(),
            import_path: String::new(),
            session_name: String::new(),
            world_draft: Default::default(),
            world_random_region: false,
            save_name: String::new(),
            region: 0,
            custom_map: false,
            map: String::new(),
            custom_region: String::new(),
            selected_save: None,
            covers: Default::default(),
            mod_browser: Default::default(),
            console_filter: String::new(),
            console_source: 0,
            follow: true,
            console_command: 0,
        }
    }

    fn go(&mut self, page: Page) {
        if self.quick.rendering {
            self.quick.tool = (page != Page::Overview).then_some(page);
            return;
        }
        if self.page != page {
            self.settings_directory = false;
            self.power.reset_gesture();
            self.page = page;
            self.input_error.clear();
        }
    }

    fn send(&mut self, action: Action) {
        self.input_error.clear();
        if self.pending.is_some() {
            return;
        }
        let completed = self.core.view.lock().unwrap().completed;
        if self.quick.rendering
            && let Action::Upload { name, .. } = &action
        {
            self.quick.upload = Some((name.clone(), completed));
        }
        if self.core.tx.send(action).is_ok() {
            self.pending = Some(completed);
        } else {
            self.input_error = "The background worker is unavailable".into();
        }
    }

    fn send_power(&mut self, v: &View, action: Action) {
        let kind = power::ResultCue::from_action(&action);
        let clear = self.pending.is_none();
        self.send(action);
        if clear && let (Some(kind), Some(before)) = (kind, self.pending) {
            self.power.watch(kind, before, v);
            if kind == power::ResultCue::Start {
                power::play(self.power_audio, power::Sound::Latch);
            }
        }
    }

    fn set_power_audio(&mut self, enabled: bool) {
        self.power_audio = enabled;
        if !enabled {
            power::silence();
        }
        if !self.data_dir.as_os_str().is_empty() {
            if let Err(error) = files::validate_managed_storage(&self.data_dir, None)
                .and_then(|_| files::atomic_json(&self.data_dir.join("power-audio.json"), &enabled))
            {
                self.input_error = format!("Cannot save sound preference: {error:#}");
            }
        }
    }

    fn ask(
        &mut self,
        title: &'static str,
        detail: impl Into<String>,
        verb: &'static str,
        action: Action,
    ) {
        self.confirm = Some(Confirm {
            title,
            detail: detail.into(),
            verb,
            action,
        });
    }

    fn sidebar(&mut self, ctx: &egui::Context, view: &View) {
        let compact = ctx.screen_rect().width() < 800.0;
        let short = ctx.screen_rect().height() < 500.0;
        let width = if compact { 62.0 } else { 171.0 };
        egui::SidePanel::left("navigation")
            .exact_width(width)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(RAIL)
                    .inner_margin(Margin::symmetric(if compact { 7 } else { 12 }, 10)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("navigation-scroll")
                    .show(ui, |ui| {
                        if !compact {
                            ui.label(
                                RichText::new("SATISHOST")
                                    .family(heading_font())
                                    .size(14.0)
                                    .color(TEXT),
                            );
                        }
                        ui.add_space(if short { 4.0 } else { 20.0 });
                        let track = ui.painter().clone();
                        let marker = track.add(egui::Shape::Noop);
                        let mut rows = Vec::with_capacity(Page::ALL.len());
                        for page in Page::ALL {
                            let available = !matches!(page, Page::Worlds | Page::Mods) || dashboard::installation_ready(view);
                            let selected = self.page == page;
                            let (rect, response) = ui.allocate_exact_size(
                                Vec2::new(
                                    ui.available_width(),
                                    if compact {
                                        40.0
                                    } else if short {
                                        32.0
                                    } else {
                                        38.0
                                    },
                                ),
                                if available && !self.quick.open { egui::Sense::click() } else { egui::Sense::hover() },
                            );
                            rows.push(rect);
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::SelectableLabel,
                                    available,
                                    selected,
                                    page.name(),
                                )
                            });
                            let painter = ui.painter_at(rect);
                            let intensity = eased(ctx, response.id.with("selected"), selected);
                            let hover = eased(ctx, response.id.with("hover"), available && response.hovered());
                            let press = eased(ctx, response.id.with("press"), response.is_pointer_button_down_on());
                            if hover + press > 0. {
                                painter.rect_filled(rect, 8., Color32::from_white_alpha((hover * 15. + press * 11.) as u8));
                            }
                            if response.has_focus() {
                                painter.rect_stroke(rect, 8., Stroke::new(1.25_f32, ORANGE.gamma_multiply(0.65)),
                                    egui::StrokeKind::Inside);
                            }
                            let ink = if available { MUTED.lerp_to_gamma(TEXT, intensity) } else { MUTED.gamma_multiply(0.55) };
                            let font = FontId::proportional(if compact { 11.5 } else { 15. });
                            let galley = painter.layout_no_wrap(page.name().into(), font.clone(), ink);
                            let (icon, side, text) = if compact {
                                // Center the stacked icon+label as one group; its painted
                                // gap stays steady if Windows uses a different font/DPI.
                                let gap = 3.;
                                let side = 17.;
                                let top = rect.center().y - (side + gap + galley.size().y) * 0.5;
                                (
                                    egui::pos2(rect.center().x, top + side * 0.5),
                                    side,
                                    egui::pos2(rect.center().x - galley.size().x * 0.5, top + side + gap),
                                )
                            } else {
                                (
                                    rect.left_center() + Vec2::new(19., dashboard_art::optical_offset(&painter, font)),
                                    26.,
                                    rect.left_center() + Vec2::new(39., -galley.size().y * 0.5),
                                )
                            };
                            dashboard_art::page(page).paint(&painter, icon, side, if available { 255 } else { 100 });
                            painter.galley(text, galley, ink);
                            if !available { response.on_hover_text("Install or select a dedicated server on the Server page first."); } else if response.clicked() {
                                self.go(page);
                            }
                        }
                        let target = Page::ALL.iter().position(|&p| p == self.page).unwrap_or(0) as f32;
                        let travel = if self.reduced_motion { 0. } else { 0.23 };
                        let animated = ctx.animate_value_with_time(ui.id().with("graphite-selection"), target, travel);
                        // egui updates the stored target on this frame but
                        // returns the previous value once when time is zero.
                        let slide = (if self.reduced_motion { target } else { animated })
                            .clamp(0., (rows.len().saturating_sub(1)) as f32);
                        if let Some((&lo, &hi)) = rows.get(slide.floor() as usize).zip(rows.get(slide.ceil() as usize)) {
                            let t = slide.fract();
                            let r = egui::Rect::from_min_max(lo.min.lerp(hi.min, t), lo.max.lerp(hi.max, t));
                            track.set(marker, egui::Shape::rect_filled(r, 8., Color32::from_rgb(77, 53, 34)));
                            #[cfg(test)]
                            ctx.data_mut(|d| d.insert_temp(egui::Id::new("nav-motion-rect"), r));
                        }
                    });
                if !compact && !short && ui.available_height() > 95.0 {
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                        dashboard_art::rail_status(ui, view, view.crash_sequence > self.power.acknowledged_crash && dashboard::stopped(view), self.simulated_power);
                    });
                }
            });
    }
}

impl eframe::App for Hub {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        BASE.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(windows)]
        chrome::show(ctx, _frame);
        self.draw(ctx);
    }
}

impl Hub {
    fn draw(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        let tray_hidden = self.tray.as_ref().is_some_and(tray::Tray::is_hidden);
        #[cfg(not(windows))]
        let tray_hidden = false;
        ctx.request_repaint_after(Duration::from_millis(if tray_hidden { 1200 } else { 200 }));
        let v = self.core.view.lock().unwrap().clone();
        self.app_updater.tick(!tray_hidden);
        if v.crash_sequence > self.power_crash_seen {
            self.power_crash_seen = v.crash_sequence;
            power::play(self.power_audio, power::Sound::Crash);
        }
        if let Some(cue) = self.power.observe_result(&v) {
            power::play(self.power_audio, cue);
        }
        if self.pending.is_some_and(|before| v.completed != before) {
            self.pending = None;
        }
        let held = self.pending.is_some();
        if self.history.observe(&v, Instant::now()) {
            self.token = Zeroizing::new(String::new());
            self.selected_save = None;
            self.confirm = None;
            self.edits.clear();
            self.live_draft = None;
        }
        let ready = !v.first_installing
            && !v.busy
            && !v.steam_setup.running()
            && !v.blocked
            && !v.stopping
            && !held
            && v.observed_at.is_some();
        let motion = if self.reduced_motion { 0.0 } else { 0.12 };
        if ctx.style().animation_time != motion {
            ctx.style_mut(|style| {
                style.animation_time = motion;
                style.scroll_animation = if self.reduced_motion {
                    egui::style::ScrollAnimation::none()
                } else {
                    Default::default()
                };
            });
        }
        let can_exit =
            !held && !v.first_installing && !v.busy && !v.stopping && !v.steam_setup.running();
        #[cfg(windows)]
        if let Some(request) = self.tray.as_ref().and_then(tray::Tray::take_request) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            match request {
                tray::Request::Show => {}
                tray::Request::Logs => self.go(Page::Console),
                tray::Request::Settings => self.go(Page::Settings),
                tray::Request::Exit => {
                    self.tray_notice_open = false;
                    self.close_prompt = can_exit;
                    self.close_blocked = !can_exit;
                }
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.close_approved {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            #[cfg(windows)]
            let handled = if self.close_to_tray && self.tray.as_ref().is_some_and(tray::Tray::available) {
                if !self.tray_notice_seen {
                    self.tray_notice_open = true;
                    self.close_prompt = false;
                    self.close_blocked = false;
                    true
                } else {
                    self.hide_in_tray(ctx)
                }
            } else {
                false
            };
            #[cfg(not(windows))]
            let handled = false;
            if !handled {
                self.close_prompt = can_exit;
                self.close_blocked = !can_exit;
            }
        }
        if v.observed_at.is_some()
            && !dashboard::installation_ready(&v)
            && matches!(self.page, Page::Worlds | Page::Mods)
        {
            self.go(Page::Overview);
        }
        // A tray-hidden hub still receives worker outcomes and builds history,
        // but its invisible UI must not create new animation repaint requests.
        // Native tray restore clears the hidden flag before requesting a frame.
        #[cfg(windows)]
        if self.tray.as_ref().is_some_and(tray::Tray::is_hidden) {
            return;
        }
        self.update_quick_lifecycle(ctx, &v);
        // Headless and single-viewport backends use the same wizard contents, without
        // painting a second interactive dashboard beneath them in the same viewport.
        if self.quick.open && ctx.embed_viewports() {
            self.show_quick_window(ctx, &v, ready, held);
            return;
        }
        self.sidebar(ctx, &v);
        let working = v.first_installing || held || v.busy || v.stopping || v.steam_setup.running();
        let problem = !self.input_error.is_empty() || v.error;
        let message = feedback_text(&v, held, &self.input_error);
        egui::TopBottomPanel::bottom("feedback")
            .exact_height(42.0)
            .frame(
                Frame::new()
                    .fill(RAIL)
                    .inner_margin(Margin::symmetric(12, 4)),
            )
            .show(ctx, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 32.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                    let color = if problem {
                        RED
                    } else if working {
                        ORANGE
                    } else {
                        MUTED
                    };
                    let icon = if problem {
                        Icon::Warning
                    } else if working {
                        Icon::Wait
                    } else {
                        Icon::Check
                    };
                    icon.show(ui, color, 16.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if dashboard_art::details_button(ui, !self.quick.open) {
                            self.feedback_open = true;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(message).color(color).size(12.0)).truncate(),
                            )
                            .on_hover_text(message);
                        });
                    });
                });
            });
        let margin = if ctx.screen_rect().width() < 800.0 {
            12
        } else {
            24
        };
        let frame = Frame::new()
            .fill(BASE)
            .inner_margin(Margin::symmetric(margin, 12));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            ui.horizontal(|ui| {
                dashboard_art::title(ui, dashboard_art::header(self.page), self.page.name(), 29.0);
                if self.page == Page::Overview || self.quick.open {
                    self.quick_start_launcher(ui, &v);
                }
                if self.page == Page::Worlds {
                    self.loaded_world_badge(ui, &v);

                }
            });
            ui.add_space(12.);
            // Each wide Settings column owns its scroll area. A third, outer scroll
            // surface consumes the wheel at the detail boundary and shifts both
            // columns (also changing their available height).
            if self.page == Page::Settings && ui.available_width() >= pages::settings_native::WIDE {
                cards::enter_page(ui, self.page.name(), 0);
                ui.add_enabled_ui(!self.quick.open, |ui| self.page_content(ui, &v, ready));
                return;
            }
            self.scrollable_page(ui, &v, ready);
        });
        #[cfg(windows)]
        let tray_notice_open = self.tray_notice_open;
        #[cfg(not(windows))]
        let tray_notice_open = false;
        if self.quick.open && !tray_hidden && !self.close_prompt && !self.close_blocked && !tray_notice_open {
            self.show_quick_window(ctx, &v, ready, held);
        } else if !self.quick.open || self.close_prompt || self.close_blocked || tray_notice_open {
            self.dialogs(ctx, &v, ready, held);
        }
        self.application_update_dialog(ctx, &v, ready);
    }
    fn scrollable_page(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        // Navigation is painted before the scroll viewport. Only the selected
        // tab's content moves, and each tab retains its own scroll position.
        if !v.blocked && v.observed_at.is_some() {
            ui.add_enabled_ui(!self.quick.open, |ui| match self.page {
                Page::Worlds => self.worlds_tabs(ui),
                Page::Steam => self.steam_tabs(ui),
                Page::Console => self.console_tabs(ui),
                Page::Mods => self.mods_tabs(ui),
                _ => {}
            });
        }
        let tab = match self.page {
            Page::Worlds => self.worlds_tab as u8,
            Page::Settings if self.settings_directory => u8::MAX,
            Page::Settings => self.settings_tab as u8,
            Page::Steam => if self.app_update_tab { 2 } else { u8::from(self.steam_setup) },
            Page::Console => u8::from(self.diagnostics),
            Page::Mods => self.mods_scroll_tab(),
            _ => 0,
        };
        egui::ScrollArea::vertical()
            .drag_to_scroll(ui.ctx().input(|i| i.any_touches()))
            .id_salt((self.page.name(), tab))
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                let enter_tab = if self.page == Page::Settings { 0 } else { tab };
                if self.page != Page::Settings {
                    pages::settings_native::motion::clear(ui.ctx());
                }
                cards::enter_page(ui, self.page.name(), enter_tab);
                ui.add_enabled_ui(!self.quick.open, |ui| self.page_content(ui, v, ready));
                ui.add_space(5.0);
            });
    }

    fn page_content(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        if v.blocked {
            section(ui, "Workspace unavailable");
            ui.label(RichText::new(&v.notice).color(RED));
            muted(
                ui,
                "Check the data folder and its settings, then reopen SatisHost.",
            );
            return;
        }
        if v.observed_at.is_none() {
            section(ui, "Checking installation");
            muted(
                ui,
                "Reading the configuration and checking the local server process.",
            );
            return;
        }
        #[cfg(windows)]
        self.runtime_panel(ui, v, ready);
        self.claim_panel(ui, v, ready);
        if !self.quick.open
            && (self.page != Page::Settings || self.settings_tab != SettingsTab::Passwords)
        {
            self.clear_join_password_draft();
            self.admin_password = Default::default();
        }
        match self.page {
            Page::Overview => self.overview(ui, v, ready),
            Page::Worlds => self.worlds_body(ui, v, ready),
            Page::Steam => self.steam_body(ui, v, ready),
            Page::Mods => self.mods(ui, v, ready),
            Page::Settings => self.settings(ui, v, ready),
            Page::Console => self.console_body(ui, v, ready),
        }
    }
}

fn feedback_text<'a>(v: &'a View, pending: bool, input_error: &'a str) -> &'a str {
    if !input_error.is_empty() {
        input_error
    } else if pending && !v.busy {
        "Waiting for the worker to finish the request…"
    } else if !v.notice.is_empty() {
        &v.notice
    } else if v.busy || v.stopping || v.steam_setup.running() {
        "Operation in progress…"
    } else if v.observed_at.is_none() {
        "Checking the installation…"
    } else {
        "Ready"
    }
}

fn log_line(ui: &mut egui::Ui, line: &LogLine) {
    ui.horizontal_top(|ui| {
        ui.label(mono(&line.time).color(MUTED));
        ui.label(mono(line.source).color(if line.source.ends_with("ERR") {
            RED
        } else {
            ORANGE
        }));
        ui.add(egui::Label::new(mono(&line.text).color(TEXT)).truncate())
            .on_hover_text(&line.text);
    });
}

#[cfg(windows)]
fn system_reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut enabled: i32 = 1;
    // This read-only query writes one Windows BOOL to the supplied pointer.
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        ) != 0
            && enabled == 0
    }
}

#[cfg(not(windows))]
fn system_reduced_motion() -> bool {
    false
}

fn theme(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let font_dir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts");
    for (key, file, family) in [
        ("segoe", "segoeui.ttf", FontFamily::Proportional),
        ("consolas", "consola.ttf", FontFamily::Monospace),
        ("segoe_semibold", "seguisb.ttf", heading_font()),
    ] {
        if let Ok(bytes) = std::fs::read(font_dir.join(file)) {
            fonts
                .font_data
                .insert(key.into(), FontData::from_owned(bytes).into());
            let fallback = fonts
                .families
                .get(&FontFamily::Proportional)
                .cloned()
                .unwrap_or_default();
            fonts
                .families
                .entry(family)
                .or_insert(fallback)
                .insert(0, key.into());
        }
    }
    if !fonts.families.contains_key(&heading_font()) {
        fonts.families.insert(
            heading_font(),
            fonts.families[&FontFamily::Proportional].clone(),
        );
    }
    ctx.set_fonts(fonts);
    let mut style = (*ctx.style()).clone();
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.panel_fill = BASE;
    visuals.window_fill = STEEL;
    visuals.extreme_bg_color = Color32::from_rgb(15, 18, 19);
    visuals.faint_bg_color = STEEL;
    visuals.selection.bg_fill = Color32::from_rgb(110, 64, 32);
    visuals.selection.stroke = Stroke::new(1.0_f32, ORANGE);
    visuals.hyperlink_color = ORANGE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(7);
        widget.bg_stroke = Stroke::NONE;
        widget.bg_fill = STEEL;
        widget.weak_bg_fill = STEEL;
    }
    visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    visuals.widgets.active.bg_stroke = Stroke::NONE;
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(46, 50, 52);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(51, 55, 57);
    style.visuals = visuals;
    style.spacing.item_spacing = Vec2::new(9.0, 6.0);
    style.spacing.button_padding = Vec2::new(11.0, 5.0);
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(15.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(14.0));
    ctx.set_style(style);
}

#[cfg(all(test, windows))]
mod tray_preferences_tests {
    #[test]
    fn tray_close_defaults_on_and_honors_a_saved_opt_out() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        assert!(super::close_to_tray_enabled(path));
        std::fs::write(path.join("close-to-tray.json"), b"false").unwrap();
        assert!(!super::close_to_tray_enabled(path));
        std::fs::write(path.join("close-to-tray.json"), b"invalid").unwrap();
        assert!(super::close_to_tray_enabled(path));
    }
}

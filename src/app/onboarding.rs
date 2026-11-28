use super::pages::settings_native::Glyph as SettingsGlyph;
use super::quick_window::WorldTask;
use super::*;
use crate::files::network::AccessMode;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum SetupStep {
    Install,
    Start,
    Access,
    World,
    Done,
}

impl SetupStep {
    pub(super) fn current(v: &View) -> Self {
        if !dashboard::installation_ready(v) {
            Self::Install
        } else {
            match v.link {
                Link::Connected
                    if v.game
                        .as_ref()
                        .is_some_and(|g| g.is_game_running == Some(true)) =>
                {
                    Self::Done
                }
                Link::Connected => Self::World,
                Link::NeedsPin | Link::Untrusted | Link::TokenNeeded | Link::TokenRejected => {
                    Self::Access
                }
                _ => Self::Start,
            }
        }
    }
}

impl SetupStep {
    fn title(self) -> &'static str {
        match self {
            Self::Install => "Install the server",
            Self::Start => "Start the server",
            Self::Access => "Administrator password",
            Self::World => "Choose your first world",
            Self::Done => "World online",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Install => "Get the official dedicated server for this PC.",
            Self::Start => "Decide where players can connect from, then start the server.",
            Self::Access => {
                "Set or enter the administrator password so SatisHost can manage the server."
            }
            Self::World => "Make a new world or bring a save from your game.",
            Self::Done => "Your world is ready for players.",
        }
    }

    fn step_label(self) -> &'static str {
        match self {
            Self::Install => "Step 1 of 4 · Install the dedicated server",
            Self::Start => "Step 2 of 4 · Start the server",
            Self::Access => "Step 3 of 4 · Access",
            Self::World => "Step 4 of 4 · Create or import a world",
            Self::Done => "Setup complete",
        }
    }

    fn art(self) -> dashboard_art::Glyph {
        use dashboard_art::Glyph;
        match self {
            Self::Install => Glyph::install,
            Self::Start => Glyph::server,
            Self::Access => Glyph::join,
            Self::World => Glyph::worlds,
            Self::Done => Glyph::online,
        }
    }
}

pub(super) fn setup_steps(ui: &mut egui::Ui, step: SetupStep) {
    let stages = [
        ("Install", SetupStep::Install),
        ("Start", SetupStep::Start),
        ("Secure", SetupStep::Access),
        ("World", SetupStep::World),
    ];
    ui.columns(stages.len(), |cells| {
        for (i, (ui, (title, glyph))) in cells.iter_mut().zip(stages).enumerate() {
            let current = step as usize == i;
            let done = step as usize > i;
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.), egui::Sense::hover());
            let status = if current {
                "Current step"
            } else if done {
                "Complete"
            } else {
                "Not started"
            };
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Label,
                    true,
                    format!("Step {}: {title}. {status}.", i + 1),
                )
            });
            let active = eased(ui.ctx(), response.id.with("current"), current);
            let fill = WELL.lerp_to_gamma(Color32::from_rgb(73, 48, 30), active);
            let p = ui.painter_at(rect);
            p.rect_filled(rect, 7., fill);
            let icon_side = if rect.width() < 84. { 19. } else { 22. };
            let marker = egui::pos2(rect.left() + 7. + icon_side * 0.5, rect.center().y);
            if glyph == SetupStep::Access {
                SettingsGlyph::Shield.paint(&p, marker, icon_side);
            } else {
                glyph.art().paint(
                    &p,
                    marker,
                    icon_side,
                    if current || done { 255 } else { 156 },
                );
            }
            if done && rect.width() >= 105. {
                let at = egui::pos2(rect.right() - 13., rect.center().y);
                let pts = [(-4., 0.), (-1., 3.), (4., -3.)]
                    .into_iter()
                    .map(|(x, y)| at + egui::vec2(x, y))
                    .collect();
                p.add(egui::Shape::line(pts, Stroke::new(1.4_f32, GREEN)));
            }
            p.text(
                egui::pos2(rect.left() + 11. + icon_side, rect.center().y),
                egui::Align2::LEFT_CENTER,
                title,
                FontId::proportional(if rect.width() < 75. { 11. } else { 13. }),
                if current || done { TEXT } else { MUTED },
            );
        }
    });
}

fn quick_panel(ui: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(STEEL)
        .corner_radius(14)
        .inner_margin(Margin::same(15))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            draw(ui);
        });
}

fn step_intro(ui: &mut egui::Ui, step: SetupStep) {
    let screen_height = ui.ctx().screen_rect().height();
    let short_start =
        step == SetupStep::Start;
    Frame::new()
        .fill(STEEL)
        .corner_radius(14)
        .inner_margin(Margin::symmetric(15, if short_start { 7 } else { 15 }))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let short = screen_height < 475. || short_start;
            let side = if short {
                29.
            } else if ui.available_width() >= 500. {
                58.
            } else {
                43.
            };
            ui.horizontal(|ui| {
                let (badge, _) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::hover());
                ui.painter().rect_filled(badge, 10., WELL);
                if step == SetupStep::Access {
                    SettingsGlyph::Shield.paint(ui.painter(), badge.center(), side * 0.79);
                } else {
                    step.art()
                        .paint(ui.painter(), badge.center(), side * 0.79, 255);
                }
                ui.vertical(|ui| {
                    ui.label(RichText::new(step.step_label()).size(12.).color(ORANGE));
                    ui.label(display(step.title(), if side > 45. { 29. } else { 23. }));
                    if !short {
                        ui.add(
                            egui::Label::new(
                                RichText::new(step.description()).size(13.).color(MUTED),
                            )
                            .wrap(),
                        );
                    }
                });
            });
        });
}

fn first_world_choices(ui: &mut egui::Ui, task: &mut Option<WorldTask>) {
    use dashboard_art::Glyph;
    let options = [
        (
            WorldTask::Create,
            Glyph::worlds,
            "New world",
            "Pick a starting area and make it yours.",
        ),
        (
            WorldTask::Import,
            Glyph::install,
            "Import save",
            "Continue a world from an existing .sav file.",
        ),
    ];
    let draw = |ui: &mut egui::Ui, i: usize| {
        let (action, glyph, title, text) = options[i];
        let width = ui.available_width();
        let horizontal = width >= 210.;
        let (rect, r) = ui.allocate_exact_size(
            egui::vec2(width, if horizontal { 82. } else { 94. }),
            egui::Sense::click(),
        );
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
        });
        let hover = eased(
            ui.ctx(),
            r.id.with("world-option-hover"),
            r.hovered() || r.has_focus(),
        );
        let press = eased(
            ui.ctx(),
            r.id.with("world-option-press"),
            r.is_pointer_button_down_on(),
        );
        let p = ui.painter_at(rect);
        p.rect_filled(
            rect,
            10.,
            WELL.lerp_to_gamma(ORANGE, (hover * 0.15 - press * 0.04).max(0.)),
        );
        let icon = 34.;
        let at = egui::pos2(rect.left() + 12., rect.top() + 11.);
        glyph.paint(&p, at + egui::vec2(icon * 0.5, icon * 0.5), icon, 255);
        let left = at.x + icon + 8.;
        p.text(
            egui::pos2(left, at.y + 1.),
            egui::Align2::LEFT_TOP,
            title,
            FontId::new(18., heading_font()),
            TEXT,
        );
        let width = (rect.right() - left - 10.).max(30.);
        let galley = p.layout(text.into(), FontId::proportional(13.), MUTED, width);
        p.galley(egui::pos2(left, at.y + 26.), galley, MUTED);
        if r.clicked() {
            r.request_focus();
            Some(action)
        } else {
            None
        }
    };
    let mut choice = None;
    if ui.available_width() >= 508. {
        ui.columns(2, |ui| {
            for (i, col) in ui.iter_mut().enumerate() {
                choice = draw(col, i).or(choice);
            }
        });
    } else {
        for i in 0..2 {
            choice = draw(ui, i).or(choice);
        }
    }
    if choice.is_some() {
        *task = choice;
    }
}

const GUIDED_MODES: [(AccessMode, SettingsGlyph, &str, &str); 2] = [
    (
        AccessMode::Lan,
        SettingsGlyph::Network,
        "LAN",
        "Same Wi-Fi or wired network.",
    ),
    (
        AccessMode::Internet,
        SettingsGlyph::Globe,
        "Internet",
        "Outside your home network.",
    ),
];

fn access_choices(
    ui: &mut egui::Ui,
    selected: &mut Option<AccessMode>,
    interactive: bool,
) -> Option<AccessMode> {
    let width = ui.available_width();
    let horizontal = width >= 290.;
    let gap = if horizontal {
        ui.spacing().item_spacing.x
    } else {
        ui.spacing().item_spacing.y
    };
    let tile_width = if horizontal {
        (width - gap) / 2.
    } else {
        width
    };
    let icon_side = if tile_width < 188. { 25. } else { 32. };
    let leading = icon_side + 20.;
    let labels = GUIDED_MODES.map(|(_, _, title, caption)| {
        let available = (tile_width - leading - 10.).max(24.);
        (
            ui.painter().layout(
                title.into(),
                FontId::new(16., heading_font()),
                TEXT,
                available,
            ),
            ui.painter()
                .layout(caption.into(), FontId::proportional(13.), MUTED, available),
        )
    });
    let h = labels
        .iter()
        .map(|(t, c)| t.size().y + c.size().y + 23.)
        .fold(64., f32::max);
    let rect_size = egui::vec2(width, if horizontal { h } else { h * 2. + gap });
    let (rack, _) = ui.allocate_exact_size(rect_size, egui::Sense::hover());
    let cards = [0, 1].map(|i| {
        let delta = if horizontal {
            egui::vec2((tile_width + gap) * i as f32, 0.)
        } else {
            egui::vec2(0., (h + gap) * i as f32)
        };
        egui::Rect::from_min_size(rack.min + delta, egui::vec2(tile_width, h))
    });
    let responses = cards.map(|rect| {
        let id = ui.make_persistent_id(("quick-access-card", rect == cards[1]));
        ui.interact(
            rect,
            id,
            if interactive {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            },
        )
    });
    let mut picked = None;
    for (i, r) in responses.iter().enumerate() {
        let (mode, _, title, _) = GUIDED_MODES[i];
        if r.clicked() && interactive {
            *selected = Some(mode);
            r.request_focus();
            picked = Some(mode);
        }
        r.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                interactive,
                *selected == Some(mode),
                title,
            )
        });
    }
    let p = ui.painter_at(rack);
    for rect in cards {
        p.rect_filled(rect, 9., WELL);
    }
    let target = (*selected == Some(AccessMode::Internet)) as u8 as f32;
    let duration = ui.style().animation_time;
    let blend = ui.ctx().animate_value_with_time(
        ui.make_persistent_id("quick-choice-travel"),
        target,
        duration,
    );
    let strength = eased(
        ui.ctx(),
        ui.make_persistent_id("quick-choice-visible"),
        selected.is_some(),
    );
    if strength > 0. {
        let rect = egui::Rect::from_min_max(
            cards[0].min.lerp(cards[1].min, blend),
            cards[0].max.lerp(cards[1].max, blend),
        );
        p.rect_filled(
            rect,
            9.,
            Color32::from_rgb(82, 54, 34).gamma_multiply(strength),
        );
    }
    for (i, ((_, glyph, _, _), (title, detail))) in GUIDED_MODES.into_iter().zip(labels).enumerate()
    {
        let r = &responses[i];
        let rect = cards[i];
        let hover = eased(
            ui.ctx(),
            r.id.with("access-hover"),
            interactive && (r.hovered() || r.has_focus()),
        );
        if hover > 0. {
            p.rect_filled(rect, 9., Color32::from_white_alpha((16. * hover) as u8));
        }
        if r.has_focus() && !r.hovered() && interactive {
            p.rect_stroke(rect, 9., Stroke::new(1_f32, BLUE), egui::StrokeKind::Inside);
        }
        glyph.paint(
            &p,
            egui::pos2(rect.left() + 10. + icon_side * 0.5, rect.center().y),
            icon_side,
        );
        let top = rect.center().y - (title.size().y + detail.size().y + 3.) * 0.5;
        let origin = egui::pos2(rect.left() + leading, top);
        let descender = title.size().y + 3.;
        p.galley(origin, title, TEXT);
        p.galley(origin + egui::vec2(0., descender), detail, MUTED);
    }
    picked
}

const NET_STATUS: [&str; 5] = [
    "Saved · used on next server start.",
    "Saving player access…",
    "Close temporary router rules in Settings before changing access.",
    "Choose how players will join.",
    "Access was not saved. Review Details and try again.",
];

fn network_status(ui: &mut egui::Ui, index: usize) {
    let w = ui.available_width();
    let font = FontId::proportional(13.);
    let labels = NET_STATUS.map(|s| ui.painter().layout(s.into(), font.clone(), MUTED, w));
    let h = labels.iter().map(|l| l.size().y).fold(0., f32::max);
    let (r, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
    let now = ui.input(|i| i.time);
    let transition_id = ui.make_persistent_id("network-status-change");
    let started = ui.data_mut(|d| {
        let old = d.get_temp::<(usize, f64)>(transition_id);
        if let Some((previous, at)) = old && previous == index { return at; }
        let at = if old.is_some() { now } else { now - 1. };
        d.insert_temp(transition_id, (index, at));
        at
    });
    let t = if ui.style().animation_time <= 0. { 1. } else { ((now - started) / 0.16).clamp(0., 1.) as f32 };
    if t < 1. { ui.ctx().request_repaint(); }
    let ink = if index == 4 { ORANGE } else { MUTED };
    ui.painter().galley_with_override_text_color(
        r.min, labels[index].clone(), ink.gamma_multiply(0.74 + 0.26 * t),
    );
}

impl Hub {
    pub(super) fn setup_wizard(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        let step = SetupStep::current(v);
        if step != SetupStep::Access {
            self.clear_admin_password_draft();
        }
        step_intro(ui, step);
        ui.add_space(
            if ui.ctx().screen_rect().height() < 560. && step == SetupStep::Start {
                3.
            } else {
                7.
            },
        );
        if step == SetupStep::Access && Self::can_show_admin_form(v) {
            self.admin_password_panel(ui, v, ready, false);
            return;
        }
        if step == SetupStep::World {
            // Reuse the real world editor without stacking it in another frame.
            self.quick_world(ui, v, ready);
            return;
        }
        quick_panel(ui, |ui| match step {
            SetupStep::Install => {
                if v.interrupted
                    || v.install.state_flags.is_some_and(|f| f != 4) && !v.first_installing
                {
                    ui.label(display("Finish server installation", 22.0));
                    muted(
                        ui,
                        "Open Updates to inspect or recover this installation before starting the server.",
                    );
                    if primary(ui, true, "Open Updates") {
                        self.go(Page::Steam);
                    }
                } else {
                    self.install_first(ui, v, ready);
                }
            }
            SetupStep::Start => {
                if ui.ctx().screen_rect().height() < 560. {
                    ui.spacing_mut().item_spacing.y = 3.;
                }
                let (status, detail, color) = dashboard::link_status(&v.link);
                if dashboard::can_start(v) {
                    // Give connection controls a genuine column. The previous third-width
                    // rack wrapped each port action onto a new line at laptop scale.
                    let width = ui.available_width();
                    if width >= 500. {
                        let lever_width = if width >= 630. { 146. } else { 107. };
                        let fields_width = width - lever_width - ui.spacing().item_spacing.x;
                        let from = ui.next_widget_position();
                        let around = |left: f32, lane_width: f32| egui::Rect::from_min_size(
                            from + egui::vec2(left, 0.),
                            // Child UIs can grow vertically; only reserve their
                            // actual used heights in the parent, not its max rect.
                            egui::vec2(lane_width, 0.),
                        );
                        let mut fields = ui.new_child(egui::UiBuilder::new()
                            .id_salt("guided-start-connection")
                            .max_rect(around(0., fields_width))
                            .layout(egui::Layout::top_down(egui::Align::Min)));
                        fields.set_width(fields_width);
                        let access = self.guided_player_access(&mut fields, v, ready);
                        fields.add_space(4.);
                        let port = self.guided_port(&mut fields, v, ready);
                        self.guided_profile_hint(&mut fields, v);

                        let mut lever = ui.new_child(egui::UiBuilder::new()
                            .id_salt("guided-start-lever")
                            .max_rect(around(width - lever_width, lever_width))
                            .layout(egui::Layout::top_down(egui::Align::Min)));
                        lever.set_width(lever_width);
                        self.guided_breaker(&mut lever, v, ready && access && port);
                        ui.advance_cursor_after_rect(fields.min_rect().union(lever.min_rect()));
                    } else {
                        let access = self.guided_player_access(ui, v, ready);
                        let port = self.guided_port(ui, v, ready);
                        self.guided_profile_hint(ui, v);
                        self.guided_breaker(ui, v, ready && access && port);
                    }
                } else {
                    ui.label(display(status, 22.0).color(color));
                    muted(ui, detail);
                    if matches!(v.link, Link::Starting) {
                        self.guided_breaker(ui, v, false);
                    }
                    if matches!(v.link, Link::Unreachable | Link::Unverified)
                        && button(ui, true, "Connection settings")
                    {
                        self.settings_tab = SettingsTab::Connection;
                        self.go(Page::Settings);
                    }
                }
            }
            SetupStep::Access => {
                self.clear_admin_password_draft();
                ui.label(display("Administrator password", 22.0));
                muted(
                    ui,
                    "The administrator password is for managing the server, not for players joining it.",
                );
                muted(
                    ui,
                    "Open Connection to review certificate trust and authenticate. For guided password setup, start the local server from SatisHost.",
                );
                if primary(ui, true, "Open Connection settings") {
                    self.settings_tab = SettingsTab::Connection;
                    self.go(Page::Settings);
                }
            }
            SetupStep::World => unreachable!("world editor owns its panel"),
            SetupStep::Done => {
                muted(ui, "Your world is running.");
            }
        });
    }

    fn quick_world(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        let mut task = self.quick.world_task;
        if task.is_none() {
            self.join_password_panel(ui, v, ready);
            muted(ui, "Optional: skip the player password by choosing a world below.");
            ui.add_space(5.);
            first_world_choices(ui, &mut task);
        } else {
            choices(
                ui,
                "guided-world-task",
                &mut task,
                &[
                    (Some(WorldTask::Create), "New world"),
                    (Some(WorldTask::Import), "Import save"),
                ],
            );
        }
        self.quick.world_task = task;
        ui.add_space(5.);
        match task {
            None => {
                if v.sessions.as_ref().is_some_and(|s| !s.sessions.is_empty())
                    && button(ui, ready, "Browse saved worlds")
                {
                    self.worlds_tab = WorldsTab::Library;
                    self.go(Page::Worlds);
                }
            },
            Some(WorldTask::Create) => self.create_world(ui, v, ready),
            Some(WorldTask::Import) => {
                if let Some((name, completed)) = self.quick.upload.as_ref()
                    && v.completed != *completed
                    && !v.error
                    && let Some(save) = v.sessions.as_ref().and_then(|list| {
                        list.sessions
                            .iter()
                            .flat_map(|s| &s.save_headers)
                            .find(|s| crate::mod_staging::control::save_matches(&s.save_name, name))
                    })
                {
                    let name = save.save_name.clone();
                    let advanced = save.is_creative_mode_enabled.unwrap_or(false);
                    ui.separator();
                    ui.label(display("Your save is ready", 20.0));
                    muted(
                        ui,
                        format!("{name} is in your Save library. Start it when you're ready."),
                    );
                    if primary(ui, ready, "Start imported world") {
                        self.ask(
                            "Start this world?",
                            format!("Load {name} on this server."),
                            "Start world",
                            Action::Load { name, advanced },
                        );
                    }
                } else {
                    self.import_save(ui, ready, ready);
                }
            }
        }
    }

    fn guided_player_access(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) -> bool {
        let saved = v.config.access_mode();
        let proposal_id = ui.make_persistent_id("quick-inflight-access");
        let mut proposal = ui.data(|d| d.get_temp::<(u64, AccessMode)>(proposal_id));
        if proposal.is_some_and(|(before, _)| self.pending != Some(before)) {
            ui.data_mut(|d| d.remove::<(u64, AccessMode)>(proposal_id));
            proposal = None;
        }
        let mut selected = proposal
            .map(|(_, mode)| mode)
            .or_else(|| (saved != AccessMode::ThisPc).then_some(saved));
        let protected = v
            .router_status
            .as_ref()
            .is_some_and(|status| status.has_owned);
        let editable = ready && self.pending.is_none() && dashboard::stopped(v) && !protected;
        ui.label(display("Where will players join from?", 18.0));
        let choice = access_choices(ui, &mut selected, editable);
        let mut failed = false;
        if let Some(choice) = choice.filter(|mode| *mode != saved) {
            match network::guided_access_config(v, choice) {
                Ok(config) => {
                    self.send(Action::Configure(Box::new(config)));
                    if let Some(before) = self.pending {
                        ui.data_mut(|d| d.insert_temp(proposal_id, (before, choice)));
                    } else {
                        failed = true;
                    }
                }
                Err(error) => {
                    self.input_error = error.to_string();
                    failed = true;
                }
            }
        }
        muted(
            ui,
            "Internet may need separate router setup. Nothing opens automatically.",
        );
        network_status(
            ui,
            if self.pending.is_some() {
                1
            } else if failed || v.error || !self.input_error.is_empty() {
                4
            } else if protected {
                2
            } else if saved == AccessMode::ThisPc {
                3
            } else {
                0
            },
        );
        saved != AccessMode::ThisPc && self.pending.is_none() && !failed
    }

    fn guided_profile_hint(&mut self, ui: &mut egui::Ui, v: &View) {
        if v.has_saved_server_profile {
            ui.label(RichText::new("Existing server profile").color(ORANGE).strong());
            muted(ui, "This port keeps its administrator password. Choose an unused port for a new profile; your worlds stay on disk.");
        }
    }

    fn guided_port(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) -> bool {
        use crate::files::network::GAME_PORT;
        let id = ui.make_persistent_id(("quick-game-port", v.config.port));
        let mut draft = ui.data(|data| data.get_temp::<String>(id))
            .unwrap_or_else(|| v.config.port.to_string());
        let allowed = ready && self.pending.is_none()
            && !v.router_status.as_ref().is_some_and(|r| r.has_owned);
        let mut next_port = None;
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(display("Game port", 15.));
            let input = ui.add_enabled(allowed, egui::TextEdit::singleline(&mut draft)
                .id_salt("quick-game-port-input").desired_width(53.).char_limit(5)
                .hint_text(GAME_PORT.to_string())).labelled_by(label.id);
            draft.retain(|ch| ch.is_ascii_digit());
            let picked = draft.parse::<u16>().ok().filter(|p| *p > 0);
            if picked != Some(v.config.port) {
                let apply = button(ui, allowed && picked.is_some(), "Apply");
                if allowed && (apply || input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                    next_port = picked;
                }
            }
            if draft != GAME_PORT.to_string() {
                if button(ui, allowed, "Default") {
                    draft = GAME_PORT.to_string();
                    if v.config.port != GAME_PORT { next_port = Some(GAME_PORT); }
                }
            } else {
                muted(ui, "Default");
            }
        });
        if let Some(port) = next_port {
            let mut config = v.config.clone();
            config.port = port;
            match config.validate() {
                Ok(()) => self.send(Action::Configure(Box::new(config))),
                Err(error) => self.input_error = error.to_string(),
            }
        }
        let selected = draft.parse::<u16>().ok().filter(|port| *port > 0);
        if selected.is_none() {
            muted(ui, "Enter a port from 1 to 65535.");
        } else if selected != Some(v.config.port) {
            muted(ui, "Apply the new port before starting.");
        }
        ui.data_mut(|data| data.insert_temp(id, draft));
        selected == Some(v.config.port) && self.pending.is_none()
    }

    fn guided_breaker(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        let operable = ready
            && self.confirm.is_none()
            && self.pending.is_none()
            && dashboard::can_start(v)
            && v.retry.is_none();
        let position = if matches!(v.link, Link::Starting) {
            power::Position::Starting
        } else if dashboard::can_start(v) {
            power::Position::Off
        } else {
            power::Position::Unavailable
        };
        // Keep both centerline labels and the grip above the footer on short Windows layouts.
        let compact = ui.ctx().screen_rect().height() < 630. || ui.available_width() < 490.;
        let plate_width = if compact { 70. } else { 102. };
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            ui.label(
                RichText::new("STOP")
                    .family(heading_font())
                    .size(15.)
                    .color(MUTED),
            );
            if matches!(
                self.quick.breaker.show_guided(
                    ui,
                    position,
                    operable,
                    self.power_audio,
                    self.reduced_motion,
                    plate_width
                ),
                Some(power::Gesture::Start)
            ) && operable
            {
                self.ask_start_server(v);
            }
            ui.label(
                RichText::new("START")
                    .family(heading_font())
                    .size(15.)
                    .color(if operable { ORANGE } else { MUTED }),
            );
            let hint = if matches!(v.link, Link::Starting) {
                "Waiting for the server to start."
            } else {
                // The access row explains why startup is unavailable. Keep
                // instructions fixed here while LAN/Internet saves.
                "Pull down to start. Click or Enter also works."
            };
            ui.add(egui::Label::new(RichText::new(hint).size(12.).color(MUTED)).wrap());
        });
    }

    pub(super) fn install_first(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        ui.label(display(
            if v.first_installing {
                "Installing your server"
            } else {
                "Set up your first server"
            },
            22.,
        ));
        if v.first_installing {
            let report = crate::install_status::current(v, &self.core.log.recent(70));
            ui.label(RichText::new(&report.label).size(16.).color(TEXT));
            if let Some(pct) = report.percent {
                ui.add(
                    egui::ProgressBar::new(pct / 100.0)
                        .fill(ORANGE)
                        .desired_height(12.)
                        .text(format!("{pct:.0}%")),
                );
            } else {
                let width = ui.available_width().max(12.);
                let (track, _) = ui.allocate_exact_size(Vec2::new(width, 8.), egui::Sense::hover());
                ui.painter().rect_filled(track, 4., WELL);
                let x = if self.reduced_motion {
                    0.
                } else {
                    ui.ctx().request_repaint_after(Duration::from_millis(30));
                    ui.input(|i| (1.0 - (i.time * 3.0).cos()) as f32 * 0.5)
                };
                let slug = track.width() * 0.27;
                let left = track.left() + x * (track.width() - slug);
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(left, track.top()),
                        Vec2::new(slug, track.height()),
                    ),
                    4.,
                    ORANGE,
                );
            }
            muted(
                ui,
                "Steam can report a new percentage for each stage. The game does not start automatically.",
            );
            if button(ui, true, "View installation log") {
                self.console_source = 2;
                self.diagnostics = false;
                self.go(Page::Console);
            }
            return;
        }
        muted(
            ui,
            "SatisHost can set up Valve SteamCMD and download the dedicated server for you.",
        );
        ui.add(egui::Label::new(mono(v.config.server.display().to_string()).color(MUTED)).wrap());
        ui.horizontal_wrapped(|ui|{
            if primary(ui,ready && !v.install.present && dashboard::stopped(v) && !v.interrupted,"Install server"){
                self.ask("Install the dedicated server?",format!("SatisHost will set up a Valve-signed SteamCMD copy if needed, then download the {} server files to:\n\n{}\n\nThis does not launch a game or replace an existing installation.",v.config.beta.as_deref().unwrap_or("public"),v.config.server.display()),"Install server",Action::InstallServerFirstRun);
            }
            if files::managed_root_for_data(&self.data_dir).is_none() && button(ui,ready,"Change folder"){
                self.settings_tab=SettingsTab::Launch;self.go(Page::Settings);
            }
        });
    }
    pub(super) fn next_world(&mut self, ui: &mut egui::Ui, v: &View) {
        if matches!(v.link, Link::Connected)
            && v.game
                .as_ref()
                .is_some_and(|g| g.is_game_running == Some(false))
        {
            ui.label(display("Choose a world to start", 18.));
            muted(ui, "The server is ready. Players can join after a world loads.");
            ui.horizontal_wrapped(|ui| {
                if button(ui, true, "Save library") {
                    self.worlds_tab = WorldsTab::Library;
                    self.go(Page::Worlds);
                }
                if button(ui, true, "Create world") {
                    self.worlds_tab = WorldsTab::Create;
                    self.go(Page::Worlds);
                }
                if button(ui, true, "Import save") {
                    self.worlds_tab = WorldsTab::Import;
                    self.go(Page::Worlds);
                }
            });
        }
    }
    pub(super) fn mod_workflow(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        if let Some(plan) = &v.mod_stage {
            card(ui, |ui| {
                ui.label(display("Review the download", 18.));
                muted(
                    ui,
                    format!(
                        "Profile: {}. This step stages separate server packages without changing your installation.",
                        plan.profile
                    ),
                );
                for pkg in &plan.packages {
                    muted(ui, format!("{}  ·  {}", pkg.id, pkg.version));
                }
                ui.horizontal_wrapped(|ui|{
                    if primary(ui,ready && !plan.packages.is_empty(),"Download server packages"){
                        self.ask("Download these server packages?", format!("Prepare {} package(s) for {} in a separate staging folder. Your live server will not change.",plan.packages.len(),plan.profile),"Download packages",Action::StageMods(plan.id.clone()));
                    }
                    if button(ui,ready,"Dismiss review"){self.send(Action::ClearModStage);}
                });
            });
        }
        if let Some(plan) = &v.staged_mod_plan {
            card(ui, |ui| {
                ui.label(display("Prepared for this server", 18.));
                muted(
                    ui,
                    format!(
                        "{} · {} package(s) available. Staged files are not active.",
                        plan.profile,
                        plan.packages.len()
                    ),
                );
                if let Some(dir) = &v.staged_mods {
                    ui.add(egui::Label::new(mono(dir.display().to_string()).color(MUTED)).wrap());
                }
                let allowed = ready && mod_browser::can_activate(v);
                if primary(ui, allowed, "Install staged mods") {
                    self.ask("Install staged mods on this server?",format!("Install {} third-party game package(s) into the empty Mods folder of:\n\n{}\n\nThe server stays stopped. The next modded start executes their code.",plan.packages.len(),v.config.server.display()),"Install staged mods",Action::ActivateStagedMods(plan.id.clone()));
                }
                if !allowed {
                    muted(
                        ui,
                        "Activation needs a stopped, unmanaged server with no active or retained packages.",
                    );
                }
            });
        }
    }
}

#[cfg(test)]
mod port_layout_tests {
    use super::*;

    // Reserve space for the real title, milestones and feedback bar. A scroll
    // container can mask a tall layout, so test the actual unscrolled bounds.
    #[test]
    fn compact_start_fits_port_and_lever_before_the_footer() {
        for (width, height) in [(780., 690.), (640., 480.)] {
            let ctx = egui::Context::default();
            theme(&ctx);
            let mut v = power_preview::preview_view();
            v.has_saved_server_profile = true;
            let (tx, _rx) = std::sync::mpsc::channel();
            let mut hub = Hub::with_worker(Handle {
                tx,
                view: std::sync::Arc::new(std::sync::Mutex::new(std::sync::Arc::new(v.clone()))),
                log: crate::process::Log::default(),
            });
            let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width,height));
            let mut bottom = 0.;
            let out = ctx.run(egui::RawInput {screen_rect: Some(canvas), ..Default::default()}, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.add_space(94.);
                    hub.setup_wizard(ui, &v, true);
                    // CentralPanel expands its min_rect to the whole viewport.
                    // The layout cursor, in contrast, advances only over widgets.
                    bottom = ui.next_widget_position().y - ui.spacing().item_spacing.y;
                });
            });
            assert!(bottom <= height - 40., "{width} x {height}: content ends at {bottom}");
            for expected in ["Game port", "START", "STOP", "Existing server profile", "Internet"] {
                let (text, visible) = out.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == expected => Some((t.visual_bounding_rect(), s.clip_rect)),
                    _ => None,
                }).unwrap_or_else(|| panic!("{expected} missing at {width} x {height}"));
                assert!(visible.contains_rect(text) && text.bottom() <= height - 40.,
                    "{expected} clipped or under the footer at {width} x {height}: {text:?}");
            }
            assert!(_rx.try_recv().is_err());
        }
    }
}

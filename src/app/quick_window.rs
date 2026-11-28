//! The first-run assistant owns its own native viewport. The dashboard keeps its
//! route, and the same worker/actions and confirmation checks serve both surfaces.
use super::onboarding::{SetupStep, setup_steps};
use super::*;

const DEPARTURE_SECONDS: f64 = 0.28;

#[derive(Default)]
pub(super) struct QuickWindow {
    pub open: bool,
    pub rendering: bool,
    first_checked: bool,
    previously_active: bool,
    departing_at: Option<f64>,
    stage: Option<u8>,
    sheen: Option<(f64, f32)>,
    pub tool: Option<Page>,
    pub world_task: Option<WorldTask>,
    pub breaker: power::Control,
    pub upload: Option<(String, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum WorldTask {
    Create,
    Import,
}

pub(super) fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("satishost-first-run-assistant")
}

pub(super) fn world_active(v: &View) -> bool {
    matches!(v.link, Link::Connected)
        && v.game
            .as_ref()
            .is_some_and(|g| g.is_game_running == Some(true))
}

fn departure_opacity(start: f64, now: f64) -> f32 {
    let t = ((now - start) / DEPARTURE_SECONDS).clamp(0., 1.) as f32;
    1. - t * t * (3. - 2. * t)
}

fn fixed_row(ui: &mut egui::Ui, height: f32, draw: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), height),
        egui::Layout::left_to_right(egui::Align::Center),
        draw,
    );
}

impl Hub {
    pub(super) fn open_quick_window(&mut self) {
        self.page = Page::Overview;
        self.quick = QuickWindow {
            open: true,
            first_checked: true,
            ..Default::default()
        };
    }

    pub(super) fn open_quick_window_manually(&mut self, v: &View) {
        self.open_quick_window();
        self.quick.previously_active = world_active(v);
    }

    fn finish_quick_window(&mut self, ctx: &egui::Context) {
        self.quick = QuickWindow {
            first_checked: true,
            ..Default::default()
        };
        self.page = Page::Overview;
        self.confirm = None;
        self.dialog_focus = Default::default();
        self.channel_filter = None;
        self.feedback_open = false;
        self.clear_admin_password_draft();
        self.clear_join_password_draft();
        self.admin_password = Default::default();
        self.token = Default::default();
        self.quick_setup = Some(false);
        if !self.data_dir.as_os_str().is_empty()
            && let Err(e) = files::atomic_json(&self.data_dir.join("guided-setup.json"), &false)
        {
            self.input_error = format!("Could not remember first-run preference: {e}");
        }
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
    }

    pub(super) fn update_quick_lifecycle(&mut self, ctx: &egui::Context, v: &View) {
        if !self.quick.first_checked && v.observed_at.is_some() && !v.blocked {
            self.quick.first_checked = true;
            if self.page == Page::Overview && self.quick_setup != Some(false) && !world_active(v) {
                self.open_quick_window();
            }
        }
        if self
            .quick
            .upload
            .as_ref()
            .is_some_and(|(_, before)| v.completed != *before && v.error)
        {
            self.quick.upload = None;
        }
        let active = world_active(v);
        if self.quick.open {
            let now = ctx.input(|i| i.time);
            if active && !self.quick.previously_active {
                self.quick.departing_at.get_or_insert(now);
            }
            if let Some(start) = self.quick.departing_at {
                if self.reduced_motion || now >= start + DEPARTURE_SECONDS {
                    self.finish_quick_window(ctx);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
            }
        }
        if active {
            self.quick.previously_active = true;
        } else if matches!(v.link, Link::Loading)
            || matches!(v.link, Link::Connected)
                && v.game.as_ref().and_then(|g| g.is_game_running) == Some(false)
        {
            // An unknown/unavailable API reading is not proof that an existing
            // world stopped. Reopening the wizard must survive a transient gap.
            self.quick.previously_active = false;
        }
    }

    pub(super) fn show_quick_window(
        &mut self,
        parent: &egui::Context,
        v: &View,
        ready: bool,
        held: bool,
    ) {
        let opacity = self
            .quick
            .departing_at
            .map(|start| departure_opacity(start, parent.input(|i| i.time)));
        let departing = opacity.is_some();
        let id = viewport_id();
        let builder = egui::ViewportBuilder::default()
            .with_title("SatisHost | Quick Start")
            .with_inner_size([780.0, 690.0])
            .with_min_inner_size([420.0, 370.0])
            .with_decorations(!cfg!(windows))
            .with_resizable(true);
        parent.show_viewport_immediate(id, builder, |ctx, class| {
            let native = class != egui::ViewportClass::Embedded;
            let mut leave = native && ctx.input(|i| i.viewport().close_requested());
            #[cfg(not(windows))]
            let native_fade = false;
            #[cfg(windows)]
            let native_fade = native && super::chrome::quick(ctx, opacity);
            self.quick.rendering = true;
            let step = SetupStep::current(v);
            let loading = departing || matches!(v.link, Link::Loading);
            let current = if loading { SetupStep::Done as u8 } else { step as u8 };
            let time = ctx.input(|i| i.time);
            if self.quick.tool.is_some() || self.reduced_motion || departing {
                self.quick.sheen = None;
            } else if let Some(last) = self.quick.stage && last != current {
                self.quick.sheen = Some((time, if current < last { -1. } else { 1. }));
            }
            self.quick.stage = Some(current);
            egui::TopBottomPanel::top("guided-header")
                .frame(Frame::new().fill(RAIL).inner_margin(Margin::symmetric(16, 8)))
                .show(ctx, |ui| {
                    fixed_row(ui, 34., |ui| {
                        let (badge, _) = ui.allocate_exact_size(Vec2::splat(32.), egui::Sense::hover());
                        dashboard_art::Glyph::server_head.paint(ui.painter(), badge.center(), 32., 255);
                        ui.label(display("Quick Start", 22.));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if primary(ui, true, "Exit Quick Start") {
                                leave = true;
                            }
                            if self.simulated_power {
                                ui.label(RichText::new("PREVIEW").color(ORANGE).size(11.))
                                    .on_hover_text("Demo only. Use sample values, not real credentials.");
                            } else if ui.available_width() >= 165. {
                                ui.label(RichText::new("SATISHOST  /  FIRST RUN").color(MUTED).size(11.));
                            }
                        });
                    });
                });
            egui::TopBottomPanel::bottom("guided-feedback")
                .frame(Frame::new().fill(RAIL).inner_margin(Margin::symmetric(16, 6)))
                .show(ctx, |ui| {
                    let bad = !departing && (v.error || !self.input_error.is_empty());
                    let waiting = !departing && (held || v.busy || v.first_installing || v.steam_setup.running());
                    let feedback = if departing { "Returning to the dashboard" } else { feedback_text(v, held, &self.input_error) };
                    let (label, ink, icon) = if departing { ("World online", GREEN, Icon::Check) }
                        else if bad { ("Needs attention", RED, Icon::Warning) }
                        else if waiting { ("Working", ORANGE, Icon::Wait) }
                        else { ("Status", MUTED, Icon::Info) };
                    let show_details = !departing && (bad || waiting || !v.notice.is_empty());
                    // Footer text and Details have permanently reserved regions.
                    // Saving LAN/Internet must not re-anchor the message from its
                    // right edge or move any controls as the worker responds.
                    let (rack, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.), egui::Sense::hover());
                    let left_width = (rack.width() * 0.30).min(124.);
                    let right_width = (rack.width() * 0.22).min(76.);
                    let status = egui::Rect::from_min_size(rack.min, egui::vec2(left_width, rack.height()));
                    let mut status_ui = ui.new_child(egui::UiBuilder::new().id_salt("guided-status-caption")
                        .max_rect(status).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    icon.show(&mut status_ui, ink, 15.);
                    status_ui.add(egui::Label::new(RichText::new(label).color(ink).size(12.)).truncate());

                    let message = egui::Rect::from_min_max(rack.left_top() + egui::vec2(left_width, 0.),
                        rack.right_bottom() - egui::vec2(right_width + 5., 0.));
                    let mut message_ui = ui.new_child(egui::UiBuilder::new().id_salt("guided-status-text")
                        .max_rect(message).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    message_ui.add(egui::Label::new(RichText::new(feedback).color(MUTED).size(12.)).truncate())
                        .on_hover_text(feedback);

                    if show_details {
                        let details = egui::Rect::from_min_max(rack.right_top() - egui::vec2(right_width, 0.), rack.right_bottom());
                        let mut details_ui = ui.new_child(egui::UiBuilder::new().id_salt("guided-status-details")
                            .max_rect(details).layout(egui::Layout::right_to_left(egui::Align::Center)));
                        if button(&mut details_ui, true, "Details") {
                            self.feedback_open = true;
                        }
                    }
                });
            egui::TopBottomPanel::top("guided-milestones")
                .frame(Frame::new().fill(BASE).inner_margin(Margin::symmetric(16, 6)))
                .show(ctx, |ui| {
                    if let Some(tool) = self.quick.tool.filter(|_| !departing) {
                        fixed_row(ui, 36., |ui| {
                            ui.set_height(36.);
                            if button(ui, true, "Back to Quick Start") { self.quick.tool = None; }
                            ui.label(RichText::new(tool.name()).size(13.).color(MUTED));
                        });
                    } else {
                        setup_steps(ui, if departing { SetupStep::Done } else if loading { SetupStep::World } else { step });
                    }
                });
            egui::CentralPanel::default()
                .frame(Frame::new().fill(BASE).inner_margin(Margin::symmetric(16, 5)))
                .show(ctx, |ui| {
                    let scroll = (self.quick.tool.map(Page::name), self.quick.world_task, step, loading);
                    let view = egui::ScrollArea::vertical()
                        .auto_shrink([false; 2]).id_salt(("quick-scroll", scroll))
                        .show(ui, |ui| {
                            match self.quick.tool.filter(|_| !departing) {
                                Some(Page::Settings) => self.settings(ui, v, ready),
                                Some(Page::Console) => self.console(ui, v, ready),
                                Some(Page::Steam) => self.steam(ui, v, ready),
                                _ if loading => {
                                    Frame::new().fill(STEEL).corner_radius(14).inner_margin(Margin::same(16))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            if departing {
                                                ui.label(display("Your world is online", 24.0));
                                                muted(ui, "Returning to the server dashboard.");
                                            } else {
                                                ui.label(display("Starting your world", 24.0));
                                                muted(ui, "Quick Start will return to the dashboard once the game reports the world is running.");
                                            }
                                        });
                                }
                                _ => {
                                    #[cfg(windows)]
                                    self.runtime_panel(ui, v, ready);
                                    self.setup_wizard(ui, v, ready);
                                }
                            }
                            ui.add_space(4.);
                        });
                    if let Some((started, direction)) = self.quick.sheen {
                        let progress = ((time - started) / 0.45) as f32;
                        if progress < 1. {
                            super::pages::settings_native::motion::surface_sheen(
                                ui.painter(), view.inner_rect, direction, progress,
                            );
                            ctx.request_repaint();
                        } else {
                            self.quick.sheen = None;
                        }
                    }
                });
            if !departing {
                self.dialogs(ctx, v, ready, held);
            } else if let Some(opacity) = opacity.filter(|_| !native_fade) {
                // Embedded/headless renderers don't have an independent HWND.
                // Fade their content into the same backdrop used by the dashboard.
                ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("guided-departure")))
                    .rect_filled(ctx.screen_rect(), 0., BASE.gamma_multiply(1. - opacity));
            }
            self.quick.rendering = false;
            if leave { self.finish_quick_window(parent); }
        });
    }
}

#[cfg(test)]
mod departure_tests {
    use super::*;
    use std::sync::{Arc, Mutex, mpsc};

    const WINDOW: Vec2 = Vec2::new(780., 690.);

    fn frame(hub: &mut Hub, ctx: &egui::Context, time: f64) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, WINDOW)),
                time: Some(time),
                ..Default::default()
            },
            |ctx| hub.draw(ctx),
        )
    }

    fn has(output: &egui::FullOutput, text: &str) -> bool {
        output.shapes.iter().any(|item| {
            matches!(&item.shape, egui::Shape::Text(t) if t.galley.text() == text)
        })
    }

    #[test]
    fn saving_player_access_does_not_shift_quick_start_footer_or_controls() {
        let (tx, rx) = mpsc::channel();
        let v = power_preview::preview_view();
        let view = Arc::new(Mutex::new(Arc::new(v)));
        let mut hub = Hub::with_worker(Handle {
            tx, view: view.clone(), log: crate::process::Log::default(),
        });
        hub.open_quick_window();
        let ctx = egui::Context::default();
        theme(&ctx);
        let _ = frame(&mut hub, &ctx, 1.0);
        let ready = frame(&mut hub, &ctx, 1.1);
        hub.pending = Some(view.lock().unwrap().completed);
        let waiting = frame(&mut hub, &ctx, 1.2);
        {
            let mut state = view.lock().unwrap();
            let v = Arc::make_mut(&mut state);
            v.completed += 1;
            v.notice = "Player access saved".into();
        }
        let saved = frame(&mut hub, &ctx, 1.4);

        let at = |out: &egui::FullOutput, label: &str| out.shapes.iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos),
                _ => None,
            }).unwrap_or_else(|| panic!("missing {label}"));
        // Identify the message by its stable footer lane, not the copy a
        // particular worker state returns (or the ellipsis on smaller windows).
        let footer_message = |out: &egui::FullOutput, status: &str| {
            let status = at(out, status);
            out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if (t.pos.y - status.y).abs() < 1.
                    && t.pos.x > status.x + 50. && t.galley.text() != "Details" =>
                    Some((t.pos, t.galley.text().to_owned())),
                _ => None,
            }).min_by(|(a, _), (b, _)| a.x.total_cmp(&b.x))
                .expect("feedback must be visible beside the footer status")
        };
        let (initial_at, initial_text) = footer_message(&ready, "Status");
        let (saving_at, saving_text) = footer_message(&waiting, "Working");
        let (saved_at, saved_text) = footer_message(&saved, "Status");
        assert_ne!(initial_text, saving_text, "pending state must report different feedback");
        assert_eq!(saved_text, "Player access saved");
        assert_eq!(initial_at, saving_at);
        assert_eq!(initial_at, saved_at);
        assert_eq!(at(&waiting, "Details"), at(&saved, "Details"));
        for label in ["Game port", "START", "STOP", "Pull down to start. Click or Enter also works."] {
            assert_eq!(at(&ready, label), at(&waiting, label), "{label}");
            assert_eq!(at(&ready, label), at(&saved, label), "{label}");
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn quick_departure_after_world_ack_keeps_the_wizard_then_returns_without_actions() {
        for reduced in [false, true] {
            let (tx, rx) = mpsc::channel();
            let mut v = power_preview::preview_view();
            v.link = Link::Loading;
            let view = Arc::new(Mutex::new(Arc::new(v)));
            let mut hub = Hub::with_worker(Handle {
                tx,
                view: view.clone(),
                log: crate::process::Log::default(),
            });
            hub.reduced_motion = reduced;
            hub.open_quick_window();
            let ctx = egui::Context::default();
            theme(&ctx);
            let loading = frame(&mut hub, &ctx, 0.9);
            assert!(has(&loading, "Starting your world") && hub.quick.open);
            power_preview::world(Arc::make_mut(&mut view.lock().unwrap()), true);
            let started = frame(&mut hub, &ctx, 1.0);
            if reduced {
                assert!(!hub.quick.open && has(&started, "Live overview"));
            } else {
                assert!(hub.quick.open && has(&started, "Your world is online"));
                let midway = frame(&mut hub, &ctx, 1.0 + 0.5 * DEPARTURE_SECONDS);
                let fade_color = BASE.gamma_multiply(0.5);
                assert!(midway.shapes.iter().any(|item| {
                    matches!(&item.shape, egui::Shape::Rect(r)
                        if r.rect.size() == WINDOW && r.fill == fade_color)
                }));
                let end = frame(&mut hub, &ctx, 1.0 + DEPARTURE_SECONDS + 0.01);
                assert!(!hub.quick.open && has(&end, "Live overview"));
                assert_eq!(hub.quick_setup, Some(false));
            }
            assert!(hub.page == Page::Overview);
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn manually_reopened_online_wizard_ignores_a_transient_lost_api_reading() {
        let (tx, rx) = mpsc::channel();
        let mut v = power_preview::preview_view();
        power_preview::world(&mut v, true);
        let view = Arc::new(Mutex::new(Arc::new(v.clone())));
        let mut hub = Hub::with_worker(Handle {
            tx,
            view: view.clone(),
            log: crate::process::Log::default(),
        });
        hub.reduced_motion = false;
        hub.open_quick_window_manually(&v);
        let ctx = egui::Context::default();
        theme(&ctx);
        let _ = frame(&mut hub, &ctx, 1.0);
        {
            let mut view = view.lock().unwrap();
            let v = Arc::make_mut(&mut view);
            v.link = Link::Unreachable;
            v.game = None;
        }
        let _ = frame(&mut hub, &ctx, 1.1);
        *view.lock().unwrap() = Arc::new(v);
        let output = frame(&mut hub, &ctx, 1.6);
        assert!(hub.quick.open && hub.quick.departing_at.is_none());
        assert!(has(&output, "Exit Quick Start"));
        assert!(rx.try_recv().is_err());
    }
}

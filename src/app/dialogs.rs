use super::*;

#[derive(Default)]
pub(super) struct DialogFocus {
    active: Option<egui::Id>,
    opener: Option<egui::Id>,
    restore: Option<egui::Id>,
    since: f64,
}

#[derive(Clone, Copy)]
enum Tone {
    Information,
    Decision,
    Error,
    Exit,
    Working,
}

impl Tone {
    fn tint(self) -> Color32 {
        match self {
            Self::Information | Self::Working => BLUE,
            Self::Decision | Self::Exit => ORANGE,
            Self::Error => RED,
        }
    }

    fn paint(self, p: &egui::Painter, center: egui::Pos2, side: f32) {
        use dashboard_art::Glyph;
        use egui::{Rect, StrokeKind, vec2};
        let ink = self.tint();
        let scaled = |x, y| vec2(x, y) * side / 32.;
        let at = |x, y| center + scaled(x, y);
        let outer = Rect::from_center_size(center, Vec2::splat(side));
        p.rect_filled(outer.translate(scaled(0., 2.)), 7, Color32::from_gray(18));
        p.rect_filled(outer, 7, Color32::from_gray(46));
        p.rect_stroke(
            outer.shrink(0.5),
            7,
            Stroke::new(1.0_f32, Color32::from_gray(67)),
            StrokeKind::Inside,
        );
        match self {
            Self::Information => Glyph::feed.paint(p, center, side * 0.63, 255),
            Self::Error => Glyph::fault.paint(p, center, side * 0.78, 255),
            Self::Working => Glyph::updates_download.paint(p, center, side * 0.70, 255),
            Self::Decision => {
                let shell = vec![at(0., -10.), at(11., 8.), at(-11., 8.)];
                p.add(egui::Shape::convex_polygon(
                    shell,
                    Color32::from_rgb(181, 92, 36),
                    Stroke::NONE,
                ));
                let shell = vec![at(0., -9.), at(9., 6.), at(-9., 6.)];
                p.add(egui::Shape::convex_polygon(shell, ink, Stroke::NONE));
                p.line_segment([at(0., -4.), at(0., 1.)], Stroke::new(side * 0.063, BASE));
                p.circle_filled(at(0., 4.), side * 0.033, BASE);
            }
            Self::Exit => {
                let door = Rect::from_min_max(at(-10., -10.), at(4., 10.));
                p.rect_filled(
                    door.translate(scaled(1., 1.)),
                    3,
                    Color32::from_rgb(20, 18, 16),
                );
                p.rect_filled(door, 3, Color32::from_rgb(142, 100, 61));
                p.rect_filled(door.shrink(2.), 2, Color32::from_gray(28));
                p.add(egui::Shape::convex_polygon(
                    vec![at(-8., -7.), at(-2., -9.), at(-2., 8.), at(-8., 7.)],
                    Color32::from_rgb(216, 142, 73),
                    Stroke::NONE,
                ));
                p.circle_filled(at(-4.5, 1.), side * 0.030, Color32::from_rgb(60, 40, 24));
                p.line_segment([at(0., 0.), at(11., 0.)], Stroke::new(side * 0.075, ink));
                p.add(egui::Shape::convex_polygon(
                    vec![at(7., -4.), at(12., 0.), at(7., 4.)],
                    ink,
                    Stroke::NONE,
                ));
            }
        }
    }
}

impl DialogFocus {
    pub(super) fn closed(&mut self) {
        self.active = None;
        self.restore = self.opener.take();
    }

    pub(super) fn update_confirmation(
        &mut self, ctx: &egui::Context, safe_to_restart: bool,
    ) -> ((bool, bool), bool) {
        self.sheet(ctx, "Restart SatisHost to update?", Tone::Decision, |ui, first| {
            message(ui,
                "SatisHost will close completely. Setup will install the new version, then reopen the app. The game server and saved worlds will not be changed.",
                (!safe_to_restart).then_some("Stop the server and wait for maintenance to finish before installing."),
            );
            actions(ui, first, "Cancel", Some(("Update and restart", safe_to_restart, true)))
        })
    }

    fn sheet<T>(
        &mut self,
        ctx: &egui::Context,
        title: &str,
        tone: Tone,
        body: impl FnOnce(&mut egui::Ui, bool) -> T,
    ) -> (T, bool) {
        let id = egui::Id::new(("SatisHost dialog", title));
        let first = self.active != Some(id);
        let now = ctx.input(|i| i.time);
        if first {
            self.opener = self
                .restore
                .take()
                .or(self.opener)
                .or_else(|| ctx.memory(|m| m.focused()));
            self.active = Some(id);
            self.since = now;
        }
        let duration = f64::from(ctx.style().animation_time);
        let t = if duration == 0.0 {
            1.0
        } else {
            ((now - self.since) / duration).clamp(0.0, 1.0) as f32
        };
        if t < 1.0 {
            ctx.request_repaint();
        }
        let ease = t * t * (3.0 - 2.0 * t);
        let mut modal = egui::Modal::new(id).frame(
            Frame::new()
                .fill(RAIL)
                .corner_radius(14)
                .inner_margin(Margin::same(20)),
        );
        modal.backdrop_color = Color32::from_black_alpha((60.0 + 68.0 * ease) as u8);
        let response = modal.show(ctx, |ui| {
            let preferred = match tone {
                Tone::Exit | Tone::Decision => 350.0,
                Tone::Working => 318.0,
                Tone::Information | Tone::Error => 390.0,
            };
            ui.set_width((ctx.screen_rect().width() - 64.0).clamp(120.0, preferred));
            ui.multiply_opacity(0.65 + 0.35 * ease);
            ui.vertical_centered(|ui| {
                let (badge, _) = ui.allocate_exact_size(Vec2::splat(42.0), egui::Sense::hover());
                tone.paint(ui.painter(), badge.center(), 40.0);
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(display(title, 23.0))
                        .halign(egui::Align::Center)
                        .wrap(),
                );
            });
            ui.add_space(6.0);
            body(ui, first)
        });
        let escape = response.should_close();
        (response.inner, escape)
    }
}

fn message(ui: &mut egui::Ui, text: &str, note: Option<&str>) {
    egui::ScrollArea::vertical()
        .max_height((ui.ctx().screen_rect().height() - 216.0).max(40.0))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(text).size(14.0).color(TEXT))
                        .halign(egui::Align::Center)
                        .wrap()
                        .selectable(true),
                );
                if let Some(note) = note {
                    ui.add_space(5.0);
                    ui.add(
                        egui::Label::new(RichText::new(note).size(13.0).color(MUTED))
                            .halign(egui::Align::Center)
                            .wrap(),
                    );
                }
            });
        });
}

fn actions(
    ui: &mut egui::Ui,
    first: bool,
    safe: &str,
    other: Option<(&str, bool, bool)>,
) -> (bool, bool) {
    ui.add_space(13.0);
    let spacing = 8.0;
    let count = if other.is_some() { 2 } else { 1 };
    let available = ui.available_width();
    let side_by_side = count == 2 && available >= 252.0;
    let width = if side_by_side {
        (available - spacing) / 2.0
    } else {
        available.min(208.0)
    };
    let paint = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.x = spacing;
        let safe = controls::sized_surface(ui, safe, true, false, None, width);
        if first {
            safe.request_focus();
        }
        let other = other.is_some_and(|(label, enabled, accent)| {
            controls::sized_surface(ui, label, enabled, accent, None, width).clicked()
        });
        (safe.clicked() && !first, other && !first)
    };
    if side_by_side {
        ui.horizontal(paint).inner
    } else {
        ui.vertical_centered(paint).inner
    }
}

impl Hub {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context, v: &View, ready: bool, held: bool) {
        #[cfg(windows)]
        if self.tray_notice_open {
            let ((stay, hide), escape) = self.dialog_focus.sheet(
                ctx, "Keep running in the tray?", Tone::Working, |ui, first| {
                    message(ui, "Closing this window hides SatisHost in the Windows notification area. Your server keeps running. Right-click its icon there to open the app or exit.", Some("You can change this in Settings → Interface."));
                    actions(ui, first, "Keep open", Some(("Hide in tray", true, true)))
                },
            );
            if stay || hide || escape {
                self.tray_notice_open = false;
                self.dialog_focus.closed();
            }
            if hide && self.hide_in_tray(ctx) {
                self.tray_notice_seen = true;
                self.save_tray_flag("tray-notice-seen.json", true);
            }
            return;
        }
        if self.close_blocked {
            let text = if held || v.busy || v.stopping || v.steam_setup.running() {
                format!(
                    "Keep SatisHost open until this operation finishes.\n\n{}",
                    feedback_text(v, held, &self.input_error)
                )
            } else {
                "The operation has finished. You can now close SatisHost.".into()
            };
            let (done, escape) =
                self.dialog_focus
                    .sheet(ctx, "Close paused", Tone::Working, |ui, first| {
                        message(ui, &text, None);
                        actions(ui, first, "Keep working", None).0
                    });
            if done || escape {
                self.close_blocked = false;
                self.dialog_focus.closed();
            }
        } else if self.close_prompt {
            let owned = v.owned;
            let running = owned || !v.processes.exact.is_empty();
            let detail = if owned {
                "Your server will keep running after the hub closes. Automatic supervision ends. When you reopen SatisHost, the server will appear as an external process."
            } else if running {
                "The externally started server will keep running after you close SatisHost."
            } else {
                "The server is offline. Closing SatisHost won’t affect your saves."
            };
            let has_router_leases = v
                .router_status
                .as_ref()
                .is_some_and(|status| status.has_owned);
            let ((stay, leave), escape) =
                self.dialog_focus
                    .sheet(ctx, "Close SatisHost?", Tone::Exit, |ui, first| {
                        let note = has_router_leases.then_some("Temporary UPnP rules stop renewing when the app closes. To remove them now, go to Settings → Player access.");
                        message(ui, detail, note);
                        actions(
                            ui,
                            first,
                            "Keep working",
                            Some(("Close SatisHost", !held && !v.busy && !v.stopping && !v.steam_setup.running(), true)),
                        )
                    });
            if stay || leave || escape {
                self.close_prompt = false;
                self.dialog_focus.closed();
            }
            if leave {
                self.close_approved = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else if let Some(confirm) = self.confirm.take() {
            let available = confirm.available(v);
            // Force stop remains a user-confirmed fallback while a graceful stop is waiting.
            let can_apply = if matches!(&confirm.action, Action::ForceStop(_)) {
                !held && !v.busy && !v.steam_setup.running()
            } else {
                ready
            };
            let ((cancel, apply), escape) =
                self.dialog_focus
                    .sheet(ctx, confirm.title, Tone::Decision, |ui, first| {
                        message(
                            ui,
                            &confirm.detail,
                            (!available).then_some(
                                "The server state changed. Cancel and review this action.",
                            ),
                        );
                        actions(
                            ui,
                            first,
                            "Cancel",
                            Some((confirm.verb, can_apply && available, true)),
                        )
                    });
            if apply {
                self.dialog_focus.closed();
                self.send_power(v, confirm.action);
            } else if cancel || escape {
                self.dialog_focus.closed();
            } else {
                self.confirm = Some(confirm);
            }
        } else if let Some(filter) = &mut self.channel_filter {
            let ((choice, cancel), escape) = self.dialog_focus.sheet(
                ctx,
                "Choose release channel",
                Tone::Information,
                |ui, first| {
                    let step = ui.input_mut(|input| {
                        if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                            1
                        } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                            -1
                        } else {
                            0
                        }
                    });
                    let field = ui.add(
                        egui::TextEdit::singleline(filter)
                            .hint_text("Filter channels")
                            .desired_width(f32::INFINITY),
                    );
                    if first {
                        field.request_focus();
                    }
                    let mut rows = vec![field];
                    let mut choice = None;
                    let height = (ui.ctx().screen_rect().height() - 208.0).clamp(48.0, 208.0);
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let query = filter.trim().to_lowercase();
                            let mut found = false;
                            for (name, build) in &v.branches {
                                if !name.to_lowercase().contains(&query) {
                                    continue;
                                }
                                found = true;
                                ui.horizontal(|ui| {
                                    let r = surface(
                                        ui,
                                        name,
                                        ready && !build.password_required,
                                        false,
                                        Some(name == v.config.beta.as_deref().unwrap_or("public")),
                                    );
                                    if r.clicked() {
                                        choice = Some(name.clone());
                                    }
                                    if r.enabled() {
                                        rows.push(r);
                                    }
                                    muted(
                                        ui,
                                        format!(
                                            "Build {}{}",
                                            build.build,
                                            if build.password_required {
                                                " · locked"
                                            } else {
                                                ""
                                            }
                                        ),
                                    );
                                });
                            }
                            if !found {
                                muted(ui, "No matching channels.");
                            }
                        });
                    if let Some(i) = rows.iter().position(|r| r.has_focus()) {
                        ui.memory_mut(|m| {
                            m.set_focus_lock_filter(
                                rows[i].id,
                                egui::EventFilter {
                                    vertical_arrows: true,
                                    ..Default::default()
                                },
                            )
                        });
                        if step != 0 {
                            let next = (i as isize + step).rem_euclid(rows.len() as isize) as usize;
                            rows[next].request_focus();
                            rows[next].scroll_to_me(None);
                        }
                    }
                    // Leave initial focus on the filter, not the footer button.
                    (choice, actions(ui, false, "Cancel", None).0 && !first)
                },
            );
            if choice.is_some() || cancel || escape {
                self.channel_filter = None;
                self.dialog_focus.closed();
            }
            if let Some(branch) = choice
                && branch != v.config.beta.as_deref().unwrap_or("public")
            {
                self.select_branch(v, branch);
            }
        } else if self.feedback_open {
            let error = v.error || !self.input_error.is_empty();
            let detail = feedback_text(v, held, &self.input_error);
            let (done, escape) = self.dialog_focus.sheet(
                ctx,
                if error {
                    "Operation failed"
                } else {
                    "Operation details"
                },
                if error {
                    Tone::Error
                } else {
                    Tone::Information
                },
                |ui, first| {
                    message(ui, detail, None);
                    let (done, copy) =
                        actions(ui, first, "Close", Some(("Copy message", true, false)));
                    if copy {
                        ctx.copy_text(detail.to_owned());
                    }
                    done
                },
            );
            if done || escape {
                self.feedback_open = false;
                self.dialog_focus.closed();
            }
        } else if !held
            && !v.busy
            && let Some(id) = self.dialog_focus.restore.take()
            && ctx
                .read_response(id)
                .is_some_and(|response| response.enabled())
        {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }
}

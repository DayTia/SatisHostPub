use super::*;
use crate::worker::{SetupState, validate_password};
use zeroize::Zeroize;

pub(super) fn secret_input(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    buffer: &mut Zeroizing<String>,
) -> egui::Response {
    ui.label(label);
    let field = ui.horizontal(|ui| {
        let width = (ui.available_width() - 42.0).clamp(40.0, 346.0);
        let (eye, reveal) = ui.allocate_exact_size(egui::vec2(28.0, 25.0), egui::Sense::click());
        let visible = reveal.is_pointer_button_down_on()
            || (reveal.has_focus() && ui.input(|i| i.key_down(egui::Key::Space)));
        reveal.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Hold to show password"));
        let ink = if visible || reveal.hovered() || reveal.has_focus() { ORANGE } else { MUTED };
        let center = eye.center();
        let stroke = egui::Stroke::new(1.4_f32, ink);
        ui.painter().add(egui::Shape::closed_line(
            vec![center + egui::vec2(-8.0, 0.0), center + egui::vec2(-4.0, -4.0),
                 center + egui::vec2(4.0, -4.0), center + egui::vec2(8.0, 0.0),
                 center + egui::vec2(4.0, 4.0), center + egui::vec2(-4.0, 4.0)],
            stroke,
        ));
        ui.painter().circle_filled(center, 2.0, ink);
        reveal.on_hover_text("Hold to show password");
        ui.add(
        egui::TextEdit::singleline(&mut **buffer)
            .id_salt(id)
            .password(!visible)
            .interactive(!visible)
            .hint_text("Enter password")
            .char_limit(128)
            .desired_width(width),
        )
    }).inner;
    field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, label));
    // Do not keep password copies in egui's undo history across frames/submits.
    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field.id) {
        state.clear_undoer();
        state.store(ui.ctx(), field.id);
    }
    field
}

impl Hub {
    pub(super) fn clear_admin_password_draft(&mut self) {
        self.claim_password.zeroize();
        self.claim_repeat.zeroize();
    }

    pub(super) fn can_show_admin_form(v: &View) -> bool {
        v.can_setup_connection
            && matches!(
                v.link,
                Link::NeedsPin | Link::TokenNeeded | Link::TokenRejected
            )
    }

    pub(super) fn claim_panel(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        // The guided Access step renders this same form inline instead.
        if self.quick.open {
            return;
        }
        if self.page == Page::Settings
            && self.settings_tab == SettingsTab::Connection
            && !self.settings_directory
            && Self::can_show_admin_form(v)
        {
            // The connection page embeds this form in its own scrollable body.
            return;
        }
        let relevant_page = matches!(self.page, Page::Overview | Page::Worlds);
        if relevant_page && Self::can_show_admin_form(v) {
            self.admin_password_panel(ui, v, ready, false);
        } else {
            self.clear_admin_password_draft();
        }
    }

    pub(super) fn admin_password_panel(
        &mut self,
        ui: &mut egui::Ui,
        v: &View,
        ready: bool,
        guided: bool,
    ) {
        if self.claim_panel_state != v.setup_state {
            self.claim_password.zeroize();
            self.claim_repeat.zeroize();
            self.claim_panel_state = v.setup_state;
        }
        card(ui, |ui| {
            if guided {
                ui.label(display("Step 3 of 4 · Access", 16.0).color(ORANGE));
                ui.label(display("Administrator password", 22.0));
            }
            if v.setup_state == SetupState::Unknown {
                if !guided {
                    section(ui, "Set up server management");
                }
                muted(
                    ui,
                    "Check this local server first. On a new server you choose the administrator password; on an existing server you sign in with the one already set.",
                );
                if surface(ui, "Check server setup", ready, true, None).clicked() {
                    self.send(Action::CheckLocalSetup);
                }
                return;
            }

            let new = v.setup_state == SetupState::New;
            section(
                ui,
                if new {
                    "Set up a new server"
                } else {
                    "Sign in to this server"
                },
            );
            muted(
                ui,
                if new {
                    "Choose a name and administrator password. You’ll use it to manage this server in Satisfactory, not to join as a player."
                } else {
                    "This server already has an administrator. Enter the password set in Satisfactory’s Server Manager, not a Steam password or player join password."
                },
            );
            if !new {
                muted(
                    ui,
                    format!(
                        "Game port {}. Reinstalling SatisHost does not reset the game's password. For a separate setup, stop the server and choose an unused port in Connection.",
                        v.config.port
                    ),
                );
            }
            if new {
                ui.label("Server name");
                ui.add(
                    egui::TextEdit::singleline(&mut self.claim_name)
                        .hint_text("Server name")
                        .char_limit(64)
                        .desired_width(346.0_f32.min(ui.available_width())),
                );
            }
            let password = secret_input(
                ui,
                "server-password",
                if new {
                    "New administrator password"
                } else {
                    "Existing administrator password"
                },
                &mut self.claim_password,
            );
            let submitted = if new {
                let field = secret_input(
                    ui,
                    "server-password-confirm",
                    "Confirm administrator password",
                    &mut self.claim_repeat,
                );
                if !self.claim_repeat.is_empty() && *self.claim_password != *self.claim_repeat {
                    muted(ui, "The passwords don’t match.");
                } else {
                    muted(ui, "Use at least 8 characters.");
                }
                field
            } else {
                password
            };
            let enabled = ready
                && validate_password(&self.claim_password, if new { 8 } else { 1 }).is_ok()
                && (!new
                    || (!self.claim_name.trim().is_empty()
                        && *self.claim_password == *self.claim_repeat));
            let enter = submitted.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if surface(
                ui,
                if new {
                    "Set password and connect"
                } else {
                    "Sign in and connect"
                },
                enabled,
                true,
                None,
            )
            .clicked()
                || (enabled && enter)
            {
                let password = std::mem::take(&mut self.claim_password);
                self.claim_repeat.zeroize();
                self.send(Action::SetupLocalApi {
                    name: new.then(|| self.claim_name.trim().to_owned()),
                    password,
                });
            }
            muted(
                ui,
                "SatisHost doesn’t save passwords. Windows protects the connection token.",
            );
        });
        ui.add_space(10.0);
    }

    pub(super) fn clear_join_password_draft(&mut self) {
        self.join_admin.zeroize();
        self.join_password.zeroize();
        self.join_repeat.zeroize();
        self.join_password_open = false;
    }

    pub(super) fn join_password_panel(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        use super::pages::settings_native::{Glyph, panel, row};
        let target = if matches!(v.link, Link::Connected) {
            v.password_target
        } else {
            None
        };
        if self.join_target != target {
            self.join_admin.zeroize();
            self.join_password.zeroize();
            self.join_repeat.zeroize();
            self.join_target = target;
            self.join_password_open = false;
        }
        panel(ui, "Joining the game", None, |ui| {
            row(
                ui,
                Glyph::Passwords,
                "Player join password",
                "Optional. Share this password with players, not your administrator password.",
                |ui| {
                    if target.is_some()
                        && !self.join_password_open
                        && button(ui, ready, if self.quick.rendering {
                            "Set optional player password"
                        } else {
                            "Manage join password"
                        })
                    {
                        self.join_password_open = true;
                    }
                },
            );
            let Some(target) = target else {
                muted(
                    ui,
                    "Connect to your running server to set or remove a player password.",
                );
                return;
            };
            if !self.join_password_open {
                return;
            }
            let recent = v.has_recent_admin(target);
            if recent {
                self.join_admin.zeroize();
            } else {
                secret_input(
                    ui,
                    "join-current-admin",
                    "Existing administrator password",
                    &mut self.join_admin,
                );
            }
            secret_input(
                ui,
                "join-new-password",
                "New player join password",
                &mut self.join_password,
            );
            secret_input(
                ui,
                "join-confirm-password",
                "Repeat new player join password",
                &mut self.join_repeat,
            );
            if !self.join_repeat.is_empty() && *self.join_password != *self.join_repeat {
                muted(ui, "The new passwords don't match.");
            } else {
                muted(
                    ui,
                    "Use at least 8 characters and make it different from the administrator password. Leave both fields blank only to remove protection.",
                );
            }
            let admin_valid = recent || validate_password(&self.join_admin, 1).is_ok();
            let join_valid = validate_password(&self.join_password, 8).is_ok()
                && *self.join_password == *self.join_repeat
                && (recent || *self.join_password != *self.join_admin);
            ui.horizontal_wrapped(|ui| {
                let set = button(ui, ready && admin_valid && join_valid, "Review password change");
                let clear = button(ui, ready && admin_valid && self.join_password.is_empty() && self.join_repeat.is_empty(), "Review password removal");
                if set || clear {
                    let admin = (!recent).then(|| std::mem::take(&mut self.join_admin));
                    self.join_repeat.zeroize();
                    let player = set.then(|| std::mem::take(&mut self.join_password));
                    self.ask(
                        if set { "Set player join password?" } else { "Remove player join password?" },
                        if set {
                            "The game will apply the new password for players joining this server. Existing player sign-ins may be invalidated."
                        } else {
                            "Anyone who can reach this server over the network will be able to join without a player password. This does not change the administrator password."
                        },
                        if set { "Set player password" } else { "Remove player password" },
                        Action::SetJoinPassword { target, admin, player },
                    );
                }
                if button(ui, true, "Hide password form") {
                    self.join_password_open = false;
                    self.join_admin.zeroize();
                    self.join_password.zeroize();
                    self.join_repeat.zeroize();
                }
            });
        });
        ui.add_space(10.0);
    }
}

#[cfg(windows)]
impl Hub {
    pub(super) fn runtime_panel(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        use crate::prerequisites::State;
        if !matches!(self.page, Page::Overview | Page::Settings) {
            return;
        }
        let Some(runtime) = v
            .game_runtime
            .filter(|report| report.state == State::Missing)
        else {
            return;
        };
        card(ui, |ui| {
            section(ui, "Windows prerequisite");
            muted(ui, runtime.message());
            if surface(
                ui,
                "Prepare Microsoft Visual C++",
                ready && runtime.depot_candidate_present && dashboard::stopped(v),
                true,
                None,
            )
            .clicked()
            {
                self.ask(
                    "Prepare the Windows runtime?",
                    "Use the verified Microsoft installer shipped with this game server. Windows may show its administrator approval. This does not change your game files or worlds.",
                    "Prepare runtime",
                    Action::PrepareGameRuntime,
                );
            }
            ui.hyperlink_to(
                "Microsoft runtime information",
                "https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist",
            );
        });
        ui.add_space(10.0);
    }
}

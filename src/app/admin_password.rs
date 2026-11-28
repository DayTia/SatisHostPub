use super::*;
use crate::app::claim::secret_input;
use crate::process::listeners::Endpoint;
use crate::worker::validate_password;
use zeroize::Zeroize;

#[derive(Default)]
pub(super) struct Draft {
    target: Option<Endpoint>,
    open: bool,
    current: Zeroizing<String>,
    new: Zeroizing<String>,
    repeat: Zeroizing<String>,
}

impl Hub {
    pub(super) fn passwords(
        &mut self,
        ui: &mut egui::Ui,
        v: &View,
        ready: bool,
        heading: Option<super::pages::settings_native::PaneHeading>,
    ) {
        use super::pages::settings_native::{Glyph, headed_panel, row};
        let target = if matches!(v.link, Link::Connected) {
            v.password_target
        } else {
            None
        };
        if self.admin_password.target != target {
            self.admin_password = Draft {
                target,
                ..Default::default()
            };
        }
        headed_panel(ui, "Server credentials", None, heading, |ui| {
            row(
                ui,
                Glyph::Key,
                "Administrator password",
                "Use this password to manage the server. It is not the password players use to join.",
                |ui| {
                    if target.is_none() {
                        if button(ui, true, "Open connection setup") {
                            self.settings_tab = SettingsTab::Connection;
                        }
                    } else if !self.admin_password.open
                        && button(ui, ready, "Change administrator password")
                    {
                        self.admin_password.open = true;
                    }
                },
            );
            let Some(target) = target else {
                muted(
                    ui,
                    "Start and connect to the server first. A new server asks you to set its administrator password on first connection.",
                );
                return;
            };
            if !self.admin_password.open {
                return;
            }
            let draft = &mut self.admin_password;
            let recent = v.has_recent_admin(target);
            if recent {
                draft.current.zeroize();
            } else {
                secret_input(
                    ui,
                    "admin-password-existing",
                    "Current administrator password",
                    &mut draft.current,
                );
            }
            secret_input(
                ui,
                "admin-password-replacement",
                "New administrator password",
                &mut draft.new,
            );
            secret_input(
                ui,
                "admin-password-confirm",
                "Repeat new administrator password",
                &mut draft.repeat,
            );
            let new_valid =
                !draft.new.trim().is_empty() && validate_password(&draft.new, 8).is_ok();
            let distinct = recent || *draft.new != *draft.current;
            let same = *draft.new == *draft.repeat;
            if !draft.repeat.is_empty() && !same {
                muted(ui, "The new passwords don't match.");
            } else if !draft.new.is_empty() && !distinct {
                muted(ui, "Choose a password different from the current one.");
            } else {
                muted(
                    ui,
                    "Use at least 8 characters. The game does not allow an empty administrator password.",
                );
            }
            let enabled = ready
                && (recent || validate_password(&draft.current, 1).is_ok())
                && new_valid
                && distinct
                && same;
            ui.horizontal_wrapped(|ui| {
                if primary(ui, enabled, "Review administrator password change") {
                    let current = (!recent).then(|| std::mem::take(&mut self.admin_password.current));
                    let new = std::mem::take(&mut self.admin_password.new);
                    self.admin_password = Draft { target: Some(target), ..Default::default() };
                    self.ask(
                        "Change administrator password?",
                        "The game will invalidate existing administrator and player sign-ins. Administrators need the new administrator password. Players keep using the separate player join password if one is set. Worlds are not reset.",
                        "Change password",
                        Action::ChangeAdminPassword { target, current, new },
                    );
                }
                if button(ui, true, "Cancel change") {
                    self.admin_password = Draft { target: Some(target), ..Default::default() };
                }
            });
        });
        ui.add_space(10.);
        self.join_password_panel(ui, v, ready);
    }
}

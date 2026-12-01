use super::{pages::updates_ui as ui_parts, *};
use crate::app_update::{CURRENT, State};
use std::sync::atomic::Ordering;
use ui_parts::{Tone, UpdateGlyph};

fn can_restart(v: &View, ready: bool) -> bool {
    ready && dashboard::stopped(v) && !v.booting && v.retry.is_none()
}

impl Hub {
    pub(super) fn application_updates(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        let installable = cfg!(all(windows, target_arch = "x86_64"))
            && crate::files::managed_root_for_data(&self.data_dir).is_some();
        let safe_to_restart = can_restart(v, ready);
        let state = &self.app_updater.state;
        let (label, tone, offered) = match state {
            State::Idle => ("Not checked", Tone::Neutral, None),
            State::Checking => ("Checking GitHub", Tone::Checking, None),
            State::Current => ("Up to date", Tone::Current, None),
            State::Available(offer) => ("Update available", Tone::Available, Some(offer)),
            State::Downloading(offer, _) => ("Downloading", Tone::Checking, Some(offer)),
            State::Staged(offer, _) => ("Ready to install", Tone::Available, Some(offer)),
            State::Failed(_) => ("Check failed", Tone::Failed, None),
            State::DownloadFailed(offer, _) => ("Download failed", Tone::Failed, Some(offer)),
        };
        let mut check = false;
        let mut download = false;
        ui_parts::panel(ui, 0., |ui, _| {
            ui_parts::status_head(
                ui,
                "SatisHost application",
                UpdateGlyph::Download,
                label,
                tone,
            );
            ui.add_space(12.);
            ui.columns(2, |cells| {
                cells[0].label(RichText::new("Installed version").color(MUTED));
                cells[0].label(display(CURRENT, 22.));
                cells[1].label(RichText::new("GitHub release").color(MUTED));
                cells[1].label(display(
                    offered.map_or(
                        if matches!(state, State::Current) {
                            "No newer version"
                        } else {
                            "-"
                        },
                        |offer| offer.version.as_str(),
                    ),
                    22.,
                ));
            });
            ui.add_space(12.);
            match state {
                State::Failed(msg) | State::DownloadFailed(_, msg) => {
                    muted(ui, msg);
                }
                State::Downloading(offer, progress) => {
                    let fetched = progress.load(Ordering::Relaxed);
                    let mib = 1024. * 1024.;
                    ui_parts::progress(
                        ui,
                        &format!(
                            "Downloading update ({:.1} / {:.1} MiB)",
                            fetched as f64 / mib,
                            offer.size as f64 / mib
                        ),
                        (offer.size > 0).then(|| {
                            (100. * fetched as f64 / offer.size as f64).min(100.) as f32
                        }),
                        self.reduced_motion,
                    );
                }
                State::Staged(_, _) => {
                    muted(
                        ui,
                        "Setup will restart SatisHost. Worlds, mods and SteamCMD stay in place.",
                    );
                }
                _ => {
                    muted(
                        ui,
                        "Stable releases from GitHub. Downloads and installs never start on their own.",
                    );
                }
            }
            if offered.is_some() && !dashboard::stopped(v) {
                ui.label(
                    RichText::new("The server is running. Stop it before installing the update.")
                        .color(ORANGE),
                );
            } else if offered.is_some() && !safe_to_restart {
                muted(
                    ui,
                    "Finish server maintenance before installing the update.",
                );
            }
            if !installable {
                muted(
                    ui,
                    "Automatic installation is available for the Windows x64 copy installed with Setup.",
                );
            }
            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                check = ui_parts::action(
                    ui,
                    "Check for updates",
                    None,
                    130.,
                    self.app_updater.enabled()
                        && !matches!(
                            state,
                            State::Checking | State::Downloading(_, _) | State::Staged(_, _)
                        ),
                    false,
                    None,
                )
                .clicked();
                if matches!(state, State::Available(_) | State::DownloadFailed(_, _)) {
                    download = ui_parts::action(
                        ui,
                        "Download update",
                        Some(UpdateGlyph::Download),
                        156.,
                        installable,
                        true,
                        None,
                    )
                    .clicked();
                }
                if matches!(state, State::Staged(_, _))
                    && ui_parts::action(
                        ui,
                        "Install and restart",
                        None,
                        165.,
                        safe_to_restart && installable,
                        true,
                        None,
                    )
                    .clicked()
                {
                    self.app_update_confirm = true;
                    self.app_update_error = None;
                }
            });
            if let Some(error) = &self.app_update_error {
                ui.label(RichText::new(error).color(ORANGE));
            }
        });
        if check {
            self.app_updater.check_now();
        }
        if download {
            self.app_updater.download();
        }
    }

    pub(super) fn application_update_dialog(&mut self, ctx: &egui::Context, v: &View, ready: bool) {
        if !self.app_update_confirm {
            return;
        }
        let safe_to_restart = can_restart(v, ready) && self.pending.is_none();
        let mut accept = false;
        let mut cancel = false;
        let dialog = egui::Modal::new(egui::Id::new("satishost-app-update-confirm")).show(ctx, |ui| {
            ui.set_max_width(375.);
            ui.heading("Restart SatisHost to update?");
            muted(ui, "SatisHost will close completely. Setup will install the new version, then reopen the app. The game server and saved worlds will not be changed.");
            ui.add_space(10.);
            if !safe_to_restart {
                muted(ui, "The server must be stopped and maintenance must be finished.");
            }
            ui.horizontal_wrapped(|ui| {
                cancel = ui_parts::action(ui, "Cancel", None, 95., true, false, None).clicked();
                accept = ui_parts::action(ui, "Update and restart", None, 165., safe_to_restart, true, None).clicked();
            });
        });
        if cancel || dialog.should_close() {
            self.app_update_confirm = false;
        } else if accept && safe_to_restart {
            self.app_update_confirm = false;
            #[cfg(windows)]
            match self.app_updater.install() {
                Ok(()) => {
                    self.close_approved = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(err) => self.app_update_error = Some(format!("{err:#}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn update_restart_requires_stopped_server_and_idle_worker() {
        let mut v = View::default();
        assert!(can_restart(&v, true));
        assert!(!can_restart(&v, false));
        v.owned = true;
        assert!(!can_restart(&v, true));
        v.owned = false;
        v.port_taken = true;
        assert!(!can_restart(&v, true));
        v.port_taken = false;
        v.retry = Some(5);
        assert!(!can_restart(&v, true));
    }
}

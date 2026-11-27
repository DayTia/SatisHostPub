use super::*;

impl Hub {
    pub(super) fn server_name_card(&mut self, ui: &mut egui::Ui, view: &View, ready: bool) {
        dashboard::card(ui, |ui| {
            ui.label(display("Server name", 17.0));
            muted(
                ui,
                "Shown to players in Satisfactory's Server Manager. Does not rename your world or saves.",
            );
            let target = view.password_target;
            let editable = ready && matches!(view.link, Link::Connected) && target.is_some();
            let id =
                ui.make_persistent_id(("server-rename", &view.config.server, view.config.port));
            let mut name = ui
                .data(|data| data.get_temp::<String>(id))
                .unwrap_or_default();
            ui.add_enabled_ui(editable, |ui| {
                ui.add_sized(
                    [ui.available_width().min(340.0), 32.0],
                    egui::TextEdit::singleline(&mut name)
                        .char_limit(64)
                        .hint_text("Enter the new name"),
                );
            });
            let normalized = files::server_display_name(&name);
            if let Some(target) = target
                && primary(ui, editable && normalized.is_ok(), "Review new name")
                && let Ok(name) = normalized
            {
                self.ask(
                    "Rename this server?",
                    format!("Players will see {name} in Satisfactory. This does not change the address, passwords or saved worlds."),
                    "Rename server",
                    Action::RenameServer { target, name: name.to_owned() },
                );
            }
            if !editable {
                muted(ui, "Start the server and connect as admin to rename it.");
            }
            ui.data_mut(|data| data.insert_temp(id, name));
        });
    }
}

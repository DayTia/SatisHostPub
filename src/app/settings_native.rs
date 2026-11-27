use super::*;

#[path = "settings_motion.rs"]
pub(in crate::app) mod motion;

pub(in crate::app) const WIDE: f32 = 752.;

// Approved 5×5 graphite icon atlas. Each 48 px cell includes transparent
// gutters so adjacent sprites cannot bleed with fractional DPI scaling.
#[derive(Clone, Copy)]
pub(in crate::app) enum Glyph {
    Performance = 0,
    Saves = 1,
    Rules = 2,
    Access = 3,
    Connection = 4,
    Passwords = 5,
    Paths = 6,
    Maintenance = 7,
    Display = 8,
    Meter = 9,
    Players = 10,
    Network = 11,
    Chart = 12,
    Clock = 13,
    Pause = 14,
    Seasonal = 15,
    Weather = 16,
    Shield = 17,
    Globe = 19,
    Key = 20,
    Restart = 21,
    Updates = 22,
    Port = 23,
    Storage = 24,
}

#[derive(Clone, Copy)]
pub(in crate::app) struct PaneHeading {
    title: &'static str,
    subtitle: &'static str,
    bandwidth: Option<bool>,
}

impl PaneHeading {
    pub(in crate::app) fn new(tab: SettingsTab, nested: bool) -> Self {
        let (title, subtitle, _) = metadata(tab);
        let (title, subtitle) = if nested {
            (
                "Network tuning",
                "Set bandwidth and connection timeouts independently of the game's network preset.",
            )
        } else {
            (title, subtitle)
        };
        Self {
            title,
            subtitle,
            bandwidth: (tab == SettingsTab::Performance).then_some(nested),
        }
    }

    pub(in crate::app) fn show(self, ui: &mut Ui, wide: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.label(display(self.title, if wide { 25. } else { 22. }));
            if let Some(nested) = self.bandwidth {
                let name = if nested {
                    "Back to Performance"
                } else {
                    "Network tuning"
                };
                let action = |ui: &mut Ui| {
                    if segment_enabled(ui, name, None, true).clicked() {
                        ui.ctx().data_mut(|data| {
                            data.insert_temp(egui::Id::new(ID_BANDWIDTH), !nested)
                        });
                    }
                };
                if ui.available_width() > 165. {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), action);
                } else {
                    action(ui);
                }
            }
        });
        if wide || ui.clip_rect().height() > 430. {
            ui.label(RichText::new(self.subtitle).size(14.).color(MUTED));
        }
    }
}

fn texture(ctx: &egui::Context) -> egui::TextureHandle {
    let id = egui::Id::new("settings-icons-graphite");
    if let Some(tex) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return tex;
    }
    let img = image::load_from_memory(include_bytes!("../../assets/settings/glyphs.png"))
        .expect("embedded settings sprite atlas")
        .to_rgba8();
    let tex = ctx.load_texture(
        "settings-icons-graphite",
        egui::ColorImage::from_rgba_unmultiplied([240, 240], img.as_raw()),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

impl Glyph {
    pub(in crate::app) fn paint(self, p: &egui::Painter, center: egui::Pos2, scale: f32) {
        let index = self as usize;
        let tex = texture(p.ctx());
        let uv = egui::pos2((index % 5) as f32 / 5., (index / 5) as f32 / 5.);
        p.image(
            tex.id(),
            egui::Rect::from_center_size(center, Vec2::splat(scale)),
            egui::Rect::from_min_size(uv, Vec2::splat(0.2)),
            Color32::WHITE,
        );
    }
}

/// Align icon pixels with the visible ink of the first title line, not
/// with the advance box (whose ascender/descender padding varies by font).
pub(in crate::app) fn first_line_ink_y(galley: &egui::Galley) -> f32 {
    galley.rows.first().map_or(galley.rect.center().y, |row| {
        let ink = row.visuals.mesh_bounds;
        if ink.is_positive() {
            ink.center().y
        } else {
            row.rect.center().y
        }
    })
}

pub(super) fn metadata(tab: SettingsTab) -> (&'static str, &'static str, Glyph) {
    match tab {
        SettingsTab::Performance => (
            "Performance",
            "Startup limits for simulation and player connections.",
            Glyph::Performance,
        ),
        SettingsTab::Saves => (
            "Save files",
            "Control when the server saves its world and how many copies it keeps.",
            Glyph::Saves,
        ),
        SettingsTab::Live => (
            "Game rules",
            "Choose how your world behaves and what the game reports.",
            Glyph::Rules,
        ),
        SettingsTab::PlayerAccess => (
            "Player access",
            "Choose who can reach and join your server.",
            Glyph::Access,
        ),
        SettingsTab::Connection => (
            "Connection",
            "Manage the private connection between SatisHost and your server.",
            Glyph::Connection,
        ),
        SettingsTab::Passwords => (
            "Passwords",
            "Keep the administrator and player passwords separate.",
            Glyph::Passwords,
        ),
        SettingsTab::Launch => (
            "Paths & launch",
            "Manage where files live and how the server starts.",
            Glyph::Paths,
        ),
        SettingsTab::Maintenance => (
            "Maintenance",
            "Control restart and update behavior.",
            Glyph::Maintenance,
        ),
        SettingsTab::Display => (
            "Display",
            "Tailor the SatisHost window and controls.",
            Glyph::Display,
        ),
    }
}

pub(super) fn navigation(ui: &mut Ui, tab: SettingsTab, settled: bool) -> (egui::Rect, bool) {
    let (label, _, glyph) = metadata(tab);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            settled,
            label,
        )
    });
    let selected = controls::eased(ui.ctx(), response.id.with("selection"), settled);
    let hover = controls::eased(
        ui.ctx(),
        response.id.with("hover"),
        response.hovered() || response.has_focus(),
    );
    let pressed = controls::eased(
        ui.ctx(),
        response.id.with("press"),
        response.is_pointer_button_down_on(),
    );
    let p = ui.painter_at(rect);
    // The continuous track is painted behind all rows. Hover and press are overlays,
    // not nine independent selection backgrounds that blink during a long jump.
    p.rect_filled(rect, 8., TEXT.gamma_multiply(hover * 0.075));
    p.rect_filled(rect, 8., BASE.gamma_multiply(pressed * 0.20));
    let ink = TEXT.lerp_to_gamma(ORANGE, selected);
    let title = p.layout_no_wrap(
        label.to_owned(),
        // Selection is conveyed by the shared track and ink color. Keeping the
        // same font avoids a baseline/width hop when a row becomes active.
        FontId::new(14., heading_font()),
        ink,
    );
    let title_pos = rect.left_center() + egui::vec2(45., -title.size().y * 0.5);
    glyph.paint(
        &p,
        egui::pos2(rect.left() + 24., title_pos.y + first_line_ink_y(&title)),
        22.,
    );
    p.galley(title_pos, title, ink);
    let clicked = response.clicked();
    if clicked {
        response.request_focus();
    }
    (rect, clicked)
}

pub(in crate::app) fn panel<R>(
    ui: &mut Ui,
    title: &str,
    tag: Option<&str>,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    headed_panel(ui, title, tag, None, body)
}

pub(in crate::app) fn headed_panel<R>(
    ui: &mut Ui,
    title: &str,
    tag: Option<&str>,
    heading: Option<PaneHeading>,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    Frame::new()
        .fill(STEEL)
        .corner_radius(14)
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(heading) = heading {
                heading.show(ui, true);
                ui.add_space(11.);
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(display(title, 17.));
                if let Some(tag) = tag {
                    if ui.available_width() >= 165. {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            badge(ui, tag)
                        });
                    } else {
                        badge(ui, tag);
                    }
                }
            });
            ui.add_space(10.);
            body(ui)
        })
        .inner
}

fn badge(ui: &mut Ui, label: &str) {
    Frame::new()
        .fill(Color32::from_gray(43))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(11, 5))
        .show(ui, |ui| ui.label(display(label, 11.).color(MUTED)));
}

/// Two aligned columns when there is enough space. At small scales, keep the
/// label and detail readable and move the live controls below them.
pub(in crate::app) fn row<R>(
    ui: &mut Ui,
    icon: Glyph,
    label: &str,
    help: &str,
    controls: impl FnOnce(&mut Ui) -> R,
) -> R {
    let label_and_icon = |ui: &mut Ui| {
        ui.horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(20., 20.), egui::Sense::hover());
            let label_y = ui
                .vertical(|ui| {
                    let title = egui::WidgetText::from(display(label, 14.)).into_galley(
                        ui,
                        Some(egui::TextWrapMode::Wrap),
                        ui.available_width(),
                        egui::TextStyle::Body,
                    );
                    let offset = first_line_ink_y(&title);
                    let y = ui.label(title).rect.top() + offset;
                    if !help.is_empty() {
                        ui.label(RichText::new(help).size(12.).color(MUTED));
                    }
                    y
                })
                .inner;
            icon.paint(ui.painter(), egui::pos2(rect.center().x, label_y), 22.);
        });
    };
    if ui.available_width() >= 600. {
        ui.horizontal_top(|ui| {
            let total = ui.available_width();
            let controls_width = (total * 0.51).clamp(344., 418.);
            let width = total - controls_width - ui.spacing().item_spacing.x;
            ui.allocate_ui_with_layout(
                egui::vec2(width, 42.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(width);
                    label_and_icon(ui);
                },
            );
            ui.allocate_ui_with_layout(
                egui::vec2(controls_width, 32.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(controls_width);
                    controls(ui)
                },
            )
            .inner
        })
        .inner
    } else {
        label_and_icon(ui);
        ui.add_space(2.);
        controls(ui)
    }
}

pub(in crate::app) fn divider(ui: &mut Ui) {
    ui.add_space(4.);
    ui.separator();
    ui.add_space(4.);
}

/// Render actual tinted button surfaces in Settings rather than text
/// against an identically colored card. Rect size is stable as state changes.
pub(in crate::app) fn segment(ui: &mut Ui, label: &str, selected: bool) -> egui::Response {
    segment_enabled(ui, label, Some(selected), true)
}

fn segment_enabled(ui: &mut Ui, label: &str, selection: Option<bool>, enabled: bool) -> egui::Response {
    let max_width = ui.max_rect().width().min(ui.clip_rect().width()).max(26.);
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        FontId::new(14., heading_font()),
        TEXT,
    );
    job.wrap.max_width = max_width - 20.;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts(|font| font.layout_job(job));
    let width = (galley.size().x + 24.).max(58.).min(max_width);
    let enabled = enabled && ui.is_enabled();
    // Block input and report the disabled semantic state without recursively
    // dimming the painter. The configured value must remain readable.
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 32.), sense);
    if !enabled && response.has_focus() {
        response.surrender_focus();
    }
    let selected_t = controls::eased(ui.ctx(), response.id.with("selected"), selection == Some(true));
    let hover = controls::eased(
        ui.ctx(),
        response.id.with("hover"),
        enabled && response.hovered(),
    );
    let press = controls::eased(
        ui.ctx(),
        response.id.with("press"),
        enabled && response.is_pointer_button_down_on(),
    );
    let focus = controls::eased(
        ui.ctx(),
        response.id.with("focus"),
        enabled && response.has_focus(),
    );

    let neutral = if enabled {
        Color32::from_gray(58)
    } else {
        Color32::from_gray(51)
    };
    let active = if enabled {
        Color32::from_rgb(100, 65, 33)
    } else {
        Color32::from_rgb(79, 59, 40)
    };
    let fill = neutral
        .lerp_to_gamma(active, selected_t)
        .lerp_to_gamma(TEXT, hover * 0.14)
        .lerp_to_gamma(BASE, press * 0.24);
    let ink = if enabled {
        TEXT.lerp_to_gamma(ORANGE, selected_t)
    } else {
        MUTED.lerp_to_gamma(ORANGE, selected_t * 0.5)
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8., fill);
    if focus > 0. {
        painter.rect_stroke(
            rect.shrink(1.0),
            7.,
            Stroke::new(1.5_f32, ORANGE.gamma_multiply(focus)),
            egui::StrokeKind::Inside,
        );
    }
    let elided = galley.elided;
    let pos = rect.center() - egui::vec2(galley.size().x * 0.5, first_line_ink_y(&galley));
    painter.galley_with_override_text_color(pos, galley, ink);
    response.widget_info(|| match selection {
        Some(selected) => egui::WidgetInfo::selected(egui::WidgetType::RadioButton, enabled, selected, label),
        None => egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label),
    });
    if enabled && response.clicked() {
        response.request_focus();
    }
    if elided {
        response.on_hover_text(label)
    } else {
        response
    }
}

pub(in crate::app) fn segments<T: Clone + PartialEq>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    options: &[(T, &str)],
) {
    segments_enabled(ui, id, value, options, true);
}

pub(in crate::app) fn segments_enabled<T: Clone + PartialEq>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    options: &[(T, &str)],
    enabled: bool,
) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(7., 6.);
        controls::choice_group(ui, id, value, options, |ui, label, selected| {
            segment_enabled(ui, label, Some(selected), enabled)
        });
    });
}

pub(in crate::app) fn toggle(ui: &mut Ui, value: &mut bool, label: &str) -> bool {
    let response = segment(ui, if *value { "On" } else { "Off" }, *value).on_hover_text(label);
    let changed = response.clicked();
    if changed {
        *value = !*value;
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *value, label)
    });
    changed
}

pub(in crate::app) const ID_BANDWIDTH: &str = "settings-native-bandwidth-page";

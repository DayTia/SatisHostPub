use super::*;

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Check,
    Wait,
    Warning,
    Error,
    Info,
    Exit,
}

impl Icon {
    pub fn show(self, ui: &mut egui::Ui, color: Color32, size: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
        let stroke = Stroke::new(1.6_f32, color);
        let path = |points: &[(f32, f32)]| {
            let points = points
                .iter()
                .map(|&(x, y)| rect.min + Vec2::new(x, y) * size / 20.0)
                .collect();
            ui.painter().add(egui::Shape::line(points, stroke));
        };
        match self {
            Self::Check => path(&[(3., 10.), (8., 15.), (17., 5.)]),
            Self::Wait => {
                path(&[(3., 3.), (17., 3.), (5., 17.), (15., 17.), (4., 3.)]);
            }
            Self::Warning => {
                path(&[(10., 2.), (19., 17.), (1., 17.), (10., 2.)]);
                path(&[(10., 7.), (10., 11.)]);
                path(&[(9., 14.), (11., 14.)]);
            }
            Self::Error => {
                path(&[
                    (6., 2.),
                    (14., 2.),
                    (18., 6.),
                    (18., 14.),
                    (14., 18.),
                    (6., 18.),
                    (2., 14.),
                    (2., 6.),
                    (6., 2.),
                ]);
                path(&[(7., 7.), (13., 13.)]);
                path(&[(13., 7.), (7., 13.)]);
            }
            Self::Info => {
                path(&[
                    (3., 3.),
                    (17., 3.),
                    (17., 16.),
                    (8., 16.),
                    (3., 19.),
                    (3., 3.),
                ]);
                path(&[(6., 7.), (14., 7.)]);
                path(&[(6., 11.), (12., 11.)]);
            }
            Self::Exit => {
                path(&[(10., 3.), (3., 3.), (3., 17.), (10., 17.)]);
                path(&[(7., 10.), (18., 10.), (14., 6.)]);
                path(&[(18., 10.), (14., 14.)]);
            }
        }
    }
}

pub(super) fn eased(ctx: &egui::Context, id: egui::Id, active: bool) -> f32 {
    let time = ctx.style().animation_time;
    if time == 0.0 {
        return if active { 1.0 } else { 0.0 };
    }
    ctx.animate_bool_with_time_and_easing(id, active, time, |t| t * t * (3.0 - 2.0 * t))
}

pub(super) fn surface(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    accent: bool,
    selected: Option<bool>,
) -> egui::Response {
    sized_surface(ui, label, enabled, accent, selected, 0.0)
}

pub(super) fn sized_surface(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    accent: bool,
    selected: Option<bool>,
    min_width: f32,
) -> egui::Response {
    surface_positioned(ui, label, enabled, accent, selected, min_width, 0.)
}

/// Optical correction for a compact action beside an independently laid out
/// heading. Move the entire interactive surface without growing its row.
pub(super) fn header_surface(ui: &mut egui::Ui, label: &str) -> egui::Response {
    surface_positioned(ui, label, true, false, None, 0., 2.)
}

fn surface_positioned(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    accent: bool,
    selected: Option<bool>,
    min_width: f32,
    top_offset: f32,
) -> egui::Response {
    let space = if min_width > 0.0 {
        ui.available_width()
    } else {
        ui.max_rect().width()
    };
    let max_width = space.min(ui.clip_rect().width()).max(28.0);
    ui.add_enabled_ui(enabled, |ui| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.into(),
            FontId::proportional(14.0),
            TEXT,
        );
        job.wrap.max_width = max_width - 22.0;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = ui.fonts(|fonts| fonts.layout_job(job));
        let elided = galley.elided;
        let width = (galley.size().x + 22.0)
            .max(min_width.max(if accent { 106.0 } else { 28.0 }))
            .min(max_width);
        let size = egui::vec2(width, 30.);
        let (rect, r) = if top_offset == 0. {
            ui.allocate_exact_size(size, egui::Sense::click())
        } else {
            let (id, rect) = ui.allocate_space(size);
            let rect = rect.translate(egui::vec2(0., top_offset));
            (rect, ui.interact(rect, id, egui::Sense::click()))
        };
        let active = ui.is_enabled();
        r.widget_info(|| match selected {
            Some(value) => {
                egui::WidgetInfo::selected(egui::WidgetType::RadioButton, active, value, label)
            }
            None => egui::WidgetInfo::labeled(egui::WidgetType::Button, active, label),
        });
        let selected_amount = eased(ui.ctx(), r.id.with("selection"), selected == Some(true));
        let hover = eased(ui.ctx(), r.id.with("hover"), r.hovered() && active);
        let mut fill = if accent && active {
            ORANGE
        } else {
            STEEL.lerp_to_gamma(Color32::from_rgb(91, 59, 34), selected_amount)
        };
        fill = fill.lerp_to_gamma(if accent { TEXT } else { BLUE }, hover * 0.18);
        let press = eased(
            ui.ctx(),
            r.id.with("press"),
            r.is_pointer_button_down_on() && active,
        );
        fill = fill.lerp_to_gamma(
            if accent {
                Color32::from_rgb(223, 139, 65)
            } else {
                Color32::from_rgb(78, 89, 98)
            },
            press,
        );
        if r.has_focus() && active {
            fill = fill.lerp_to_gamma(BLUE, if accent { 0.19 } else { 0.25 });
        }
        ui.painter().rect_filled(rect, 8.0, fill);
        let ink = if active && accent { BASE } else { TEXT };
        ui.painter().galley_with_override_text_color(
            rect.center() - galley.size() * 0.5,
            galley,
            ink,
        );

        if r.clicked() {
            r.request_focus();
        }
        if elided { r.on_hover_text(label) } else { r }
    })
    .inner
}

/// A full-surface finite choice. Tab or arrows move focus. Enter/Space commit.
pub(super) fn choices<T: Clone + PartialEq>(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut T,
    options: &[(T, &str)],
) {
    choice_group(ui, id, value, options, |ui, label, selected| {
        surface(ui, label, true, false, Some(selected))
    });
}

pub(super) fn choice_group<T: Clone + PartialEq>(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut T,
    options: &[(T, &str)],
    mut paint: impl FnMut(&mut egui::Ui, &str, bool) -> egui::Response,
) {
    ui.push_id(id, |ui| {
        ui.horizontal_wrapped(|ui| {
            let mut buttons = Vec::with_capacity(options.len());
            for (key, label) in options {
                let r = paint(ui, label, value == key);
                if r.clicked() {
                    *value = key.clone();
                }
                buttons.push(r);
            }
            if let Some(i) = buttons.iter().position(|r| r.has_focus()) {
                ui.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        buttons[i].id,
                        egui::EventFilter {
                            horizontal_arrows: true,
                            ..Default::default()
                        },
                    )
                });
                let delta = ui.input_mut(|input| {
                    if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) {
                        1
                    } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
                        -1
                    } else {
                        0
                    }
                });
                if delta != 0 {
                    let next = (i as isize + delta).rem_euclid(buttons.len() as isize) as usize;
                    buttons[next].request_focus();
                }
            }
        });
    });
}

pub(super) fn disclosure(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    title: &str,
    initially_open: bool,
    contents: impl FnOnce(&mut egui::Ui),
) {
    let id = ui.make_persistent_id(("content-panel", id));
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        id,
        initially_open,
    );
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::CollapsingHeader,
            true,
            state.is_open(),
            title,
        )
    });
    if response.clicked() {
        response.request_focus();
        state.toggle(ui);
    }
    let hover = eased(
        ui.ctx(),
        id.with("panel-hover"),
        response.hovered() || response.has_focus(),
    );
    let open = eased(ui.ctx(), id.with("panel-open"), state.is_open());
    let fill = WELL
        .lerp_to_gamma(STEEL, open * 0.65)
        .lerp_to_gamma(BLUE, hover * 0.17);
    ui.painter().rect_filled(rect, 9.0, fill);
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.into(),
        FontId::new(14.0, heading_font()),
        TEXT,
    );
    job.wrap.max_width = (rect.width() - 70.0).max(24.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let label = ui.fonts(|fonts| fonts.layout_job(job));
    let label_pos = rect.left_center() + egui::vec2(13.0, -label.size().y / 2.0);
    ui.painter_at(rect).galley(label_pos, label, TEXT);
    ui.painter_at(rect).text(
        rect.right_center() - egui::vec2(13.0, 0.0),
        egui::Align2::RIGHT_CENTER,
        if state.is_open() { "Hide" } else { "Show" },
        FontId::proportional(12.0),
        MUTED.lerp_to_gamma(TEXT, hover),
    );
    state.show_body_unindented(ui, |ui| {
        Frame::new()
            .fill(WELL)
            .corner_radius(9)
            .inner_margin(Margin::symmetric(13, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                contents(ui);
            });
    });
}

/// A keyboard-operable, fixed-size switch. Its thumb moves within its track; text never moves.
pub(super) fn toggle(ui: &mut egui::Ui, value: &mut bool, label: &str) -> egui::Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let w = ui.available_width().max(28.);
    let max = ui.max_rect().width().min(ui.clip_rect().width()).max(38.);
    let wrap = if ui.layout().main_dir() == egui::Direction::TopDown {
        w
    } else {
        max
    };
    let text = ui.fonts(|f| f.layout(label.to_owned(), font, TEXT, (wrap - 44.).max(35.)));
    let (rect, mut r) = ui.allocate_exact_size(
        egui::vec2(
            (43. + text.size().x).min(wrap),
            (text.size().y + 7.).max(26.),
        ),
        egui::Sense::click(),
    );
    if r.clicked() {
        *value = !*value;
        r.request_focus();
        r.mark_changed();
    }
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *value, label)
    });
    let active = eased(ui.ctx(), r.id.with("switch"), *value);
    let hover = eased(
        ui.ctx(),
        r.id.with("switch-hover"),
        r.hovered() || r.has_focus(),
    );
    let track = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 17., rect.center().y),
        egui::vec2(34., 18.),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(
        track,
        9.,
        LINE.lerp_to_gamma(ORANGE, active)
            .lerp_to_gamma(BLUE, 0.15 * hover),
    );
    p.circle_filled(
        egui::pos2(track.left() + 9. + 16. * active, track.center().y),
        6.,
        TEXT.lerp_to_gamma(BASE, active),
    );
    p.galley_with_override_text_color(
        egui::pos2(rect.left() + 43., rect.center().y - text.size().y / 2.),
        text,
        if ui.is_enabled() { TEXT } else { MUTED },
    );
    r
}

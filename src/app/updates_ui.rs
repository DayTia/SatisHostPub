//! Native surfaces for the approved graphite Updates and SteamCMD screens.
use super::*;
use egui::{Align, Layout, Response, Sense, Ui};
#[cfg(test)]
use egui::Rect;

macro_rules! update_glyphs {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub(in crate::app) enum UpdateGlyph { $($variant),+ }
        impl UpdateGlyph {
            fn source(self) -> (&'static str, &'static [u8]) {
                match self {
                    $(Self::$variant => (concat!("satis-update-", $name),
                        include_bytes!(concat!("../../assets/dashboard/updates_", $name, ".png")))),+
                }
            }
        }
    };
}

update_glyphs!(
    Download => "download", Wrench => "wrench", Server => "server",
    Channel => "channel", Snapshots => "snapshots", Backup => "backup", Log => "log",
    Available => "available", Checking => "checking", Current => "current", Failed => "error"
);

impl UpdateGlyph {
    fn paint(self, p: &egui::Painter, center: egui::Pos2, side: f32, alpha: u8) {
        let (name, bytes) = self.source();
        dashboard_art::Sprite::load(p.ctx(), egui::Id::new(name), name, bytes)
            .paint(p, center, side, alpha);
    }
}

const PANEL: Color32 = Color32::from_gray(36);
const WELL_BG: Color32 = Color32::from_gray(44);
const CONTROL: Color32 = Color32::from_gray(52);
const ACCENT_BG: Color32 = Color32::from_rgb(73, 50, 30);
const ACCENT_INK: Color32 = Color32::from_rgb(255, 173, 85);
const SUB: Color32 = Color32::from_rgb(176, 175, 173);

#[derive(Clone, Copy)]
pub(super) enum Tone {
    Neutral,
    Available,
    Checking,
    Current,
    Failed,
}

impl Tone {
    fn visual(self) -> (Option<UpdateGlyph>, Color32, Color32) {
        match self {
            Self::Neutral => (None, WELL_BG, SUB),
            Self::Available => (Some(UpdateGlyph::Available), ACCENT_BG, ACCENT_INK),
            Self::Checking => (
                Some(UpdateGlyph::Checking),
                Color32::from_rgb(38, 50, 61),
                Color32::from_rgb(162, 201, 236),
            ),
            Self::Current => (
                Some(UpdateGlyph::Current),
                Color32::from_rgb(38, 58, 48),
                Color32::from_rgb(157, 217, 185),
            ),
            Self::Failed => (
                Some(UpdateGlyph::Failed),
                Color32::from_rgb(59, 40, 44),
                Color32::from_rgb(255, 179, 187),
            ),
        }
    }
}

pub(super) fn badge(ui: &mut Ui, text: &str, tone: Tone) {
    let (glyph, fill, ink) = tone.visual();
    let font = FontId::new(12., heading_font());
    let parsed = ui.painter().layout_no_wrap(text.into(), font.clone(), ink);
    let width = match (text, glyph.is_some()) {
        ("Verified", _) => 133.0_f32,
        (_, true) => 159.,
        (_, false) => 80.,
    };
    let label_width = parsed.size().x + if glyph.is_some() { 42. } else { 3. };
    Frame::new()
        .fill(fill)
        .corner_radius(7)
        .inner_margin(Margin::symmetric(9, 5))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(label_width.max(width).min(ui.available_width()), 23.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    if let Some(glyph) = glyph {
                        let (slot, _) = ui.allocate_exact_size(Vec2::splat(23.), Sense::hover());
                        let label =
                            ui.add(egui::Label::new(display(text, 12.).color(ink)).truncate());
                        let axis = label.rect.center().y
                            + dashboard_art::optical_offset(ui.painter(), font);
                        glyph.paint(ui.painter(), egui::pos2(slot.center().x, axis), 21., 255);
                    } else {
                        ui.add(egui::Label::new(display(text, 12.).color(ink)).truncate());
                    }
                },
            );
        });
}

pub(super) fn heading(ui: &mut Ui, title: &str, glyph: Option<UpdateGlyph>) {
    if let Some(glyph) = glyph {
        dashboard_art::labelled_icon(
            ui,
            18.,
            FontId::new(16., heading_font()),
            title,
            TEXT,
            |ui, center| {
                glyph.paint(ui.painter(), center, 18., 255);
            },
        );
    } else {
        ui.add(egui::Label::new(display(title, 16.)).wrap());
    }
}

pub(super) fn status_head(ui: &mut Ui, title: &str, glyph: UpdateGlyph, label: &str, tone: Tone) {
    if ui.available_width() >= 350. {
        ui.horizontal(|ui| {
            heading(ui, title, Some(glyph));
            right(ui, 34., |ui| badge(ui, label, tone));
        });
    } else {
        heading(ui, title, Some(glyph));
        badge(ui, label, tone);
    }
}

pub(super) fn right<R>(ui: &mut Ui, height: f32, contents: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_size_before_wrap().x.max(0.), height),
        Layout::right_to_left(Align::Center),
        contents,
    )
    .inner
}

pub(super) fn panel(ui: &mut Ui, min_height: f32, contents: impl FnOnce(&mut Ui, f32)) {
    let x = if ui.available_width() >= 400. { 22 } else { 16 };
    Frame::new()
        .fill(PANEL)
        .corner_radius(14)
        .inner_margin(Margin::symmetric(x, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let top = ui.cursor().top();
            contents(ui, top);
            space_to(ui, top, (min_height - 32.).max(0.));
        });
}

pub(super) fn space_to(ui: &mut Ui, top: f32, relative: f32) {
    ui.add_space((top + relative - ui.cursor().top()).max(0.));
}

/// When space is limited, stack cards instead of reducing the string and
/// action area or introducing a horizontal scrollbar.
pub(super) fn row<S>(
    ui: &mut Ui,
    state: &mut S,
    left: impl FnOnce(&mut S, &mut Ui, bool),
    right: impl FnOnce(&mut S, &mut Ui, bool),
) {
    let width = ui.available_width();
    if width < 740. {
        left(state, ui, false);
        ui.add_space(12.);
        right(state, ui, false);
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 16.;
        let left_width = ((width - 16.) * 0.667).round();
        ui.allocate_ui_with_layout(
            Vec2::new(left_width, 0.),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(left_width);
                left(state, ui, true);
            },
        );
        let remainder = ui.available_width();
        ui.allocate_ui_with_layout(
            Vec2::new(remainder, 0.),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(remainder);
                right(state, ui, true);
            },
        );
    });
}

pub(super) fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0_f32, Color32::from_gray(65)),
    );
}

pub(super) fn field(ui: &mut Ui, value: &str) {
    Frame::new()
        .fill(WELL_BG)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(14, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(value).size(14.).color(TEXT)).truncate())
                .on_hover_text(value);
        });
}

pub(super) fn action(
    ui: &mut Ui,
    title: &str,
    glyph: Option<UpdateGlyph>,
    min_width: f32,
    enabled: bool,
    accent: bool,
    selected: Option<bool>,
) -> Response {
    let available = ui.available_width().min(ui.clip_rect().width()).max(24.);
    let painter = ui.painter().clone();
    ui.add_enabled_ui(enabled, |ui| {
        let icon_width = if glyph.is_some() { 23. } else { 0. };
        let mut job = egui::text::LayoutJob::simple_singleline(
            title.into(),
            FontId::new(13., heading_font()),
            TEXT,
        );
        job.wrap.max_width = (available - 22. - icon_width).max(12.);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let text = ui.fonts(|fonts| fonts.layout_job(job));
        let width = (text.size().x + 22. + icon_width)
            .max(min_width)
            .min(available);
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 34.), Sense::click());
        let active = ui.is_enabled();
        response.widget_info(|| match selected {
            Some(set) => {
                egui::WidgetInfo::selected(egui::WidgetType::RadioButton, active, set, title)
            }
            None => egui::WidgetInfo::labeled(egui::WidgetType::Button, active, title),
        });
        let chosen = match selected {
            Some(set) => eased(ui.ctx(), response.id.with("selected"), set),
            None => {
                if accent {
                    1.
                } else {
                    0.
                }
            }
        };
        let hover = eased(
            ui.ctx(),
            response.id.with("hover"),
            active && (response.hovered() || response.has_focus()),
        );
        let push = eased(
            ui.ctx(),
            response.id.with("press"),
            active && response.is_pointer_button_down_on(),
        );
        let fill = if active {
            CONTROL
                .lerp_to_gamma(ACCENT_BG, chosen)
                .lerp_to_gamma(TEXT, hover * 0.10)
                .lerp_to_gamma(BASE, push * 0.25)
        } else {
            WELL_BG
        };
        let ink = if active {
            TEXT.lerp_to_gamma(ACCENT_INK, chosen)
        } else {
            MUTED.gamma_multiply(0.76)
        };
        let painter = painter.with_clip_rect(rect);
        painter.rect_filled(rect, 8., fill);
        let label_width = text.size().x;
        let content_x = rect.center().x - (label_width + icon_width) * 0.5;
        if let Some(glyph) = glyph {
            let y = rect.center().y + dashboard_art::optical_for_galley(&painter, &text);
            glyph.paint(
                &painter,
                egui::pos2(content_x + 8., y),
                16.,
                if active { 255 } else { 110 },
            );
        }
        painter.galley_with_override_text_color(
            egui::pos2(
                content_x + icon_width,
                rect.center().y - text.size().y * 0.5,
            ),
            text.clone(),
            ink,
        );
        if response.clicked() {
            response.request_focus();
        }
        if text.elided {
            response.on_hover_text(title)
        } else {
            response
        }
    })
    .inner
}

pub(super) fn link(ui: &mut Ui, title: &str, glyph: Option<UpdateGlyph>) -> Response {
    let icon_width = if glyph.is_some() { 24. } else { 0. };
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.into(),
        FontId::new(13., heading_font()),
        ACCENT_INK,
    );
    job.wrap.max_width = (ui.available_width() - 12. - icon_width).max(12.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts(|font| font.layout_job(job));
    let elided = galley.elided;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(galley.size().x + 12. + icon_width, 24.),
        Sense::click(),
    );
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, ui.is_enabled(), title));
    let ink = ACCENT_INK.lerp_to_gamma(
        TEXT,
        eased(
            ui.ctx(),
            response.id.with("hover"),
            response.hovered() || response.has_focus(),
        ) * 0.35,
    );
    let painter = ui.painter_at(rect);
    let y = rect.center().y + dashboard_art::optical_for_galley(&painter, &galley);
    if let Some(icon) = glyph {
        icon.paint(&painter, egui::pos2(rect.left() + 8., y), 16., 255);
    }
    // Use a real chevron on the same text axis rather than a font-specific glyph.
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(rect.right() - 6., y - 3.),
            egui::pos2(rect.right() - 3., y),
            egui::pos2(rect.right() - 6., y + 3.),
        ],
        Stroke::new(1.2_f32, ink),
    ));
    painter.galley_with_override_text_color(
        rect.left_center() + Vec2::new(icon_width, -galley.size().y * 0.5),
        galley,
        ink,
    );
    if response.clicked() {
        response.request_focus();
    }
    let response = if elided {
        response.on_hover_text(title)
    } else {
        response
    };
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn tabs(ui: &mut Ui, current: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        let mut responses = Vec::new();
        for (tab, glyph, title, width) in [
            (false, UpdateGlyph::Download, "Game updates", 134.),
            (true, UpdateGlyph::Wrench, "SteamCMD setup", 153.),
        ] {
            let response = action(
                ui,
                title,
                Some(glyph),
                width,
                true,
                false,
                Some(*current == tab),
            );
            if response.clicked() {
                *current = tab;
            }
            responses.push(response);
        }
        if let Some(index) = responses.iter().position(|r| r.has_focus()) {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    responses[index].id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
            if ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)
            }) {
                responses[1 - index].request_focus();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steam::{Branch, Check};
    use std::sync::{Arc, Mutex, mpsc};

    fn fixture(check: Check, latest: &str) -> (Hub, View) {
        let view = View {
            config: Config::default(),
            install: files::Install {
                present: true,
                build: Some("26110418".into()),
                ..Default::default()
            },
            link: Link::Offline,
            steam_check: check,
            branches: std::collections::BTreeMap::from([(
                "public".into(),
                Branch {
                    build: latest.into(),
                    password_required: false,
                },
            )]),
            ..Default::default()
        };
        let (tx, _) = mpsc::channel();
        let hub = Hub::with_worker(Handle {
            tx,
            view: Arc::new(Mutex::new(Arc::new(view.clone()))),
            log: crate::process::Log::default(),
        });
        (hub, view)
    }

    fn paint(hub: &mut Hub, view: &View, width: f32) -> Vec<(String, Rect)> {
        let ctx = egui::Context::default();
        theme(&ctx);
        let mut out = egui::FullOutput::default();
        for time in [0., 0.1] {
            out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(width, 960.),
                    )),
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(Frame::new().fill(BASE))
                        .show(ctx, |ui| hub.steam(ui, view, true));
                },
            );
        }
        out.shapes
            .iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(text) = &shape.shape {
                    Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                } else {
                    None
                }
            })
            .collect()
    }

    fn label<'a>(painted: &'a [(String, Rect)], title: &str) -> &'a Rect {
        &painted
            .iter()
            .find(|(text, _)| text == title)
            .unwrap_or_else(|| panic!("missing {title:?} from {painted:?}"))
            .1
    }

    #[test]
    fn real_check_states_and_wide_card_alignment() {
        for (check, latest, title) in [
            (Check::Verified, "26728027", "Update available"),
            (Check::Running, "26728027", "Checking Steam"),
            (Check::Verified, "26110418", "Up to date"),
            (
                Check::Failed("fixture".into()),
                "26728027",
                "Update check failed",
            ),
        ] {
            let (mut hub, view) = fixture(check, latest);
            let drawn = paint(&mut hub, &view, 1016.);
            let server = label(&drawn, "Dedicated server");
            let channel = label(&drawn, "Release channel");
            let status = label(&drawn, title);
            let snapshots = label(&drawn, "Version snapshots");
            let maintenance = label(&drawn, "Maintenance");
            assert!(status.left() > server.right() && status.right() < channel.left());
            assert!((server.top() - channel.top()).abs() < 12.);
            assert!((snapshots.top() - maintenance.top()).abs() < 12.);
            assert!(
                (280. ..=425.).contains(&snapshots.top()),
                "{title}: {drawn:?}"
            );
            if matches!(view.steam_check, Check::Running | Check::Failed(_)) {
                assert!(!drawn.iter().any(|(text, _)| text == latest));
            }
        }
    }

    #[test]
    fn narrow_cards_stack_and_missing_steam_has_recovery_surfaces() {
        let (mut hub, view) = fixture(Check::Unchecked, "26728027");
        let drawn = paint(&mut hub, &view, 380.);
        assert!(label(&drawn, "Dedicated server").top() < label(&drawn, "Release channel").top());
        assert!(label(&drawn, "Version snapshots").top() < label(&drawn, "Maintenance").top());
        hub.steam_setup = true;
        let drawn = paint(&mut hub, &view, 380.);
        for title in [
            "Selected executable",
            "Needs setup",
            "Browse…",
            "Enter path…",
            "Rescan and check",
            "Install SteamCMD…",
            "Valve SteamCMD guide",
        ] {
            let rect = label(&drawn, title);
            assert!(
                rect.left() >= 0. && rect.right() <= 380. && rect.top() >= 0.,
                "{title}: {rect:?}; {drawn:?}"
            );
        }
    }
}

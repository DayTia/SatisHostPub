//! Native surfaces for the approved graphite Updates and SteamCMD screens.
use super::*;
#[cfg(test)]
use egui::Rect;
use egui::{Align, Layout, Response, Sense, Ui};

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
pub(in crate::app) enum Tone {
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

pub(in crate::app) fn status_head(ui: &mut Ui, title: &str, glyph: UpdateGlyph, label: &str, tone: Tone) {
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

fn visible_row_width(ui: &Ui) -> f32 {
    let available = ui.available_rect_before_wrap();
    (available.right().min(ui.clip_rect().right()) - available.left()).max(0.)
}

fn available_control_width(ui: &Ui) -> f32 {
    if ui.layout().main_wrap() {
        // A wrapped row can move the widget to its next line.
        ui.available_width().min(ui.clip_rect().width()).max(0.)
    } else {
        visible_row_width(ui)
    }
}

pub(super) fn right<R>(ui: &mut Ui, height: f32, contents: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        Vec2::new(visible_row_width(ui), height),
        Layout::right_to_left(Align::Center),
        contents,
    )
    .inner
}

pub(in crate::app) fn panel(ui: &mut Ui, min_height: f32, contents: impl FnOnce(&mut Ui, f32)) {
    let outer = visible_row_width(ui);
    let x = if outer >= 400. { 22 } else { 16 };
    Frame::new()
        .fill(PANEL)
        .corner_radius(14)
        .inner_margin(Margin::symmetric(x, 16))
        .show(ui, |ui| {
            ui.set_width((outer - 2. * x as f32).max(0.));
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
    let width = visible_row_width(ui);
    if width < 740. {
        left(state, ui, false);
        ui.add_space(12.);
        right(state, ui, false);
        return;
    }

    // Fixed starting positions are calculated from the visible viewport,
    // not from whatever width the first card reports after layout.
    const GAP: f32 = 16.;
    const MIN_RIGHT: f32 = 258.;
    let right_width = ((width - GAP) * 0.345).round().max(MIN_RIGHT);
    let left_width = width - GAP - right_width;
    let start = ui.available_rect_before_wrap();
    let left_rect = egui::Rect::from_min_max(
        start.min,
        egui::pos2(start.left() + left_width, start.bottom()),
    );
    let right_rect = egui::Rect::from_min_max(
        egui::pos2(left_rect.right() + GAP, start.top()),
        egui::pos2(start.left() + width, start.bottom()),
    );
    let row_id = ui.next_auto_id();
    let column = |ui: &mut Ui, label, bounds: egui::Rect| {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(row_id.with(label))
                .max_rect(bounds)
                .layout(Layout::top_down(Align::Min)),
        );
        child.set_width(bounds.width());
        // Text, error strings and executable paths must not resize a lane.
        child.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        child
    };
    let mut lhs = column(ui, "updates-left", left_rect);
    left(state, &mut lhs, true);
    let mut rhs = column(ui, "updates-right", right_rect);
    right(state, &mut rhs, true);
    ui.advance_cursor_after_rect(egui::Rect::from_min_max(
        start.min,
        egui::pos2(
            right_rect.right(),
            lhs.min_rect().bottom().max(rhs.min_rect().bottom()),
        ),
    ));
}

/// Equal cards once there is room for both SteamCMD paths. Draw the two
/// children once (including input), then give both backgrounds the tallest
/// measured content height. A repair review can be longer than the adjacent
/// executable card; it must not enlarge just the one tile or cover the next row.
pub(super) fn steamcmd_cards<S>(
    ui: &mut Ui,
    state: &mut S,
    left: impl FnOnce(&mut S, &mut Ui, bool, f32),
    right: impl FnOnce(&mut S, &mut Ui, bool, f32),
) {
    let width = visible_row_width(ui);
    const GAP: f32 = 16.;
    if width < 740. {
        panel(ui, 0., |ui, top| left(state, ui, false, top));
        ui.add_space(12.);
        panel(ui, 0., |ui, top| right(state, ui, false, top));
        return;
    }
    let width_each = (width - GAP) * 0.5;
    let origin = ui.next_widget_position();
    let id = ui.next_auto_id();
    let painter = ui.painter();
    // Reserve the background slots first to keep text/hit areas in front.
    let backgrounds = [
        painter.add(egui::Shape::Noop),
        painter.add(egui::Shape::Noop),
    ];
    let inner_pad = egui::vec2(16., 16.);
    let column = |ui: &mut Ui, idx: usize| {
        let lane = origin + egui::vec2(idx as f32 * (width_each + GAP), 0.);
        let slot = egui::Rect::from_min_max(
            lane + inner_pad,
            egui::pos2(lane.x + width_each - inner_pad.x, ui.clip_rect().bottom().max(lane.y + inner_pad.y)),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id.with(idx))
            .max_rect(slot).layout(Layout::top_down(Align::Min)));
        // Cap x independently from the scroll viewport. Content may extend
        // down, but only the parent scroll surface can reveal lower rows.
        let horizontal_clip = egui::Rect::from_min_max(
            egui::pos2(slot.left(), ui.clip_rect().top()),
            egui::pos2(slot.right(), ui.clip_rect().bottom()),
        );
        child.set_clip_rect(ui.clip_rect().intersect(horizontal_clip));
        child.set_width(slot.width());
        child.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        child
    };
    let mut lhs = column(ui, 0);
    let top = lhs.cursor().top();
    left(state, &mut lhs, true, top);
    let mut rhs = column(ui, 1);
    let top = rhs.cursor().top();
    right(state, &mut rhs, true, top);
    let bottom = (origin.y + 305.)
        .max(lhs.min_rect().bottom().max(rhs.min_rect().bottom()) + inner_pad.y);
    for (i, background) in backgrounds.into_iter().enumerate() {
        let x = origin.x + i as f32 * (width_each + GAP);
        ui.painter().set(background, egui::Shape::rect_filled(
            egui::Rect::from_min_max(egui::pos2(x, origin.y), egui::pos2(x + width_each, bottom)),
            14., PANEL,
        ));
    }
    ui.advance_cursor_after_rect(egui::Rect::from_min_max(
        origin, egui::pos2(origin.x + width, bottom),
    ));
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

/// Long absolute paths stay on one line; the full value remains selectable
/// and visible on hover instead of pushing maintenance actions below the fold.
pub(super) fn path_detail(ui: &mut Ui, caption: &str, path: &std::path::Path) {
    let text = format!("{caption}: {}", path.display());
    ui.add(egui::Label::new(RichText::new(&text).color(MUTED)).truncate())
        .on_hover_ui(|ui| {
            ui.set_max_width(520.);
            ui.add(
                egui::Label::new(RichText::new(&text).monospace())
                    .wrap()
                    .selectable(true),
            );
        });
}

pub(in crate::app) fn action(
    ui: &mut Ui,
    title: &str,
    glyph: Option<UpdateGlyph>,
    min_width: f32,
    enabled: bool,
    accent: bool,
    selected: Option<bool>,
) -> Response {
    let available = available_control_width(ui);
    let painter = ui.painter().clone();
    ui.add_enabled_ui(enabled, |ui| {
        let glyph = glyph.filter(|_| available >= 53.);
        let icon_width = if glyph.is_some() { 23. } else { 0. };
        let mut job = egui::text::LayoutJob::simple_singleline(
            title.into(),
            FontId::new(13., heading_font()),
            TEXT,
        );
        job.wrap.max_width = (available - 22. - icon_width).max(0.);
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
    let available = available_control_width(ui);
    let glyph = glyph.filter(|_| available >= 48.);
    let icon_width = if glyph.is_some() { 24. } else { 0. };
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.into(),
        FontId::new(13., heading_font()),
        ACCENT_INK,
    );
    job.wrap.max_width = (available - 12. - icon_width).max(0.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts(|font| font.layout_job(job));
    let elided = galley.elided;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new((galley.size().x + 12. + icon_width).min(available), 24.),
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

pub(super) fn tabs(ui: &mut Ui, steam: &mut bool, app: &mut bool) {
    let current = if *app { 2 } else { usize::from(*steam) };
    ui.horizontal_wrapped(|ui| {
        let mut responses = Vec::new();
        for (tab, glyph, title, width) in [
            (0, UpdateGlyph::Download, "Game updates", 134.),
            (1, UpdateGlyph::Wrench, "SteamCMD setup", 153.),
            (2, UpdateGlyph::Channel, "SatisHost update", 151.),
        ] {
            let response = action(
                ui,
                title,
                Some(glyph),
                width,
                true,
                false,
                Some(current == tab),
            );
            if response.clicked() {
                *steam = tab == 1;
                *app = tab == 2;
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
            if let Some(step) = ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
                    Some(responses.len() - 1)
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) {
                    Some(1)
                } else {
                    None
                }
            }) {
                responses[(index + step) % responses.len()].request_focus();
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

    #[test]
    fn steamcmd_lanes_and_buttons_stay_inside_default_and_compact_windows() {
        use crate::installer::{Intent, Plan, Status};
        let long_path = PathBuf::from(format!(
            r"C:\Program Files\Satisfactory Dedicated Server\{}\steamcmd.exe",
            "SteamCMDToolLibraryForDifferentServerInstances".repeat(4)
        ));
        for (physical, dpi, scroll) in [
            (egui::vec2(1160., 770.), 1., false),
            (egui::vec2(1160., 770.), 1.25, true),
            (egui::vec2(1160., 770.), 1.50, true),
            (egui::vec2(640., 500.), 1., true),
        ] {
            let size = physical / dpi;
            for phase in [
                Status::Idle,
                Status::Ready(long_path.clone()),
                Status::Review(Plan {
                    id: "geometry-test".into(),
                    intent: Intent::Repair,
                    previous_override: Some(long_path.clone()),
                    previous_selection: Some(long_path.clone()),
                }),
            ] {
                let target = if matches!(phase, Status::Review(_)) {
                    "Install and select"
                } else {
                    "Install SteamCMD\u{2026}"
                };
                let (mut hub, mut view) = fixture(Check::Unchecked, "26728027");
                view.steam_setup = phase;
                view.observed_at = Some(Instant::now());
                *hub.core.view.lock().unwrap() = Arc::new(view);
                hub.page = Page::Steam;
                hub.steam_setup = true;
                hub.quick_setup = Some(false);
                hub.reduced_motion = true;
                let ctx = egui::Context::default();
                theme(&ctx);
                let mut action_visible = false;
                let mut manual_visible = false;
                let mut drawn = Vec::new();
                let mut right_start = None;
                let mut left_start = None;
                let mut card_bounds = Vec::new();
                for frame in 0..5 {
                    let events = if scroll && frame >= 2 {
                        vec![
                            egui::Event::PointerMoved(egui::pos2(size.x - 100., 340.)),
                            egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: egui::vec2(0., -210.),
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]
                    } else {
                        Vec::new()
                    };
                    let mut input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                        time: Some(frame as f64 * 0.15),
                        events,
                        ..Default::default()
                    };
                    input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(dpi);
                    let out = ctx.run(input, |ctx| hub.draw(ctx));
                    for shape in out.shapes {
                        match shape.shape {
                            egui::Shape::Rect(ref r)
                                if r.fill == PANEL && r.corner_radius.nw == 14 =>
                            {
                                if frame == 1 { card_bounds.push(r.rect); }
                                assert!(
                                    r.rect.right() <= shape.clip_rect.right() + 1.
                                        && r.rect.right() <= size.x - 9.,
                                    "{size:?}, card overflows {:?} within {:?}",
                                    r.rect,
                                    shape.clip_rect
                                );
                            }
                            egui::Shape::Text(ref t) => {
                                let title = t.galley.text();
                                let rect = t.visual_bounding_rect();
                                if frame == 1 && title == "Selected executable" {
                                    left_start = Some(rect);
                                }
                                if frame == 1 && title == "Manage SteamCMD" {
                                    right_start = Some(rect);
                                }
                                if frame == 4 || title == target {
                                    drawn.push((frame, title.to_owned(), rect, shape.clip_rect));
                                }
                                if title == "Manual setup" && shape.clip_rect.contains_rect(rect) {
                                    manual_visible = true;
                                }
                                if title == target
                                    && rect.top() >= shape.clip_rect.top()
                                    && rect.bottom() <= shape.clip_rect.bottom()
                                {
                                    assert!(
                                        rect.left() >= shape.clip_rect.left() - 1.
                                            && rect.right() <= shape.clip_rect.right() + 1.
                                            && !t.galley.elided,
                                        "{size:?}, clipped action {title}: {rect:?} within {:?}",
                                        shape.clip_rect
                                    );
                                    action_visible = true;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                assert!(
                    action_visible,
                    "{size:?}: {target} was not fully reachable: {drawn:?}"
                );
                let [left_card, right_card, ..] = card_bounds.as_slice() else {
                    panic!("Missing SteamCMD cards at {dpi}x: {card_bounds:?}");
                };
                assert!((left_card.width() - right_card.width()).abs() < 1.,
                    "SteamCMD widths differ at {dpi}x: {card_bounds:?}");
                if right_card.left() > left_card.right() {
                    assert!((left_card.top() - right_card.top()).abs() < 1.
                        && (left_card.bottom() - right_card.bottom()).abs() < 1.,
                        "Side-by-side cards must have the same top and bottom: {card_bounds:?}");
                } else {
                    assert!((left_card.left() - right_card.left()).abs() < 1.
                        && right_card.top() >= left_card.bottom(),
                        "Stacked cards must fit the same column: {card_bounds:?}");
                }
                // At >100% DPI egui can cull the off-screen manual card in the
                // first frame. Verify reachability after scrolling as well.
                if let Some(manual) = card_bounds.get(2) {
                    assert!(manual.top() >= left_card.bottom().max(right_card.bottom()),
                        "SteamCMD must not cover the manual instructions: {card_bounds:?}");
                }
                assert!(manual_visible, "{size:?}: manual instructions not reachable: {drawn:?}");
                if !scroll {
                    let left = left_start.expect("missing left card");
                    let right = right_start.expect("missing right card");
                    assert!(
                        right.left() > left.right() && right.top() < left.top(),
                        "{size:?}, default cards not aligned: {left:?} / {right:?}"
                    );
                }
            }
        }
    }
}

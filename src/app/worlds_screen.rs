use super::*;
use crate::api::{SaveHeader, Session};
use egui::{Align, Align2, Layout, Pos2, Rect, Sense, pos2, vec2};

const CONTROL: Color32 = Color32::from_gray(50);
const ACTIVE: Color32 = Color32::from_rgb(73, 50, 29);
const PANEL_GAP: f32 = 16.0;

#[derive(Clone, Copy)]
enum Mark {
    Library,
    Planet,
    Upload,
    Download,
    File,
    Folder,
    Play,
    Refresh,
    Picture,
}

impl Mark {
    fn paint(self, p: &egui::Painter, center: Pos2, ink: Color32) {
        let at = |x, y| center + vec2(x, y);
        let stroke = Stroke::new(1.5_f32, ink);
        let path = |points: &[(f32, f32)]| {
            p.add(egui::Shape::line(
                points.iter().map(|&(x, y)| at(x, y)).collect(),
                stroke,
            ));
        };
        match self {
            Self::Planet => {
                p.circle_filled(center, 7.4, Color32::from_rgb(154, 82, 35));
                p.circle_filled(
                    center - vec2(0.7, 0.65),
                    6.8,
                    Color32::from_rgb(238, 144, 61),
                );
                let land = Color32::from_rgb(207, 194, 174);
                for line in [
                    &[
                        (-5.6, -3.6),
                        (-3.4, -5.8),
                        (-0.7, -5.8),
                        (-1.8, -2.8),
                        (-0.6, -1.2),
                        (-3.6, -0.9),
                        (-4.4, 1.8),
                        (-5.8, -0.1),
                    ][..],
                    &[
                        (3.7, -4.6),
                        (5.6, -2.0),
                        (5.6, 1.7),
                        (3.6, 3.0),
                        (2.6, 4.9),
                        (1.1, 2.3),
                        (3.0, 0.1),
                        (2.3, -1.5),
                    ][..],
                ] {
                    // Lands are two rounded-scale silhouettes, not a screenshot raster.
                    p.add(egui::Shape::closed_line(
                        line.iter().map(|&(x, y)| at(x, y)).collect(),
                        Stroke::new(1.6_f32, land),
                    ));
                    p.circle_filled(at(line[1].0, line[1].1 + 1.5), 1.4, land);
                }
            }
            Self::Library => {
                p.rect_filled(
                    Rect::from_min_max(at(-5., -6.), at(5., 6.)),
                    2.,
                    Color32::from_gray(98),
                );
                p.rect_filled(Rect::from_min_max(at(-3., -5.), at(2., -1.)), 0., TEXT);
                p.rect_filled(Rect::from_min_max(at(-4., 1.), at(4., 5.)), 1., ORANGE);
            }
            Self::Upload | Self::Download => {
                let dir = if matches!(self, Self::Upload) {
                    -1.
                } else {
                    1.
                };
                path(&[(-6., 2.), (-6., 6.), (6., 6.), (6., 2.)]);
                path(&[(0., -4. * dir), (0., 4. * dir)]);
                path(&[(-3., dir), (0., 4. * dir), (3., dir)]);
            }
            Self::File => path(&[
                (-5., 6.),
                (-5., -6.),
                (1., -6.),
                (5., -2.),
                (5., 6.),
                (-5., 6.),
            ]),
            Self::Folder => path(&[
                (-7., 5.),
                (-7., -4.),
                (-2., -4.),
                (0., -2.),
                (7., -2.),
                (7., 5.),
                (-7., 5.),
            ]),
            Self::Refresh => {
                path(&[(5., -2.), (3., -5.), (-1., -6.), (-5., -4.), (-6., 0.), (-5., 4.), (-1., 6.), (3., 5.), (5., 3.)]);
                path(&[(5., -6.), (5., -2.), (1., -2.)]);
            }
            Self::Picture => {
                p.rect_stroke(Rect::from_min_max(at(-6., -5.), at(6., 5.)), 2., stroke, egui::StrokeKind::Inside);
                path(&[(-4., 3.), (-1., 0.), (1., 2.), (3., -1.), (5., 2.)]);
                p.circle_filled(at(-2., -2.), 1., ink);
            }
            Self::Play => path(&[(-3., -6.), (6., 0.), (-3., 6.), (-3., -6.)]),
        }
    }

    fn labelled(self, ui: &mut Ui, label: &str, size: f32, side: f32) -> egui::Response {
        dashboard_art::labelled_icon(
            ui,
            side,
            FontId::new(size, heading_font()),
            label,
            TEXT,
            |ui, center| {
                self.paint(ui.painter(), center, ORANGE);
            },
        )
    }
}

fn pill(
    ui: &mut Ui,
    label: &str,
    mark: Option<Mark>,
    selected: Option<bool>,
    enabled: bool,
    wide: bool,
) -> bool {
    let enabled = enabled && ui.is_enabled();
    let font = FontId::new(13., heading_font());
    let inset = if mark.is_some() { 37. } else { 22. };
    let max = if ui.layout().main_wrap() {
        ui.max_rect().width().min(ui.clip_rect().width())
    } else {
        ui.available_width()
    }
    .max(24.);
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font, TEXT);
    job.wrap.max_width = (max - inset).max(12.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts(|f| f.layout_job(job));
    let width = (galley.size().x + inset)
        .max(if wide { 128. } else { 45. })
        .min(max);
    let h = if wide && selected.is_none() { 42. } else { 34. };
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, h),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| match selected {
        Some(active) => {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, enabled, active, label)
        }
        None => egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label),
    });
    let active = eased(
        ui.ctx(),
        response.id.with("selected"),
        enabled && (selected == Some(true) || wide && selected.is_none()),
    );
    let hover = eased(
        ui.ctx(),
        response.id.with("hover"),
        enabled && (response.hovered() || response.has_focus()),
    );
    let press = eased(
        ui.ctx(),
        response.id.with("press"),
        enabled && response.is_pointer_button_down_on(),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(
        rect,
        8.,
        CONTROL
            .lerp_to_gamma(ACTIVE, active)
            .lerp_to_gamma(TEXT, (hover * 0.1 - press * 0.03).max(0.)),
    );
    if let Some(mark) = mark {
        let y = rect.center().y + dashboard_art::optical_for_galley(&p, &galley);
        mark.paint(&p, pos2(rect.left() + 16., y), if enabled { ORANGE } else { MUTED });
    }
    let left = if mark.is_some() {
        rect.left() + 30.
    } else {
        rect.center().x - galley.size().x * 0.5
    };
    let top = rect.center().y - galley.size().y * 0.5;
    p.galley_with_override_text_color(
        pos2(left, top),
        galley,
        if enabled {
            TEXT.lerp_to_gamma(ORANGE, active)
        } else {
            MUTED
        },
    );
    if response.clicked() {
        response.request_focus();
    }
    response.on_hover_text(label).clicked()
}

fn create_world_call(ui: &mut Ui, enabled: bool) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        const LABEL: &str = "Create world";
        let width = ui.available_width().clamp(80., 238.);
        let (rect, response) = ui.allocate_exact_size(vec2(width, 56.), Sense::click());
        let enabled = ui.is_enabled();
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, LABEL));
        let hover = eased(
            ui.ctx(),
            response.id.with("create-hover"),
            enabled && (response.hovered() || response.has_focus()),
        );
        let press = eased(
            ui.ctx(),
            response.id.with("create-press"),
            enabled && response.is_pointer_button_down_on(),
        );
        let p = ui.painter_at(rect);
        let fill = if enabled {
            Color32::from_rgb(109, 64, 30)
                .lerp_to_gamma(ORANGE, (hover * 0.26 - press * 0.12).max(0.))
        } else {
            CONTROL
        };
        let ink = if enabled {
            Color32::from_rgb(255, 229, 198)
        } else {
            MUTED
        };
        p.rect_filled(rect, 10., fill);
        if enabled && response.has_focus() && !response.hovered() {
            p.rect_stroke(rect, 10., Stroke::new(1_f32, BLUE), egui::StrokeKind::Inside);
        }
        let galley = p.layout_no_wrap(LABEL.to_owned(), FontId::new(18., heading_font()), ink);
        let icon_side = 24.;
        let x = rect.center().x - (galley.size().x + icon_side + 9.) / 2.;
        let y = rect.center().y + dashboard_art::optical_for_galley(&p, &galley);
        dashboard_art::Glyph::worlds.paint(
            &p,
            pos2(x + icon_side / 2., y),
            icon_side,
            if enabled { 255 } else { 136 },
        );
        p.galley(
            pos2(x + icon_side + 9., rect.center().y - galley.size().y / 2.),
            galley,
            ink,
        );
        if response.clicked() {
            response.request_focus();
        }
        response
    })
    .inner
}

fn panel(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(STEEL)
        .corner_radius(14)
        .inner_margin(20)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            draw(ui);
        });
}

/// Keep the header and the official starting-area cards in place while the
/// optional map fields reveal below it. Both the wizard and Worlds use this
/// form; their independent scroll panes have independent animation state.
fn custom_map_disclosure(
    ui: &mut Ui,
    open: &mut bool,
    map: &mut String,
    start: &mut String,
) -> egui::Response {
    let id = ui.make_persistent_id("create-world-custom-package");
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        id,
        *open,
    );
    const TITLE: &str = "Advanced: Custom map package";
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
    if response.clicked() {
        *open = !*open;
        response.request_focus();
    }
    state.set_open(*open);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, ui.is_enabled(), *open, TITLE)
    });
    let openness = state.openness(ui.ctx());
    let hot = eased(ui.ctx(), id.with("hover"), response.hovered() || response.has_focus());
    let p = ui.painter_at(rect);
    p.rect_filled(
        rect,
        8.,
        WELL.lerp_to_gamma(ACTIVE, 0.82 * openness)
            .lerp_to_gamma(TEXT, 0.08 * hot),
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        TITLE.to_owned(),
        FontId::new(13., heading_font()),
        TEXT,
    );
    job.wrap.max_width = (rect.width() - 45.).max(12.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let label = ui.fonts(|fonts| fonts.layout_job(job));
    let center = rect.right_center()
        + vec2(-16., dashboard_art::optical_for_galley(&p, &label));
    p.galley_with_override_text_color(
        rect.left_center() + vec2(11., -label.size().y * 0.5),
        label,
        TEXT,
    );
    let spin = egui::emath::Rot2::from_angle(openness * std::f32::consts::FRAC_PI_2);
    p.add(egui::Shape::line(
        [vec2(-2., -4.), vec2(2., 0.), vec2(-2., 4.)]
            .into_iter()
            .map(|v| center + spin * v)
            .collect(),
        Stroke::new(1.5_f32, MUTED.lerp_to_gamma(ORANGE, openness)),
    ));
    state.show_body_unindented(ui, |ui| {
        // Do not give focus to inputs before they are fully visible, or while
        // the old body is still being painted during the collapse.
        if openness < 1. || !*open {
            ui.disable();
        }
        Frame::new()
            .fill(WELL)
            .corner_radius(8)
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                muted(
                    ui,
                    "Use an installed map mod. This replaces the official starting-area selection.",
                );
                let label = ui.label("Map package path");
                let width = ui.available_width();
                world_input(ui, map, "/Game/…", width, 34.).labelled_by(label.id);
                let label = ui.label("Starting location ID");
                world_input(ui, start, "Optional map-specific ID", width, 34.)
                    .labelled_by(label.id);
            });
    });
    response.on_hover_text(if *open {
        "Hide this panel and return to the official starting area"
    } else {
        "Use an installed mod that provides a custom map"
    })
}

// Match the primary/secondary hierarchy on desktop; put the secondary panel under
// the primary panel when two readable columns would not fit.
fn lanes(ui: &mut Ui, ratio: f32, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    if width < 705.0 {
        left(ui);
        ui.add_space(PANEL_GAP - ui.spacing().item_spacing.y);
        right(ui);
        return;
    }
    ui.horizontal_top(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let w = (width - PANEL_GAP) * ratio;
        ui.allocate_ui_with_layout(vec2(w, 0.), Layout::top_down(Align::Min), |ui| {
            ui.set_width(w);
            left(ui);
        });
        ui.add_space((PANEL_GAP - spacing * 2.0).max(0.));
        let w = width - PANEL_GAP - w;
        ui.allocate_ui_with_layout(vec2(w, 0.), Layout::top_down(Align::Min), |ui| {
            ui.set_width(w);
            right(ui);
        });
    });
}

fn header(ui: &mut Ui, title: &str, subtitle: &str, mark: Option<Mark>) {
    ui.add_space(8.);
    if let Some(mark) = mark {
        mark.labelled(ui, title, 24., 19.);
    } else {
        ui.label(display(title, 24.));
    }
    muted(ui, subtitle);
    ui.add_space(8.);
}

fn split_meta(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        muted(ui, label);
        right_row(ui, 22., |ui| {
            ui.add(egui::Label::new(display(value, 13.)).truncate())
                .on_hover_text(value);
        });
    });
}

fn right_row<R>(ui: &mut Ui, height: f32, draw: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        Layout::right_to_left(Align::Center),
        draw,
    )
    .inner
}

fn duration(save: &SaveHeader) -> String {
    save.play_duration_seconds.map_or_else(
        || "Unavailable".into(),
        |secs| format!("{}h {:02}m", secs / 3600, secs / 60 % 60),
    )
}

fn saved_at(save: &SaveHeader) -> &str {
    if save.save_date_time.is_empty() {
        "Time unavailable"
    } else {
        &save.save_date_time
    }
}

fn save_kind(save: &SaveHeader) -> &'static str {
    match save.is_modded_save {
        Some(true) => "Modded",
        Some(false) => "Vanilla",
        None => "Mod use unknown",
    }
}

// Keep the server timestamp intact in the tooltip. A UTC date is short enough
// to read in a row without silently treating UTC as the player's local time.
fn display_save_date(raw: &str) -> String {
    if let Some((date,time)) = raw.split_once('T')
        && date.len() == 10
        && time.ends_with('Z')
        && let Some(clock) = time.get(..5)
    {
        format!("{date}  {clock}Z")
    } else { raw.to_owned() }
}

fn save_row(ui: &mut Ui, save: &SaveHeader, selected: bool) -> bool {
    let (r, hit) = ui.allocate_exact_size(vec2(ui.available_width(), 60.), Sense::click());
    hit.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            true,
            selected,
            &save.save_name,
        )
    });
    let amount = eased(ui.ctx(), hit.id.with("selection"), selected);
    let hover = eased(
        ui.ctx(),
        hit.id.with("hover"),
        hit.hovered() || hit.has_focus(),
    );
    let p = ui.painter_at(r);
    p.rect_filled(
        r,
        8.,
        STEEL
            .lerp_to_gamma(ACTIVE, amount)
            .lerp_to_gamma(TEXT, 0.07 * hover),
    );
    if amount > 0.01 {
        p.rect_filled(
            Rect::from_center_size(r.left_center() + vec2(2., 0.), vec2(3., 35.)),
            2.,
            ORANGE.gamma_multiply(amount),
        );
    }
    let file_center = r.left_center() + vec2(22., 0.);
    p.rect_filled(Rect::from_center_size(file_center, vec2(25., 29.)), 6., WELL.lerp_to_gamma(CONTROL, amount));
    Mark::File.paint(&p, file_center, MUTED.lerp_to_gamma(ORANGE, amount));
    let date_width = if r.width() > 350. { 134. } else { 0. };
    let elide = |text: &str, size, font, width: f32| {
        let mut job =
            egui::text::LayoutJob::simple_singleline(text.into(), FontId::new(size, font), TEXT);
        job.wrap.max_width = width.max(12.);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        ui.fonts(|f| f.layout_job(job))
    };
    let name = elide(
        &save.save_name,
        15.,
        heading_font(),
        r.width() - date_width - 57.,
    );
    p.galley_with_override_text_color(
        r.min + vec2(44., 9.),
        name,
        TEXT.lerp_to_gamma(ORANGE, amount),
    );
    let date_text = display_save_date(saved_at(save));
    let date = elide(
        &date_text,
        12.,
        FontFamily::Proportional,
        if date_width > 0. {
            date_width
        } else {
            r.width() - 56.
        },
    );
    if date_width > 0. {
        p.galley_with_override_text_color(
            pos2(
                r.right() - 14. - date.size().x,
                r.center().y - date.size().y * 0.5,
            ),
            date,
            MUTED,
        );
        p.text(
            r.min + vec2(44., 35.),
            Align2::LEFT_TOP,
            format!("{}  ·  {}", save_kind(save), duration(save)),
            FontId::proportional(12.),
            MUTED,
        );
    } else {
        p.galley_with_override_text_color(r.min + vec2(44., 35.), date, MUTED);
    }
    if hit.clicked() {
        hit.request_focus();
    }
    hit.on_hover_text(format!("{}\n{}", save.save_name, saved_at(save)))
        .clicked()
}

#[derive(Default)]
enum LibraryAction {
    #[default]
    None,
    Startup(String),
    Load(String, bool),
    Download(String),
    OpenFolder(String),
    Cover(String),
    Mods,
}

impl Hub {
    pub(in crate::app) fn loaded_world_badge(&mut self, ui: &mut Ui, v: &View) {
        let active = v.game.as_ref()
            .filter(|g| matches!(v.link, Link::Connected) && g.is_game_running == Some(true))
            .map(|g| g.active_session_name.as_str())
            .filter(|name| !name.trim().is_empty());
        let key = active.map(|name| covers::key(&v.config.server, name));
        if let Some(key) = key.as_deref() {
            self.covers.request(&self.data_dir, key, None, ui.ctx());
        }
        self.covers.pump(ui.ctx());
        let cover = key.as_ref().and_then(|k| self.covers.current.get(k)).and_then(Option::as_ref);
        const TITLE: &str = "Loaded world";
        // A single fixed tile, even when its asynchronously loaded screenshot
        // arrives or a long world name replaces a short one.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let width = ui.available_width().clamp(0., 288.);
            if width < 92. { return; }
            let (rect, response) = ui.allocate_exact_size(vec2(width, 46.), Sense::hover());
            let name = active.unwrap_or("No world loaded");
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{TITLE}: {name}")));
            let p = ui.painter_at(rect);
            let amt = eased(ui.ctx(), response.id.with("loaded"), active.is_some());
            p.rect_filled(rect, 10., STEEL.lerp_to_gamma(ACTIVE, amt * 0.55));
            let portrait = if width >= 164. { (width * 0.29).min(78.) } else { 0. };
            let info = Rect::from_min_max(rect.min + vec2(10., 0.), rect.max - vec2(8. + portrait, 0.));
            p.text(info.left_top() + vec2(0., 6.), Align2::LEFT_TOP, TITLE, FontId::proportional(10.), ORANGE.lerp_to_gamma(MUTED, 1. - amt * 0.92));
            let mut job = egui::text::LayoutJob::simple_singleline(name.into(), FontId::new(15., heading_font()), active.map_or(MUTED, |_| TEXT));
            job.wrap.max_width = info.width();
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            p.with_clip_rect(info).galley(info.left_top() + vec2(0., 19.), ui.fonts(|f| f.layout_job(job)), TEXT);
            if let Some(cover) = cover.filter(|_| portrait > 0.) {
                let art = Rect::from_min_max(pos2(rect.right() - portrait - 5., rect.top() + 5.), rect.right_bottom() - vec2(6., 5.));
                let slant = 10.;
                let src = cover.size_vec2();
                let scale = ((art.width() - slant) / src.x).max(art.height() / src.y);
                let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2((art.width() - slant) / (scale * src.x), art.height() / (scale * src.y)));
                let mut image = egui::Mesh::with_texture(cover.id());
                for (point, uv) in [
                    (art.left_top() + vec2(slant, 0.), uv.left_top()),
                    (art.right_top(), uv.right_top()),
                    (art.right_bottom() - vec2(slant, 0.), uv.right_bottom()),
                    (art.left_bottom(), uv.left_bottom()),
                ] {
                    image.vertices.push(egui::epaint::Vertex { pos: point, uv, color: Color32::WHITE });
                }
                image.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                p.add(egui::Shape::mesh(image));
            }
            response.on_hover_text(if active.is_some() && cover.is_none() {
                format!("{name}\nNo screenshot attached. Add one in Save library → Files and preview.")
            } else { name.to_owned() });
        });
    }

    pub(in crate::app) fn worlds_tabs(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for (tab, label, mark) in [
                (WorldsTab::Library, "Save library", Mark::Library),
                (WorldsTab::Create, "New world", Mark::Planet),
                (WorldsTab::Import, "Import save", Mark::Download),
            ] {
                if pill(
                    ui,
                    label,
                    Some(mark),
                    Some(self.worlds_tab == tab),
                    true,
                    true,
                ) {
                    self.worlds_tab = tab;
                }
            }
        });
    }

    pub(in crate::app) fn worlds_body(&mut self, ui: &mut Ui, v: &View, ready: bool) {
        self.covers.pump(ui.ctx());
        let online = connected(v, ready);
        if self.worlds_tab != WorldsTab::Create && !matches!(v.link, Link::Connected) {
            self.worlds_connection_notice(ui);
        }
        match self.worlds_tab {
            WorldsTab::Library => self.world_library(ui, v, ready, online),
            WorldsTab::Create => self.create_world(ui, v, online),
            WorldsTab::Import => self.import_save(ui, ready, online),
        }
    }

    fn worlds_connection_notice(&mut self, ui: &mut Ui) {
        ui.add_space(3.);
        let opened = Frame::new()
            .fill(STEEL)
            .corner_radius(9)
            .inner_margin(Margin::symmetric(12, 7))
            .show(ui, |ui| {
                let width = ui.available_width();
                ui.set_width(width);
                let message = "Connect to the server to create, load or upload a save.";
                if width >= 515. {
                    ui.allocate_ui_with_layout(
                        vec2(width, 34.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            muted(ui, message);
                            right_row(ui, 34., |ui| {
                                pill(ui, "Connection settings", None, None, true, false)
                            })
                        },
                    )
                    .inner
                } else {
                    muted(ui, message);
                    right_row(ui, 34., |ui| {
                        pill(ui, "Connection settings", None, None, true, false)
                    })
                }
            })
            .inner;
        if opened {
            self.settings_tab = SettingsTab::Connection;
            self.go(Page::Settings);
        }
    }

    fn world_library(&mut self, ui: &mut Ui, v: &View, ready: bool, online: bool) {
        header(ui, "Save library", "Choose a session, then select the save you want to load.", Some(Mark::Library));
        let (refresh, backup) = ui.horizontal_wrapped(|ui| {
            let refresh = pill(ui, "Refresh saves", Some(Mark::Refresh), None, ready, false);
            let backup = pill(ui, "Back up local data", Some(Mark::Library), None, stopped(v, ready), false);
            (refresh, backup)
        }).inner;
        ui.add_space(8.);
        if refresh {
            self.send(Action::Worlds);
        }
        if backup {
            self.ask("Back up local saves?", "Copy save and config folders from the configured Saved paths to the maintenance folder.", "Create backup", Action::Backup);
        }

        let mut sessions = v
            .sessions
            .iter()
            .flat_map(|s| &s.sessions)
            .collect::<Vec<_>>();
        let active = v.game.as_ref().map(|g| g.active_session_name.as_str());
        let startup = v.game.as_ref().map(|g| g.auto_load_session_name.as_str());
        sessions.sort_by_key(|s| {
            (
                Some(s.session_name.as_str()) != active,
                Some(s.session_name.as_str()) != startup,
            )
        });
        let valid = |(session, save): &(String, String)| {
            sessions.iter().any(|s| {
                s.session_name == *session && s.save_headers.iter().any(|h| h.save_name == *save)
            })
        };
        if self.selected_save.as_ref().is_none_or(|key| !valid(key)) {
            self.selected_save = sessions.iter().find_map(|s| {
                s.save_headers
                    .first()
                    .map(|h| (s.session_name.clone(), h.save_name.clone()))
            });
        }
        let mut selection = self.selected_save.clone();
        let prior = selection.clone();
        let key = ui.make_persistent_id("expanded-world-session");
        let mut expanded = match ui.data(|d| d.get_temp::<Option<String>>(key)) {
            Some(None) => None,
            Some(Some(name)) if sessions.iter().any(|s| s.session_name == name) => Some(name),
            _ => selection.as_ref().map(|p| p.0.clone()).or_else(|| sessions.first().map(|s| s.session_name.clone())),
        };
        let intent = std::cell::RefCell::new(LibraryAction::None);
        let picked = prior.as_ref().and_then(|(s, n)| {
            sessions
                .iter()
                .find(|session| session.session_name == *s)
                .and_then(|session| {
                    session
                        .save_headers
                        .iter()
                        .find(|h| h.save_name == *n)
                        .map(|h| (*session, h))
                })
        });
        lanes(
            ui,
            0.62,
            |ui| {
                if sessions.is_empty() {
                    panel(ui, |ui| {
                        ui.label(display("No server sessions yet", 17.));
                        muted(
                            ui,
                            if online && v.sessions.is_none() {
                                "Reading the server's sessions. If they don't appear, select Refresh saves or check Logs."
                            } else if online {
                                "Create a world or import a save to get started."
                            } else {
                                "Start and connect to browse server sessions. Local save files remain on disk."
                            },
                        );
                    });
                }
                for session in &sessions {
                    let name = &session.session_name;
                    let open = expanded.as_ref() == Some(name);
                    panel(ui, |ui| {
                        let count = session.save_headers.len();
                        let id = ui.make_persistent_id(("session-body", name));
                        let mut body = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open);
                        let mut shown = open;
                        let (r, hit) = ui.allocate_exact_size(vec2(ui.available_width(), 51.), Sense::click());
                        hit.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, name.as_str()));
                        if hit.clicked() {
                            shown = !open;
                            expanded = shown.then(|| name.clone());
                            if shown {
                                selection = session.save_headers.first().map(|s| (name.clone(), s.save_name.clone()));
                            }
                        }
                        let p = ui.painter_at(r);
                        let hot = eased(ui.ctx(), hit.id.with("hot"), hit.hovered() || hit.has_focus());
                        p.rect_filled(r, 8., WELL.lerp_to_gamma(CONTROL, hot));
                        Mark::Library.paint(&p, r.left_center() + vec2(18., 0.), ORANGE);
                        let head = p.with_clip_rect(Rect::from_min_max(r.min + vec2(34., 0.), r.max - vec2(25., 0.)));
                        head.text(r.min + vec2(34., 5.), Align2::LEFT_TOP, name, FontId::new(16., heading_font()), TEXT);
                        let mut desc = format!("{count} {}", if count == 1 { "save" } else { "saves" });
                        if Some(name.as_str()) == active { desc.push_str("  ·  Current world"); }
                        if Some(name.as_str()) == startup { desc.push_str("  ·  Loads at startup"); }
                        head.text(r.min + vec2(34., 29.), Align2::LEFT_TOP, desc, FontId::proportional(12.), MUTED);
                        body.set_open(shown);
                        let reveal = body.openness(ui.ctx());
                        let center = r.right_center() - vec2(14., 0.);
                        let spin = egui::emath::Rot2::from_angle(reveal * std::f32::consts::FRAC_PI_2);
                        p.add(egui::Shape::line([vec2(-2., -4.), vec2(2., 0.), vec2(-2., 4.)].map(|v| center + spin*v).to_vec(), Stroke::new(1.6_f32, ORANGE)));
                        hit.on_hover_text(name);
                        body.show_body_unindented(ui, |ui| {
                            if !shown || reveal < 1. { ui.disable(); }
                            ui.add_space(5.);
                            // The page already scrolls. A nested scroll viewport inside
                            // the animated disclosure can measure at its clipped height
                            // during expansion and leave only one save visible.
                            for (i, save) in session.save_headers.iter().enumerate() {
                                let selected = selection.as_ref().is_some_and(|p| p.0 == *name && p.1 == save.save_name);
                                if ui.push_id((&name, &save.save_name, i), |ui| save_row(ui, save, selected)).inner {
                                    selection = Some((name.clone(), save.save_name.clone()));
                                }
                            }
                            if count == 0 { muted(ui, "This session has no saves yet."); }
                            ui.add_space(6.);
                            let mut auto_load = startup == Some(name.as_str());
                            if ui.add_enabled(online && count > 0, egui::Checkbox::new(
                                &mut auto_load, "Load latest save at server startup")).changed() {
                                *intent.borrow_mut() = LibraryAction::Startup(if auto_load { name.clone() } else { String::new() });
                            }
                        });
                    });
                    ui.add_space(9.);
                }
            },
            |ui| {
                panel(ui, |ui| {
                    Mark::File.labelled(ui, "Selected save", 17., 17.);
                    if let Some((session, save)) = picked {
                        let stamp = ui.make_persistent_id("save-details-transition");
                        let now = ui.input(|input| input.time);
                        let since = ui.data_mut(|d| {
                            let since = match d.get_temp::<(String, String, f64)>(stamp) {
                                Some((s, n, t)) if s == session.session_name && n == save.save_name => t,
                                None => now - 1.,
                                _ => now,
                            };
                            d.insert_temp(stamp, (session.session_name.clone(), save.save_name.clone(), since));
                            since
                        });
                        let amount = if self.reduced_motion { 1. } else { ((now - since) / 0.17).clamp(0., 1.) as f32 };
                        if amount < 1. { ui.ctx().request_repaint(); }
                        let next = ui.scope(|ui| {
                            ui.multiply_opacity(0.40 + 0.60 * amount);
                            self.world_save_details(ui, v, session, save, online)
                        }).inner;
                        if !matches!(next, LibraryAction::None) {
                            *intent.borrow_mut() = next;
                        }
                    } else {
                        ui.add_space(12.);
                        muted(ui, "Choose a save to review or load it.");
                    }
                })
            },
        );
        if selection != prior {
            ui.ctx().request_repaint();
        }
        self.selected_save = selection;
        ui.data_mut(|d| d.insert_temp(key, expanded));
        match intent.into_inner() {
            LibraryAction::None => {}
            LibraryAction::Startup(name) if name.is_empty() => self.ask(
                "Stop loading a world automatically?",
                "On the next server start, choose a world manually. Existing saves are not changed.",
                "Turn off auto-load",
                Action::AutoLoad(name),
            ),
            LibraryAction::Startup(name) => self.ask(
                "Load the latest save at startup?",
                format!("When the server starts, Satisfactory will load the most recent save from {name}."),
                "Enable auto-load", Action::AutoLoad(name)),
            LibraryAction::Load(name, advanced) => self.ask("Load this save?", format!("{name} will replace the active session. The API may pause while the world loads."), "Load save", Action::Load { name, advanced }),
            LibraryAction::Download(name) => {
                let stem = name.rsplit_once('.').filter(|(_, ext)| ext.eq_ignore_ascii_case("sav")).map_or(name.as_str(), |(name, _)| name);
                let filename = format!("{}.sav", files::save_name(stem).unwrap_or("server-save"));
                if let Some(path) = save_dialog(&filename) {
                    self.ask("Download save?", path.display().to_string(), "Download", Action::Download { name, path });
                }
            }
            LibraryAction::OpenFolder(name) => {
                if let Err(error) = Self::open_world_save_folder(v, &name) {
                    self.input_error = error.to_string();
                    self.feedback_open = true;
                }
            }
            LibraryAction::Cover(name) => {
                if let Some(path) = open_dialog("Game screenshot", &["png", "jpg", "jpeg"]) {
                    self.covers.request(&self.data_dir, &covers::key(&v.config.server, &name), Some(path), ui.ctx());
                }
            }
            LibraryAction::Mods => self.go(Page::Mods),
        }

        if v.sessions.is_some() && !matches!(v.link, Link::Connected) {
            muted(
                ui,
                "Showing the last known server saves. Live actions are unavailable.",
            );
        }
        if !v.local_saves.is_empty() {
            disclosure(
                ui,
                "local-saves",
                &format!("Local save files ({})", v.local_saves.len()),
                false,
                |ui| {
                    muted(ui, "Files found in the configured Saved locations.");
                    for (name, bytes) in &v.local_saves {
                        ui.label(mono(format!(
                            "{name} · {:.2} MiB",
                            *bytes as f64 / 1_048_576.0
                        )));
                    }
                },
            );
        }
        if v.game
            .as_ref()
            .is_some_and(|g| g.is_game_running == Some(true))
        {
            disclosure(
                ui,
                "save-active-world",
                "Save the active world",
                false,
                |ui| {
                    singleline(ui, &mut self.save_name, "New save name");
                    let valid = valid_save_name(ui, &self.save_name);
                    if pill(
                        ui,
                        "Save now",
                        Some(Mark::Library),
                        None,
                        online && valid,
                        false,
                    ) {
                        self.send(Action::Save(self.save_name.clone()));
                    }
                },
            );
        }
    }

    fn open_world_save_folder(v: &View, name: &str) -> anyhow::Result<()> {
        let installed = v.config.server.join("FactoryGame/Saved");
        let file = crate::api::local_save_location(&[&v.config.saved, &installed], name)?;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{}\"", file.display())).spawn()?;
        }
        #[cfg(not(windows))]
        std::process::Command::new("xdg-open")
            .arg(file.parent().ok_or_else(|| anyhow::anyhow!("Save has no containing folder"))?)
            .spawn()?;
        Ok(())
    }

    fn world_save_details(
        &mut self,
        ui: &mut Ui,
        v: &View,
        session: &Session,
        save: &SaveHeader,
        online: bool,
    ) -> LibraryAction {
        ui.add_space(12.);
        ui.label(display(&save.save_name, 21.));
        muted(ui, saved_at(save));
        let cover_key = covers::key(&v.config.server, &session.session_name);
        self.covers
            .request(&self.data_dir, &cover_key, None, ui.ctx());
        if let Some(cover) = self.covers.current.get(&cover_key).and_then(Option::as_ref) {
            ui.add(
                egui::Image::new(cover)
                    .max_width(ui.available_width())
                    .max_height(120.)
                    .corner_radius(7),
            );
        }
        ui.add_space(8.);
        for (key, value) in [
            ("Session", session.session_name.clone()),
            ("Play time", duration(save)),
            ("Save type", save_kind(save).into()),
        ] {
            ui.separator();
            split_meta(ui, key, &value);
        }
        if !save.map_name.is_empty() || save.build_version.is_some() {
            ui.add_space(6.);
            muted(
                ui,
                format!(
                    "{}{}",
                    save.map_name,
                    save.build_version
                        .map(|n| format!(" · Game CL {n}"))
                        .unwrap_or_default()
                )
                .trim_start_matches(" · "),
            );
        }
        if save.is_modded_save != Some(false)
            && v.mod_controls
                .as_ref()
                .is_some_and(|state| !state.disabled.is_empty())
        {
            ui.label(
                RichText::new(
                    "Some mods are disabled. SatisHost checks this world before loading it.",
                )
                .color(ORANGE),
            );
            if pill(ui, "Manage server mods", None, None, true, false) {
                return LibraryAction::Mods;
            }
        }
        ui.add_space(13.);
        let mut action = LibraryAction::None;
        ui.horizontal_wrapped(|ui| {
            if pill(ui, "Load save", Some(Mark::Play), None, online, true) {
                action = LibraryAction::Load(
                    save.save_name.clone(),
                    save.is_creative_mode_enabled.unwrap_or(false),
                );
            }
        });
        ui.add_space(5.);
        disclosure(ui, ("save-file-actions", session.session_name.as_str()), "Files and preview", false, |ui| {
            ui.horizontal_wrapped(|ui| {
                if pill(ui, "Export .sav", Some(Mark::Download), None, online, false) {
                    action = LibraryAction::Download(save.save_name.clone());
                }
                if pill(ui, "Open folder", Some(Mark::Folder), None, true, false) {
                    action = LibraryAction::OpenFolder(save.save_name.clone());
                }
                if pill(ui, "Choose screenshot", Some(Mark::Picture), None, true, false) {
                    action = LibraryAction::Cover(session.session_name.clone());
                }
            });
            muted(ui, "The game server does not send a save thumbnail. You can attach a screenshot to this session.");
        });
        if let Some(message) = &self.covers.notice {
            muted(ui, message);
        }
        action
    }

    fn create_starting_area(&mut self, ui: &mut Ui) {
        ui.add_enabled_ui(!self.custom_map, |ui| {
            art::random_start_card(ui, &mut self.world_random_region);
            art::region_picker(ui, &mut self.region, &mut self.world_random_region);
            art::region_guide(ui, self.region, self.world_random_region);
        });
    }

    pub(in crate::app) fn create_world(&mut self, ui: &mut Ui, v: &View, online: bool) {
        let title = |ui: &mut Ui| {
            header(
                ui,
                "Create a world",
                "Pick a starting area and name your session.",
                Some(Mark::Planet),
            );
        };
        if ui.available_width() >= 660. {
            ui.horizontal_top(|ui| {
                ui.vertical(title);
                right_row(ui, 54., |ui| {
                    muted(ui, "Four starting areas · one map");
                });
            });
        } else {
            title(ui);
        }
        // On a short or narrow canvas the required first input must not be
        // buried beneath two rows of photographs.
        let use_after_form =
            self.quick.rendering || ui.available_width() < 655. || ui.clip_rect().height() < 550.;
        if !use_after_form {
            self.create_starting_area(ui);
            ui.add_space(8.);
        }
        panel(ui, |ui| {
            let label = ui
                .horizontal_wrapped(|ui| {
                    let label = Mark::Library.labelled(ui, "Name your world", 19., 18.);
                    ui.label(RichText::new("Required").size(11.).color(ORANGE));
                    label
                })
                .inner;
            muted(
                ui,
                "Use a unique session name to find it later in the save library.",
            );
            let w = ui.available_width();
            world_input(ui, &mut self.session_name, "e.g. Copper Coast", w, 46.)
                .labelled_by(label.id);
            valid_save_name(ui, &self.session_name);
            custom_map_disclosure(ui, &mut self.custom_map, &mut self.map, &mut self.custom_region);
        });
        if use_after_form {
            ui.add_space(6.);
            self.create_starting_area(ui);
        }
        ui.add_space(6.);
        let changelist = v
            .query
            .as_ref()
            .map(|q| q.changelist)
            .filter(|cl| *cl != 0)
            .or(v.install.changelist);
        panel(ui, |ui| self.world_draft.show(ui, changelist));
        let settings = self.world_draft.settings(changelist);
        let invalid = if self.session_name.trim().is_empty() {
            Some("Enter a session name to create the world.")
        } else if files::save_name(&self.session_name).is_err() {
            Some("Fix the session name above.")
        } else if self.custom_map && !self.map.trim().starts_with('/') {
            Some("Enter the map package path. It must start with /.")
        } else {
            None
        };
        ui.add_space(6.);
        let active = v
            .game
            .as_ref()
            .is_some_and(|g| g.is_game_running == Some(true));
        let (heading, help, destination) = match v.link {
            Link::Connected if !online => (
                "Server busy",
                "Wait for the current server action to finish.",
                None,
            ),
            Link::Connected if invalid.is_some() || settings.is_err() => (
                "Finish your world draft",
                "The server is connected. Check the details below before creating the world.",
                None,
            ),
            Link::Connected if active => (
                "Ready to create",
                "The new world will replace the currently loaded session, not delete its saves.",
                None,
            ),
            Link::Connected => (
                "Ready to create",
                "Creates your new world and loads it on this server.",
                None,
            ),
            Link::Checking | Link::Starting | Link::Loading => (
                "Server not ready",
                "Wait for the server to connect. Your draft stays here.",
                None,
            ),
            Link::Offline if !self.quick.rendering => (
                "Server offline",
                "Start the server to create this world. You can prepare its settings now.",
                Some((Page::Overview, "Open Server")),
            ),
            Link::Offline => (
                "Server offline",
                "Start the server in Quick Start before creating a world.",
                None,
            ),
            _ => (
                "Server not connected",
                "Finish connecting to the server before creating the world. Your draft stays here.",
                Some((Page::Settings, "Connection settings")),
            ),
        };
        let mut create = false;
        panel(ui, |ui| {
            ui.label(display(heading, 16.));
            muted(ui, help);
            if let Some(issue) = invalid.filter(|_| online) {
                muted(ui, issue);
            }
            if let Err(problem) = &settings
                && online
            {
                ui.label(RichText::new(problem.as_str()).color(ORANGE));
            }
            ui.horizontal_wrapped(|ui| {
                create = create_world_call(ui, online && invalid.is_none() && settings.is_ok())
                    .clicked();
                if let Some((page, label)) = destination
                    && button(ui, true, label)
                {
                    if page == Page::Settings {
                        self.settings_tab = SettingsTab::Connection;
                    }
                    self.go(page);
                }
            });
        });
        if let (true, Ok(settings)) = (create, settings) {
            let (map, region) = if self.custom_map {
                (
                    self.map.trim().to_owned(),
                    self.custom_region.trim().to_owned(),
                )
            } else if self.world_random_region {
                (String::new(), String::new())
            } else {
                (String::new(), art::REGIONS[self.region].id.into())
            };
            let creative = settings.has_creative_rules();
            let (title, confirm) = if creative {
                ("Create a creative world?", "Create creative world")
            } else {
                ("Create this world?", "Create world")
            };
            self.ask(
                title,
                format!(
                    "{} will become the active session. {}",
                    self.session_name.trim(),
                    self.world_draft.review(&settings)
                ),
                confirm,
                Action::Create {
                    name: self.session_name.clone(),
                    region,
                    map,
                    settings,
                },
            );
        }
    }

    pub(in crate::app) fn import_save(&mut self, ui: &mut Ui, ready: bool, online: bool) {
        header(
            ui,
            "Import a save",
            "Copy an existing Satisfactory world save to this server.",
            None,
        );
        lanes(
            ui,
            0.655,
            |ui| {
                panel(ui, |ui| {
                    ui.label(display("Upload a local save", 18.));
                    ui.add_space(14.);
                    let label = ui.label(display("Save file", 14.));
                    let path = std::path::Path::new(self.import_path.trim());
                    let name = path.file_name().and_then(|n| n.to_str());
                    let browse = save_file_picker(ui, name, &self.import_path, label.id, ready);
                    if browse && let Some(path) = open_dialog("Satisfactory save", &["sav"]) {
                        self.import_name = path
                            .file_stem()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        self.import_path = path.display().to_string();
                    }
                    disclosure(ui, "import-save-path", "Enter a file path", false, |ui| {
                        world_input(
                            ui,
                            &mut self.import_path,
                            "Absolute path to a .sav file",
                            ui.available_width(),
                            40.,
                        )
                        .labelled_by(label.id);
                    });
                    ui.add_space(15.);
                    let label = ui.label(display("Save name on server", 14.));
                    ui.horizontal(|ui| {
                        let width = ui.available_width();
                        world_input(
                            ui,
                            &mut self.import_name,
                            "A new name without .sav",
                            width - 34.,
                            44.,
                        )
                        .labelled_by(label.id);
                        muted(ui, ".sav");
                    });
                    let path = std::path::Path::new(self.import_path.trim());
                    let path_ok = path.is_absolute()
                        && path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("sav"));
                    if !self.import_path.trim().is_empty() && !path_ok {
                        muted(ui, "Choose an absolute path to a .sav file.");
                    }
                    let upload_ok = valid_save_name(ui, &self.import_name) && path_ok;
                    ui.add_space(14.);
                    ui.separator();
                    ui.add_space(12.);
                    right_row(ui, 42., |ui| {
                        if pill(
                            ui,
                            "Upload save",
                            Some(Mark::Upload),
                            None,
                            online && upload_ok,
                            true,
                        ) {
                            self.ask(
                                "Upload this save?",
                                format!(
                                    "Copy {} to the server as {}.",
                                    self.import_path, self.import_name
                                ),
                                "Upload save",
                                Action::Upload {
                                    name: self.import_name.clone(),
                                    path: PathBuf::from(self.import_path.trim()),
                                },
                            );
                        }
                    });
                })
            },
            |ui| {
                panel(ui, |ui| {
                    ui.label(display("After upload", 18.));
                    ui.add_space(9.);
                    muted(ui, "Import and loading are separate.");
                    ui.add_space(8.);
                    for (i, (mark, title, text)) in [
                        (
                            Mark::Upload,
                            "Copy to server",
                            "The original stays on your PC.",
                        ),
                        (
                            Mark::Folder,
                            "Find it in Save Library",
                            "The copy appears with its new name.",
                        ),
                        (
                            Mark::Play,
                            "Load it when ready",
                            "Your current world keeps running.",
                        ),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if i > 0 {
                            ui.separator();
                        }
                        ui.horizontal(|ui| {
                            icon_block(ui, mark);
                            ui.vertical(|ui| {
                                ui.label(display(title, 14.));
                                muted(ui, text);
                            });
                        });
                        ui.add_space(5.);
                    }
                    Frame::new()
                        .fill(Color32::from_gray(43))
                        .corner_radius(8)
                        .inner_margin(10)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            muted(ui, "Uploading does not switch worlds.");
                        });
                })
            },
        );
    }
}

fn save_file_picker(
    ui: &mut Ui,
    name: Option<&str>,
    path: &str,
    labelled_by: egui::Id,
    ready: bool,
) -> bool {
    Frame::new()
        .fill(Color32::from_gray(43))
        .corner_radius(9)
        .inner_margin(12)
        .show(ui, |ui| {
            const ROW_HEIGHT: f32 = 34.;
            const ICON_SIZE: f32 = 32.;
            const GAP: f32 = 9.;
            let width = ui.available_width();
            ui.set_width(width);
            let along = width >= 258.;
            let title = name.unwrap_or("Choose a .sav file");
            let hint = if name.is_some() {
                "Selected from this PC"
            } else {
                "Use an existing Satisfactory save."
            };
            let browse = ui
                .allocate_ui_with_layout(
                    vec2(width, ROW_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = GAP;
                        let (slot, _) =
                            ui.allocate_exact_size(Vec2::splat(ICON_SIZE), Sense::hover());
                        // Let the button and the label share the same finite row
                        // even if the filename has to be elided at a larger scale.
                        let label_width =
                            (ui.available_width() - if along { 98. } else { 0. }).max(24.);
                        let font = FontId::new(15., heading_font());
                        let label = ui
                            .allocate_ui_with_layout(
                                vec2(label_width, ROW_HEIGHT),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.set_max_width(label_width);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(title).font(font.clone()).color(TEXT),
                                        )
                                        .truncate(),
                                    )
                                    .labelled_by(labelled_by)
                                    .on_hover_text(if path.is_empty() { title } else { path })
                                },
                            )
                            .inner;
                        let y = label.rect.center().y
                            + dashboard_art::optical_offset(ui.painter(), font);
                        let art = Pos2::new(slot.center().x, y);
                        ui.painter().rect_filled(
                            Rect::from_center_size(art, Vec2::splat(ICON_SIZE)),
                            7.,
                            ACTIVE,
                        );
                        Mark::File.paint(ui.painter(), art, ORANGE);
                        along
                            && right_row(ui, ROW_HEIGHT, |ui| {
                                pill(ui, "Browse…", None, None, ready, false)
                            })
                    },
                )
                .inner;
            ui.horizontal(|ui| {
                ui.add_space(ICON_SIZE + GAP);
                muted(ui, hint);
            });
            if along {
                browse
            } else {
                right_row(ui, ROW_HEIGHT, |ui| {
                    pill(ui, "Browse…", None, None, ready, false)
                })
            }
        })
        .inner
}

fn icon_block(ui: &mut Ui, mark: Mark) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(32.), Sense::hover());
    ui.painter().rect_filled(r, 7., ACTIVE);
    mark.paint(ui.painter(), r.center(), ORANGE);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Screen {
        hub: Hub,
        view: View,
        ctx: egui::Context,
        width: f32,
        time: f64,
        labels: Vec<(String, Rect)>,
    }

    impl Screen {
        fn new(width: f32) -> Self {
            let mut view = View {
                link: Link::Connected,
                ..View::default()
            };
            view.sessions = Some(serde_json::from_value(serde_json::json!({
                "sessions": [
                    {"sessionName":"Copper Coast","saveHeaders":[
                        {"saveName":"Coast main","saveDateTime":"2026-11-27T18:05:00Z","playDurationSeconds":23040,"isModdedSave":false},
                        {"saveName":"Coast earlier","saveDateTime":"2026-11-27T18:00:00Z","playDurationSeconds":22740,"isModdedSave":false}
                    ]},
                    {"sessionName":"Steel Ridge","saveHeaders":[{"saveName":"Ridge main"}]}
                ]
            })).unwrap());
            let ctx = egui::Context::default();
            theme(&ctx);
            let (tx, _rx) = std::sync::mpsc::channel();
            let hub = Hub::with_worker(Handle {
                tx,
                view: std::sync::Arc::new(std::sync::Mutex::new(std::sync::Arc::new(view.clone()))),
                log: crate::process::Log::default(),
            });
            let mut s = Self {
                hub,
                view,
                ctx,
                width,
                time: 0.0,
                labels: Vec::new(),
            };
            s.frame(Vec::new());
            s.frame(Vec::new());
            s
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.frame_after(0.1, events);
        }

        fn frame_after(&mut self, tick: f64, events: Vec<egui::Event>) {
            self.time += tick;
            let canvas = Rect::from_min_size(Pos2::ZERO, vec2(self.width, 1700.));
            let output = self.ctx.run(
                egui::RawInput {
                    screen_rect: Some(canvas),
                    events,
                    time: Some(self.time),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .show(ctx, |ui| {
                            self.hub.worlds_tabs(ui);
                            self.hub.worlds_body(ui, &self.view, true);
                        });
                },
            );
            self.labels = output
                .shapes
                .iter()
                .filter_map(|item| match &item.shape {
                    egui::Shape::Text(t) => {
                        let rect = t
                            .visual_bounding_rect()
                            .intersect(canvas)
                            .intersect(item.clip_rect);
                        rect.is_positive()
                            .then(|| (t.galley.text().to_owned(), rect))
                    }
                    _ => None,
                })
                .collect();
        }

        fn label(&self, name: &str) -> Rect {
            self.labels
                .iter()
                .rev()
                .find(|(text, _)| text == name)
                .unwrap_or_else(|| {
                    panic!("missing {name:?} at {} pt: {:?}", self.width, self.labels)
                })
                .1
        }

        fn click(&mut self, label: &str) {
            let pos = self.label(label).center();
            for pressed in [true, false] {
                self.frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            self.frame(Vec::new());
        }
    }

    fn pointer(pos: Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn key(key: egui::Key, pressed: bool) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    #[test]
    fn custom_map_disclosure_keeps_header_fixed_and_moves_the_next_panel_continuously() {
        const DISCLOSURE: &str = "Advanced: Custom map package";
        for width in [360., 1034.] {
            let mut s = Screen::new(width);
            s.ctx.style_mut(|style| style.animation_time = 0.18);
            s.click("New world");
            let before = s.label("World rules").top();
            let header = s.label(DISCLOSURE);
            let official_y = s.label("Grass Fields").top();
            let interval = 1. / 60.;
            s.frame_after(interval, pointer(header.center(), true));
            s.frame_after(interval, pointer(header.center(), false));
            let start_y = s.label("World rules").top();
            assert!(s.hub.custom_map && start_y >= before - 1.);
            let mut last = start_y;
            let mut forward = 0;
            for _ in 0..16 {
                s.frame_after(interval, Vec::new());
                let y = s.label("World rules").top();
                assert!(y >= last - 1., "width {width}: {last} -> {y}");
                if y > last + 1. {
                    forward += 1;
                }
                last = y;
            }
            assert!(forward > 2 && last > before + 40.);
            assert_eq!(header, s.label(DISCLOSURE));
            if width > 660. {
                assert_eq!(official_y, s.label("Grass Fields").top());
            }
            s.label("Starting location ID");
            s.frame_after(interval, pointer(header.center(), true));
            s.frame_after(interval, pointer(header.center(), false));
            assert!(!s.hub.custom_map);
            let mut reverse = 0;
            for _ in 0..16 {
                s.frame_after(interval, Vec::new());
                let y = s.label("World rules").top();
                assert!(y <= last + 1., "width {width}: {last} -> {y}");
                if y < last - 1. {
                    reverse += 1;
                }
                last = y;
            }
            assert!(reverse > 2 && (last - before).abs() < 1.);
            assert_eq!(header, s.label(DISCLOSURE));
            assert!(!s.labels.iter().any(|(label, _)| label == "Map package path"));
        }
    }

    #[test]
    fn custom_map_disclosure_keyboard_reduced_motion_and_exact_world_options() {
        let mut s = Screen::new(1034.);
        s.ctx.style_mut(|style| style.animation_time = 0.);
        s.hub.session_name = "Custom draft".into();
        s.click("New world");
        let header = s.label("Advanced: Custom map package");
        let original = s.label("World rules").top();
        s.click("Advanced: Custom map package");
        assert!(s.hub.custom_map);
        assert_eq!(header, s.label("Advanced: Custom map package"));
        s.label("Starting location ID");
        s.frame_after(1. / 60., key(egui::Key::Space, true));
        assert!(!s.hub.custom_map);
        assert!(!s.labels.iter().any(|(label, _)| label == "Map package path"));
        assert_eq!(original, s.label("World rules").top());
        s.frame_after(1. / 60., key(egui::Key::Space, false));
        s.frame_after(1. / 60., key(egui::Key::Enter, true));
        assert!(s.hub.custom_map);
        s.label("Starting location ID");
        s.frame_after(1. / 60., key(egui::Key::Enter, false));
        s.hub.map = "/Game/Mods/CustomMap".into();
        s.hub.custom_region = "CustomStart".into();
        s.frame(Vec::new());
        s.frame(Vec::new());
        s.click("Create world");
        assert!(matches!(&s.hub.confirm.as_ref().unwrap().action,
            Action::Create { map, region, .. } if map == "/Game/Mods/CustomMap" && region == "CustomStart"));
    }

    #[test]
    fn loaded_badge_only_paints_the_linked_session_image_without_resizing() {
        let mut s = Screen::new(900.);
        super::super::power_preview::world(&mut s.view, true);
        let k = covers::key(&s.view.config.server, "Copper Works");
        let tex = s.ctx.load_texture("test screenshot",
            egui::ColorImage::new([12, 8], ORANGE), egui::TextureOptions::LINEAR);
        let image = tex.id();
        s.hub.covers.current.insert(k.clone(), Some(tex));
        let mut paint = |time: f64| s.ctx.run(egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 320.))),
            time: Some(time),
            ..Default::default()
        }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| s.hub.loaded_world_badge(ui, &s.view));
            });
        });
        let with = paint(1.);
        drop(paint);
        s.hub.covers.current.insert(k, None);
        let without = s.ctx.run(egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 320.))),
            time: Some(1.5),
            ..Default::default()
        }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| s.hub.loaded_world_badge(ui, &s.view));
            });
        });
        let text = |out: &egui::FullOutput| out.shapes.iter().find_map(|item| match &item.shape {
            egui::Shape::Text(t) if t.galley.text() == "Copper Works" => Some(t.pos),
            _ => None,
        });
        assert!(text(&with).is_some());
        assert_eq!(text(&with), text(&without));
        assert!(with.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Mesh(m) if m.texture_id == image)));
        assert!(!without.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Mesh(m) if m.texture_id == image)));
    }

    #[test]
    fn library_selects_real_save_and_keeps_details_in_viewport_lanes() {
        for width in [360.0, 1034.0] {
            let mut s = Screen::new(width);
            let left = s.label("Coast earlier");
            let right = s.label("Selected save");
            if width < 705. {
                assert!(right.top() > left.bottom());
            } else {
                assert!(right.left() > left.right());
            }
            s.click("Coast earlier");
            s.click("Load save");
            assert!(matches!(&s.hub.confirm.as_ref().unwrap().action,
                Action::Load { name, advanced: false } if name == "Coast earlier"));
            s.hub.confirm = None;
            assert!(!s.labels.iter().any(|(n, _)| n == "Export .sav"));
            s.click("Files and preview");
            s.frame_after(0.3, Vec::new());
            assert!(s.labels.iter().any(|(n, _)| n == "Export .sav"));
            s.click("Steel Ridge");
            s.frame_after(0.3, Vec::new());
            assert!(s.labels.iter().any(|(name, _)| name == "Ridge main"));
        }
    }

    #[test]
    fn import_picker_button_and_filename_align_and_connection_opens_settings() {
        for width in [290.0, 360.0, 1034.0] {
            let mut s = Screen::new(width);
            s.click("Import save");
            let file_name = s.label("Choose a .sav file");
            let browse = s.label("Browse…");
            if width >= 360. {
                assert!(
                    (browse.center().y - file_name.center().y).abs() <= 2.,
                    "{width}"
                );
                assert!(browse.left() > file_name.right(), "{width}");
            } else {
                assert!(browse.top() > file_name.bottom(), "{width}");
            }
            s.view.link = Link::Offline;
            s.frame(Vec::new());
            s.click("Connection settings");
            assert!(s.hub.page == Page::Settings);
            assert!(s.hub.settings_tab == SettingsTab::Connection);
        }
    }

    #[test]
    fn offline_world_keeps_draft_but_never_creates_until_connected() {
        for width in [360., 1034.] {
            let mut s = Screen::new(width);
            s.view.link = Link::Offline;
            s.hub.session_name = "Offline draft".into();
            s.click("New world");
            s.click("Reset to standard rules");
            assert_eq!(
                s.hub.world_draft.settings(None).unwrap(),
                Default::default()
            );
            s.click("Resources");
            s.click("Fossil-rich");
            s.click("Create world");
            assert!(s.hub.confirm.is_none());
            s.label("Server offline");
            s.click("Open Server");
            assert!(s.hub.page == Page::Overview);
            assert!(s.hub.world_draft.settings(None).is_err());
            s.view.install.changelist = Some(crate::api::world_creation::GAME_MODE_MIN_CL);
            s.view.link = Link::Connected;
            s.frame(Vec::new());
            s.click("Create world");
            assert!(matches!(&s.hub.confirm.as_ref().unwrap().action,
                Action::Create {settings, ..} if settings.has_game_modes()));
        }
    }

    #[test]
    fn new_world_rules_reach_create_and_never_leak_into_import() {
        use crate::api::world_creation::{CreativeRule, NodePurity, NodeRandomization};
        let mut s = Screen::new(1040.);
        s.view.install.changelist = Some(crate::api::world_creation::GAME_MODE_MIN_CL);
        s.hub.session_name = "Rule Test".into();
        s.click("New world");
        assert!(s.labels.iter().any(|(name, _)| name == "Costs"));
        assert!(
            s.labels
                .iter()
                .any(|(name, _)| name == "Reset to standard rules")
        );
        // Clicking a tab alone must not change game mode.
        s.click("Creative");
        s.click("Create world");
        assert!(
            !s.hub
                .confirm
                .as_ref()
                .unwrap()
                .detail
                .contains("permanently")
        );
        s.hub.confirm = None;
        s.click("Resources");
        s.click("Basic-rich");
        s.click("All pure");
        s.click("Costs");
        s.click("+"); // last of three is the electricity multiplier
        s.click("Creative");
        s.click("No power");
        s.click("3");
        s.click("Create world");
        let confirm = s.hub.confirm.as_ref().unwrap();
        assert!(
            confirm
                .detail
                .contains("Achievements will be permanently disabled")
        );
        let Action::Create { settings, .. } = &confirm.action else {
            panic!("wrong worker action")
        };
        assert_eq!(settings.power_cost, 200);
        assert_eq!(settings.node_randomization, NodeRandomization::BasicRich);
        assert_eq!(settings.node_purity, NodePurity::AllPure);
        assert!(settings.creative_rules.contains(&CreativeRule::NoPower));
        assert_eq!(settings.starting_tier, Some(3));
        s.hub.confirm = None;
        s.click("Unlock all tiers");
        s.click("Create world");
        assert!(
            matches!(&s.hub.confirm.as_ref().unwrap().action, Action::Create {settings, ..}
            if settings.starting_tier.is_none() && settings.creative_rules.contains(&CreativeRule::UnlockAllTiers))
        );
        s.hub.confirm = None;
        s.click("Import save");
        assert!(!s.labels.iter().any(|(l, _)| l == "World rules"));
        s.click("New world");
        s.click("Reset to standard rules");
        s.click("Create world");
        assert!(
            matches!(&s.hub.confirm.as_ref().unwrap().action, Action::Create {settings, ..}
            if settings == &Default::default())
        );
    }

    #[test]
    fn create_and_import_preserve_real_lifecycle_actions() {
        for width in [360.0, 1034.0] {
            let mut s = Screen::new(width);
            s.hub.session_name = "New Coast".into();
            s.click("New world");
            if width < 655. {
                assert!(s.label("Name your world").top() < s.label("Grass Fields").top());
            } else {
                assert!(s.label("Name your world").top() > s.label("Grass Fields").top());
            }
            s.click("Random starting area");
            s.click("Create world");
            assert!(
                matches!(&s.hub.confirm.as_ref().unwrap().action, Action::Create {region, ..} if region.is_empty())
            );
            s.hub.confirm = None;
            s.click("Rocky Desert"); // a tile takes precedence over random
            s.click("Create world");
            assert!(matches!(&s.hub.confirm.as_ref().unwrap().action,
                Action::Create { name, region, map, settings } if !settings.has_game_modes() && !settings.has_creative_rules() && name == "New Coast" && region == "Rocky Desert" && map.is_empty()));
            s.hub.confirm = None;
            let path = std::env::temp_dir().join("Coast from this PC.sav");
            s.hub.import_path = path.display().to_string();
            s.hub.import_name = "Coast imported".into();
            s.click("Import save");
            s.label("Coast from this PC.sav");
            let left = s.label("Upload a local save");
            let right = s.label("After upload");
            if width < 705. {
                assert!(right.top() > left.bottom());
            } else {
                assert!(right.left() > left.right());
            }
            s.click("Upload save");
            assert!(matches!(&s.hub.confirm.as_ref().unwrap().action,
                Action::Upload { name, path: chosen } if name == "Coast imported" && chosen == &path));
        }
    }
}

pub(super) fn world_input(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    height: f32,
) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .margin(Margin::symmetric(12, 8))
            .font(FontId::proportional(16.))
            .background_color(CONTROL)
            .vertical_align(Align::Center)
            .min_size(vec2(24., height))
            .desired_width((width - 24.).max(24.)),
    )
}

use super::{MUTED, ORANGE, STEEL, TEXT};
use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2,
};

pub fn nav_icon(p: &Painter, center: Pos2, index: usize, color: Color32) {
    let at = |x, y| center + vec2(x, y);
    let s = Stroke::new(1.45_f32, color);
    let line = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            s,
        ));
    };
    match index {
        0 => {
            for x in [-6., 1.] {
                for y in [-6., 1.] {
                    p.rect_stroke(
                        Rect::from_min_size(at(x, y), vec2(5., 5.)),
                        0.,
                        s,
                        egui::StrokeKind::Inside,
                    );
                }
            }
        }
        1 => {
            line(&[
                (-7., 4.),
                (-3., -4.),
                (0., 0.),
                (4., -6.),
                (7., 4.),
                (-7., 4.),
            ]);
        }
        2 => {
            line(&[(-6., 2.), (-6., 6.), (6., 6.), (6., 2.)]);
            line(&[(0., -7.), (0., 2.)]);
            line(&[(-3., -1.), (0., 2.), (3., -1.)]);
        }
        3 => {
            line(&[
                (-6., -3.),
                (0., -7.),
                (6., -3.),
                (6., 4.),
                (0., 7.),
                (-6., 4.),
                (-6., -3.),
                (0., 0.),
                (6., -3.),
            ]);
            line(&[(0., 0.), (0., 7.)]);
        }
        4 => {
            for (y, x) in [(-5., -2.), (0., 3.), (5., -3.)] {
                line(&[(-7., y), (7., y)]);
                p.rect_filled(Rect::from_center_size(at(x, y), vec2(3., 4.)), 0., color);
            }
        }
        _ => {
            line(&[(-6., -4.), (-2., 0.), (-6., 4.)]);
            line(&[(0., 4.), (6., 4.)]);
        }
    }
}

pub struct Region {
    pub label: &'static str,
    pub id: &'static str,
    pub terrain: &'static str,
    pub guide: &'static str,
    bytes: &'static [u8],
}

pub const REGIONS: [Region; 4] = [
    Region {
        label: "Grass Fields",
        id: "Grass Fields",
        terrain: "Open meadows",
        guide: "Gentle terrain with room to build. Expect to connect distant resource sites.",
        bytes: include_bytes!("../../assets/worlds/grassy-fields.png"),
    },
    Region {
        label: "Rocky Desert",
        id: "Rocky Desert",
        terrain: "Coastal shelves",
        guide: "A balanced coast with water, space and a useful mix of nearby resources.",
        bytes: include_bytes!("../../assets/worlds/rocky-desert.png"),
    },
    Region {
        label: "Northern Forest",
        id: "Northern Forest",
        terrain: "Wooded ridges",
        guide: "Rich deposits in dense woodland. Plan for tight spaces and changes in elevation.",
        bytes: include_bytes!("../../assets/worlds/northern-forest.png"),
    },
    Region {
        label: "Dune Desert",
        id: "DuneDesert",
        terrain: "Wide dunes",
        guide: "Wide spaces and plentiful ore. Water and early biomass take more planning.",
        bytes: include_bytes!("../../assets/worlds/dune-desert.png"),
    },
];

fn portrait(ctx: &egui::Context, index: usize) -> egui::TextureHandle {
    let id = egui::Id::new(("starting-area-texture", index));
    if let Some(handle) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return handle;
    }
    let src = image::load_from_memory_with_format(REGIONS[index].bytes, image::ImageFormat::Png)
        .expect("embedded, tested drop-zone portrait")
        .into_rgba8();
    let pixel_size = [src.width() as usize, src.height() as usize];
    let tex = ctx.load_texture(
        REGIONS[index].label,
        egui::ColorImage::from_rgba_unmultiplied(pixel_size, src.as_raw()),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

fn crop_uv(source: Vec2, dest: Vec2, zoom: f32) -> Rect {
    let a = source.x / source.y;
    let b = dest.x / dest.y.max(1.0);
    let size = if b > a {
        vec2(1.0, a / b)
    } else {
        vec2(b / a, 1.0)
    };
    Rect::from_center_size(pos2(0.5, 0.50), size * (0.975 / zoom))
}

/// A native toggle-card; the four photographs use the gallery's cached textures.
/// Slanted mesh boundaries are real image geometry, not transparent raster assets.
pub(super) fn random_start_card(ui: &mut egui::Ui, selected: &mut bool) -> egui::Response {
    const LABEL: &str = "Random starting area";
    let width = ui.available_width().min(ui.clip_rect().width()).max(90.);
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, 62.), egui::Sense::click());
    let sweep_id = response.id.with("random-portrait-sweep-start");
    let now = ui.input(|i| i.time);
    let animated = ui.style().animation_time > 0.;
    if response.clicked() {
        *selected = !*selected;
        ui.ctx().data_mut(|d| {
            if animated {
                d.insert_temp(sweep_id, now);
            } else {
                d.remove::<f64>(sweep_id);
            }
        });

        response.request_focus();
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, *selected, LABEL)
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let motion = |key, on| super::eased(ui.ctx(), response.id.with(key), on);
    let active = motion("random-selected", *selected);
    let hover = motion(
        "random-hovered",
        enabled && (response.hovered() || response.has_focus()),
    );
    let press = motion(
        "random-pressed",
        enabled && response.is_pointer_button_down_on(),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(
        rect,
        12.,
        STEEL
            .lerp_to_gamma(Color32::from_rgb(72, 48, 29), active)
            .lerp_to_gamma(ORANGE, (hover * 0.10 - press * 0.06).max(0.)),
    );
    if active > 0. {
        p.rect_stroke(
            rect,
            12.,
            Stroke::new(1_f32, ORANGE.gamma_multiply(active * 0.68)),
            egui::StrokeKind::Inside,
        );
    }
    if response.has_focus() && !response.hovered() {
        p.rect_stroke(
            rect.shrink(2.),
            10.,
            Stroke::new(1_f32, super::BLUE),
            egui::StrokeKind::Inside,
        );
    }

    // Preserve enough room for the label at compact widths and give the strip
    // an intentional, bounded width on desktop rather than stretching it.
    let strip_width = (width * 0.40)
        .min(282.)
        .min((width - 139.).max(width * 0.22));
    let strip = Rect::from_min_max(
        pos2(rect.right() - 10. - strip_width, rect.top() + 8.),
        rect.right_bottom() - vec2(10., 8.),
    );
    // One activation, one left-to-right sweep. The rest of the card's
    // selection state appears immediately in reduced-motion mode.
    let elapsed = if animated {
        ui.ctx()
            .data(|d| d.get_temp::<f64>(sweep_id))
            .map(|at| (now - at) / 0.76)
    } else {
        None
    };
    let sweep = elapsed.filter(|p| (0. ..1.).contains(p)).map(|p| p as f32);
    if sweep.is_some() {
        ui.ctx().request_repaint();
    }
    start_area_strip(&p, strip, active, hover, sweep);
    let text_left = rect.left() + 14.;
    let label_max = (strip.left() - text_left - 8.).max(35.);
    let font = FontId::new(if width < 282. { 15. } else { 17. }, super::heading_font());
    let label = p.layout(LABEL.to_owned(), font, TEXT, label_max);
    let subtitle = if *selected {
        "Selected · server chooses"
    } else {
        "Let the server choose"
    };
    let narrow = width < 268. || label.rows.len() > 1;
    let top = if narrow {
        rect.center().y - label.size().y * 0.5
    } else {
        rect.top() + 10.
    };
    p.galley_with_override_text_color(
        pos2(text_left, top),
        label,
        TEXT.lerp_to_gamma(ORANGE, active),
    );
    if !narrow {
        let detail = p.layout_no_wrap(subtitle.to_owned(), FontId::proportional(12.), MUTED);
        if detail.size().x <= label_max {
            p.galley_with_override_text_color(
                pos2(text_left, rect.top() + 35.),
                detail,
                MUTED.lerp_to_gamma(ORANGE, active * 0.6),
            );
        }
    }
    response
}

fn cell_phase(sweep: f32, index: usize) -> Option<f32> {
    let phase = sweep * REGIONS.len() as f32 - index as f32;
    (0. ..1.).contains(&phase).then_some(phase)
}

fn start_area_strip(p: &Painter, rect: Rect, active: f32, hover: f32, sweep: Option<f32>) {
    let skew = (rect.width() * 0.065).clamp(2., 10.);
    let gap = if rect.width() < 75. { 1.5 } else { 3. };
    let cell = (rect.width() - skew - (REGIONS.len() - 1) as f32 * gap) / REGIONS.len() as f32;
    let base_tone = Color32::from_gray((178. + 56. * active + 8. * hover).round() as u8);
    for i in 0..REGIONS.len() {
        let phase = sweep.and_then(|sweep| cell_phase(sweep, i));
        let gleam = phase.map_or(0., |n| (std::f32::consts::PI * n).sin().powi(2));
        let tone = base_tone.lerp_to_gamma(Color32::WHITE, gleam);
        let x = rect.left() + i as f32 * (cell + gap);
        let tex = portrait(p.ctx(), i);
        let uv = crop_uv(tex.size_vec2(), vec2(cell, rect.height()), 1.0);
        let mut mesh = egui::Mesh::with_texture(tex.id());
        let corners = [
            (pos2(x + skew, rect.top()), uv.left_top()),
            (pos2(x + cell + skew, rect.top()), uv.right_top()),
            (pos2(x + cell, rect.bottom()), uv.right_bottom()),
            (pos2(x, rect.bottom()), uv.left_bottom()),
        ];
        for (pos, uv) in corners {
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv,
                color: tone,
            });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        p.add(Shape::mesh(mesh));
        if let Some(phase) = phase {
            let mut sheen = egui::Mesh::default();
            // All glint vertices remain inside this one portrait. The brighter
            // center and clear edges fade both temporally and spatially.
            let at = phase * 1.40 - 0.20;
            for (delta, ink) in [
                (-0.20, Color32::TRANSPARENT),
                (0., Color32::from_white_alpha((gleam * 125.) as u8)),
                (0.20, Color32::TRANSPARENT),
            ] {
                let progress = (at + delta).clamp(0., 1.);
                sheen.colored_vertex(pos2(x + skew + cell * progress, rect.top()), ink);
                sheen.colored_vertex(pos2(x + cell * progress, rect.bottom()), ink);
            }
            sheen
                .indices
                .extend_from_slice(&[0, 2, 3, 0, 3, 1, 2, 4, 5, 2, 5, 3]);
            p.add(Shape::mesh(sheen));
        }
    }
}

// Selection is one motion shared by the gallery, not four independent hover effects.
// We interpolate in area space and resolve to this frame's rectangles: changing
// columns, resizing or scrolling never leaves a marker at stale screen coordinates.
const TRAVEL_SECS: f64 = 0.32;

#[derive(Clone, Copy)]
struct Travel {
    start: [f32; 4],
    target: usize,
    since: f64,
}
impl Travel {
    fn settled(zone: usize, now: f64) -> Self {
        let mut start = [0.; 4];
        start[zone] = 1.;
        Self {
            start,
            target: zone,
            since: now,
        }
    }
    fn weights(self, now: f64) -> [f32; 4] {
        let t = ((now - self.since) / TRAVEL_SECS).clamp(0., 1.) as f32;
        let eased = t * t * (3. - 2. * t);
        std::array::from_fn(|i| self.start[i] * (1. - eased) + f32::from(i == self.target) * eased)
    }
    fn update(&mut self, zone: usize, now: f64, reduced: bool) -> [f32; 4] {
        if reduced {
            *self = Self::settled(zone, now);
        } else if self.target != zone {
            self.start = self.weights(now);
            self.target = zone;
            self.since = now;
        }
        self.weights(now)
    }
}

fn travel(ui: &egui::Ui, selected: usize) -> [f32; 4] {
    let id = egui::Id::new("satis-world-area-travel");
    let now = ui.input(|i| i.time);
    let reduced = ui.style().animation_time <= 0.;
    let weights = ui.ctx().data_mut(|data| {
        let tr = data.get_temp_mut_or_insert_with(id, || Travel::settled(selected, now));
        tr.update(selected, now, reduced)
    });
    if weights[selected] < 1. {
        ui.ctx().request_repaint();
    }
    weights
}

fn region(
    ui: &mut egui::Ui,
    index: usize,
    selected: bool,
    select: f32,
    height: f32,
) -> (Rect, bool) {
    let zone = &REGIONS[index];
    let (rect, r) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
    r.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            true,
            selected,
            zone.label,
        )
    });
    if ui.is_rect_visible(rect) {
        let hover = super::eased(ui.ctx(), r.id.with("hover"), r.hovered() || r.has_focus());
        let press = super::eased(ui.ctx(), r.id.with("press"), r.is_pointer_button_down_on());
        let tex = portrait(ui.ctx(), index);
        let photo = Rect::from_min_max(
            rect.min + vec2(8., 8.),
            pos2(rect.right() - 8., rect.bottom() - 79.),
        );
        ui.painter()
            .rect_filled(rect, 12.0, STEEL.lerp_to_gamma(ORANGE, hover * 0.045));
        egui::Image::new(&tex)
            .uv(crop_uv(
                tex.size_vec2(),
                photo.size(),
                1.0 + select * 0.08 + hover * 0.024,
            ))
            .corner_radius(8.0)
            .tint(Color32::from_gray(
                (215.0 + select * 34.0 + hover * 6.0 - press * 12.0) as u8,
            ))
            .paint_at(ui, photo);
        let p = ui.painter_at(rect);
        let label_pos = pos2(rect.left() + 16.0, photo.bottom() + 9.0);
        p.text(
            label_pos,
            Align2::LEFT_TOP,
            zone.label,
            FontId::new(
                if rect.width() < 137.0 { 14.0 } else { 17.0 },
                super::heading_font(),
            ),
            TEXT,
        );
        p.text(
            pos2(label_pos.x, photo.bottom() + 37.0),
            Align2::LEFT_TOP,
            zone.terrain,
            FontId::proportional(12.0),
            MUTED,
        );
        if select > 0.001 {
            p.rect_stroke(
                rect,
                12.,
                Stroke::new(2.0_f32, ORANGE.gamma_multiply(select)),
                egui::StrokeKind::Inside,
            );
        }
        let focus = super::eased(ui.ctx(), r.id.with("focus"), r.has_focus() && !r.hovered());
        if focus > 0.001 {
            p.rect_stroke(
                rect,
                12.,
                Stroke::new(2.0_f32, super::BLUE.gamma_multiply(focus)),
                egui::StrokeKind::Inside,
            );
        }
    }
    if r.clicked() {
        r.request_focus()
    }
    (rect, r.on_hover_text(zone.guide).clicked())
}

// Real portrait artwork like the game selector. Keep columns readable and bound vertical travel on small screens.
pub fn region_picker(ui: &mut egui::Ui, selected: &mut usize, random: &mut bool) -> bool {
    let width = ui.available_width();
    let columns = if width >= 655.0 {
        4
    } else if width >= 272.0 {
        2
    } else {
        1
    };
    let height = if columns == 4 {
        (width * 0.306).clamp(218.0, 312.0)
    } else if columns == 2 {
        (width * 0.34).clamp(160.0, 195.0)
    } else {
        168.0
    };
    let previous = *selected;
    let weights = travel(ui, previous);
    let fixed_amount = super::eased(ui.ctx(), ui.id().with("fixed-starting-area"), !*random);
    let mut clicked = None;
    let mut anchors = [Vec2::ZERO; 4];
    for row in 0..4 / columns {
        ui.columns(columns, |cells| {
            for (i, cell) in cells.iter_mut().enumerate() {
                let n = row * columns + i;
                let (rect, hit) = region(
                    cell,
                    n,
                    !*random && previous == n,
                    weights[n] * fixed_amount,
                    height,
                );
                anchors[n] = (rect.right_top() + vec2(-86., 17.)).to_vec2();
                if hit {
                    clicked = Some(n);
                }
            }
        });
    }
    if let Some(n) = clicked {
        *selected = n;
        *random = false;
    }
    let weights = travel(ui, *selected);
    let at = (0..4).fold(Vec2::ZERO, |v, i| v + anchors[i] * weights[i]);
    let badge = Rect::from_min_size(at.to_pos2(), vec2(76., 24.));
    let p = ui.painter();
    if fixed_amount > 0. {
        p.rect_filled(
            badge,
            8.,
            Color32::from_rgb(73, 50, 29).gamma_multiply(fixed_amount),
        );
        let c = badge.left_center() + vec2(12., 0.);
        p.add(Shape::line(
            vec![c + vec2(-4., 0.), c + vec2(-1., 3.), c + vec2(4., -3.)],
            Stroke::new(1.7_f32, ORANGE.gamma_multiply(fixed_amount)),
        ));
        p.text(
            badge.left_center() + vec2(22., 0.),
            Align2::LEFT_CENTER,
            "Selected",
            FontId::proportional(12.),
            ORANGE.gamma_multiply(fixed_amount),
        );
    }
    clicked.is_some()
}

// Reserve room for the tallest caption at the current width, not the active
// caption. Selecting a longer description cannot move the session controls.
pub fn region_guide(ui: &mut egui::Ui, selected: usize, random: bool) {
    let weights = travel(ui, selected);
    let width = ui.available_width();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let random_hint = "The server will choose the starting area.";
    let random_galley = ui
        .painter()
        .layout(random_hint.to_owned(), font.clone(), MUTED, width);
    let mut height = random_galley.size().y;
    let dominant = (0..4)
        .max_by(|a, b| weights[*a].total_cmp(&weights[*b]))
        .unwrap_or(selected);
    let captions = REGIONS.each_ref().map(|area| {
        let galley = ui
            .painter()
            .layout(area.guide.to_owned(), font.clone(), MUTED, width);
        height = height.max(galley.size().y);
        galley
    });
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Label,
            true,
            if random {
                random_hint
            } else {
                REGIONS[selected].guide
            },
        )
    });
    let ink = MUTED.gamma_multiply((weights[dominant] * 2. - 1.).clamp(0., 1.));
    let (caption, ink) = if random {
        (random_galley, MUTED)
    } else {
        (captions[dominant].clone(), ink)
    };
    ui.painter()
        .galley_with_override_text_color(rect.min, caption, ink);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn random_glint_visits_each_portrait_once_from_left_to_right() {
        for (n, expected) in [0, 1, 2, 3].into_iter().enumerate() {
            let mid = (n as f32 + 0.5) / 4.;
            let phases: Vec<_> = (0..4)
                .filter_map(|i| cell_phase(mid, i).map(|t| (i, t)))
                .collect();
            assert_eq!(phases, [(expected, 0.5)]);
        }
        assert!((0..4).all(|i| cell_phase(1., i).is_none()));
    }

    #[test]
    fn random_card_has_one_keyboard_target_and_holds_all_four_slanted_portraits() {
        for width in [288., 670., 1240.] {
            let ctx = egui::Context::default();
            super::super::theme(&ctx);
            ctx.style_mut(|s| s.animation_time = 0.);
            let available = Rect::from_min_size(Pos2::ZERO, vec2(width, 90.));
            let mut selected = false;
            for frame in 0..=2 {
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(available),
                        events: if frame == 1 {
                            vec![egui::Event::Key {
                                key: egui::Key::Space,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers::NONE,
                            }]
                        } else {
                            vec![]
                        },
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let response = random_start_card(ui, &mut selected);
                            if frame == 0 {
                                response.request_focus();
                            }
                            assert_eq!(response.rect.height(), 62.);
                        });
                    },
                );
                let images: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
                            Some(mesh)
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(images.len(), 4, "all regions, no glint when reduced motion");
                for m in images {
                    assert!(m.vertices.iter().all(|v| available.contains(v.pos)));
                    assert!(
                        m.vertices[0].pos.x > m.vertices[3].pos.x,
                        "genuine slanted silhouette"
                    );
                }
            }
            assert!(selected, "Space should toggle the whole native card");
        }
    }

    #[test]
    fn marker_moves_across_real_tiles_without_moving_the_form_and_respects_reduced_motion() {
        let ctx = egui::Context::default();
        super::super::theme(&ctx);
        let frame = |now: f64, mut selected: usize, width: f32, reduced: bool| {
            ctx.style_mut(|s| s.animation_time = if reduced { 0. } else { 0.12 });
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1200.))),
                    time: Some(now),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        region_picker(ui, &mut selected, &mut false);
                        region_guide(ui, selected, false);
                        ui.label("Session name");
                    });
                },
            );
            let at = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == label => Some(t.pos),
                        _ => None,
                    })
                    .expect("rendered label")
            };
            (at("Selected"), at("Session name"))
        };
        let (first, form) = frame(0., 0, 950., false);
        let (from, _) = frame(0.10, 3, 950., false);
        let (half, form_mid) = frame(0.26, 3, 950., false);
        let (dest, form_end) = frame(0.50, 3, 950., false);
        assert_eq!(first, from);
        assert!(half.x > first.x + 100. && half.x < dest.x - 100.);
        assert_eq!((form_mid, form_end), (form, form));
        // Retarget mid-flight without snapping to any tile.
        frame(0.51, 1, 950., false);
        let (moving, _) = frame(0.60, 1, 950., false);
        let (retargeted, _) = frame(0.60, 0, 950., false);
        assert_eq!(moving, retargeted);
        let (snap, _) = frame(0.61, 0, 950., true);
        assert_eq!(snap, first);
        // Responsive two-column layout: even when text wraps to a different
        // number of lines, the input below the picker does not shift.
        let (narrow0, form0) = frame(1., 0, 340., true);
        let (narrow3, form3) = frame(1.01, 3, 340., true);
        assert!(narrow3.y > narrow0.y + 100.);
        assert_eq!(form0, form3);
    }

    #[test]
    fn four_portraits_decode_and_are_not_repeated_or_placeholders() {
        let mut hashes = std::collections::HashSet::new();
        for area in REGIONS {
            let im = image::load_from_memory(area.bytes).unwrap();
            assert!(im.width() >= 200 && im.height() >= 420);
            assert!(hashes.insert(<sha2::Sha256 as sha2::Digest>::digest(area.bytes)));
        }
        for dest in [vec2(190., 230.), vec2(300., 90.), vec2(120., 260.)] {
            let uv = crop_uv(vec2(202., 423.), dest, 1.035);
            assert!(uv.min.x >= 0. && uv.max.x <= 1. && uv.min.y >= 0. && uv.max.y <= 1.);
            assert!((uv.width() / uv.height() * 202. / 423. - dest.x / dest.y).abs() < 0.001);
        }
    }
}

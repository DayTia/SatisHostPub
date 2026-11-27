//! Embedded artwork from the approved graphite SatisHost design.
use super::*;
use egui::{Align2, Galley, Pos2, Rect, Sense, TextureHandle};

/// A graphite sprite keeps a stable slot size, but shadows and asymmetrically
/// cut pixels don't dictate where its visible body sits next to a label.
#[derive(Clone)]
pub(in crate::app) struct Sprite {
    texture: TextureHandle,
    ink_offset: Vec2,
}

impl Sprite {
    pub(in crate::app) fn load(
        ctx: &egui::Context,
        key: egui::Id,
        name: &str,
        bytes: &[u8],
    ) -> Self {
        if let Some(sprite) = ctx.data(|data| data.get_temp::<Self>(key)) {
            return sprite;
        }
        let img = image::load_from_memory(bytes)
            .expect("embedded graphite artwork")
            .to_rgba8();
        let [w, h] = [img.width() as usize, img.height() as usize];
        let sprite = Self {
            ink_offset: ink_offset(img.as_raw(), w, h),
            texture: ctx.load_texture(
                name,
                egui::ColorImage::from_rgba_unmultiplied([w, h], img.as_raw()),
                egui::TextureOptions::LINEAR,
            ),
        };
        ctx.data_mut(|data| data.insert_temp(key, sprite.clone()));
        sprite
    }

    pub(in crate::app) fn paint(&self, p: &egui::Painter, center: Pos2, side: f32, alpha: u8) {
        let size = self.texture.size_vec2();
        let scale = side / size.x.max(size.y);
        p.image(
            self.texture.id(),
            Rect::from_center_size(center - self.ink_offset * scale, size * scale),
            Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::from_white_alpha(alpha),
        );
    }
}

fn ink_offset(rgba: &[u8], width: usize, height: usize) -> Vec2 {
    let mut columns = vec![0; width];
    let mut rows = vec![0; height];
    for (i, pixel) in rgba.chunks_exact(4).enumerate() {
        // Discard very soft shadow fringes before locating the visible ink.
        let weight = usize::from(pixel[3].saturating_sub(48));
        columns[i % width] += weight;
        rows[i / width] += weight;
    }
    let axis = |weights: &[usize]| {
        let total: usize = weights.iter().sum();
        if total == 0 {
            return 0.;
        }
        let trim = total / 40;
        let edge = |iter: &mut dyn Iterator<Item = (usize, &usize)>| {
            let mut remainder = trim;
            for (index, &weight) in iter {
                if weight > remainder {
                    return index as f32 + 0.5;
                }
                remainder -= weight;
            }
            weights.len() as f32 * 0.5
        };
        let first = edge(&mut weights.iter().enumerate());
        let last = edge(&mut weights.iter().enumerate().rev());
        let half = weights.len() as f32 * 0.5;
        // A little optical correction without making irregular silhouettes drift.
        ((first + last) * 0.5 - half).clamp(-half * 0.30, half * 0.30)
    };
    egui::vec2(axis(&columns), axis(&rows))
}

/// Offset from the center of a single-line label box to the center of the
/// type's visible body. Use a stable H/x reference rather than chasing
/// descenders or uppercase letters in each changing status.
pub(in crate::app) fn optical_offset(p: &egui::Painter, font: FontId) -> f32 {
    let sample = p.layout_no_wrap("Hx".into(), font, TEXT);
    optical_offset_from_sample(&sample)
}

fn optical_offset_from_sample(sample: &Galley) -> f32 {
    let (mut total, mut count) = (0., 0u32);
    if let Some(row) = sample.rows.first() {
        for glyph in &row.glyphs {
            if !glyph.uv_rect.is_nothing() {
                total += glyph.pos.y + glyph.uv_rect.offset.y + glyph.uv_rect.size.y * 0.5;
                count += 1;
            }
        }
    }
    if count == 0 {
        0.
    } else {
        total / count as f32 - sample.size().y * 0.5
    }
}

pub(in crate::app) fn optical_for_galley(p: &egui::Painter, galley: &Galley) -> f32 {
    galley
        .job
        .sections
        .first()
        .map_or(0., |s| optical_offset(p, s.format.font_id.clone()))
}

/// A finite row with a deliberate visible gap. Keep native Label semantics
/// and use its actual position, including egui's DPI/line-height resolution.
pub(in crate::app) fn labelled_icon(
    ui: &mut egui::Ui,
    side: f32,
    font: FontId,
    text: impl Into<String>,
    ink: Color32,
    icon: impl FnOnce(&egui::Ui, Pos2),
) -> egui::Response {
    let text = text.into();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = if side >= 24. { 10. } else { 7. };
        let (slot, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
        let sample = ui.painter().layout_no_wrap("Hx".into(), font.clone(), TEXT);
        let label = ui.add(egui::Label::new(RichText::new(&text).font(font).color(ink)).wrap());
        let axis = label.rect.top() + sample.size().y * 0.5 + optical_offset_from_sample(&sample);
        icon(ui, egui::pos2(slot.center().x, axis));
        label
    })
    .inner
}

macro_rules! glyphs {
    ($($n:ident),+ $(,)?) => {
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy)]
        pub(super) enum Glyph { $($n),+ }
        impl Glyph {
            fn source(self) -> (&'static str, &'static [u8]) {
                match self {
                    $(Self::$n => (concat!("satis-glyph-", stringify!($n)),
                        include_bytes!(concat!("../../assets/dashboard/", stringify!($n), ".png")))),+
                }
            }
        }
    }
}
glyphs!(
    server,
    worlds,
    updates,
    updates_download,
    mods,
    settings,
    logs,
    online,
    offline,
    fault,
    feed,
    join,
    metrics,
    history,
    copy,
    install,
    server_head
);

impl Glyph {
    fn sprite(self, ctx: &egui::Context) -> Sprite {
        let (name, bytes) = self.source();
        Sprite::load(ctx, egui::Id::new(name), name, bytes)
    }
    pub(super) fn paint(self, p: &egui::Painter, center: Pos2, side: f32, alpha: u8) {
        self.sprite(p.ctx()).paint(p, center, side, alpha);
    }
}

pub(super) fn page(page: Page) -> Glyph {
    match page {
        Page::Overview => Glyph::server,
        Page::Worlds => Glyph::worlds,
        Page::Steam => Glyph::updates,
        Page::Mods => Glyph::mods,
        Page::Settings => Glyph::settings,
        Page::Console => Glyph::logs,
    }
}

pub(super) fn header(which: Page) -> Glyph {
    match which {
        Page::Overview | Page::Mods => Glyph::server_head,
        Page::Steam => Glyph::updates_download,
        Page::Console => Glyph::feed,
        _ => page(which),
    }
}

pub(super) fn title(ui: &mut egui::Ui, glyph: Glyph, title: &str, size: f32) {
    labelled_icon(
        ui,
        size,
        FontId::new(size, heading_font()),
        title,
        TEXT,
        |ui, center| {
            glyph.paint(ui.painter(), center, size, 255);
        },
    );
}

pub(super) fn status(v: &View, tripped: bool) -> (Glyph, &'static str, &'static str, Color32) {
    if tripped || v.error || v.blocked {
        (Glyph::fault, "Needs attention", "Check server logs", RED)
    } else if v.stopping {
        (Glyph::offline, "Stopping", "Finishing shutdown", ORANGE)
    } else {
        match v.link {
            Link::Connected if v.game.as_ref().and_then(|g| g.is_game_running) == Some(true) => {
                (Glyph::online, "World Online", "World running", GREEN)
            }
            Link::Connected => (Glyph::online, "Server Online", "API connected", GREEN),
            Link::Starting | Link::Loading => {
                (Glyph::offline, "Starting", "Waiting for the server", ORANGE)
            }
            Link::Offline => (
                Glyph::offline,
                "World Offline",
                "Ready for the next start",
                MUTED,
            ),
            _ => (
                Glyph::offline,
                "Not connected",
                "Check server access",
                MUTED,
            ),
        }
    }
}

pub(super) fn rail_status(ui: &mut egui::Ui, v: &View, tripped: bool, simulated: bool) {
    let (glyph, label, detail, color) = status(v, tripped);
    let size = Vec2::new(ui.available_width(), 76.);
    let (r, info) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter_at(r);
    p.rect_filled(r, 10., Color32::from_gray(43));
    let headline = egui::Rect::from_min_max(
        r.left_top() + egui::vec2(44., 5.),
        r.right_bottom() - egui::vec2(8., 29.),
    );
    let text = p.with_clip_rect(headline);
    let main_font = FontId::new(12., heading_font());
    let detail_font = FontId::proportional(10.);
    let main_top = headline.top() + 5.;
    let detail_top = headline.top() + 23.;
    let axis = |top, font: FontId| {
        let sample = p.layout_no_wrap("Hx".into(), font, TEXT);
        top + sample.size().y * 0.5 + optical_offset_from_sample(&sample)
    };
    glyph.paint(
        &p,
        egui::pos2(
            r.left() + 24.,
            (axis(main_top, main_font.clone()) + axis(detail_top, detail_font.clone())) * 0.5,
        ),
        27.,
        255,
    );
    text.text(
        headline.min + egui::vec2(0., 5.),
        Align2::LEFT_TOP,
        label,
        main_font,
        color,
    );
    text.text(
        headline.min + egui::vec2(0., 23.),
        Align2::LEFT_TOP,
        detail,
        detail_font,
        MUTED,
    );
    let separator = r.bottom() - 26.;
    p.hline(
        r.left() + 9. ..=r.right() - 9.,
        separator,
        Stroke::new(1.0_f32, LINE),
    );
    let address = if simulated && matches!(v.link, Link::Connected) {
        Some(format!("LAN  192.0.2.24:{}", v.config.port))
    } else {
        network::verified_rail_address(v)
    };
    p.text(
        r.left_bottom() + egui::vec2(9., -13.),
        Align2::LEFT_CENTER,
        address.as_deref().unwrap_or("No active address"),
        FontId::proportional(10.),
        MUTED,
    );
    info.on_hover_text(format!("{label} · {detail}"));
}

pub(super) fn details_button(ui: &mut egui::Ui, enabled: bool) -> bool {
    let width = (ui.available_width() * 0.43).clamp(88., 137.);
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(width, 32.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "Server details")
    });
    let hover = eased(ui.ctx(), resp.id.with("hover"), enabled && resp.hovered());
    ui.painter()
        .rect_filled(rect, 8., Color32::from_gray(43 + (12. * hover) as u8));
    let p = ui.painter();
    let font = FontId::proportional(12.);
    let chip = rect.left_center() + Vec2::new(15., optical_offset(p, font.clone()));
    let metal = Color32::from_rgb(196, 187, 174);
    let signal = Color32::from_rgb(238, 157, 67);
    p.rect_filled(Rect::from_center_size(chip, Vec2::new(17., 14.)), 3., metal);
    p.rect_filled(Rect::from_center_size(chip, Vec2::new(14., 11.)), 2., WELL);
    p.rect_filled(
        Rect::from_center_size(chip - egui::vec2(3., 0.), Vec2::splat(4.)),
        1.,
        signal,
    );
    for branch in [-3., 3.] {
        let end = chip + egui::vec2(5., branch);
        p.line_segment(
            [chip, chip + egui::vec2(3., branch)],
            Stroke::new(0.8_f32, metal),
        );
        p.line_segment(
            [chip + egui::vec2(3., branch), end],
            Stroke::new(0.8_f32, metal),
        );
        p.circle_filled(end, 1.1, signal);
    }
    ui.painter().text(
        rect.left_center() + Vec2::new(30., 0.),
        Align2::LEFT_CENTER,
        if width >= 119. && ui.ctx().screen_rect().width() >= 800. {
            "Server details"
        } else {
            "Details"
        },
        font,
        TEXT,
    );
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprite_axis_uses_visible_body_not_a_shadow_outside_it() {
        let mut bytes = vec![0; 20 * 20 * 4];
        for y in 8..16 {
            for x in 10..16 {
                bytes[(y * 20 + x) * 4 + 3] = 255;
            }
        }
        for x in 0..20 {
            bytes[x * 4 + 3] = 35;
        }
        assert_eq!(ink_offset(&bytes, 20, 20), egui::vec2(3., 2.));
        assert_eq!(ink_offset(&[0; 16], 2, 2), Vec2::ZERO);
    }

    #[test]
    fn label_axis_stays_with_first_row_even_when_label_wraps() {
        for ppp in [1., 1.25, 1.5, 2.] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(ppp);
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(142., 30.),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_max_width(142.);
                            let font = FontId::proportional(16.);
                            let line_height = ui.fonts(|f| f.row_height(&font));
                            let mut anchor = Pos2::ZERO;
                            let response = labelled_icon(
                                ui,
                                18.,
                                font,
                                "Settings for opening your world to players",
                                TEXT,
                                |_, center| anchor = center,
                            );
                            assert!(response.rect.height() > line_height);
                            assert!(anchor.y >= response.rect.top());
                            assert!(anchor.y < response.rect.top() + line_height);
                            assert!(response.rect.left() - (anchor.x + 9.) >= 6.5);
                        },
                    );
                });
            });
        }
    }
}

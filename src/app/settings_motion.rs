use super::*;

use egui::{Id, Mesh, Rect, Shape, epaint::ClippedShape, layers::ShapeIdx};
use std::sync::Arc;

const SECONDS: f64 = 0.30;
const STATE_ID: &str = "settings-section-reflection";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct Location {
    pub(in crate::app) tab: SettingsTab,
    pub(in crate::app) nested: bool,
}

impl Location {
    pub(in crate::app) fn read(ui: &Ui, tab: SettingsTab) -> Self {
        Self {
            tab,
            nested: tab == SettingsTab::Performance
                && ui
                    .ctx()
                    .data(|d| d.get_temp::<bool>(Id::new(ID_BANDWIDTH)).unwrap_or(false)),
        }
    }

    fn rank(self) -> usize {
        super::super::SETTINGS_GROUPS
            .iter()
            .flat_map(|(_, tabs)| tabs.iter())
            .position(|(t, _)| *t == self.tab)
            .unwrap_or_default()
            * 2
            + usize::from(self.nested)
    }
}

pub(in crate::app) fn selection(
    ui: &Ui,
    marker: ShapeIdx,
    rows: &[(SettingsTab, Rect)],
    tab: SettingsTab,
) {
    let Some((_, first)) = rows.first() else {
        return;
    };
    let Some((_, target)) = rows.iter().find(|(t, _)| *t == tab) else {
        return;
    };
    // Animate relative coordinates: scrolling/relocating the rail must not make
    // the highlight chase an old screen coordinate.
    let offset = target.top() - first.top();
    let reduced = ui.style().animation_time <= 0.;
    let animated = ui.ctx().animate_value_with_time(
        ui.id().with("category-highlight"),
        offset,
        if reduced { 0. } else { 0.23 },
    );
    let rect = first.translate(egui::vec2(0., if reduced { offset } else { animated }));
    ui.painter().set(
        marker,
        Shape::Vec(vec![
            Shape::rect_filled(rect, 8., Color32::from_rgb(73, 50, 30)),
            Shape::rect_filled(
                Rect::from_center_size(
                    rect.left_center() + egui::vec2(1.5, 0.),
                    egui::vec2(3., 18.),
                ),
                1.,
                ORANGE,
            ),
        ]),
    );
}

#[derive(Clone)]
struct PendingReflection {
    to: Location,
    started: f64,
    direction: f32,
    // Shapes only, never widgets, responses, drafts or a copy of the app.
    // No paint snapshot is taken from Passwords or Connection.
    ghost: Arc<[ClippedShape]>,
    viewport: Option<(Rect, f32)>,
}

pub(in crate::app) fn clear(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<PendingReflection>(Id::new(STATE_ID)));
}

pub(in crate::app) fn compact_enter(ui: &Ui, from: Location, tab: SettingsTab) {
    if ui.style().animation_time <= 0. {
        return;
    }
    store(ui, from, Location::read(ui, tab), Arc::from([]), None);
}

fn store(
    ui: &Ui,
    from: Location,
    to: Location,
    ghost: Arc<[ClippedShape]>,
    viewport: Option<(Rect, f32)>,
) {
    let started = ui.input(|i| i.time);
    let direction = if to.rank() < from.rank() { -1. } else { 1. };
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            Id::new(STATE_ID),
            PendingReflection {
                to,
                started,
                direction,
                ghost,
                viewport,
            },
        )
    });
    ui.ctx().request_repaint();
}

/// Diagonal boundary in inline coordinates (always increasing in the direction
/// of travel). Only paint rides the boundary; the Settings UI has one origin.
#[derive(Clone, Copy)]
struct Sweep {
    viewport: Rect,
    direction: f32,
    center: f32,
    tilt: f32,
    half_width: f32,
}

impl Sweep {
    fn new(viewport: Rect, direction: f32, progress: f32) -> Self {
        let tilt = (viewport.height() * 0.19).min(viewport.width() * 0.31);
        let half_width = (viewport.width() * 0.075).clamp(18., 56.);
        let pad = tilt * 0.5 + half_width;
        // A soft take-off and landing, with most time spent inside the pane.
        let t = progress + (progress * progress * (3. - 2. * progress) - progress) * 0.67;
        Self {
            viewport,
            direction,
            center: -pad + t * (viewport.width() + 2. * pad),
            tilt,
            half_width,
        }
    }

    fn axis_at_y(self, y: f32) -> f32 {
        self.center - self.tilt * ((y - self.viewport.top()) / self.viewport.height() - 0.5)
    }

    fn screen_x(self, axis: f32) -> f32 {
        if self.direction > 0. {
            self.viewport.left() + axis
        } else {
            self.viewport.right() - axis
        }
    }

    fn unrevealed_at(self, span: Rect, y: f32) -> Rect {
        let x = self.screen_x(self.axis_at_y(y));
        if self.direction > 0. {
            Rect::from_min_max(egui::pos2(span.left().max(x), span.top()), span.max)
        } else {
            Rect::from_min_max(span.min, egui::pos2(span.right().min(x), span.bottom()))
        }
    }

    fn draw(self, ui: &Ui, ghost: &[ClippedShape]) {
        let p = ui.painter_at(self.viewport);
        // The CPU paint list allows rectangular scissors. Only the narrow old/new
        // seam uses small horizontal bands; the diffuse light hides that edge.
        // Paint a stable base on the old side so taller incoming content cannot
        // shine through the outgoing section.
        if !ghost.is_empty() {
            for band in bands(self.viewport) {
                let unvisited = self.unrevealed_at(band, band.center().y);
                if unvisited.is_positive() {
                    p.rect_filled(unvisited, 0., BASE);
                }
            }
            for old in ghost {
                let clip = self.viewport.intersect(old.clip_rect);
                if !clip.is_positive() {
                    continue;
                }
                let visible = clip.intersect(old.shape.visual_bounding_rect());
                if !visible.is_positive() {
                    continue;
                }
                if self
                    .unrevealed_at(visible, visible.top())
                    .contains_rect(visible)
                    && self
                        .unrevealed_at(visible, visible.bottom())
                        .contains_rect(visible)
                {
                    p.with_clip_rect(clip).add(old.shape.clone());
                    continue;
                }
                // Use the exact same band grid as the base. Only repeat shapes
                // that actually touch the diagonal; usually just large cards.
                for band in bands(self.viewport) {
                    let unvisited = self.unrevealed_at(band, band.center().y).intersect(clip);
                    if unvisited.is_positive() && unvisited.intersects(visible) {
                        p.with_clip_rect(unvisited).add(old.shape.clone());
                    }
                }
            }
        }

        p.add(Shape::mesh(self.reflection()));
    }

    fn reflection(self) -> Mesh {
        let mut mesh = Mesh::default();
        // A broad warm edge, a deliberately soft core and no opaque white fill.
        // The brightest point sits just past the cut (leading side).
        let tones = [
            (-1.0, Color32::TRANSPARENT),
            (-0.58, Color32::from_rgba_unmultiplied(117, 91, 68, 12)),
            (-0.16, Color32::from_rgba_unmultiplied(246, 169, 105, 32)),
            (0.06, Color32::from_rgba_unmultiplied(249, 191, 139, 48)),
            (0.23, Color32::from_rgba_unmultiplied(205, 132, 84, 31)),
            (0.62, Color32::from_rgba_unmultiplied(117, 81, 62, 11)),
            (1.0, Color32::TRANSPARENT),
        ];
        for (i, (at, color)) in tones.into_iter().enumerate() {
            for y in [self.viewport.top(), self.viewport.bottom()] {
                mesh.colored_vertex(
                    egui::pos2(self.screen_x(self.axis_at_y(y) + at * self.half_width), y),
                    color,
                );
            }
            if i > 0 {
                let base = (i as u32 - 1) * 2;
                mesh.add_triangle(base, base + 1, base + 2);
                mesh.add_triangle(base + 1, base + 3, base + 2);
            }
        }
        mesh
    }
}

/// Use the same reflection outside Settings, without caching outgoing content.
pub(in crate::app) fn surface_sheen(painter: &egui::Painter, viewport: Rect, direction: f32, progress: f32) {
    if viewport.is_positive() && (0.0..1.0).contains(&progress) {
        painter.with_clip_rect(viewport).add(Shape::mesh(Sweep::new(viewport, direction, progress).reflection()));
    }
}

fn bands(viewport: Rect) -> impl Iterator<Item = Rect> {
    let count = (viewport.height() / 16.).ceil().clamp(1., 52.) as usize;
    let step = viewport.height() / count as f32;
    (0..count).map(move |i| {
        Rect::from_min_max(
            egui::pos2(viewport.left(), viewport.top() + i as f32 * step),
            egui::pos2(
                viewport.right(),
                (viewport.top() + (i + 1) as f32 * step).min(viewport.bottom()),
            ),
        )
    })
}

pub(in crate::app) struct Transition {
    start: usize,
    viewport: Rect,
    scene: Option<(Sweep, Arc<[ClippedShape]>)>,
}

impl Transition {
    pub(in crate::app) fn begin(ui: &Ui, shown: Location) -> Self {
        let viewport = ui.clip_rect().intersect(ui.available_rect_before_wrap());
        let start = ui
            .ctx()
            .graphics(|g| g.get(ui.layer_id()).map_or(0, |l| l.next_idx().0));
        let mut result = Self {
            start,
            viewport,
            scene: None,
        };
        let ctx = ui.ctx();
        let Some(pending) = ctx.data(|d| d.get_temp::<PendingReflection>(Id::new(STATE_ID))) else {
            return result;
        };
        let now = ui.input(|i| i.time);
        let progress = ((now - pending.started) / SECONDS).clamp(0., 1.) as f32;
        let changed_size = pending.viewport.is_some_and(|(v, ppp)| {
            (ppp - ctx.pixels_per_point()).abs() > 0.001
                || (v.min - viewport.min).length() > 1.
                || (v.max - viewport.max).length() > 1.
        });
        if progress >= 1.
            || pending.to != shown
            || ui.style().animation_time <= 0.
            || changed_size
            || !viewport.is_positive()
            || !viewport.is_finite()
        {
            clear(ctx);
            return result;
        }

        result.scene = Some((
            Sweep::new(viewport, pending.direction, progress),
            pending.ghost,
        ));
        ctx.request_repaint();
        result
    }

    pub(in crate::app) fn content(
        &self,
        ui: &mut Ui,
        shown: Location,
        render: impl FnOnce(&mut Ui),
    ) {
        let rect = ui.available_rect_before_wrap();
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("settings-mounted-section", shown.tab as u8, shown.nested))
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(ui.clip_rect().intersect(Rect::from_x_y_ranges(
            rect.x_range(),
            ui.clip_rect().y_range(),
        )));
        child.set_width(rect.width());
        render(&mut child);
        ui.advance_cursor_after_rect(child.min_rect());
    }

    pub(in crate::app) fn finish(self, ui: &Ui, shown: Location, target: Location) {
        if shown != target && ui.style().animation_time > 0. {
            // Cache only the actual live pane, never the composed effect. Rapid
            // clicks replace rather than queue transitions or grow the buffer.
            // An authentication pane is never included in the outgoing paint.
            let ghost = if matches!(shown.tab, SettingsTab::Passwords | SettingsTab::Connection) {
                Arc::from([])
            } else {
                ui.ctx().graphics(|g| {
                    g.get(ui.layer_id())
                        .into_iter()
                        .flat_map(|l| l.all_entries().skip(self.start))
                        .filter(|s| {
                            !matches!(s.shape, Shape::Noop)
                                && s.clip_rect.intersects(self.viewport)
                                && s.shape.visual_bounding_rect().intersects(self.viewport)
                        })
                        .take(768)
                        .cloned()
                        .collect::<Vec<_>>()
                        .into()
                })
            };
            store(
                ui,
                shown,
                target,
                ghost,
                Some((self.viewport, ui.ctx().pixels_per_point())),
            );
        }

        if let Some((sweep, ghost)) = self.scene {
            sweep.draw(ui, &ghost);
        }
    }
}

#[cfg(test)]
#[path = "settings_motion_tests.rs"]
mod tests;

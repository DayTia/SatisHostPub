// Full native Hub routing, real egui pointer releases at 60 Hz, in-memory worker.
use super::*;
use crate::process::Log;
use std::sync::{Mutex, mpsc};

struct Window {
    ctx: egui::Context,
    hub: Hub,
    rx: mpsc::Receiver<Action>,
    bounds: Rect,
    frame: u32,
    paint: Vec<ClippedShape>,
}
impl Window {
    fn new(size: Vec2, reduce: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let v = View {
            observed_at: Some(Instant::now()),
            net_tuning: Some(crate::network_tuning::Snapshot {
                revision: "fixture-settings-motion".into(),
                tick_rate: Some(30),
                internet_rate: None,
                lan_rate: None,
                initial_timeout: None,
                connected_timeout: None,
                rotating_autosaves: Some(3),
                mixed: false,
            }),
            install: files::Install {
                present: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let ctx = egui::Context::default();
        theme(&ctx);
        let mut hub = Hub::with_worker(Handle {
            tx,
            view: Arc::new(Mutex::new(Arc::new(v))),
            log: Log::default(),
        });
        hub.quick_setup = Some(false);
        hub.reduced_motion = reduce;
        hub.go(Page::Settings);
        hub.settings_tab = SettingsTab::Performance;
        let mut s = Self {
            ctx,
            hub,
            rx,
            bounds: Rect::from_min_size(egui::Pos2::ZERO, size),
            frame: 0,
            paint: vec![],
        };
        s.idle(17);
        s
    }
    fn tick(&mut self, events: Vec<egui::Event>) {
        self.frame += 1;
        let input = egui::RawInput {
            screen_rect: Some(self.bounds),
            time: Some(f64::from(self.frame) / 60.),
            events,
            ..Default::default()
        };
        self.paint = self.ctx.run(input, |ctx| self.hub.draw(ctx)).shapes;
    }
    fn idle(&mut self, n: usize) {
        for _ in 0..n {
            self.tick(vec![]);
        }
    }
    fn label(&self, title: &str, left: f32) -> Rect {
        self.paint
            .iter()
            .rev()
            .find_map(|c| {
                let Shape::Text(t) = &c.shape else {
                    return None;
                };
                let r = t
                    .visual_bounding_rect()
                    .intersect(c.clip_rect)
                    .intersect(self.bounds);
                (t.galley.text() == title && r.left() >= left && r.is_positive()).then_some(r)
            })
            .unwrap_or_else(|| panic!("Missing {title} after x={left} frame {}", self.frame))
    }
    fn click(&mut self, pos: egui::Pos2) {
        self.tick(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.tick(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
    }
    fn nav(&mut self, label: &str) {
        let r = self
            .paint
            .iter()
            .find_map(|c| {
                let Shape::Text(t) = &c.shape else {
                    return None;
                };
                let r = t.visual_bounding_rect().intersect(c.clip_rect);
                (t.galley.text() == label && r.is_positive() && r.center().x < 430.).then_some(r)
            })
            .unwrap_or_else(|| panic!("Missing rail label {label}"));
        self.click(r.center());
    }
    fn track(&self) -> Rect {
        self.paint
            .iter()
            .find_map(|c| {
                let Shape::Vec(items) = &c.shape else {
                    return None;
                };
                match items.first()? {
                    Shape::Rect(r) if r.fill == Color32::from_rgb(73, 50, 30) => Some(r.rect),
                    _ => None,
                }
            })
            .expect("real shared selection track")
    }
    fn glint(&self) -> Option<(&Mesh, Rect)> {
        self.paint.iter().find_map(|item| {
            let Shape::Mesh(mesh) = &item.shape else {
                return None;
            };
            mesh.vertices
                .iter()
                .any(|v| v.color == Color32::from_rgba_unmultiplied(249, 191, 139, 48))
                .then_some((mesh.as_ref(), item.clip_rect))
        })
    }

    fn rail(&self) -> Rect {
        self.paint
            .iter()
            .find_map(|c| {
                let Shape::Rect(r) = &c.shape else {
                    return None;
                };
                (r.fill == STEEL
                    && r.corner_radius.nw == 14
                    && (175. ..230.).contains(&r.rect.width()))
                .then_some(r.rect)
            })
            .expect("stationary settings card")
    }
}

#[test]
fn settings_motion_reflection_sweeps_over_fixed_content_and_rail_can_reverse() {
    let mut w = Window::new(egui::vec2(1240., 760.), false);
    let rail = w.rail();
    let start = w.track().center().y;
    w.hub.token = zeroize::Zeroizing::new("draft-not-submitted".to_owned());
    w.nav("Maintenance");
    let end = w.label("Maintenance", 180.).center().y;
    let mut rail_centers = Vec::new();
    let mut headings = Vec::new();
    let mut reflections = Vec::new();
    let mut old_text_was_clipped = false;
    for _ in 0..20 {
        w.tick(vec![]);
        assert_eq!(w.rail(), rail);
        rail_centers.push(w.track().center().y);
        headings.push(w.label("Maintenance", 430.));
        if let Some((mesh, clip)) = w.glint() {
            let upper = mesh.vertices[6].pos;
            let lower = mesh.vertices[7].pos;
            assert!(
                (lower.x - upper.x).abs() > 28.,
                "a genuinely diagonal reflection"
            );
            assert!(clip.left() > rail.right() && mesh.is_valid());
            let hotspot = upper.lerp(lower, 0.5).x;
            if clip.x_range().contains(hotspot) {
                reflections.push((hotspot, clip));
            }
            old_text_was_clipped |= w.paint.iter().any(|p| {
                let Shape::Text(t) = &p.shape else {
                    return false;
                };
                let bounds = t.visual_bounding_rect();
                bounds.left() >= clip.left()
                    && t.galley.text() == "Simulation"
                    && p.clip_rect.left() > bounds.left()
                    && p.clip_rect.left() < bounds.right()
            });
        }
        assert!(!w.paint.iter().any(|s| matches!(&s.shape, Shape::Rect(r)
            if r.fill == Color32::WHITE && r.rect.width() > w.bounds.width()*0.5)));
    }
    assert!(rail_centers[2] > start + 2. && rail_centers[2] < end - 2.);
    assert!(rail_centers.windows(2).all(|y| y[0] <= y[1] + 0.01));
    assert!(
        headings.iter().all(|r| *r == headings[0]),
        "neither x nor y of the incoming pane ever slides"
    );
    assert!(reflections.len() > 6);
    assert!(
        reflections
            .windows(2)
            .all(|x| x[0].0 < x[1].0 && x[0].1 == x[1].1)
    );
    assert!(
        old_text_was_clipped,
        "the old label must recede behind the reflection, not simply fade or slide"
    );
    assert!(w.glint().is_none());

    w.nav("Save files");
    w.idle(3);
    let mid = w.track().center().y;
    w.nav("Display");
    w.idle(1);
    assert!(
        (w.track().center().y - mid).abs() < 100.,
        "retarget rather than snapping"
    );
    w.idle(20);
    w.label("Interface scale", 430.);
    assert_eq!(w.rail(), rail);
    assert!(
        w.hub.token.as_str() == "draft-not-submitted"
            && w.rx.try_recv().is_err()
            && w.hub.confirm.is_none()
    );
    assert!(
        w.ctx
            .data(|d| d.get_temp::<PendingReflection>(Id::new(STATE_ID)))
            .is_none()
    );
}

#[test]
fn settings_motion_compact_and_reduced_motion_leave_controls_at_fixed_coordinates() {
    for reduced in [false, true] {
        let mut w = Window::new(egui::vec2(670., 620.), reduced);
        let back = w.label("All settings", 0.);
        w.click(back.center());
        w.idle(2);
        w.click(w.label("Display", 0.).center());
        let mut rects = vec![];
        let mut saw_reflection = false;
        for _ in 0..20 {
            w.tick(vec![]);
            rects.push(w.label("Interface scale", 0.));
            saw_reflection |= w.glint().is_some();
            assert_eq!(w.label("All settings", 0.), back);
        }
        assert!(rects.iter().all(|r| *r == rects[0]));
        assert_eq!(saw_reflection, !reduced);
        assert!(w.rx.try_recv().is_err());
    }
    let mut desktop = Window::new(egui::vec2(1240., 670.), true);
    desktop.nav("Display");
    let selected = desktop.track();
    desktop.idle(1);
    assert_eq!(selected, desktop.track());
    desktop.label("Interface scale", 430.);
    assert!(
        desktop
            .ctx
            .data(|d| d.get_temp::<PendingReflection>(Id::new(STATE_ID)))
            .is_none()
            && desktop.glint().is_none()
    );
}

#[test]
fn settings_motion_sensitive_panes_are_not_cached_and_new_controls_accept_clicks() {
    let size = egui::vec2(1240., 760.);
    let mut reference = Window::new(size, true);
    reference.nav("Performance");
    reference.idle(2);
    let ticks = reference.label("45 TPS", 430.).center();

    let mut w = Window::new(size, false);
    w.nav("Connection");
    w.idle(20);
    w.nav("Performance");
    let cached = w
        .ctx
        .data(|d| d.get_temp::<PendingReflection>(Id::new(STATE_ID)).unwrap());
    assert!(
        cached.ghost.is_empty(),
        "authentication pixels must not be retained"
    );
    w.idle(10);
    assert!(w.glint().is_some());
    assert_eq!(ticks, w.label("45 TPS", 430.).center());
    w.click(ticks);
    w.idle(20);
    assert!(w.hub.confirm.is_none() && w.rx.try_recv().is_err());
    w.label("Review startup changes", 430.);
    assert!(
        w.paint
            .iter()
            .filter(|p| matches!(&p.shape, Shape::Text(t)
        if t.galley.text()=="45 TPS" && p.clip_rect.intersects(t.visual_bounding_rect())))
            .count()
            == 1
    );
}

#[test]
fn settings_motion_detail_scroll_never_drags_the_directory_and_restores_its_section_offset() {
    let mut w = Window::new(egui::vec2(1240., 465.), false);
    let rail = w.rail();
    let original: Vec<_> = w
        .paint
        .iter()
        .filter_map(|s| {
            let Shape::Text(t) = &s.shape else {
                return None;
            };
            let rect = t.visual_bounding_rect().intersect(s.clip_rect);
            (rect.left() > 430. && rect.top() > 210. && rect.is_positive())
                .then(|| (t.galley.text().to_owned(), rect.top()))
        })
        .collect();
    let wheel_pos = egui::pos2(850., 410.);
    w.tick(vec![egui::Event::PointerMoved(wheel_pos)]);
    w.tick(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., -115.),
        modifiers: egui::Modifiers::NONE,
    }]);
    w.idle(35);
    assert_eq!(rail, w.rail());
    // Pick an actual, still visible control as a scroll anchor (the heading
    // itself may now be above the clipped body).
    let (anchor, y) = w
        .paint
        .iter()
        .find_map(|s| {
            let Shape::Text(t) = &s.shape else {
                return None;
            };
            let rect = t.visual_bounding_rect().intersect(s.clip_rect);
            (rect.left() > 430. && rect.is_positive()).then_some(())?;
            original
                .iter()
                .any(|(label, y)| label == t.galley.text() && rect.top() < y - 15.)
                .then(|| (t.galley.text().to_owned(), rect.top()))
        })
        .expect("a visible control must move with an actual right-pane wheel event");
    w.nav("Save files");
    w.idle(16);
    w.label("Rolling auto-save copies", 430.);
    w.nav("Performance");
    w.idle(16);
    assert_eq!(w.rail(), rail);
    assert!(
        (w.label(&anchor, 430.).top() - y).abs() < 0.5,
        "the right scroll state belongs to its section"
    );
    assert!(w.rx.try_recv().is_err());
}

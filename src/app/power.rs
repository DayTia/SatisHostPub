use super::*;
use egui::{Align2, Pos2, Rect, Sense, TextureHandle, TextureOptions};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Position {
    Off,
    Starting,
    On,
    Stopping,
    Tripped,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Gesture {
    Start,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sound {
    Detent,
    Latch,
    Stop,
    Crash,
    Reset,
    Restart,
    ButtonTap,
    ForceTap,
    Ready,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ResultCue {
    Start,
    Stop,
    Restart,
    ForceStop,
}

impl ResultCue {
    pub(super) fn from_action(action: &Action) -> Option<Self> {
        match action {
            Action::Start(_) => Some(Self::Start),
            Action::Stop {
                restart: Some(_), ..
            } => Some(Self::Restart),
            Action::Stop { restart: None, .. } => Some(Self::Stop),
            Action::ForceStop(_) => Some(Self::ForceStop),
            _ => None,
        }
    }
}

struct Watch {
    kind: ResultCue,
    before: u64,
    crash: u64,
    expiry: Instant,
    went_through_transition: bool,
}

pub(super) fn play(enabled: bool, sound: Sound) {
    #[cfg(windows)]
    windows::play(enabled, sound);
    #[cfg(not(windows))]
    let _ = (enabled, sound);
}

pub(super) fn silence() {
    #[cfg(windows)]
    windows::silence();
}

#[cfg(windows)]
mod windows {
    use super::Sound;

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn PlaySoundW(data: *const u16, module: *mut core::ffi::c_void, flags: u32) -> i32;
    }
    // PlaySound retains its memory pointer until playback ends. All bytes are
    // embedded and live for the process lifetime. Never play a Windows fallback.
    #[repr(align(4))]
    struct Audio<const N: usize>([u8; N]);
    macro_rules! clip {
        ($n:literal) => {{
            static CLIP: Audio<
                { include_bytes!(concat!("../../assets/power/", $n, ".wav")).len() },
            > = Audio(*include_bytes!(concat!("../../assets/power/", $n, ".wav")));
            CLIP.0.as_ptr().cast::<u16>()
        }};
    }
    pub(super) fn play(enabled: bool, sound: Sound) {
        if !enabled {
            return;
        }
        let data = match sound {
            Sound::Detent => clip!("detent"),
            Sound::Latch => clip!("latch"),
            Sound::Stop => clip!("stop"),
            Sound::Crash => clip!("crash"),
            Sound::Reset => clip!("reset"),
            Sound::Restart => clip!("restart"),
            Sound::ButtonTap => clip!("button-tap"),
            Sound::ForceTap => clip!("force-tap"),
            Sound::Ready => clip!("ready"),
        };
        const ASYNC: u32 = 1;
        const NODEFAULT: u32 = 2;
        const MEMORY: u32 = 4;
        const NOSTOP: u32 = 16;
        let flags = ASYNC
            | NODEFAULT
            | MEMORY
            | if matches!(sound, Sound::Detent) {
                NOSTOP
            } else {
                0
            };
        let _ = unsafe { PlaySoundW(data, core::ptr::null_mut(), flags) };
    }

    pub(super) fn silence() {
        let _ = unsafe { PlaySoundW(core::ptr::null(), core::ptr::null_mut(), 0) };
    }
}

#[derive(Default)]
pub(super) struct Control {
    art: Option<Art>,
    drag: Option<Drag>,
    pub(super) acknowledged_crash: u64,
    watch: Option<Watch>,
    feedback: Option<(&'static str, f64)>,
    #[cfg(test)]
    pub(super) test_drag: Option<(Rect, f32)>,
}
struct Drag {
    start: bool,
    position: f32,
    origin: f32,
    furthest_step: u8,
}
struct Art {
    plate: TextureHandle,
    atlas: TextureHandle,
    lamp: TextureHandle,
}

fn texture(ctx: &egui::Context, id: &str, bytes: &[u8]) -> TextureHandle {
    let data = image::load_from_memory(bytes)
        .expect("checked-in power control image")
        .into_rgba8();
    ctx.load_texture(
        id,
        egui::ColorImage::from_rgba_unmultiplied(
            [data.width() as usize, data.height() as usize],
            data.as_raw(),
        ),
        TextureOptions::LINEAR,
    )
}

impl Art {
    fn load(ctx: &egui::Context) -> Self {
        Self {
            plate: texture(
                ctx,
                "breaker-plate",
                include_bytes!("../../assets/power/baseplate.png"),
            ),
            atlas: texture(
                ctx,
                "breaker-atlas",
                include_bytes!("../../assets/power/handle-atlas.png"),
            ),
            lamp: texture(
                ctx,
                "breaker-lamp",
                include_bytes!("../../assets/power/pilot-lamp.png"),
            ),
        }
    }
}

const LATCH: f32 = 0.87;
// Grip center in the 360 × 450 breaker artwork, shared by hit targets and
// the engraved travel guides. Down is Start; up is Stop.
const GUIDE_BAND: f32 = 13.0;
const GRIP_UP_Y: f32 = 128.0;
const GRIP_DOWN_Y: f32 = 330.0;
fn target(position: Position) -> f32 {
    match position {
        Position::On | Position::Starting | Position::Stopping => 1.0,
        Position::Tripped => 0.53,
        _ => 0.0,
    }
}

fn request(start: bool, travel: f32) -> Option<Gesture> {
    (travel >= LATCH).then_some(if start { Gesture::Start } else { Gesture::Stop })
}

fn image_rect(plate: Rect, x: f32, y: f32, w: f32, h: f32) -> Rect {
    let s = plate.width() / 360.0;
    Rect::from_min_size(plate.min + Vec2::new(x, y) * s, Vec2::new(w, h) * s)
}

fn travel_guides(p: &egui::Painter, plate: Rect) {
    let font = FontId::new(9.5, heading_font());
    for (label, y, rising) in [
        ("STOP", plate.top() - GUIDE_BAND * 0.5, true),
        ("START", plate.bottom() + GUIDE_BAND * 0.5, false),
    ] {
        let g = p.layout_no_wrap(label.to_owned(), font.clone(), TEXT);
        let offset = dashboard_art::optical_for_galley(p, &g);
        let total = g.size().x + 12.;
        let left = plate.center().x - total * 0.5;
        let tint = Color32::from_rgb(198, 191, 180);
        p.galley_with_override_text_color(
            Pos2::new(left + 12., y - g.size().y * 0.5 - offset),
            g,
            tint,
        );
        let dy = if rising { -1. } else { 1. };
        p.line(
            vec![
                Pos2::new(left, y - dy * 1.5),
                Pos2::new(left + 3.5, y + dy * 2.),
                Pos2::new(left + 7., y - dy * 1.5),
            ],
            Stroke::new(0.85_f32, tint),
        );
    }
}

fn uv() -> Rect {
    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
}

impl Control {
    pub(super) fn reset_gesture(&mut self) {
        self.drag = None;
    }

    pub(super) fn watch(&mut self, kind: ResultCue, before: u64, crash: u64) {
        self.watch = Some(Watch {
            kind,
            before,
            crash,
            expiry: Instant::now() + Duration::from_secs(180),
            went_through_transition: false,
        });
    }

    pub(super) fn observe_result(&mut self, v: &View) -> Option<Sound> {
        let pending = self.watch.as_mut()?;
        if Instant::now() > pending.expiry
            || v.crash_sequence != pending.crash
            || (v.completed != pending.before && v.error && !v.busy && !v.booting && !v.stopping)
        {
            self.watch = None;
            return None;
        }
        if v.stopping
            || v.booting
            || matches!(v.link, Link::Starting | Link::Loading | Link::Offline)
        {
            pending.went_through_transition = true;
        }
        if v.completed == pending.before || v.busy || v.stopping || v.booting {
            return None;
        }
        let launched = v.owned
            && matches!(
                v.link,
                Link::Connected | Link::NeedsPin | Link::TokenNeeded | Link::TokenRejected
            );
        let stopped = !v.owned && matches!(v.link, Link::Offline) && v.processes.stopped();
        let cue = match pending.kind {
            ResultCue::Start if launched => Sound::Ready,
            ResultCue::Restart if launched && pending.went_through_transition => Sound::Restart,
            ResultCue::Stop | ResultCue::ForceStop if stopped => Sound::Stop,
            _ => return None,
        };
        self.watch = None;
        Some(cue)
    }

    pub(super) fn explain(&mut self, ctx: &egui::Context, message: &'static str) {
        self.feedback = Some((message, ctx.input(|i| i.time) + 2.8));
        ctx.request_repaint_after(Duration::from_millis(2800));
    }

    pub(super) fn explanation(&self, ctx: &egui::Context) -> Option<&'static str> {
        self.feedback
            .filter(|(_, until)| ctx.input(|i| i.time) < *until)
            .map(|(line, _)| line)
    }

    pub(super) fn show_compact(
        &mut self,
        ui: &mut egui::Ui,
        position: Position,
        enabled: bool,
        sound: bool,
        reduce_motion: bool,
    ) -> Option<Gesture> {
        self.show_plate(ui, position, enabled, sound, reduce_motion, None)
    }

    pub(super) fn show_guided(
        &mut self,
        ui: &mut egui::Ui,
        position: Position,
        enabled: bool,
        sound: bool,
        reduce_motion: bool,
        width: f32,
    ) -> Option<Gesture> {
        self.show_plate(ui, position, enabled, sound, reduce_motion, Some(width))
    }

    fn show_plate(
        &mut self,
        ui: &mut egui::Ui,
        position: Position,
        enabled: bool,
        sound: bool,
        reduce_motion: bool,
        guided_width: Option<f32>,
    ) -> Option<Gesture> {
        let w = guided_width.unwrap_or_else(|| (ui.available_width() * 0.24).clamp(80.0, 112.0));
        // Labels flank the breaker vertically, leaving the status card all
        // of its width. Guided setup already supplies its own Start/Stop cues.
        let band = if guided_width.is_none() { GUIDE_BAND } else { 0. };
        let (slot, _) = ui.allocate_exact_size(Vec2::new(w, w * 1.25 + band * 2.), Sense::hover());
        let plate = Rect::from_min_size(slot.min + egui::vec2(0., band), Vec2::new(w, w * 1.25));
        let operable = enabled && matches!(position, Position::Off | Position::On);
        let grip_y = if position == Position::Off {
            GRIP_UP_Y
        } else {
            GRIP_DOWN_Y
        };
        let hitbox = image_rect(plate, 77.0, grip_y - 30.0, 206.0, 65.0);
        let id = ui.id().with("server-power-grip");
        #[cfg(test)]
        {
            self.test_drag = operable.then_some((hitbox, plate.height() * 0.46));
        }
        // Use the whole plate only for focus/outline; grab begins over the grip.
        let response = ui.interact(
            hitbox,
            id,
            if operable {
                Sense::click_and_drag()
            } else {
                Sense::hover()
            },
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                operable,
                if position == Position::On {
                    "Pull up to stop"
                } else {
                    "Pull down to start"
                },
            )
        });
        let focused = response.has_focus();
        if operable && response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        let mut action = None;
        let cancel_pull = self.drag.is_some()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if !operable || cancel_pull || !ui.input(|i| i.focused) {
            self.drag = None;
        } else {
            if response.drag_started_by(egui::PointerButton::Primary)
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                self.drag = Some(Drag {
                    start: position == Position::Off,
                    position: target(position),
                    origin: origin.y,
                    furthest_step: 0,
                });
            }
            if let Some(drag) = self.drag.as_mut() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                let down = ui
                    .input(|i| i.pointer.interact_pos())
                    .map_or(0.0, |p| (p.y - drag.origin) / (plate.height() * 0.46));
                let travel = (if drag.start { down } else { -down }).clamp(0.0, 1.0);
                let step = [0.16, 0.33, 0.51, 0.70]
                    .iter()
                    .filter(|n| travel >= **n)
                    .count() as u8;
                if step > drag.furthest_step {
                    drag.furthest_step = step;
                    play(sound, Sound::Detent);
                }
                drag.position = if drag.start { travel } else { 1.0 - travel };
                if response.drag_stopped() {
                    if ui.input(|i| i.pointer.button_released(egui::PointerButton::Primary)) {
                        action = request(drag.start, travel);
                    }
                    self.drag = None;
                } else if !ui.input(|i| i.pointer.primary_down()) {
                    self.drag = None;
                }
            }
            if guided_width.is_some()
                && !response.drag_stopped()
                && response.clicked_by(egui::PointerButton::Primary)
            {
                response.request_focus();
                action = request(position == Position::Off, 1.0);
            }
            if focused
                && ui.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                        || i.consume_key(egui::Modifiers::NONE, egui::Key::Space)
                })
            {
                action = request(position == Position::Off, 1.0);
                self.drag = None;
            }
        }
        let value = self
            .drag
            .as_ref()
            .map_or_else(|| target(position), |d| d.position);
        let seconds = if self.drag.is_some() || reduce_motion {
            0.0
        } else {
            0.34
        };
        let animated = ui
            .ctx()
            .animate_value_with_time(id.with("swing"), value, seconds);
        let art = self.art.get_or_insert_with(|| Art::load(ui.ctx()));
        let p = ui.painter();
        p.image(art.plate.id(), plate, uv(), Color32::WHITE);
        if guided_width.is_none() {
            travel_guides(p, plate);
        }
        let frame = (animated.clamp(0.0, 1.0) * 60.0).round() as usize;
        let (x, y) = ((frame % 9) as f32 * 188.0, (frame / 9) as f32 * 249.0);
        let tile = Rect::from_min_max(
            Pos2::new(x / 1692.0, y / 1743.0),
            Pos2::new((x + 188.0) / 1692.0, (y + 249.0) / 1743.0),
        );
        p.image(
            art.atlas.id(),
            image_rect(plate, 86.0, 107.0, 188.0, 249.0),
            tile,
            Color32::WHITE,
        );
        let lamp = image_rect(plate, 268.92, 78.3, 37.44, 37.44);
        p.image(art.lamp.id(), lamp, uv(), Color32::WHITE);
        let glow = match position {
            Position::Tripped => Some(Color32::from_rgb(239, 83, 68)),
            _ if self.drag.is_some() => Some(Color32::from_rgb(238, 176, 52)),
            Position::On | Position::Starting => Some(Color32::from_rgb(99, 205, 102)),
            Position::Stopping => Some(Color32::from_rgb(238, 176, 52)),
            _ => None,
        };
        if let Some(ink) = glow {
            p.circle_filled(lamp.center(), lamp.width() * 0.34, ink.gamma_multiply(0.3));
            p.circle_filled(lamp.center(), lamp.width() * 0.29, ink);
            p.circle_filled(
                lamp.center() - Vec2::splat(lamp.width() * 0.07),
                lamp.width() * 0.09,
                Color32::from_white_alpha(130),
            );
        }
        if focused {
            p.rect_stroke(
                hitbox,
                6,
                egui::Stroke::new(1.5_f32, ORANGE),
                egui::StrokeKind::Inside,
            );
        }
        action
    }
}

#[derive(Clone, Copy)]
pub(super) enum Push {
    Restart,
    ForceStop,
}

pub(super) fn push_button(
    ui: &mut egui::Ui,
    kind: Push,
    enabled: bool,
    interactive: bool,
    reduced_motion: bool,
) -> egui::Response {
    let label = match kind {
        Push::Restart => "Restart",
        Push::ForceStop => "Force stop",
    };
    let size = Vec2::new(78.0_f32.min(ui.available_width()), 104.);
    let sense = if interactive {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, r) = if matches!(kind, Push::Restart) {
        // Lower the amber button, its caption and its hit area together, not
        // the power rack's reserved row or its neighboring Force Stop button.
        let (id, slot) = ui.allocate_space(size);
        let rect = slot.translate(Vec2::new(0., 2.));
        (rect, ui.interact(rect, id, sense))
    } else {
        ui.allocate_exact_size(size, sense)
    };
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, interactive, label));
    let now = ui.input(|i| i.time);
    let tap_id = r.id.with("recent-tap");
    if interactive && r.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(tap_id, now));
    }
    let flash = !reduced_motion
        && ui
            .ctx()
            .data(|d| d.get_temp::<f64>(tap_id))
            .is_some_and(|t| now - t < 0.12);
    if flash {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
    let pressed = flash || (interactive && r.is_pointer_button_down_on());
    let duration = if reduced_motion { 0.0 } else { 0.13 };
    let depth = ui
        .ctx()
        .animate_bool_with_time(r.id.with("press"), pressed, duration);
    let hover =
        ui.ctx()
            .animate_bool_with_time(r.id.with("hover"), interactive && r.hovered(), duration);
    let center = rect.center_top() + Vec2::new(0., 39.);
    let p = ui.painter();
    let rgb = Color32::from_rgb;
    let case = Rect::from_center_size(center + Vec2::new(0., 3.), Vec2::new(65., 68.));
    p.rect_filled(case.translate(Vec2::new(0., 4.)), 12, rgb(19, 18, 16));
    p.rect_filled(case, 11, rgb(52, 50, 45));
    p.rect_stroke(
        case.shrink(1.),
        10,
        egui::Stroke::new(1.0_f32, rgb(98, 92, 80)),
        egui::StrokeKind::Inside,
    );
    p.rect_filled(case.shrink(5.), 9, rgb(39, 38, 34));
    for x in [-25., 25.] {
        for y in [-26., 26.] {
            let q = center + Vec2::new(x, y + 3.);
            p.circle_filled(q, 2.9, rgb(26, 25, 23));
            p.circle_filled(q - Vec2::new(0., 0.6), 2.1, rgb(120, 114, 99));
            p.line_segment(
                [q - Vec2::new(1.35, 0.7), q + Vec2::new(1.1, 0.5)],
                egui::Stroke::new(0.8_f32, rgb(48, 46, 41)),
            );
        }
    }
    p.circle_filled(center + Vec2::new(0., 4.), 24.2, rgb(18, 18, 17));
    p.circle_filled(center + Vec2::new(0., 3.), 23.0, rgb(110, 103, 88));
    p.circle_filled(center + Vec2::new(0., 3.), 21.5, rgb(27, 25, 23));
    let cap = center + Vec2::new(0., 5. * depth);
    let (rest, lit, disabled, rim, ink) = match kind {
        Push::Restart => (
            rgb(228, 143, 57),
            rgb(250, 171, 79),
            rgb(125, 93, 60),
            rgb(83, 46, 25),
            rgb(69, 42, 26),
        ),
        Push::ForceStop => (
            rgb(208, 62, 61),
            rgb(238, 93, 86),
            rgb(119, 55, 55),
            rgb(79, 32, 36),
            rgb(255, 223, 215),
        ),
    };
    let paint = if enabled {
        rest.lerp_to_gamma(lit, hover)
    } else {
        disabled.lerp_to_gamma(rest, hover * 0.30)
    };
    p.circle_filled(cap + Vec2::new(0., 4. - 2. * depth), 18., rim);
    p.circle_filled(cap, 18., paint);
    p.circle_filled(
        cap - Vec2::new(0., 0.8),
        16.2,
        paint.lerp_to_gamma(Color32::WHITE, 0.23),
    );
    p.circle_filled(cap + Vec2::new(0., 0.8), 14.8, paint);
    match kind {
        Push::ForceStop => {
            p.rect_filled(Rect::from_center_size(cap, Vec2::splat(10.)), 2., ink);
        }
        Push::Restart => {
            let arc: Vec<_> = (0..=24)
                .map(|i| {
                    let angle = (-0.84 + 5.3 * i as f32 / 24.) - 1.57;
                    cap + Vec2::new(angle.cos(), angle.sin()) * 6.9
                })
                .collect();
            if let Some(tip) = arc.last().copied() {
                p.add(egui::Shape::line(arc, egui::Stroke::new(1.9_f32, ink)));
                p.add(egui::Shape::convex_polygon(
                    vec![
                        tip + egui::vec2(4., 0.),
                        tip + egui::vec2(-1.5, 3.1),
                        tip + egui::vec2(-1.2, -3.1),
                    ],
                    ink,
                    egui::Stroke::NONE,
                ));
            }
        }
    }
    if r.has_focus() {
        p.rect_stroke(
            rect.shrink(1.),
            10.,
            egui::Stroke::new(1.0_f32, ORANGE),
            egui::StrokeKind::Inside,
        );
    }
    p.text(
        rect.center_bottom() - egui::vec2(0., 10.),
        Align2::CENTER_CENTER,
        label,
        egui::FontId::new(13., heading_font()),
        if enabled { TEXT } else { MUTED },
    );
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_guides_use_no_extra_width_and_do_not_move_the_grip_relative_to_the_plate() {
        for width in [295., 470., 960.] {
            for position in [Position::Off, Position::On] {
                let ctx = egui::Context::default();
                theme(&ctx);
                let mut control = Control::default();
                let mut plate = Rect::NOTHING;
                let mut measured_width = 0.;
                let frame = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 400.))),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let scope = ui.scope(|ui| {
                                let w = (ui.available_width() * 0.24).clamp(80., 112.);
                                plate = Rect::from_min_size(ui.cursor().min + egui::vec2(0., GUIDE_BAND), egui::vec2(w, w * 1.25));
                                assert!(control.show_compact(ui, position, true, false, true).is_none());
                            });
                            measured_width = scope.response.rect.width();
                        });
                    },
                );
                let (hitbox, pull_distance) = control.test_drag.expect("unchanged operable grip");
                let old_grip_y = if position == Position::Off {
                    128.0
                } else {
                    330.0
                };
                let legacy = image_rect(plate, 77., old_grip_y - 30., 206., 65.);
                // Egui may round allocations to a physical-pixel boundary.
                assert!((hitbox.min - legacy.min).length() < 0.8);
                assert!((hitbox.max - legacy.max).length() < 0.8);
                assert!((pull_distance - plate.height() * 0.46).abs() < 0.8);
                assert!((measured_width - plate.width()).abs() < 0.8);
                for (label, y) in [
                    ("STOP", plate.top() - GUIDE_BAND * 0.5),
                    ("START", plate.bottom() + GUIDE_BAND * 0.5),
                ] {
                    let text = frame.shapes.iter().find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
                        _ => None,
                    }).expect("native label paint");
                    assert!(text.left() >= plate.left() && text.right() <= plate.right());
                    assert!((text.center().y - y).abs() < 1.6);
                    assert!(if label == "STOP" { text.bottom() <= plate.top() } else { text.top() >= plate.bottom() });
                }
            }
        }
    }

    #[test]
    fn only_full_travel_issues_a_request() {
        assert_eq!(request(true, 0.4), None);
        assert_eq!(request(false, 0.86), None);
        assert_eq!(request(true, 0.87), Some(Gesture::Start));
        assert_eq!(request(false, 1.0), Some(Gesture::Stop));
        assert_eq!(target(Position::Tripped), 0.53);
    }
}

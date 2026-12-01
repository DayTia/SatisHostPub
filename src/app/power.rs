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
    SavePress,
    SaveRelease,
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
    submitted: Instant,
    restart_from: Option<crate::process::Instance>,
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
    use std::cell::Cell;

    thread_local! {
        static LAST_SOUND: Cell<Option<Sound>> = const { Cell::new(None) };
    }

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
            Sound::SavePress => clip!("save-press"),
            Sound::SaveRelease => clip!("save-release"),
            Sound::ForceTap => clip!("force-tap"),
            Sound::Ready => clip!("ready"),
        };
        const ASYNC: u32 = 1;
        const NODEFAULT: u32 = 2;
        const MEMORY: u32 = 4;
        const NOSTOP: u32 = 16;
        LAST_SOUND.with(|last| {
            // The teeth can be closer than one sample's tail. Don't let that
            // swallow the next click, but never cut an electrical/impact cue.
            let flags = ASYNC
                | NODEFAULT
                | MEMORY
                | if sound == Sound::Detent && last.get() != Some(Sound::Detent) {
                    NOSTOP
                } else {
                    0
                };
            if unsafe { PlaySoundW(data, core::ptr::null_mut(), flags) } != 0 {
                last.set(Some(sound));
            }
        });
    }

    pub(super) fn silence() {
        let _ = unsafe { PlaySoundW(core::ptr::null(), core::ptr::null_mut(), 0) };
        LAST_SOUND.with(|last| last.set(None));
    }
}

#[derive(Default)]
pub(super) struct Control {
    art: Option<Art>,
    drag: Option<Drag>,
    returning: Option<GripReturn>,
    pub(super) acknowledged_crash: u64,
    watch: Option<Watch>,
    pub(super) quick_save: QuickSave,
    feedback: Option<(&'static str, f64)>,
    #[cfg(test)]
    pub(super) test_drag: Option<(Rect, f32)>,
    #[cfg(test)]
    test_detent_ticks: usize,
}
#[derive(Default)]
pub(super) struct QuickSave {
    pub(super) submission: Option<u64>,
    pressed_at: Option<f64>,
    release_at: Option<f64>,
    #[cfg(test)]
    pub(super) button_cues: Vec<Sound>,
    result: Option<(bool, Instant)>,
}

impl QuickSave {
    pub(super) fn button_cue(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        available: bool,
    ) -> Option<Sound> {
        let primary = egui::PointerButton::Primary;
        let (now, pressed, released, down) = ui.input(|input| {
            let pointer = &input.pointer;
            (input.time, pointer.button_pressed(primary), pointer.button_released(primary), pointer.button_down(primary))
        });
        let press_on_key = available && pressed && (response.is_pointer_button_down_on()
            || response.clicked_by(primary));
        const MIN_CUE_GAP: f64 = 0.28;
        let mut cue = None;
        if press_on_key && self.pressed_at.is_none() {
            self.release_at = None;
            self.pressed_at = Some(now);
            cue = Some(Sound::SavePress);
        }
        if released {
            if let Some(press) = self.pressed_at.take() {
                // The second click follows mouse-up, but a quick tap must leave
                // enough room for the press transient to sound distinct.
                self.release_at = Some(now.max(press + MIN_CUE_GAP));
            }
        } else if !down {
            self.pressed_at = None;
        }
        if let Some(due) = self.release_at {
            if now >= due && cue.is_none() {
                self.release_at = None;
                cue = Some(Sound::SaveRelease);
            } else {
                ui.ctx().request_repaint_after(Duration::from_secs_f64((due - now).max(0.)));
            }
        }
        #[cfg(test)]
        self.button_cues.extend(cue);
        cue
    }

    pub(super) fn enabled(&self, v: &View, ready: bool) -> bool {
        ready && self.submission.is_none() && !v.busy && !v.stopping && !v.booting
            && matches!(v.link, Link::Connected)
            && v.game.as_ref().is_some_and(|g| g.is_game_running == Some(true))
    }

    fn observe(&mut self, v: &View) {
        if self.submission.is_some_and(|before| before != v.completed) {
            self.submission = None;
            self.result = Some((!v.error, Instant::now()));
        }
    }

    fn label(&self) -> &'static str {
        if self.submission.is_some() {
            "Saving..."
        } else if let Some((ok, _)) = self
            .result
            .filter(|(_, t)| t.elapsed() < Duration::from_secs(2))
        {
            if ok { "Saved" } else { "Save failed" }
        } else {
            "Save World"
        }
    }
}

struct Drag {
    start: bool,
    position: f32,
    from: f32,
    origin: f32,
    teeth: Detents,
}

const RETURN_SECONDS: f64 = 0.34;
const TEETH: [f32; 4] = [0.18, 0.38, 0.62, 0.82];
const TOOTH_PLAY: f32 = 0.018;

/// Teeth live along the physical travel, not the distance from a chosen end.
/// Small pointer jitter at a single tooth must not make a rattling sound.
#[derive(Clone, Copy)]
struct Detents(usize);

impl Detents {
    fn at(position: f32) -> Self {
        Self(TEETH.partition_point(|&tooth| position >= tooth))
    }

    fn advance(&mut self, position: f32) -> bool {
        let previous = self.0;
        while self.0 < TEETH.len() && position >= TEETH[self.0] + TOOTH_PLAY {
            self.0 += 1;
        }
        while self.0 > 0 && position <= TEETH[self.0 - 1] - TOOTH_PLAY {
            self.0 -= 1;
        }
        self.0 != previous
    }
}

#[derive(Clone, Copy, Default)]
struct Travel {
    from: f32,
    to: f32,
    began: f64,
}

impl Travel {
    fn sample(self, now: f64, seconds: f64) -> (f32, bool) {
        let t = ((now - self.began) / seconds).clamp(0., 1.) as f32;
        let t_linear = t;
        let t = t * t * (3. - 2. * t);
        (
            self.from + (self.to - self.from) * t,
            t_linear < 1. && self.from != self.to,
        )
    }
}

struct GripReturn {
    sweep: Travel,
    teeth: Detents,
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
        Position::On | Position::Starting => 1.0,
        Position::Tripped => 0.53,
        _ => 0.0,
    }
}

// Once the grip crosses the latch on release, do not draw even one frame at
// its previous detent while the command and its first snapshot are in flight.
fn handle_value(action: Option<Gesture>, position: Position, drag: Option<&Drag>) -> f32 {
    match action {
        Some(Gesture::Start) => 1.,
        Some(Gesture::Stop) => 0.,
        None => drag.map_or_else(|| target(position), |d| d.position),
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
        self.returning = None;
    }

    fn tick_detent(&mut self, sound: bool, crossed: bool) {
        if sound && crossed {
            #[cfg(not(test))]
            play(true, Sound::Detent);
            #[cfg(test)]
            {
                self.test_detent_ticks += 1;
            }
        }
    }

    pub(super) fn watch(&mut self, kind: ResultCue, before: u64, v: &View) {
        self.watch = Some(Watch {
            kind,
            before,
            crash: v.crash_sequence,
            submitted: Instant::now(),
            restart_from: if kind == ResultCue::Restart {
                v.password_target.map(|target| target.instance)
            } else {
                None
            },
            went_through_transition: false,
        });
    }

    pub(super) fn pending_cue(&self) -> Option<ResultCue> {
        self.watch.as_ref().map(|watch| watch.kind)
    }

    // A queued command, not a stale poll of the last state, owns the detent.
    // A cancelled confirmation never submits a command or holds a latch.
    pub(super) fn position(&self, v: &View, confirming: Option<ResultCue>) -> Position {
        let intent = self.pending_cue().or(confirming.filter(|cue|
            matches!(cue, ResultCue::Start | ResultCue::Stop)));
        match intent {
            Some(ResultCue::Start | ResultCue::Restart) => Position::Starting,
            Some(ResultCue::Stop | ResultCue::ForceStop) => Position::Stopping,
            None if v.stopping => Position::Stopping,
            None if v.booting || matches!(v.link, Link::Starting | Link::Loading) => Position::Starting,
            None if v.owned || !v.processes.exact.is_empty() || matches!(v.link, Link::Connected) => Position::On,
            None if v.crash_sequence > self.acknowledged_crash && dashboard::stopped(v) => Position::Tripped,
            None if dashboard::can_start(v) => Position::Off,
            None => Position::Unavailable,
        }
    }

    pub(super) fn push_feedback(&self, kind: Push, confirming: Option<ResultCue>) -> PushFeedback {
        let cue = match kind {
            Push::Restart => ResultCue::Restart,
            Push::ForceStop => ResultCue::ForceStop,
        };
        // Only this action's submission drives its lamp. A normal shutdown,
        // maintenance shutdown, or an unconfirmed dialog must not light it.
        let since = self
            .watch
            .as_ref()
            .filter(|watch| watch.kind == cue)
            .map(|watch| watch.submitted);
        PushFeedback {
            held: since.is_some() || confirming == Some(cue),
            since,
        }
    }

    pub(super) fn observe_result(&mut self, v: &View) -> Option<Sound> {
        self.quick_save.observe(v);
        let pending = self.watch.as_mut()?;
        // The worker has its own explicit shutdown deadline and publishes a
        // failure when exit cannot be verified. Don't spring back just because
        // the window was in the tray for longer than the sound cue timeout.
        let stale_start = matches!(pending.kind, ResultCue::Start | ResultCue::Restart)
            && pending.submitted.elapsed() > Duration::from_secs(180)
            && !v.stopping
            && !v.busy
            && !v.booting;
        // A rejected restart can still leave the server shutting down normally;
        // it no longer promises a relaunch, so the Restart lamp must go out.
        let failed = v.completed != pending.before
            && v.error
            && !v.busy
            && (pending.kind == ResultCue::Restart || (!v.booting && !v.stopping));
        if stale_start || v.crash_sequence != pending.crash || failed {
            self.watch = None;
            return None;
        }
        if v.stopping
            || v.booting
            || matches!(v.link, Link::Starting | Link::Loading | Link::Offline)
        {
            pending.went_through_transition = true;
        }
        if v.completed == pending.before || v.busy || v.stopping {
            return None;
        }
        let launched = v.owned
            && matches!(
                v.link,
                Link::Connected | Link::NeedsPin | Link::TokenNeeded | Link::TokenRejected
            );
        // The worker confirms shutdown from process identity, not an API timeout.
        let stopped = !v.owned && v.processes.stopped() && v.force_targets.is_empty();
        // A hidden window can miss both the shutdown and launch snapshots.
        // Compare the verified API process (including its creation identity),
        // not just PID, to recognize the new server when the window next draws.
        let replaced = pending.restart_from.is_some_and(|before| {
            v.password_target
                .is_some_and(|after| after.instance != before)
        });
        let cue = match pending.kind {
            ResultCue::Start if launched && !v.booting => Sound::Ready,
            ResultCue::Restart
                if launched && (replaced || (pending.went_through_transition && !v.booting)) =>
            {
                Sound::Restart
            }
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
        let band = if guided_width.is_none() {
            GUIDE_BAND
        } else {
            0.
        };
        let (slot, _) = ui.allocate_exact_size(Vec2::new(w, w * 1.25 + band * 2.), Sense::hover());
        let plate = Rect::from_min_size(slot.min + egui::vec2(0., band), Vec2::new(w, w * 1.25));
        let operable = enabled && matches!(position, Position::Off | Position::On);
        let now = ui.input(|i| i.time);
        let focused_window = ui.input(|i| i.focused);
        let rest = target(position);
        if !operable
            || !focused_window
            || reduce_motion
            || self.returning.as_ref().is_some_and(|r| r.sweep.to != rest)
        {
            self.returning = None;
        }
        let settled_or_returning = self
            .returning
            .as_ref()
            .map_or(rest, |r| r.sweep.sample(now, RETURN_SECONDS).0);
        let grip = self
            .drag
            .as_ref()
            .map_or(settled_or_returning, |d| d.position);
        let grip_y = GRIP_UP_Y + (GRIP_DOWN_Y - GRIP_UP_Y) * grip;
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
        let mut bumped = false;
        let cancel_pull = (self.drag.is_some() || self.returning.is_some())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if !operable || cancel_pull || !focused_window {
            self.reset_gesture();
        } else {
            if response.drag_started_by(egui::PointerButton::Primary)
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                self.returning = None;
                self.drag = Some(Drag {
                    start: position == Position::Off,
                    position: settled_or_returning,
                    from: settled_or_returning,
                    origin: origin.y,
                    teeth: Detents::at(settled_or_returning),
                });
            }
            if let Some(drag) = self.drag.as_mut() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                let down = ui
                    .input(|i| i.pointer.interact_pos())
                    .map_or(0.0, |p| (p.y - drag.origin) / (plate.height() * 0.46));
                drag.position = (drag.from + down).clamp(0., 1.);
                bumped |= drag.teeth.advance(drag.position);
                if response.drag_stopped() {
                    if ui.input(|i| i.pointer.button_released(egui::PointerButton::Primary)) {
                        let travel = if drag.start {
                            drag.position
                        } else {
                            1. - drag.position
                        };
                        action = request(drag.start, travel);
                        if action.is_none() && drag.position != rest {
                            if reduce_motion {
                                // Reduced motion draws the whole return in one frame.
                                bumped |= drag.teeth.advance(rest);
                            } else {
                                self.returning = Some(GripReturn {
                                    sweep: Travel {
                                        from: drag.position,
                                        to: rest,
                                        began: now,
                                    },
                                    teeth: drag.teeth,
                                });
                            }
                        }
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
                self.returning = None;
            }
            if focused
                && ui.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                        || i.consume_key(egui::Modifiers::NONE, egui::Key::Space)
                })
            {
                action = request(position == Position::Off, 1.0);
                self.reset_gesture();
            }
        }
        let returning = self.returning.as_mut().map(|r| {
            let (pose, moving) = r.sweep.sample(now, RETURN_SECONDS);
            bumped |= r.teeth.advance(pose);
            (pose, moving)
        });
        if let Some((_, moving)) = returning {
            if moving {
                ui.ctx().request_repaint_after(Duration::from_millis(16));
            } else {
                self.returning = None;
            }
        }
        // Coalesce crossings when a frame skips several teeth. No sounds
        // queued for later, when the lever might no longer be moving.
        self.tick_detent(sound, bumped);
        let value = returning.map_or_else(
            || handle_value(action, position, self.drag.as_ref()),
            |(pose, _)| pose,
        );
        let seconds =
            if self.drag.is_some() || action.is_some() || returning.is_some() || reduce_motion {
                0.0
            } else {
                0.34
            };
        let animated = ui
            .ctx()
            .animate_value_with_time(id.with("swing"), value, seconds);
        // egui seeds the new endpoint but can return the previous value from
        // this call even at duration zero. Paint the actual grip immediately.
        let animated = if seconds == 0.0 { value } else { animated };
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
            Position::On => Some(Color32::from_rgb(99, 205, 102)),
            Position::Starting | Position::Stopping => Some(Color32::from_rgb(238, 176, 52)),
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

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct PushFeedback {
    pub(super) held: bool,
    since: Option<Instant>,
}

impl PushFeedback {
    fn pilot(self, reduced_motion: bool) -> (bool, Option<Duration>) {
        self.since.map_or((false, None), |since| {
            blink(since.elapsed().as_secs_f64(), reduced_motion)
        })
    }
}

// Two changes per second. Reduced motion keeps the action's lamp steadily lit.
fn blink(elapsed: f64, reduced_motion: bool) -> (bool, Option<Duration>) {
    if reduced_motion {
        return (true, None);
    }
    let phase = elapsed.rem_euclid(1.);
    let until_edge = if phase < 0.5 { 0.5 - phase } else { 1. - phase };
    (phase < 0.5, Some(Duration::from_secs_f64(until_edge)))
}

#[derive(Clone, Copy)]
struct KeyMotion {
    depth: f32,
    hover: f32,
}

const KEY_STROKE_SECONDS: f64 = 0.13;
const KEY_TAP_SECONDS: f64 = 0.09;

#[derive(Clone, Copy, Default)]
struct EasedKey {
    stroke: Travel,
    shown: f32,
}

impl EasedKey {
    fn set(&mut self, down: bool, now: f64, reduced: bool) -> (f32, bool) {
        let to = if down { 1. } else { 0. };
        if reduced {
            self.stroke = Travel {
                from: to,
                to,
                began: now,
            };
        } else if self.stroke.to != to {
            // The previous frame may have been an idle/200 ms refresh. On
            // an observed edge, begin from the actual visible pose *now*.
            // Applying the previous frame's delta here would skip the stroke.
            self.stroke = Travel {
                from: self.shown,
                to,
                began: now,
            };
        }
        let (shown, moving) = self.stroke.sample(now, KEY_STROKE_SECONDS);
        self.shown = shown;
        (shown, moving)
    }
}

#[derive(Clone, Copy, Default)]
struct KeyState {
    contact: EasedKey,
    highlight: EasedKey,
    tap_until: f64,
}

fn key_motion(
    ui: &egui::Ui,
    r: &egui::Response,
    key: &'static str,
    depressible: bool,
    hoverable: bool,
    held: bool,
    reduced: bool,
) -> KeyMotion {
    let now = ui.input(|i| i.time);
    let hit = depressible && r.clicked();
    let pointer_down = depressible && r.is_pointer_button_down_on();
    let hover = hoverable && r.hovered();
    // Physical identity, independent of label, interactivity or responsive layout.
    let id = egui::Id::new(("satis-key", ui.ctx().viewport_id(), key));
    let (motion, moving, tap_wait) = ui.ctx().data_mut(|data| {
        let k = data.get_temp_mut_or_default::<KeyState>(id);
        if hit && !reduced {
            k.tap_until = now + KEY_TAP_SECONDS;
        }
        let tapping = !reduced && now < k.tap_until;
        let (depth, contact_moving) = k.contact.set(held || tapping || pointer_down, now, reduced);
        let (hover, highlight_moving) = k.highlight.set(hover, now, reduced);
        (
            KeyMotion { depth, hover },
            contact_moving || highlight_moving,
            tapping.then(|| Duration::from_secs_f64(k.tap_until - now)),
        )
    });
    if moving {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    } else if let Some(wait) = tap_wait {
        ui.ctx().request_repaint_after(wait);
    }
    motion
}

#[derive(Clone, Copy)]
struct KeyMaterial {
    face: Color32,
    hover: Color32,
    idle: Color32,
    side: Color32,
    ink: Color32,
    light: Color32,
}

impl KeyMaterial {
    const AMBER: Self = Self {
        face: Color32::from_rgb(228, 143, 57),
        hover: Color32::from_rgb(250, 171, 79),
        idle: Color32::from_rgb(125, 93, 60),
        side: Color32::from_rgb(83, 46, 25),
        ink: Color32::from_rgb(69, 42, 26),
        light: Color32::from_rgb(255, 211, 119),
    };
    const SCARLET: Self = Self {
        face: Color32::from_rgb(208, 62, 61),
        hover: Color32::from_rgb(238, 93, 86),
        idle: Color32::from_rgb(119, 55, 55),
        side: Color32::from_rgb(79, 32, 36),
        ink: Color32::from_rgb(255, 223, 215),
        light: Color32::from_rgb(255, 126, 99),
    };
}

#[derive(Clone, Copy)]
enum KeyProfile {
    Round(f32),
    Bar { size: Vec2, corner: f32 },
}

impl KeyProfile {
    fn outset(self, delta: f32) -> Self {
        match self {
            Self::Round(radius) => Self::Round(radius + delta),
            Self::Bar { size, corner } => Self::Bar {
                size: size + Vec2::splat(delta * 2.),
                corner: corner + delta,
            },
        }
    }

    fn fill(self, painter: &egui::Painter, at: Pos2, color: Color32) {
        match self {
            Self::Round(radius) => {
                painter.circle_filled(at, radius, color);
            }
            Self::Bar { size, corner } => {
                painter.rect_filled(Rect::from_center_size(at, size), corner, color);
            }
        }
    }
}

fn paint_key_housing(p: &egui::Painter, case: Rect, fasteners: Vec2) {
    let rgb = Color32::from_rgb;
    p.rect_filled(case.translate(Vec2::new(0., 4.)), 12, rgb(19, 18, 16));
    p.rect_filled(case, 11, rgb(52, 50, 45));
    p.rect_stroke(
        case.shrink(1.),
        10,
        Stroke::new(1.0_f32, rgb(98, 92, 80)),
        egui::StrokeKind::Inside,
    );
    p.rect_filled(case.shrink(5.), 9, rgb(39, 38, 34));
    for x in [-fasteners.x, fasteners.x] {
        for y in [-fasteners.y, fasteners.y] {
            let q = case.center() + Vec2::new(x, y);
            p.circle_filled(q, 2.9, rgb(26, 25, 23));
            p.circle_filled(q - Vec2::new(0., 0.6), 2.1, rgb(120, 114, 99));
            p.line_segment(
                [q - Vec2::new(1.35, 0.7), q + Vec2::new(1.1, 0.5)],
                Stroke::new(0.8_f32, rgb(48, 46, 41)),
            );
        }
    }
}

// All three keys share the same receptacle, moving cap, glossy bevel and internal
// lighting. Only the profile and the symbol cut into the cap are different.
fn paint_key_cap(
    p: &egui::Painter,
    origin: Pos2,
    profile: KeyProfile,
    material: KeyMaterial,
    motion: KeyMotion,
    available: bool,
    glow: f32,
) -> Pos2 {
    let rgb = Color32::from_rgb;
    profile
        .outset(6.2)
        .fill(p, origin + Vec2::new(0., 4.), rgb(18, 18, 17));
    profile
        .outset(5.)
        .fill(p, origin + Vec2::new(0., 3.), rgb(110, 103, 88));
    profile
        .outset(3.5)
        .fill(p, origin + Vec2::new(0., 3.), rgb(27, 25, 23));

    let cap = origin + Vec2::new(0., 5. * motion.depth);
    let idle = material
        .idle
        .lerp_to_gamma(material.face, motion.hover * 0.30);
    let lit = material.face.lerp_to_gamma(material.hover, motion.hover);
    let face = idle
        .lerp_to_gamma(lit, if available { 1. } else { motion.depth })
        .lerp_to_gamma(material.light, glow * 0.74);
    if glow > 0. {
        // The contact light spills onto the inside of the socket, not around
        // the whole casing like a generic focus ring.
        profile
            .outset(2.)
            .fill(p, cap, material.light.gamma_multiply(0.38 * glow));
    }
    profile.fill(
        p,
        cap + Vec2::new(0., 4. - 2. * motion.depth),
        material.side,
    );
    profile.fill(p, cap, face);
    let bevel = face.lerp_to_gamma(Color32::WHITE, 0.23 + glow * 0.27);
    profile
        .outset(-1.8)
        .fill(p, cap - Vec2::new(0., 0.8), bevel);
    profile.outset(-3.2).fill(p, cap + Vec2::new(0., 0.8), face);
    cap
}

pub(super) fn save_button(
    ui: &mut egui::Ui,
    state: &QuickSave,
    enabled: bool,
    reduced: bool,
) -> egui::Response {
    let label = state.label();
    let width = ui.available_width().max(0.);
    let (rect, r) = ui.allocate_exact_size(
        Vec2::new(width, 51.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let p = ui.painter();
    // The edges line up with the mounting plates of the two keys above.
    let case_width = (width - 13.).max(0.);
    let case = Rect::from_center_size(
        rect.center() - Vec2::new(0., 1.),
        Vec2::new(case_width, 44.),
    );
    let origin = case.center() - Vec2::new(0., 3.);
    let saving = state.submission.is_some();
    let motion = key_motion(ui, &r, "save-world", enabled, enabled, saving, reduced);
    let material = KeyMaterial::AMBER;
    // The illuminated cap stays bright at contact and cools as it rises;
    // completion changes the label, not the light or physics in one frame.
    let baseline = if enabled || saving { 1. } else { motion.depth };
    let glow = ((0.11 + motion.hover * 0.23) * baseline + motion.depth * 0.89).min(1.);
    paint_key_housing(p, case, Vec2::new(case_width / 2. - 7.5, 14.5));
    let cap = paint_key_cap(
        p,
        origin,
        KeyProfile::Bar {
            size: Vec2::new(case_width - 38., 24.),
            corner: 7.,
        },
        material,
        motion,
        enabled || saving,
        glow,
    );
    let ink = if enabled || saving {
        material.ink
    } else {
        Color32::from_rgb(255, 226, 191)
    };
    let text = p.layout_no_wrap(label.to_owned(), FontId::new(13., heading_font()), ink);
    let x = cap.x - (13. + 7. + text.size().x) * 0.5;
    let icon = Rect::from_center_size(Pos2::new(x + 6.5, cap.y), egui::vec2(13., 13.));
    let corner = icon.right_top();
    p.add(egui::Shape::closed_line(
        vec![
            icon.left_top(),
            corner - egui::vec2(3., 0.),
            corner + egui::vec2(0., 3.),
            icon.right_bottom(),
            icon.left_bottom(),
        ],
        Stroke::new(1.45_f32, ink),
    ));
    p.rect_filled(
        Rect::from_min_size(icon.min + egui::vec2(3., 1.), egui::vec2(5., 3.4)),
        0.6,
        ink,
    );
    p.rect_stroke(
        Rect::from_min_size(icon.min + egui::vec2(2.5, 7.4), egui::vec2(8., 5.)),
        0.7,
        Stroke::new(1.0_f32, ink),
        egui::StrokeKind::Inside,
    );
    let optical = dashboard_art::optical_for_galley(p, &text);
    p.galley(
        Pos2::new(x + 20., cap.y - text.size().y * 0.5 - optical),
        text,
        ink,
    );
    if r.has_focus() {
        p.rect_stroke(
            case,
            11,
            Stroke::new(1.0_f32, ORANGE),
            egui::StrokeKind::Inside,
        );
    }
    r
}

pub(super) fn push_button(
    ui: &mut egui::Ui,
    kind: Push,
    enabled: bool,
    interactive: bool,
    reduced_motion: bool,
    feedback: PushFeedback,
) -> egui::Response {
    let (label, key, material) = match kind {
        Push::Restart => ("Restart", "restart", KeyMaterial::AMBER),
        Push::ForceStop => ("Force stop", "force-stop", KeyMaterial::SCARLET),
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
    let motion = key_motion(
        ui,
        &r,
        key,
        interactive && (enabled || matches!(kind, Push::Restart)),
        interactive,
        feedback.held,
        reduced_motion,
    );
    let origin = rect.center_top() + Vec2::new(0., 39.);
    let p = ui.painter();
    let case = Rect::from_center_size(origin + Vec2::new(0., 3.), Vec2::new(65., 68.));
    paint_key_housing(p, case, Vec2::new(25., 26.));
    let (lit, next_edge) = feedback.pilot(reduced_motion);
    if let Some(after) = next_edge {
        ui.ctx().request_repaint_after(after);
    }
    let cap = paint_key_cap(
        p,
        origin,
        KeyProfile::Round(18.),
        material,
        motion,
        enabled || feedback.held,
        if lit { 0.78 } else { 0. },
    );
    if lit {
        p.circle_filled(cap, 10.5, material.light.gamma_multiply(0.77));
    }
    let ink = if lit {
        Color32::from_rgb(255, 248, 211)
    } else if feedback.since.is_some() {
        material.side
    } else {
        material.ink
    };
    match kind {
        Push::ForceStop => {
            if lit {
                p.rect_filled(
                    Rect::from_center_size(cap, Vec2::splat(13.)),
                    3,
                    material.side.gamma_multiply(0.55),
                );
            }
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
                if lit {
                    p.add(egui::Shape::line(
                        arc.clone(),
                        Stroke::new(3.6_f32, material.side.gamma_multiply(0.7)),
                    ));
                }
                p.add(egui::Shape::line(arc, Stroke::new(1.9_f32, ink)));
                p.add(egui::Shape::convex_polygon(
                    vec![
                        tip + egui::vec2(4., 0.),
                        tip + egui::vec2(-1.5, 3.1),
                        tip + egui::vec2(-1.2, -3.1),
                    ],
                    ink,
                    Stroke::NONE,
                ));
            }
        }
    }
    if r.has_focus() {
        p.rect_stroke(
            rect.shrink(1.),
            10.,
            Stroke::new(1.0_f32, ORANGE),
            egui::StrokeKind::Inside,
        );
    }
    p.text(
        rect.center_bottom() - egui::vec2(0., 10.),
        Align2::CENTER_CENTER,
        label,
        egui::FontId::new(13., heading_font()),
        if enabled || feedback.held {
            TEXT
        } else {
            MUTED
        },
    );
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_keys_reverse_from_the_current_pose_and_honor_reduced_motion() {
        let mut key = EasedKey::default();
        assert_eq!(key.set(true, 1., false), (0., true));
        let (mid, _) = key.set(true, 1.06, false);
        assert!((0.35..0.60).contains(&mid));
        assert_eq!(key.set(false, 1.07, false), (mid, true));
        let (rebound, _) = key.set(false, 1.1, false);
        assert!(0. < rebound && rebound < mid);
        assert_eq!(key.set(true, 1.11, false), (rebound, true));
        assert_eq!(key.set(true, 1.4, false), (1., false));
        assert_eq!(key.set(false, 1.41, true), (0., false));
        assert_eq!(key.set(true, 1.42, true), (1., false));
    }

    #[test]
    fn rendered_save_keeps_its_visible_depth_and_light_on_the_completion_frame() {
        let ctx = egui::Context::default();
        theme(&ctx);
        let render = |time, state: &QuickSave, enabled| {
            let output = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 140.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(164.);
                            save_button(ui, state, enabled, false);
                        });
                    });
                },
            );
            output
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    egui::Shape::Rect(r)
                        if (r.rect.height() - 24.).abs() < 0.01
                            && r.rect.width() > 90.
                            && r.fill != KeyMaterial::AMBER.side =>
                    {
                        Some((r.rect.center().y, r.fill))
                    }
                    _ => None,
                })
                .expect("the moving cap is painted")
        };
        let mut save = QuickSave::default();
        let idle = render(0., &save, true);
        save.submission = Some(0);
        assert_eq!(render(0.2, &save, false).0, idle.0);
        let engaging = render(0.245, &save, false);
        let engaged = render(0.45, &save, false);
        assert!(idle.0 < engaging.0 && engaging.0 < engaged.0);
        assert!(idle.1.g() < engaged.1.g(), "contact lamp should illuminate");
        save.observe(&View {
            completed: 1,
            ..Default::default()
        });
        assert_eq!(save.label(), "Saved");
        let completion = render(2., &save, true); // First frame after a long idle gap.
        assert_eq!(completion, engaged);
        let release1 = render(2.03, &save, true);
        let release2 = render(2.075, &save, true);
        assert!(completion.0 > release1.0 && release1.0 > release2.0 && release2.0 > idle.0);
        assert_eq!(render(2.15, &save, true), idle);
    }

    #[test]
    fn detent_hysteresis_cancels_jitter_but_allows_a_real_reversal_at_the_same_tooth() {
        let mut teeth = Detents::at(0.);
        assert!(!teeth.advance(0.18));
        assert!(teeth.advance(0.21));
        for jitter in [0.17, 0.195, 0.18, 0.196, 0.166] {
            assert!(!teeth.advance(jitter));
        }
        assert!(teeth.advance(0.15));
        assert!(!teeth.advance(0.19));
        assert!(teeth.advance(0.21));
        assert!(!teeth.advance(0.21));
    }

    #[test]
    fn rendered_lever_ticks_on_reversals_and_incomplete_release_in_either_direction() {
        for (position, direction) in [(Position::Off, 1.), (Position::On, -1.)] {
            for sound in [false, true] {
                let ctx = egui::Context::default();
                theme(&ctx);
                let mut control = Control::default();
                let mut time = 0.;
                let mut frame = |events| {
                    time += 0.02;
                    let mut command = None;
                    let _ = ctx.run(
                        egui::RawInput {
                            time: Some(time),
                            screen_rect: Some(Rect::from_min_size(
                                Pos2::ZERO,
                                Vec2::new(500., 300.),
                            )),
                            events,
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().show(ctx, |ui| {
                                command = control.show_compact(ui, position, true, sound, false);
                            });
                        },
                    );
                    assert_eq!(command, None, "a partial pull must never send a command");
                    (control.test_drag.unwrap(), control.test_detent_ticks)
                };
                frame(vec![]);
                let ((grip, travel), _) = frame(vec![]);
                let at = |t: f32| grip.center() + Vec2::new(0., travel * direction * t);
                let button = |pos, pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                frame(vec![egui::Event::PointerMoved(at(0.))]);
                assert_eq!(frame(vec![button(at(0.), true)]).1, 0);
                let tick = usize::from(sound);
                assert_eq!(frame(vec![egui::Event::PointerMoved(at(0.70))]).1, tick);
                assert_eq!(frame(vec![egui::Event::PointerMoved(at(0.28))]).1, tick * 2);
                assert_eq!(frame(vec![]).1, tick * 2, "holding still adds no ticks");
                assert_eq!(frame(vec![egui::Event::PointerMoved(at(0.70))]).1, tick * 3);
                assert_eq!(frame(vec![button(at(0.70), false)]).1, tick * 3);
                for _ in 0..20 {
                    frame(vec![]);
                }
                let ((settled, _), ticks) = frame(vec![]);
                assert_eq!(ticks, tick * 6, "three teeth sounded along the return");
                assert_eq!(settled, grip);
                assert_eq!(frame(vec![]).1, ticks, "no extra ticks once back at rest");
            }
        }
    }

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
    fn rendered_grip_never_rebounds_on_release_or_stale_busy_frames() {
        for (initial, pending, end_frame) in [
            (Position::Off, Position::Starting, 60),
            (Position::On, Position::Stopping, 0),
        ] {
            let ctx = egui::Context::default();
            theme(&ctx);
            let mut control = Control::default();
            let mut time = 0.;
            let mut frame = |position, events| {
                time += 1. / 60.;
                let mut gesture = None;
                let output = ctx.run(egui::RawInput { time: Some(time), events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(500., 300.))),
                    ..Default::default()
                }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        gesture = control.show_compact(ui, position, true, false, false);
                    });
                });
                let id = control.art.as_ref().unwrap().atlas.id();
                let uv = output.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Mesh(m) if m.texture_id == id => Some(m.vertices[0].uv),
                    _ => None,
                }).expect("the atlas is painted");
                let tile = (uv.x * 9.).round() as u32 + (uv.y * 7.).round() as u32 * 9;
                (control.test_drag, gesture, tile)
            };
            frame(initial, vec![]);
            let (hit, distance) = frame(initial, vec![]).0.unwrap();
            let from = hit.center();
            let to = from + egui::vec2(0., distance * if initial == Position::Off { 0.95 } else { -0.95 });
            let pointer = |pos, pressed| egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            };
            frame(initial, vec![egui::Event::PointerMoved(from)]);
            frame(initial, vec![pointer(from, true)]);
            frame(initial, vec![egui::Event::PointerMoved(to)]);
            let (_, accepted, tile) = frame(initial, vec![pointer(to, false)]);
            assert!(accepted.is_some());
            assert_eq!(tile, end_frame, "release frame");
            for _ in 0..4 {
                assert_eq!(frame(pending, vec![]).2, end_frame, "awaiting confirmation");
            }
        }
    }

    #[test]
    fn release_frame_and_stale_polls_keep_the_requested_detent() {
        let mut v = super::super::power_preview::preview_view();
        let mut control = Control::default();
        for (gesture, cmd, old, new) in [
            (Gesture::Start, ResultCue::Start, Position::Off, Position::Starting),
            (Gesture::Stop, ResultCue::Stop, Position::On, Position::Stopping),
        ] {
            assert_eq!(handle_value(Some(gesture), old, None), target(new));
            assert_ne!(target(old), target(new));
            let before = v.completed;
            control.watch(cmd, before, &v);
            for busy in [false, true, false] {
                v.busy = busy;
                assert_eq!(control.observe_result(&v), None);
                assert_eq!(control.position(&v, None), new);
            }
            v.completed += 1;
            if gesture == Gesture::Start {
                v.link = Link::Starting;
                v.owned = true;
                assert_eq!(control.observe_result(&v), None);
                assert_eq!(control.position(&v, None), new);
                v.link = Link::NeedsPin;
                assert_eq!(control.observe_result(&v), Some(Sound::Ready));
                assert_eq!(control.position(&v, None), Position::On);
                v.link = Link::Connected;
            } else {
                v.stopping = true;
                v.link = Link::Offline;
                assert_eq!(control.observe_result(&v), None);
                assert_eq!(control.position(&v, None), new);
                v.stopping = false;
                v.owned = false;
                assert_eq!(control.observe_result(&v), Some(Sound::Stop));
                assert_eq!(control.position(&v, None), Position::Off);
            }
        }
    }

    #[test]
    fn emergency_cap_tracks_confirmation_then_the_verified_exit() {
        let mut v = View {
            owned: true,
            link: Link::Connected,
            ..Default::default()
        };
        let mut c = Control::default();
        let confirm = Some(ResultCue::ForceStop);
        assert_eq!(c.position(&v, confirm), Position::On);
        assert_eq!(
            c.push_feedback(Push::ForceStop, confirm),
            PushFeedback {
                held: true,
                since: None
            }
        );
        assert_eq!(
            c.push_feedback(Push::Restart, confirm),
            PushFeedback::default()
        );
        assert_eq!(
            c.push_feedback(Push::ForceStop, None),
            PushFeedback::default()
        ); // Cancel
        c.watch(ResultCue::ForceStop, 0, &v);
        let active = c.push_feedback(Push::ForceStop, None);
        assert!(active.held && active.since.is_some());
        assert_eq!(
            c.push_feedback(Push::Restart, None),
            PushFeedback::default()
        );
        assert_eq!(active.pilot(true), (true, None));
        assert_eq!(blink(0.25, false), (true, Some(Duration::from_millis(250))));
        assert_eq!(
            blink(0.75, false),
            (false, Some(Duration::from_millis(250)))
        );
        assert_eq!(blink(0.75, true), (true, None));
        v.completed = 1;
        v.stopping = true;
        v.link = Link::Offline; // Lost API alone is not process exit.
        assert_eq!(c.observe_result(&v), None);
        assert_eq!(c.push_feedback(Push::ForceStop, None), active);
        v.stopping = false;
        v.owned = false;
        v.processes.inaccessible = true;
        assert_eq!(c.observe_result(&v), None);
        assert_eq!(c.push_feedback(Push::ForceStop, None), active);
        v.processes.inaccessible = false;
        assert_eq!(c.observe_result(&v), Some(Sound::Stop));
        assert_eq!(
            c.push_feedback(Push::ForceStop, None),
            PushFeedback::default()
        );
        assert_eq!(c.observe_result(&v), None);
    }

    #[test]
    fn only_a_submitted_restart_blinks_through_stop_and_start_until_ready() {
        let mut c = Control::default();
        let mut v = View {
            owned: true,
            link: Link::Connected,
            ..Default::default()
        };
        let confirm = Some(ResultCue::Restart);
        assert_eq!(
            c.push_feedback(Push::Restart, confirm),
            PushFeedback {
                held: true,
                since: None
            }
        );
        assert_eq!(
            c.push_feedback(Push::ForceStop, confirm),
            PushFeedback::default()
        );
        c.watch(ResultCue::Restart, 0, &v);
        let active = c.push_feedback(Push::Restart, None);
        assert!(active.held && active.since.is_some());
        assert_eq!(active.pilot(true), (true, None));
        assert_eq!(c.observe_result(&v), None); // Still the old online server.
        v.completed = 1;
        for (link, owned, stopping, booting) in [
            (Link::Connected, true, true, false),
            (Link::Offline, false, true, false),
            (Link::Starting, true, false, true),
            (Link::Loading, true, false, false),
        ] {
            v.link = link;
            v.owned = owned;
            v.stopping = stopping;
            v.booting = booting;
            assert_eq!(c.observe_result(&v), None);
            assert_eq!(c.push_feedback(Push::Restart, None), active);
            assert_eq!(
                c.push_feedback(Push::ForceStop, None),
                PushFeedback::default()
            );
        }
        v.link = Link::Connected;
        assert_eq!(c.observe_result(&v), Some(Sound::Restart));
        assert_eq!(
            c.push_feedback(Push::Restart, None),
            PushFeedback::default()
        );
        assert_eq!(c.observe_result(&v), None);
    }

    #[test]
    fn restart_finishes_when_a_new_verified_process_is_online_even_without_intermediate_frames() {
        use crate::process::{Instance, listeners::Endpoint};
        let target = |started| Endpoint {
            instance: Instance { pid: 42, started },
            socket: "127.0.0.1:7777".parse().unwrap(),
        };
        let mut c = Control::default();
        let mut v = View {
            owned: true,
            link: Link::Connected,
            password_target: Some(target(11)),
            ..Default::default()
        };
        c.watch(ResultCue::Restart, 0, &v);
        v.completed = 1;
        assert_eq!(c.observe_result(&v), None);
        assert!(c.push_feedback(Push::Restart, None).since.is_some());
        v.password_target = Some(target(12)); // Even a reused PID has a different start identity.
        assert_eq!(c.observe_result(&v), Some(Sound::Restart));
        assert_eq!(
            c.push_feedback(Push::Restart, None),
            PushFeedback::default()
        );
    }

    #[test]
    fn three_native_keys_share_their_housing_and_the_correct_lamp_is_painted() {
        let v = View::default();
        for (cue, expected_lamp) in [
            (Some(ResultCue::Stop), None),
            (Some(ResultCue::Restart), Some(KeyMaterial::AMBER.light)),
            (Some(ResultCue::ForceStop), Some(KeyMaterial::SCARLET.light)),
        ] {
            let mut c = Control::default();
            if let Some(cue) = cue {
                c.watch(cue, 0, &v);
            }
            let ctx = egui::Context::default();
            theme(&ctx);
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(620., 250.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(156. + ui.spacing().item_spacing.x);
                            ui.horizontal(|ui| {
                                for kind in [Push::Restart, Push::ForceStop] {
                                    push_button(
                                        ui,
                                        kind,
                                        true,
                                        true,
                                        true,
                                        c.push_feedback(kind, None),
                                    );
                                }
                            });
                            save_button(ui, &c.quick_save, true, true);
                        });
                    });
                },
            );
            let mut housings = 0;
            let mut lamps = Vec::new();
            for item in output.shapes {
                match item.shape {
                    egui::Shape::Rect(r)
                        if r.fill == Color32::from_rgb(52, 50, 45) && r.rect.height() >= 44. =>
                    {
                        housings += 1
                    }
                    egui::Shape::Circle(c) if (c.radius - 10.5).abs() < 0.01 => lamps.push(c.fill),
                    _ => {}
                }
            }
            assert_eq!(housings, 3);
            assert_eq!(
                lamps,
                expected_lamp
                    .map(|c| c.gamma_multiply(0.77))
                    .into_iter()
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn rejected_requests_restore_observed_pose_and_do_not_block_emergency_escalation() {
        let mut c = Control::default();
        let mut v = View {
            owned: true,
            link: Link::Connected,
            ..Default::default()
        };
        c.watch(ResultCue::Stop, 0, &v);
        v.stopping = true;
        assert_eq!(
            c.push_feedback(Push::ForceStop, None),
            PushFeedback::default()
        );
        assert_eq!(
            c.push_feedback(Push::Restart, None),
            PushFeedback::default()
        );
        v.completed = 1;
        v.stopping = false;
        v.error = true; // Rejected command or genuine worker timeout
        assert_eq!(c.observe_result(&v), None);
        assert_eq!(c.position(&v, None), Position::On);
        assert_eq!(
            c.push_feedback(Push::ForceStop, None),
            PushFeedback::default()
        );
        c.watch(ResultCue::ForceStop, 1, &v);
        v.completed += 1;
        assert_eq!(c.observe_result(&v), None);
        assert_eq!(c.position(&v, None), Position::On);
        assert_eq!(
            c.push_feedback(Push::ForceStop, None),
            PushFeedback::default()
        );
        c.watch(ResultCue::Restart, 2, &v);
        v.completed += 1;
        v.stopping = true; // Restart rejected; the worker may still check for a normal exit.
        assert_eq!(c.observe_result(&v), None);
        assert_eq!(c.position(&v, None), Position::Stopping);
        assert_eq!(
            c.push_feedback(Push::Restart, None),
            PushFeedback::default()
        );
        assert_eq!(
            c.push_feedback(Push::ForceStop, None),
            PushFeedback::default()
        );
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

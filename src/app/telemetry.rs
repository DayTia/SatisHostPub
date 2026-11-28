use super::*;
use std::collections::VecDeque;

const SLOTS: usize = 60;
const SAMPLE_SECONDS: u64 = 2;
const RESOURCE_WINDOW: Duration = Duration::from_secs(120);
const RESOURCE_GAP: Duration = Duration::from_secs(12);
const RESOURCE_FRAME_INTERVAL: Duration = Duration::from_micros(33_334);
const BACKGROUND_RESOURCE_FRAME_INTERVAL: Duration = Duration::from_micros(83_334);

#[derive(Clone, Copy)]
enum ChartActivity {
    Suppressed,
    Background,
    Focused,
}

/// egui 0.31 schedules nonzero repaint delays earlier by predicted_dt.
/// Add the same lead back so an inexpensive frame does not turn 30 Hz into
/// 60 Hz when buffer presentation is not blocking.
fn scheduled_chart_delay(cadence: Duration, predicted_dt: f32) -> Duration {
    cadence.saturating_add(Duration::try_from_secs_f32(predicted_dt).unwrap_or_default())
}

impl ChartActivity {
    fn for_view(visible_and_enabled: bool, minimized: bool, focused: bool) -> Self {
        if !visible_and_enabled || minimized {
            Self::Suppressed
        } else if focused {
            Self::Focused
        } else {
            Self::Background
        }
    }

    fn interval(self) -> Option<Duration> {
        match self {
            Self::Suppressed => None,
            Self::Background => Some(BACKGROUND_RESOURCE_FRAME_INTERVAL),
            Self::Focused => Some(RESOURCE_FRAME_INTERVAL),
        }
    }
}
const RESOURCE_DISPLAY_LAG: Duration = Duration::from_secs(4);
const RETENTION: Duration = Duration::from_secs(30 * 60);
const MAX_SAMPLES: usize = (RETENTION.as_secs() / SAMPLE_SECONDS) as usize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Range {
    #[default]
    Two,
    Ten,
    Thirty,
}

impl Range {
    fn minutes(self) -> u64 {
        match self {
            Self::Two => 2,
            Self::Ten => 10,
            Self::Thirty => 30,
        }
    }

    fn bucket_seconds(self) -> u64 {
        self.minutes() * 60 / SLOTS as u64
    }
}

fn age_label(seconds: u64) -> String {
    match (seconds / 60, seconds % 60) {
        (0, 0) => "Now".into(),
        (0, secs) => format!("{secs} s ago"),
        (mins, 0) => format!("{mins} min ago"),
        (mins, secs) => format!("{mins} min {secs} s ago"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Signal {
    Offline,
    Waiting,
    Attention,
    Connected,
}

impl Signal {
    fn from_link(link: &Link) -> Self {
        match link {
            Link::Offline => Self::Offline,
            Link::Checking | Link::Starting | Link::Loading => Self::Waiting,
            Link::Connected => Self::Connected,
            _ => Self::Attention,
        }
    }

    fn color(self) -> Color32 {
        match self {
            Self::Offline => MUTED,
            Self::Waiting => BLUE,
            Self::Attention => ORANGE,
            Self::Connected => GREEN,
        }
    }
}

#[derive(Clone, Copy)]
struct Sample {
    at: Instant,
    signal: Signal,
    hz: Option<f32>,
    cpu: Option<f32>,
    ram_mib: Option<f32>,
}

/// A fixed playback delay gives the painter real samples on both sides
/// of the right edge. No per-sample animation, easing or clock reset.
#[derive(Clone, Copy)]
struct PlotClock {
    now: Instant,
    viewport_at: Instant,
    reduce_motion: bool,
}

impl PlotClock {
    fn new(now: Instant, last_observation: Option<Instant>, reduce_motion: bool) -> Self {
        let viewport_at = if reduce_motion {
            last_observation.map_or(now, |anchor| {
                let steps = now.saturating_duration_since(anchor).as_secs() / SAMPLE_SECONDS;
                anchor + Duration::from_secs(steps * SAMPLE_SECONDS)
            })
        } else {
            now.checked_sub(RESOURCE_DISPLAY_LAG).unwrap_or(now)
        };
        Self { now, viewport_at, reduce_motion }
    }

    fn x(self, area: egui::Rect, at: Instant) -> f32 {
        let age = if at <= self.viewport_at {
            (self.viewport_at - at).as_secs_f32()
        } else {
            -(at - self.viewport_at).as_secs_f32()
        };
        area.right() - area.width() * age / RESOURCE_WINDOW.as_secs_f32()
    }

    fn next_frame(self, newest: Instant, activity: ChartActivity) -> Option<Duration> {
        if self.reduce_motion || self.now.saturating_duration_since(newest) > RESOURCE_GAP {
            return None;
        }
        activity.interval()
    }
}

/// Rendering only. Harmonic-mean tangents round the corners while each
/// segment still hits both observations and stays inside their value range.
fn soften_trace(points: &[egui::Pos2]) -> Vec<egui::Pos2> {
    let Some(&first) = points.first() else { return Vec::new() };
    let slope = |a: egui::Pos2, b: egui::Pos2| {
        (b.y - a.y) / (b.x - a.x).max(f32::EPSILON)
    };
    let tangent = |i: usize| -> f32 {
        if i == 0 || i + 1 >= points.len() { return 0.; }
        let (a, b, c) = (points[i - 1], points[i], points[i + 1]);
        let left = slope(a, b);
        let right = slope(b, c);
        if left * right <= 0. {
            return 0.;
        }
        let dx1 = b.x - a.x;
        let dx2 = c.x - b.x;
        let w1 = 2. * dx2 + dx1;
        let w2 = dx2 + 2. * dx1;
        (w1 + w2) / (w1 / left + w2 / right)
    };
    let mut line = vec![first];
    for (i, pair) in points.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let dx = b.x - a.x;
        let lo = a.y.min(b.y);
        let hi = a.y.max(b.y);
        let c1 = (a.y + tangent(i) * dx / 3.).clamp(lo, hi);
        let c2 = (b.y - tangent(i + 1) * dx / 3.).clamp(lo, hi);
        // This is not a resampled history. The vertices only tessellate the
        // between-observation paint; no vertex is retained as a reading.
        let steps = ((dx / 3.).ceil() as usize).clamp(3, 9);
        for n in 1..steps {
            let t = n as f32 / steps as f32;
            let m = 1. - t;
            let y = m * m * m * a.y + 3. * m * t * (m * c1 + t * c2) + t * t * t * b.y;
            line.push(egui::pos2(a.x + dx * t, y.clamp(lo, hi)));
        }
        line.push(b);
    }
    line
}

#[derive(Default)]
pub(super) struct History {
    endpoint: Option<(PathBuf, u16)>,
    samples: VecDeque<Sample>,
    epoch: Option<Instant>,
    show_ticks: bool,
    range: Range,
}

impl History {
    pub fn observe(&mut self, v: &View, now: Instant) -> bool {
        let Some(at) = v.observed_at else {
            return false;
        };
        let changed = !self
            .endpoint
            .as_ref()
            .is_some_and(|(root, port)| root == &v.config.server && *port == v.config.port);
        if changed {
            self.samples.clear();
            self.epoch = Some(at);
            self.endpoint = Some((v.config.server.clone(), v.config.port));
        }
        while self
            .samples
            .front()
            .is_some_and(|p| now.saturating_duration_since(p.at) >= RETENTION)
        {
            self.samples.pop_front();
        }
        if at > now
            || now.saturating_duration_since(at) >= RETENTION
            || self.samples.back().is_some_and(|p| p.at >= at)
        {
            return changed;
        }
        // One real observation per two-second bucket, including bursts of polls
        // after commands. Keep the latest observation without filling gaps.
        let epoch = *self.epoch.get_or_insert(at);
        let bucket = |time: Instant| time.saturating_duration_since(epoch).as_secs() / SAMPLE_SECONDS;
        if self.samples.back().is_some_and(|p| bucket(p.at) == bucket(at)) {
            self.samples.pop_back();
        }
        self.samples.push_back(Sample {
            at,
            signal: Signal::from_link(&v.link),
            cpu: v.resource_use.and_then(|s| s.cpu_percent).filter(|x| x.is_finite() && *x >= 0.0),
            ram_mib: v.resource_use.map(|s| s.working_set_bytes as f32 / 1_048_576.0),
            hz: v
                .game
                .as_ref()
                .and_then(|g| g.average_tick_rate)
                .filter(|v| v.is_finite() && *v >= 0.0),
        });
        if self.samples.len() > MAX_SAMPLES {
            self.samples.pop_front();
        }
        changed
    }

    fn slots(&self, now: Instant) -> ([Option<Sample>; SLOTS], f32) {
        let mut slots = [None; SLOTS];
        let mut peak = 0.0_f32;
        let seconds = self.range.bucket_seconds();
        for &sample in self.samples.iter().rev() {
            let age = now.saturating_duration_since(sample.at).as_secs() / seconds;
            if age >= SLOTS as u64 {
                break;
            }
            let i = SLOTS - 1 - age as usize;
            if slots[i].is_none() {
                slots[i] = Some(sample);
            }
            if let Some(rate) = sample.hz {
                peak = peak.max(rate);
            }
        }
        (slots, peak)
    }

    fn resource_runs_in(&self, cpu: bool, now: Instant, lookback: Duration) -> Vec<Vec<(Instant, f32)>> {
        let mut runs: Vec<Vec<(Instant, f32)>> = Vec::new();
        let mut previous = None;
        for sample in self.samples.iter().filter(|s| s.at <= now && now - s.at <= lookback) {
            let Some(value) = (if cpu { sample.cpu } else { sample.ram_mib }) else {
                previous = None;
                continue;
            };
            if previous.is_none_or(|last| sample.at - last > RESOURCE_GAP) {
                runs.push(Vec::new());
            }
            if let Some(run) = runs.last_mut() {
                run.push((sample.at, value));
            }
            previous = Some(sample.at);
        }
        runs
    }

    /// A rolling two-minute trace of verified process readings. Missing
    /// readings and long polling gaps always start a new stroke.
    pub fn resource_plot(&self, ui: &mut egui::Ui, cpu: bool, now: Instant, reduce_motion: bool) {
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(1.), 19.), egui::Sense::hover());
        let p = ui.painter_at(rect);
        let area = rect.shrink2(egui::vec2(2., 3.));
        if area.width() < 2. { return; }
        let accent = if cpu { BLUE } else { ORANGE };
        p.hline(area.x_range(), area.bottom(), egui::Stroke::new(1.0_f32, WELL));
        let clock = PlotClock::new(now, self.samples.back().map(|s| s.at), reduce_motion);
        // Retain neighbors just left of the visible window for continuous clipping.
        let lookback = RESOURCE_WINDOW + (now - clock.viewport_at) + RESOURCE_GAP;
        let runs = self.resource_runs_in(cpu, now, lookback);
        let trace_painter = p.with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(area.left(), rect.top()), egui::pos2(area.right(), rect.bottom()),
        ));
        let active_sample = self.samples.back().filter(|s| {
            (if cpu { s.cpu } else { s.ram_mib }).is_some()
                && now.saturating_duration_since(s.at) <= RESOURCE_WINDOW
        });
        let peak = runs.iter().flatten().map(|&(_, n)| n)
            .fold(if cpu { 5. } else { 1. }, f32::max);
        let peak = ui.ctx().animate_value_with_time(
            response.id.with(if cpu { "cpu-scale" } else { "ram-scale" }),
            peak * 1.12,
            if reduce_motion { 0. } else { 0.38 },
        );
        let point = |at: Instant, n: f32| {
            egui::pos2(
                clock.x(area, at),
                area.bottom() - area.height() * (n / peak).clamp(0., 1.),
            )
        };
        for run in &runs {
            let points: Vec<_> = run.iter().map(|&(at, n)| point(at, n)).collect();
            if let [only] = points.as_slice() {
                if area.x_range().contains(only.x) {
                    trace_painter.circle_filled(*only, 1.7, accent);
                }
            } else if let [first, .., last] = points.as_slice()
                && first.x < area.right() && last.x > area.left()
            {
                let line = soften_trace(&points);
                trace_painter.line(line.clone(), egui::Stroke::new(4.0_f32, accent.gamma_multiply(0.18)));
                trace_painter.line(line, egui::Stroke::new(1.6_f32, accent));
                if active_sample.is_some_and(|s| run.last().is_some_and(|v| v.0 == s.at))
                    && area.x_range().contains(last.x)
                {
                    trace_painter.circle_filled(*last, 2.1, accent);
                }
            }
        }
        let activity = ChartActivity::for_view(
            ui.is_rect_visible(rect) && ui.is_enabled(),
            ui.input(|i| i.viewport().minimized.unwrap_or(false)),
            ui.input(|i| i.focused),
        );
        if let Some(cadence) = active_sample.and_then(|s| clock.next_frame(s.at, activity)) {
            let lead = ui.input(|i| i.predicted_dt);
            ui.ctx().request_repaint_after(scheduled_chart_delay(cadence, lead));
        }
        let measure = if cpu { "Server CPU" } else { "Server memory" };
        if let Some(cursor) = response.hover_pos()
            && let Some(&(at, n)) = runs.iter().flatten().filter(|&&(at, n)| area.x_range().contains(point(at, n).x)).min_by(|&&(a, v), &&(b, w)| {
                (point(a, v).x - cursor.x).abs().total_cmp(&(point(b, w).x - cursor.x).abs())
            })
            && (point(at, n).x - cursor.x).abs() <= 7. {
            let value = if cpu { format!("{n:.1}%") } else { format!("{:.2} GiB", n / 1024.) };
            response.on_hover_text(format!("{measure}: {value} · {}", age_label((now - at).as_secs())));
        } else {
            response.on_hover_text(format!("{measure} · last 2 min (relative scale)"));
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, now: Instant) {
        let compact_group = |ui: &mut egui::Ui, label: &str, selected: bool| {
            ui.selectable_label(selected, RichText::new(label).size(12.5)
                .color(if selected { TEXT } else { MUTED }))
        };
        let kinds = |ui: &mut egui::Ui, ticks: &mut bool| {
            controls::choice_group(ui, "signal", ticks, &[(false, "Connection"), (true, "Tick rate")], compact_group);
        };
        let ranges = |ui: &mut egui::Ui, range: &mut Range| {
            controls::choice_group(ui, "signal-range", range,
                &[(Range::Two, "2 min"), (Range::Ten, "10 min"), (Range::Thirty, "30 min")],
                compact_group);
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            ui.spacing_mut().button_padding.x = 5.;
            ui.spacing_mut().interact_size.y = 24.;
            if ui.available_width() >= 302. {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(egui::vec2(143., 24.), egui::Layout::left_to_right(egui::Align::Center), |ui| kinds(ui, &mut self.show_ticks));
                    ui.add(egui::Separator::default().vertical().spacing(10.));
                    ranges(ui, &mut self.range);
                });
            } else {
                kinds(ui, &mut self.show_ticks);
                ranges(ui, &mut self.range);
            }
        });
        let (samples, peak) = self.slots(now);
        let (plot, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), egui::Sense::hover());
        let painter = ui.painter_at(plot);
        let step = plot.width() / SLOTS as f32;
        if step <= f32::EPSILON {
            return;
        }
        let mut has_rate = false;
        for (i, sample) in samples.iter().enumerate() {
            let x = plot.left() + i as f32 * step;
            let rect = egui::Rect::from_min_max(
                egui::pos2(x, plot.top() + 3.0),
                egui::pos2(x + step - (step * 0.24).min(2.0), plot.bottom() - 3.0),
            );
            painter.rect_filled(rect, 1.0, WELL);
            if let Some(s) = sample {
                if self.show_ticks {
                    if let Some(hz) = s.hz {
                        has_rate = true;
                        let mut bar = rect;
                        bar.min.y = bar.bottom() - bar.height() * hz / peak.max(f32::EPSILON);
                        painter.rect_filled(bar, 1.0, BLUE);
                    }
                } else {
                    painter.rect_filled(rect, 1.0, s.signal.color());
                }
            }
        }
        if self.show_ticks && !has_rate {
            painter.text(
                plot.center(),
                egui::Align2::CENTER_CENTER,
                "No tick rate samples",
                FontId::proportional(13.0),
                MUTED,
            );
        }
        if let Some(pos) = response.hover_pos() {
            let i = (((pos.x - plot.left()) / step) as usize).min(SLOTS - 1);
            let value = samples[i].map_or_else(
                || "No observation".into(),
                |s| {
                    if self.show_ticks {
                        s.hz.map_or("Unavailable".into(), |n| format!("{n:.1} TPS"))
                    } else {
                        format!("{:?}", s.signal)
                    }
                },
            );
            let age = samples[i].map_or_else(
                || age_label((SLOTS - 1 - i) as u64 * self.range.bucket_seconds()),
                |sample| age_label(now.saturating_duration_since(sample.at).as_secs()),
            );
            response.on_hover_text(format!("{age}: {value}"));
        }
        ui.horizontal_wrapped(|ui| {
            muted(ui, format!("Last {} min", self.range.minutes()));
            if self.show_ticks {
                if has_rate {
                    muted(ui, format!("Peak {peak:.1} TPS"));
                }
            } else {
                for (label, signal) in [
                    ("Offline", Signal::Offline),
                    ("Waiting", Signal::Waiting),
                    ("Attention", Signal::Attention),
                    ("Linked", Signal::Connected),
                ] {
                    ui.label(RichText::new(label).size(12.0).color(signal.color()));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn polls_are_unique_and_gaps_and_endpoint_changes_are_preserved() {
        let start = Instant::now();
        let mut h = History::default();
        let mut v = View {
            observed_at: Some(start),
            link: Link::Offline,
            ..Default::default()
        };
        h.observe(&v, start);
        h.observe(&v, start + Duration::from_secs(1));
        let later = start + Duration::from_secs(8);
        v.observed_at = Some(later);
        v.link = Link::Loading;
        h.observe(&v, later);
        let (slots, _) = h.slots(later);
        assert_eq!(slots.iter().flatten().count(), 2);
        assert_eq!(slots[55].unwrap().signal, Signal::Offline);
        assert_eq!(slots[59].unwrap().signal, Signal::Waiting);
        assert!(slots[59].unwrap().hz.is_none());
        v.config.port += 1;
        h.observe(&v, later);
        assert_eq!(h.samples.len(), 1);
        h.observe(&v, later + RETENTION);
        assert!(h.samples.is_empty());
    }

    #[test]
    fn resources_record_only_reported_samples_and_reset_on_endpoint_change() {
        let at = Instant::now();
        let mut h = History::default();
        let mut v = View { observed_at: Some(at), ..Default::default() };
        h.observe(&v, at);
        assert_eq!(h.samples[0].cpu, None);
        assert_eq!(h.samples[0].ram_mib, None);
        let next = at + Duration::from_secs(4);
        v.observed_at = Some(next);
        v.resource_use = Some(crate::process::ResourceUse { cpu_percent: Some(12.5), working_set_bytes: 1_572_864 });
        h.observe(&v, next);
        assert_eq!(h.samples[1].cpu, Some(12.5));
        assert_eq!(h.samples[1].ram_mib, Some(1.5));
        v.config.port += 1;
        v.resource_use = None;
        h.observe(&v, next);
        assert_eq!(h.samples.len(), 1);
        assert_eq!(h.samples[0].ram_mib, None);
    }

    #[test]
    fn sparkline_interpolation_keeps_real_points_exact_and_inside_bounds() {
        let points = [
            egui::pos2(0., 18.), egui::pos2(9., 6.), egui::pos2(24., 8.), egui::pos2(33., 12.),
        ];
        let trace = soften_trace(&points);
        assert_eq!(trace.first(), Some(&points[0]));
        assert_eq!(trace.last(), points.last());
        for p in points { assert!(trace.contains(&p)); }
        for pair in points.windows(2) {
            assert!(trace.iter().filter(|p| p.x >= pair[0].x && p.x <= pair[1].x)
                .all(|p| (pair[0].y.min(pair[1].y)..=pair[0].y.max(pair[1].y)).contains(&p.y)));
        }
        assert!(trace.windows(2).all(|p| p[0].x < p[1].x));
    }

    #[test]
    fn resource_plot_has_constant_motion_through_poll_boundaries_and_jitter() {
        let origin = Instant::now();
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240., 18.));
        let fixed_point = origin + Duration::from_secs(4);
        let mut previous = None;
        for frame in 0..300 {
            let now = origin + Duration::from_secs(10) + frame * RESOURCE_FRAME_INTERVAL;
            // Poll arrivals at 10, 12.4, 14.1, 17.6 and 19.8 seconds.
            let newest = [10000, 12400, 14100, 17600, 19800].into_iter()
                .map(|ms| origin + Duration::from_millis(ms))
                .take_while(|&at| at <= now).last().unwrap();
            let clock = PlotClock::new(now, Some(newest), false);
            let x = clock.x(area, fixed_point);
            if let Some(last) = previous {
                let advance: f32 = last - x;
                assert!((advance - 0.066668).abs() < 0.0001, "frame {frame}: {advance}");
            }
            assert!(clock.x(area, newest) > area.right(), "buffer exhausted at frame {frame}");
            assert_eq!(clock.next_frame(newest, ChartActivity::Focused), Some(Duration::from_micros(33_334)));
            previous = Some(x);
        }
        let now = origin + Duration::from_secs(4) + Duration::from_millis(1);
        let reduced = PlotClock::new(now, Some(fixed_point), true);
        assert_eq!(reduced.x(area, fixed_point), area.right());
        assert_eq!(reduced.next_frame(fixed_point, ChartActivity::Focused), None);
        let stale = PlotClock::new(now + RESOURCE_GAP, Some(fixed_point), false);
        assert_eq!(stale.next_frame(fixed_point, ChartActivity::Focused), None);
    }

    #[test]
    fn chart_repaint_delay_compensates_for_egui_prediction() {
        let lead = Duration::from_micros(16_667);
        let requested = scheduled_chart_delay(RESOURCE_FRAME_INTERVAL, lead.as_secs_f32());
        assert!(requested.abs_diff(Duration::from_millis(50)) < Duration::from_micros(5));
        assert_eq!(scheduled_chart_delay(RESOURCE_FRAME_INTERVAL, f32::NAN), RESOURCE_FRAME_INTERVAL);
    }

    #[test]
    fn chart_timer_is_slower_without_focus_and_silent_if_not_visible_or_disabled() {
        let now = Instant::now();
        let clock = PlotClock::new(now, Some(now), false);
        let state = |visible_enabled, minimized, focused| {
            clock.next_frame(now, ChartActivity::for_view(visible_enabled, minimized, focused))
        };
        assert_eq!(state(true, false, true), Some(Duration::from_micros(33_334)));
        assert_eq!(state(true, false, false), Some(Duration::from_micros(83_334)));
        assert_eq!(state(true, true, true), None);
        assert_eq!(state(false, false, true), None);
        // The viewport always advances on the absolute time axis. Switching
        // timer rates does not reset chart position or discard history.
        let later = PlotClock::new(now + BACKGROUND_RESOURCE_FRAME_INTERVAL, Some(now), false);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240., 18.));
        assert!(later.x(rect, now) < clock.x(rect, now));
    }

    #[test]
    fn sparkline_does_not_bridge_missing_resources_or_long_polling_gaps() {
        let start = Instant::now();
        let mut h = History::default();
        let mut v = View::default();
        for (secs, ram, cpu) in [(0, true, Some(4.)), (4, true, None), (8, true, Some(6.)), (12, false, None), (30, true, Some(7.)), (44, true, Some(8.))] {
            let at = start + Duration::from_secs(secs);
            v.observed_at = Some(at);
            v.resource_use = ram.then_some(crate::process::ResourceUse { cpu_percent: cpu, working_set_bytes: 1_048_576 });
            h.observe(&v, at);
        }
        let now = start + Duration::from_secs(44);
        assert_eq!(h.resource_runs_in(true, now, RESOURCE_WINDOW).iter().map(Vec::len).collect::<Vec<_>>(), [1, 1, 1, 1]);
        assert_eq!(h.resource_runs_in(false, now, RESOURCE_WINDOW).iter().map(Vec::len).collect::<Vec<_>>(), [3, 1, 1]);
        assert!(h.resource_runs_in(true, now + RESOURCE_WINDOW + Duration::from_secs(1), RESOURCE_WINDOW).is_empty());
    }

    #[test]
    fn desktop_history_puts_time_windows_to_the_right_of_the_plot_selector() {
        let ctx = egui::Context::default();
        let mut history = History::default();
        let frame = ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(410., 260.))),
            ..Default::default()
        }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| history.show(ui, Instant::now()));
        });
        let label = |name: &str| frame.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == name => Some(t.visual_bounding_rect()),
            _ => None,
        }).expect("visible history control");
        let pre = label("Tick rate");
        let post = label("2 min");
        assert!(pre.right() < post.left());
        assert!((pre.center().y - post.center().y).abs() < 2.);
        assert!(label("30 min").right() < 410.);
    }

    #[test]
    fn changing_range_keeps_older_samples_and_does_not_fill_gaps() {
        let start = Instant::now();
        let mut h = History::default();
        let mut v = View::default();
        for (secs, rate) in [(0, 55.0), (601, 40.0), (1750, 30.0), (1765, 35.0)] {
            let at = start + Duration::from_secs(secs);
            v.observed_at = Some(at);
            v.game = Some(crate::api::GameState {
                average_tick_rate: Some(rate),
                ..Default::default()
            });
            h.observe(&v, at);
        }
        let now = start + Duration::from_secs(1770);
        let (slots, peak) = h.slots(now);
        assert_eq!(slots.iter().flatten().count(), 2);
        assert_eq!(peak, 35.0);
        h.range = Range::Ten;
        let (slots, _) = h.slots(now);
        assert_eq!(slots.iter().flatten().count(), 2);
        h.range = Range::Thirty;
        let (slots, peak) = h.slots(now);
        assert_eq!(slots.iter().flatten().count(), 3);
        assert_eq!(slots.last().unwrap().unwrap().hz, Some(35.0));
        assert_eq!(peak, 55.0);
        assert!(slots[1..20].iter().all(Option::is_none));
        h.range = Range::Two;
        assert_eq!(h.samples.len(), 4);
    }

    #[test]
    fn rapid_polls_are_bounded_without_truncating_the_history_window() {
        let start = Instant::now();
        let mut h = History::default();
        let mut v = View::default();
        for part in 0..=3700 {
            let at = start + Duration::from_millis(part * 500);
            v.observed_at = Some(at);
            h.observe(&v, at);
        }
        assert_eq!(h.samples.len(), MAX_SAMPLES);
        let span = h.samples.back().unwrap().at.duration_since(h.samples.front().unwrap().at);
        assert!(span >= Duration::from_secs(1796));
        assert!(span < RETENTION);
    }
}

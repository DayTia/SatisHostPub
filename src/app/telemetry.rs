use super::*;
use std::collections::VecDeque;

const WINDOW: Duration = Duration::from_secs(120);
const SLOTS: usize = 60;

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
}

#[derive(Default)]
pub(super) struct History {
    endpoint: Option<(PathBuf, u16)>,
    samples: VecDeque<Sample>,
    show_ticks: bool,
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
            self.endpoint = Some((v.config.server.clone(), v.config.port));
        }
        self.samples
            .retain(|p| now.saturating_duration_since(p.at) < WINDOW);
        if now.saturating_duration_since(at) >= WINDOW
            || self.samples.back().is_some_and(|p| p.at >= at)
        {
            return changed;
        }
        self.samples.push_back(Sample {
            at,
            signal: Signal::from_link(&v.link),
            hz: v
                .game
                .as_ref()
                .and_then(|g| g.average_tick_rate)
                .filter(|v| v.is_finite() && *v >= 0.0),
        });
        if self.samples.len() > SLOTS {
            self.samples.pop_front();
        }
        changed
    }

    fn slots(&self, now: Instant) -> [Option<Sample>; SLOTS] {
        let mut slots = [None; SLOTS];
        for &sample in &self.samples {
            let age = now.saturating_duration_since(sample.at).as_secs() / 2;
            if age < SLOTS as u64 {
                slots[SLOTS - 1 - age as usize] = Some(sample);
            }
        }
        slots
    }

    pub fn show(&mut self, ui: &mut egui::Ui, now: Instant) {
        ui.horizontal_wrapped(|ui| {
            ui.label(display("Last two minutes", 16.0));
            choices(
                ui,
                "signal",
                &mut self.show_ticks,
                &[(false, "Connection"), (true, "Tick rate")],
            );
        });
        let samples = self.slots(now);
        let peak = samples
            .iter()
            .flatten()
            .filter_map(|s| s.hz)
            .fold(0.0_f32, f32::max);
        let (plot, response) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), egui::Sense::hover());
        let painter = ui.painter_at(plot);
        let step = plot.width() / SLOTS as f32;
        let mut has_rate = false;
        for (i, sample) in samples.iter().enumerate() {
            let x = plot.left() + i as f32 * step;
            let rect = egui::Rect::from_min_max(
                egui::pos2(x, plot.top() + 3.0),
                egui::pos2(x + (step - 2.0).max(1.0), plot.bottom() - 3.0),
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
                        s.hz.map_or("Unavailable".into(), |n| format!("{n:.1} Hz"))
                    } else {
                        format!("{:?}", s.signal)
                    }
                },
            );
            response.on_hover_text(format!("{} s ago · {value}", (SLOTS - 1 - i) * 2));
        }
        ui.horizontal_wrapped(|ui| {
            muted(ui, "Last 2 min");
            if self.show_ticks {
                if has_rate {
                    muted(ui, format!("Peak {peak:.1} Hz"));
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
        let slots = h.slots(later);
        assert_eq!(slots.iter().flatten().count(), 2);
        assert_eq!(slots[55].unwrap().signal, Signal::Offline);
        assert_eq!(slots[59].unwrap().signal, Signal::Waiting);
        assert!(slots[59].unwrap().hz.is_none());
        v.config.port += 1;
        h.observe(&v, later);
        assert_eq!(h.samples.len(), 1);
        h.observe(&v, later + WINDOW);
        assert!(h.samples.is_empty());
    }
}

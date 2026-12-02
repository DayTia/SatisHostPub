//! The two log workspaces share the worker's bounded, credential-filtered log.
use super::*;
use egui::{Align2, Pos2, Rect, Sense};
use std::sync::mpsc;

const ACCENT: Color32 = Color32::from_rgb(255, 174, 79);
const SELECTED: Color32 = Color32::from_rgb(73, 49, 26);
const KEY: Color32 = Color32::from_rgb(151, 149, 147);
const SOURCES: [&str; 5] = ["All output", "Game", "SteamCMD", "SatisHost", "API console"];

#[derive(Clone, Copy)]
enum Glyph {
    Activity,
    Diagnostics,
    FrameRate,
    FrameTiming,
    Network,
    Output,
    Copy,
    Save,
    Run,
}

impl Glyph {
    fn paint(self, p: &egui::Painter, center: Pos2, side: f32, alpha: u8) {
        macro_rules! sprite {
            ($name:literal) => {
                (
                    $name,
                    include_bytes!(concat!("../../assets/logs_", $name, ".png")).as_slice(),
                )
            };
        }
        let (name, bytes) = match self {
            Self::Activity => sprite!("activity"),
            Self::Diagnostics => sprite!("diagnostics"),
            Self::FrameRate => sprite!("frame_rate"),
            Self::FrameTiming => sprite!("frame_timing"),
            Self::Network => sprite!("network"),
            Self::Output => sprite!("output"),
            Self::Copy => sprite!("copy"),
            Self::Save => sprite!("save"),
            Self::Run => sprite!("run"),
        };
        let key = egui::Id::new(("logs-glyph", name));
        dashboard_art::Sprite::load(p.ctx(), key, name, bytes).paint(p, center, side, alpha);
    }
}

struct Check {
    label: &'static str,
    detail: &'static str,
    action: &'static str,
    icon: Glyph,
}

const CHECKS: [Check; 8] = [
    Check {
        label: "Frame rate",
        detail: "Engine frame rate",
        action: crate::api::DIAGNOSTIC_COMMANDS[0],
        icon: Glyph::FrameRate,
    },
    Check {
        label: "Frame timing",
        detail: "CPU and frame times",
        action: crate::api::DIAGNOSTIC_COMMANDS[1],
        icon: Glyph::FrameTiming,
    },
    Check {
        label: "Network",
        detail: "Network statistics",
        action: crate::api::DIAGNOSTIC_COMMANDS[2],
        icon: Glyph::Network,
    },
    Check {
        label: "Clear statistics",
        detail: "Hide engine stat overlays",
        action: crate::api::DIAGNOSTIC_COMMANDS[3],
        icon: Glyph::Activity,
    },
    Check {
        label: "Level streaming",
        detail: "Loaded level statistics",
        action: crate::api::DIAGNOSTIC_COMMANDS[4],
        icon: Glyph::Diagnostics,
    },
    Check {
        label: "Gameplay ticks",
        detail: "Engine gameplay timings",
        action: crate::api::DIAGNOSTIC_COMMANDS[5],
        icon: Glyph::FrameTiming,
    },
    Check {
        label: "Engine memory",
        detail: "Unreal subsystem memory",
        action: crate::api::DIAGNOSTIC_COMMANDS[6],
        icon: Glyph::Diagnostics,
    },
    Check {
        label: "Engine stat help",
        detail: "List supported engine stat groups",
        action: crate::api::DIAGNOSTIC_COMMANDS[7],
        icon: Glyph::Output,
    },
];

fn log_color(line: &LogLine) -> Color32 {
    let text = line.text.to_ascii_lowercase();
    if line.source.ends_with("ERR") || text.contains("error:") || text.starts_with("fatal ") {
        RED
    } else if text.contains("warning:") || text.contains("timed out") {
        ACCENT
    } else if text.contains("autosave completed") || text.contains("api connected") {
        GREEN
    } else {
        TEXT
    }
}

fn source(line: &LogLine) -> (usize, &str) {
    match line.source {
        s if s.starts_with("SERVER") || s == "GAME LOG" => (1, SOURCES[1]),
        s if s.starts_with("STEAM") => (2, SOURCES[2]),
        "HUB" => (3, SOURCES[3]),
        "API COMMAND" | "API CONSOLE" | "API REJECTED" => (4, SOURCES[4]),
        s => (0, s),
    }
}

fn matching(lines: &[LogLine], channel: usize, query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| {
            ((channel == 0 || source(line).0 == channel)
                && (query.is_empty() || line.text.to_lowercase().contains(&query)))
            .then_some(i)
        })
        .collect()
}

fn activity_text(lines: &[LogLine], rows: &[usize]) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for &row in rows {
        let line = &lines[row];
        let _ = writeln!(text, "{} UTC [{}] {}", line.time, line.source, line.text);
    }
    text
}

fn diagnostic_result(lines: &[LogLine]) -> Option<(usize, Vec<&str>)> {
    // The worker records a separate dispatch marker. Command output may itself
    // contain a preset string (e.g. from 'stat help'); it is not another command.
    let (start, marker) = lines
        .iter()
        .enumerate()
        .rev()
        .find(|(_, line)| matches!(line.source, "API COMMAND" | "API REJECTED"))?;
    if marker.source == "API REJECTED" {
        return None;
    }
    let check = CHECKS.iter().position(|entry| entry.action == marker.text)?;
    Some((
        check,
        lines[start + 1..]
            .iter()
            .filter(|line| line.source == "API CONSOLE")
            .map(|line| line.text.as_str())
            .collect(),
    ))
}

fn sample_activity() -> Vec<LogLine> {
    [
        (
            "18:32:41",
            "HUB",
            "Launch requested for the selected installation.",
        ),
        ("18:32:43", "SERVER", "Dedicated server process started."),
        ("18:32:46", "SERVER", "Loading session: Copper Works."),
        ("18:32:51", "SERVER", "Server is listening on port 7777."),
        ("18:32:52", "HUB", "Management API connected."),
        ("18:33:05", "SERVER", "Player connected."),
        (
            "18:36:24",
            "SERVER",
            "Warning: connection timed out; the player can reconnect.",
        ),
        ("18:37:08", "SERVER", "Autosave completed: Copper Works."),
    ]
    .into_iter()
    .map(|(time, source, text)| LogLine {
        time: time.into(),
        source,
        text: text.into(),
    })
    .collect()
}

fn sample_result(check: usize) -> Vec<&'static str> {
    match check {
        0 => vec!["Average frame rate: 59.9 fps"],
        1 => vec![
            "Frame time: 16.7 ms",
            "Game thread: 8.3 ms",
            "Render thread: 2.9 ms",
        ],
        2 => vec!["In: 16.4 KiB/s", "Out: 19.3 KiB/s", "Round trip: 26 ms"],
        3 => vec!["Engine stat overlays cleared."],
        _ => vec![],
    }
}

fn title_with(ui: &mut egui::Ui, icon: Option<Glyph>, title: &str) {
    if let Some(icon) = icon {
        dashboard_art::labelled_icon(
            ui,
            20.,
            FontId::new(18., heading_font()),
            title,
            TEXT,
            |ui, center| {
                icon.paint(ui.painter(), center, 20., 255);
            },
        );
    } else {
        ui.label(display(title, 18.));
    }
}

enum ButtonStyle {
    Tool,
    Mode(bool),
    Accent,
    Source(bool),
}

fn action_button(
    ui: &mut egui::Ui,
    label: &str,
    style: ButtonStyle,
    icon: Option<Glyph>,
    active: bool,
) -> egui::Response {
    let enabled = active && ui.is_enabled();
    let selected = match style {
        ButtonStyle::Mode(value) | ButtonStyle::Source(value) => Some(value),
        _ => None,
    };
    let emphasized = selected == Some(true) || matches!(style, ButtonStyle::Accent);
    let plain = matches!(style, ButtonStyle::Mode(_) | ButtonStyle::Source(_));
    let compact = matches!(style, ButtonStyle::Source(_));
    let color = if !enabled {
        KEY
    } else if emphasized {
        ACCENT
    } else if plain {
        MUTED
    } else {
        TEXT
    };
    let font = if compact {
        FontId::proportional(13.)
    } else {
        FontId::new(13., heading_font())
    };
    let glyph_width = if icon.is_some() { 20. } else { 0. };
    let mut job = egui::text::LayoutJob::simple_singleline(label.into(), font, color);
    job.wrap.max_width =
        (ui.clip_rect().right() - ui.max_rect().left() - 24. - glyph_width).max(24.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let text = ui.fonts(|fonts| fonts.layout_job(job));
    let width = text.size().x + 24. + glyph_width;
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(width, if compact { 30. } else { 35. }),
                Sense::click(),
            );
            response.widget_info(|| {
                if let Some(value) = selected {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        enabled,
                        value,
                        label,
                    )
                } else {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label)
                }
            });
            let hover = eased(
                ui.ctx(),
                response.id.with("logs-over"),
                enabled && (response.hovered() || response.has_focus()),
            );
            let press = eased(
                ui.ctx(),
                response.id.with("logs-press"),
                response.is_pointer_button_down_on(),
            );
            let selection = if matches!(style, ButtonStyle::Accent) {
                1.
            } else {
                eased(ui.ctx(), response.id.with("logs-selected"), emphasized)
            };
            let fill = if plain { RAIL } else { Color32::from_gray(44) };
            let fill = fill
                .lerp_to_gamma(SELECTED, if enabled { selection } else { 0. })
                .lerp_to_gamma(ACCENT, 0.1 * hover + 0.08 * press);
            let p = ui.painter_at(rect);
            p.rect_filled(rect, 8., fill);
            if let Some(icon) = icon {
                let y = rect.center().y + dashboard_art::optical_for_galley(&p, &text);
                icon.paint(
                    &p,
                    egui::pos2(rect.left() + 19.5, y),
                    15.,
                    if enabled { 255 } else { 125 },
                );
            }
            p.galley(
                rect.left_center() + Vec2::new(12. + glyph_width, -text.size().y * 0.5),
                text.clone(),
                color,
            );
            response
        })
        .inner;
    if text.elided {
        response.on_hover_text(label)
    } else {
        response
    }
}

fn check_tile(ui: &mut egui::Ui, check: &Check, current: bool, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 69.), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::RadioButton,
            ui.is_enabled(),
            current,
            check.label,
        )
    });
    let hover = eased(
        ui.ctx(),
        response.id.with("diagnostic-hover"),
        response.hovered() || response.has_focus(),
    );
    let active = eased(ui.ctx(), response.id.with("diagnostic-picked"), current);
    let press = eased(
        ui.ctx(),
        response.id.with("diagnostic-press"),
        response.is_pointer_button_down_on(),
    );
    ui.painter().rect_filled(
        rect,
        9.,
        RAIL.lerp_to_gamma(SELECTED, active)
            .lerp_to_gamma(ACCENT, hover * 0.09 + press * 0.09),
    );
    let painter = ui.painter_at(rect.shrink(7.));
    let title_font = FontId::new(14., heading_font());
    let detail_font = FontId::proportional(11.);
    let title_y = rect.top() + 20.;
    let detail_y = rect.top() + 44.;
    let y = (title_y
        + dashboard_art::optical_offset(&painter, title_font.clone())
        + detail_y
        + dashboard_art::optical_offset(&painter, detail_font.clone()))
        * 0.5;
    check
        .icon
        .paint(&painter, egui::pos2(rect.left() + 22., y), 18., 255);
    let x = rect.left() + 42.;
    painter.text(
        egui::pos2(x, title_y),
        Align2::LEFT_CENTER,
        check.label,
        title_font,
        if current { ACCENT } else { TEXT },
    );
    painter.text(
        egui::pos2(x, detail_y),
        Align2::LEFT_CENTER,
        check.detail,
        detail_font,
        MUTED,
    );
    response
        .on_hover_text(format!("{}: {}", check.label, check.detail))
        .clicked()
}

fn toolbar(
    ui: &mut egui::Ui,
    title: &str,
    glyph: Option<Glyph>,
    tools: impl FnOnce(&mut egui::Ui),
) {
    if ui.available_width() >= 500. {
        ui.horizontal(|ui| {
            title_with(ui, glyph, title);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), tools);
        });
    } else {
        title_with(ui, glyph, title);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), tools);
        });
    }
}

fn clipped_text(ui: &egui::Ui, rect: Rect, text: &str, size: f32, color: Color32, bold: bool) {
    let font = if bold {
        FontId::new(size, heading_font())
    } else {
        FontId::proportional(size)
    };
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap.max_width = rect.width().max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let text = ui.fonts(|f| f.layout_job(job));
    ui.painter_at(rect).galley(
        rect.left_center() - Vec2::new(0., 0.5 * text.size().y),
        text,
        color,
    );
}

fn log_row(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    raw: [&str; 3],
    text_color: Color32,
    kind: RowKind,
) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    if !matches!(kind, RowKind::Bare) {
        ui.painter().rect_filled(rect, 6., RAIL);
    }
    let offset = if width < 390. {
        [10., 79., 151.]
    } else {
        [12., 113., 242.]
    };
    let size = if matches!(kind, RowKind::Header) {
        [10., 10., 10.]
    } else {
        [12., 12., 13.]
    };
    let bounds = [offset[1] - 4., offset[2] - 7., width - 11.];
    for col in 0..3 {
        let r = Rect::from_min_max(
            rect.min + Vec2::new(offset[col], 0.),
            egui::pos2(rect.left() + bounds[col], rect.bottom()),
        );
        clipped_text(
            ui,
            r,
            raw[col],
            size[col],
            [KEY, MUTED, text_color][col],
            col == 1 || matches!(kind, RowKind::Header),
        );
    }
    if !matches!(kind, RowKind::Header) {
        response.on_hover_text(raw[2]);
    }
}

enum RowKind {
    Header,
    Shaded,
    Bare,
}

struct Export {
    reply: std::sync::Arc<std::sync::Mutex<mpsc::Receiver<std::io::Result<()>>>>,
}
impl Clone for Export {
    fn clone(&self) -> Self {
        Self {
            reply: self.reply.clone(),
        }
    }
}

fn poll_export(ctx: &egui::Context, key: egui::Id) -> (bool, Option<std::io::Result<()>>) {
    let Some(export) = ctx.data(|d| d.get_temp::<Export>(key)) else {
        return (false, None);
    };
    match export.reply.lock().expect("export result lock").try_recv() {
        Ok(result) => {
            ctx.data_mut(|d| d.remove::<Export>(key));
            (false, Some(result))
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            ctx.data_mut(|d| d.remove::<Export>(key));
            (
                false,
                Some(Err(std::io::Error::other("export worker closed"))),
            )
        }
        Err(mpsc::TryRecvError::Empty) => (true, None),
    }
}

#[cfg(windows)]
fn export_text(ctx: &egui::Context, key: egui::Id, filename: &str, data: String) -> bool {
    let Some(path) = rfd::FileDialog::new()
        .add_filter("Text document", &["txt"])
        .set_file_name(filename)
        .save_file()
    else {
        return false;
    };
    // The chosen path remains the sole destination. Do not silently redirect the export.
    if path.file_name().is_none() {
        return false;
    }
    let (tx, rx) = mpsc::channel();
    ctx.data_mut(|d| {
        d.insert_temp(
            key,
            Export {
                reply: std::sync::Arc::new(std::sync::Mutex::new(rx)),
            },
        )
    });
    let repaint = ctx.clone();
    std::thread::spawn(move || {
        let res = write_export(&path, &data);
        let _ = tx.send(res);
        repaint.request_repaint();
    });
    true
}

#[cfg(any(windows, test))]
fn write_export(path: &std::path::Path, data: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("missing output folder"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    temporary.write_all(data.as_bytes())?;
    temporary.as_file_mut().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(not(windows))]
fn export_text(_: &egui::Context, _: egui::Id, _: &str, _: String) -> bool {
    false
}

fn copy_save(
    ui: &mut egui::Ui,
    key: egui::Id,
    preview: bool,
    working: bool,
    diagnostic: bool,
    has_content: bool,
    value: impl Fn() -> String,
) -> Option<&'static str> {
    let can_export = cfg!(windows) && !preview;
    let response = action_button(
        ui,
        "Save .txt",
        if diagnostic {
            ButtonStyle::Tool
        } else {
            ButtonStyle::Accent
        },
        Some(Glyph::Save),
        can_export && !working && has_content,
    );
    let response = if preview {
        response.on_disabled_hover_text("The design preview does not write files.")
    } else if !cfg!(windows) {
        response.on_disabled_hover_text("Text export is available in the Windows application.")
    } else {
        response
    };
    if response.clicked()
        && export_text(
            ui.ctx(),
            key,
            if diagnostic {
                "SatisHost-diagnostic.txt"
            } else {
                "SatisHost-activity.txt"
            },
            value(),
        )
    {
        return Some("Saving text export…");
    }
    if action_button(
        ui,
        if diagnostic {
            "Copy output"
        } else {
            "Copy lines"
        },
        ButtonStyle::Tool,
        Some(Glyph::Copy),
        has_content,
    )
    .clicked()
    {
        ui.ctx().copy_text(value());
        return Some(if diagnostic {
            "Diagnostic output copied."
        } else {
            "Matching lines copied."
        });
    }
    None
}

fn small_note(ui: &mut egui::Ui, fallback: &str, status: Option<(String, bool)>, right: &str) {
    let (label, color) = status.map_or_else(
        || (fallback.into(), MUTED),
        |(note, is_error)| (note, if is_error { RED } else { GREEN }),
    );
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(label).color(color).size(12.));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(right).color(KEY).size(12.)).truncate());
        });
    });
}

type Feedback = (String, bool, f64);
fn notice(ui: &egui::Ui, key: egui::Id, text: impl Into<String>, error: bool) {
    let now = ui.input(|i| i.time);
    ui.data_mut(|d| d.insert_temp(key, (text.into(), error, now)));
    ui.ctx().request_repaint_after(Duration::from_secs(7));
}

fn current_notice(ui: &egui::Ui, key: egui::Id) -> Option<(String, bool)> {
    let now = ui.input(|i| i.time);
    ui.data(|d| d.get_temp::<Feedback>(key))
        .filter(|entry| now - entry.2 < 7.)
        .map(|(text, error, _)| (text, error))
}

fn export_feedback(ui: &egui::Ui, key: egui::Id) -> bool {
    let (working, done) = poll_export(ui.ctx(), key.with("export"));
    if let Some(result) = done {
        match result {
            Ok(()) => notice(ui, key, "Text file saved.", false),
            Err(error) => notice(ui, key, format!("Could not save output: {error}"), true),
        }
    }
    working
}

#[derive(Clone, Copy)]
enum RunStatus {
    Pending { completed: u64, check: usize },
    Failed { check: usize },
}

impl Hub {
    pub(in crate::app) fn console_tabs(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Server output, installation progress, and SatisHost events in one place.",
            )
            .color(MUTED)
            .size(14.),
        );
        ui.add_space(10.);
        Frame::new()
            .fill(RAIL)
            .corner_radius(10.)
            .inner_margin(4)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (active, label, icon) in [
                        (false, "Activity", Glyph::Activity),
                        (true, "Diagnostics", Glyph::Diagnostics),
                    ] {
                        if action_button(
                            ui,
                            label,
                            ButtonStyle::Mode(self.diagnostics == active),
                            Some(icon),
                            true,
                        )
                        .clicked()
                        {
                            self.diagnostics = active;
                        }
                    }
                });
            });
        ui.add_space(12.);
    }

    pub(in crate::app) fn console(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        self.console_tabs(ui);
        self.console_body(ui, v, ready);
    }

    pub(in crate::app) fn console_body(&mut self, ui: &mut egui::Ui, v: &View, ready: bool) {
        let preview = self.simulated_power;
        let mut lines = if preview {
            sample_activity()
        } else {
            Vec::new()
        };
        lines.extend(
            self.core.log.recent(1800).into_iter().filter(|line| {
                !preview || line.text != "Preview mode: server commands are simulated"
            }),
        );
        if self.diagnostics {
            self.diagnostic_panel(ui, v, ready, preview, &lines);
        } else {
            self.activity_panel(ui, preview, &lines);
        }
    }

    fn activity_panel(&mut self, ui: &mut egui::Ui, preview: bool, lines: &[LogLine]) {
        let key = ui.make_persistent_id("logs-activity");
        let working = export_feedback(ui, key);
        card(ui, |ui| {
            let old_source = self.console_source;
            let old_follow = self.follow;
            let mut search_changed = false;
            let matches = matching(lines, self.console_source, &self.console_filter);
            toolbar(ui, "Activity feed", None, |ui| {
                if let Some(message) = copy_save(
                    ui,
                    key.with("export"),
                    preview,
                    working,
                    false,
                    !matches.is_empty(),
                    || activity_text(lines, &matches),
                ) {
                    notice(ui, key, message, false);
                }
            });
            ui.add_space(5.);
            let screen_width = ui
                .available_width()
                .min(ui.clip_rect().right() - ui.cursor().left());
            ui.horizontal(|ui| {
                let width = (screen_width - 142.).clamp(135., 370.);
                Frame::new()
                    .fill(RAIL)
                    .corner_radius(8.)
                    .inner_margin(Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (lens, _) =
                                ui.allocate_exact_size(Vec2::splat(15.), Sense::hover());
                            let font = egui::TextStyle::Body.resolve(ui.style());
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut self.console_filter)
                                    .font(font.clone())
                                    .margin(Margin::symmetric(2, 4))
                                    .hint_text("Search messages")
                                    .frame(false)
                                    .char_limit(256)
                                    .desired_width((width - 51.).max(90.)),
                            );
                            let p = ui.painter();
                            let center = egui::pos2(
                                lens.center().x,
                                r.rect.center().y + dashboard_art::optical_offset(p, font),
                            );
                            let ring = center - Vec2::splat(1.1);
                            let stroke = Stroke::new(1.5_f32, KEY);
                            p.circle_stroke(ring, 4.1, stroke);
                            p.line_segment(
                                [ring + Vec2::splat(2.8), center + Vec2::splat(4.9)],
                                stroke,
                            );
                            search_changed = r.changed();
                            r.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::TextEdit,
                                    true,
                                    "Search messages",
                                )
                            });
                        });
                    });
                if screen_width >= 305. {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        controls::toggle(ui, &mut self.follow, "Follow output");
                    });
                }
            });
            if screen_width < 305. {
                controls::toggle(ui, &mut self.follow, "Follow output");
            }
            let columns = if screen_width >= 560. {
                5
            } else if screen_width >= 300. {
                3
            } else {
                2
            };
            for (group, names) in SOURCES.chunks(columns).enumerate() {
                ui.horizontal(|ui| {
                    for (col, &name) in names.iter().enumerate() {
                        let i = group * columns + col;
                        if action_button(
                            ui,
                            name,
                            ButtonStyle::Source(self.console_source == i),
                            None,
                            true,
                        )
                        .clicked()
                        {
                            self.console_source = i;
                        }
                    }
                });
            }
            if !self.console_filter.is_empty() && button(ui, true, "Clear filter") {
                self.console_filter.clear();
                search_changed = true;
            }
            let jump_to_newest =
                self.follow && (!old_follow || search_changed || old_source != self.console_source);
            let matches = if search_changed || old_source != self.console_source {
                matching(lines, self.console_source, &self.console_filter)
            } else {
                matches
            };
            ui.add_space(4.);
            let width = ui.available_width();
            log_row(
                ui,
                width.min(screen_width),
                33.,
                ["RECEIVED · UTC", "SOURCE", "MESSAGE"],
                MUTED,
                RowKind::Header,
            );
            if matches.is_empty() {
                ui.add_space(12.);
                muted(
                    ui,
                    if lines.is_empty() {
                        "Waiting for server, installer or app output."
                    } else {
                        "No output matches this source and filter."
                    },
                );
                if (self.console_source != 0 || !self.console_filter.is_empty())
                    && button(ui, true, "Show all output")
                {
                    self.console_source = 0;
                    self.console_filter.clear();
                }
            } else {
                let height = (ui.clip_rect().bottom() - ui.cursor().top() - 47.).clamp(111., 470.);
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt("logs-activity-rows")
                    .auto_shrink([false, true])
                    .max_height(height)
                    .stick_to_bottom(self.follow);
                if jump_to_newest {
                    let total = matches.len() as f32 * (34. + ui.spacing().item_spacing.y);
                    scroll = scroll.vertical_scroll_offset((total - height).max(0.));
                }
                scroll.show_rows(ui, 34., matches.len(), |ui, range| {
                    let width = ui.available_width().min(screen_width);
                    for index in range {
                        let item = &lines[matches[index]];
                        log_row(
                            ui,
                            width,
                            34.,
                            [&item.time, source(item).1, &item.text],
                            log_color(item),
                            if index % 2 == 0 {
                                RowKind::Shaded
                            } else {
                                RowKind::Bare
                            },
                        );
                    }
                });
            }
            ui.add_space(5.);
            let count = if preview {
                "Example entries".into()
            } else {
                format!("{} matching", matches.len())
            };
            small_note(
                ui,
                "Copy and export use the current filters, including matching rows off-screen.",
                current_notice(ui, key),
                &count,
            );
        });
    }

    fn diagnostic_panel(
        &mut self,
        ui: &mut egui::Ui,
        v: &View,
        ready: bool,
        preview: bool,
        lines: &[LogLine],
    ) {
        let key = ui.make_persistent_id("logs-diagnostic");
        let working = export_feedback(ui, key);
        let online = matches!(v.link, Link::Connected);
        let status_key = key.with("last-command-status");
        let mut status = ui.data(|d| d.get_temp::<RunStatus>(status_key));
        if let Some(RunStatus::Pending { completed, check }) = status
            && v.completed != completed
        {
            status = v.error.then_some(RunStatus::Failed { check });
            ui.data_mut(|d| {
                if let Some(value) = status {
                    d.insert_temp(status_key, value);
                } else {
                    d.remove::<RunStatus>(status_key);
                }
            });
        }
        let mut selected = self.console_command.min(CHECKS.len() - 1);
        let draft_key = key.with("diagnostic-command-draft");
        let mut draft = ui.data(|d| d.get_temp::<String>(draft_key)).unwrap_or_default();
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                title_with(ui, Some(Glyph::Diagnostics), "Built-in checks");
                let status = if online {
                    "Management API connected"
                } else {
                    "Management API not connected"
                };
                let color = if online { GREEN } else { ORANGE };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(status).size(12.).strong().color(color));
                });
            });
            ui.label(RichText::new("Run a diagnostic through the connected game server. A dedicated-server build may reject engine checks or return no text.").size(13.).color(MUTED));
            ui.add_space(8.);
            let start = ui.available_width();
            let columns = if start >= 760. {
                4
            } else if start >= 404. {
                2
            } else {
                1
            };
            for (i, row) in CHECKS[..4].chunks(columns).enumerate() {
                ui.horizontal(|ui| {
                    let width = (start - ui.spacing().item_spacing.x * (columns - 1) as f32)
                        / columns as f32;
                    for (j, check) in row.iter().enumerate() {
                        let idx = i * columns + j;
                        if check_tile(ui, check, selected == idx, width) {
                            selected = idx;
                            draft.clear();
                        }
                    }
                });
            }
            egui::CollapsingHeader::new("Console command list")
                .id_salt(key.with("command-list"))
                .show(ui, |ui| {
                    for (idx, check) in CHECKS.iter().enumerate() {
                        if ui.selectable_label(selected == idx, format!("{}  -  {}", check.action, check.label))
                            .on_hover_text(check.detail)
                            .clicked()
                        {
                            selected = idx;
                            draft.clear();
                        }
                    }
                    muted(ui, "For backups, shutdown and API credentials, use their dedicated controls.");
                });
            let command_pending = matches!(status, Some(RunStatus::Pending { .. }));
            let transport_ready = online && ready && !v.busy && !v.stopping
                && (preview || (self.pending.is_none() && !command_pending));
            let mut submit = false;
            ui.horizontal_wrapped(|ui| {
                let field = ui.add(egui::TextEdit::singleline(&mut draft)
                    .id(draft_key)
                    .hint_text("Command, e.g. stat levels")
                    .char_limit(64)
                    .desired_width(ui.available_width().min(280.)));
                submit = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            });
            let command = if draft.trim().is_empty() {
                Some(selected)
            } else {
                crate::api::diagnostic_index(&draft)
            };
            if command.is_none() {
                ui.label(RichText::new("Choose an exact command from the list.").size(12.).color(ORANGE));
            }
            self.console_command = command.unwrap_or(selected);
            ui.add_space(7.);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Selected check: {}", CHECKS[command.unwrap_or(selected)].label))
                        .size(12.)
                        .color(MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if action_button(
                        ui,
                        "Run diagnostic",
                        ButtonStyle::Accent,
                        Some(Glyph::Run),
                        transport_ready && command.is_some(),
                    )
                    .clicked() || (submit && transport_ready)
                    {
                        let Some(check) = command else { return; };
                        if preview {
                            ui.data_mut(|d| d.insert_temp(key.with("preview-result"), check));
                        } else {
                            self.send(Action::Console(CHECKS[check].action.into()));
                            let next = self.pending.map_or(
                                RunStatus::Failed { check },
                                |completed| RunStatus::Pending {
                                    completed,
                                    check,
                                },
                            );
                            status = Some(next);
                            ui.data_mut(|d| d.insert_temp(status_key, next));
                        }
                    }
                });
            });
            ui.data_mut(|d| d.insert_temp(draft_key, draft));
            if online && !transport_ready && !command_pending && !preview {
                muted(ui, "Wait for the current server operation to finish before running a diagnostic.");
            }
            if !online && !preview {
                if button(ui, true, "Open connection settings") {
                    self.settings_tab = SettingsTab::Connection;
                    self.go(Page::Settings);
                }
            }
        });
        ui.add_space(10.);
        let result = if preview {
            let n = ui
                .data(|d| d.get_temp::<usize>(key.with("preview-result")))
                .unwrap_or(1);
            Some((n, sample_result(n)))
        } else {
            diagnostic_result(lines)
        };
        card(ui, |ui| {
            let has_output =
                status.is_none() && result.as_ref().is_some_and(|(_, lines)| !lines.is_empty());
            toolbar(ui, "Diagnostic output", Some(Glyph::Output), |ui| {
                if let Some(message) = copy_save(
                    ui,
                    key.with("export"),
                    preview,
                    working,
                    true,
                    has_output,
                    || {
                        result
                            .as_ref()
                            .map_or_else(String::new, |(_, lines)| lines.join("\n") + "\n")
                    },
                ) {
                    notice(ui, key, message, false);
                }
            });
            ui.add_space(5.);
            Frame::new().fill(RAIL).corner_radius(8.).inner_margin(13).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(RunStatus::Pending { check, .. }) = status {
                    muted(ui, format!("Running {}…", CHECKS[check].label));
                } else if let Some(RunStatus::Failed { check }) = status {
                    ui.label(display(format!("{} did not complete", CHECKS[check].label), 15.).color(ORANGE));
                    muted(ui, "Check the server connection or see the Activity feed for details.");
                } else if let Some((check, output)) = &result {
                    ui.label(display(format!("{}  ·  {}", CHECKS[*check].label,
                        if preview { "Example result" } else { "Last result" }), 15.));
                    ui.add_space(4.);
                    if output.is_empty() {
                        muted(ui, "The server accepted the check but returned no text. Some engine checks only show an in-game overlay.");
                    } else {
                        egui::ScrollArea::vertical().id_salt("diagnostic-output-body").max_height(224.)
                            .auto_shrink([false, true]).show(ui, |ui| {
                            for (i, line) in output.iter().enumerate() {
                                if i != 0 { ui.separator(); }
                                // Human-friendly label/value layout for concise metric values,
                                // preserving the complete engine text for all other responses.
                                if let Some((label, value)) = metric(line) {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new(label).size(13.).color(MUTED));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(display(value, 13.));
                                        });
                                    });
                                } else {
                                    ui.add(egui::Label::new(RichText::new(*line).size(13.)).selectable(true).wrap());
                                }
                            }
                        });
                    }
                } else {
                    ui.label(display("No diagnostic output yet", 15.));
                    muted(ui, "Run one of the checks above. Any text returned by the server will appear here.");
                }
            });
            small_note(
                ui,
                "Copy and export include the diagnostic output only.",
                current_notice(ui, key),
                if preview { "Example entries" } else { "" },
            );
        });
    }
}

fn metric(line: &str) -> Option<(&str, &str)> {
    let (label, value) = line.split_once(": ")?;
    (label.chars().count() <= 32
        && value.chars().count() <= 28
        && value.as_bytes().first().is_some_and(u8::is_ascii_digit))
    .then_some((label, value))
}

#[cfg(test)]
mod log_panel_tests {
    use super::*;
    #[test]
    fn responsive_ui_copies_matching_live_lines_and_routes_real_checks() {
        use crate::process::Log;
        use std::sync::{Arc, Mutex};
        for width in [380., 1020.] {
            let (tx, rx) = mpsc::channel();
            let log = Log::default();
            log.add("HUB", "Installed");
            log.add("SERVER", "Autosave completed: Copper");
            log.add("SERVER ERR", "Warning: client timed out");
            let view = View {
                link: Link::Connected,
                ..Default::default()
            };
            let mut hub = Hub::with_worker(Handle {
                tx,
                view: Arc::new(Mutex::new(Arc::new(view.clone()))),
                log,
            });
            let ctx = egui::Context::default();
            theme(&ctx);
            ctx.style_mut(|s| s.animation_time = 0.0);
            let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 914.));
            let mut time = 0.;
            let mut draw = |hub: &mut Hub, v: &View, events| {
                time += 0.06;
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(bounds),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            egui::ScrollArea::vertical()
                                .auto_shrink([false; 2])
                                .show(ui, |ui| hub.console(ui, v, true));
                        });
                    },
                )
            };
            let find = |out: &egui::FullOutput, label: &str| {
                out.shapes
                    .iter()
                    .find_map(|shape| {
                        if let egui::Shape::Text(text) = &shape.shape
                            && text.galley.text() == label
                        {
                            let visible = text
                                .visual_bounding_rect()
                                .intersect(shape.clip_rect)
                                .intersect(bounds);
                            if visible.is_positive() {
                                return Some(visible.center());
                            }
                        }
                        None
                    })
                    .unwrap_or_else(|| panic!("{label:?} not visible on {width}px"))
            };
            let mut tap = |hub: &mut Hub, v: &View, label| {
                let frame = draw(hub, v, Vec::new());
                let target = find(&frame, label);
                let mut output = egui::FullOutput::default();
                for pressed in [true, false] {
                    output.append(draw(
                        hub,
                        v,
                        vec![
                            egui::Event::PointerMoved(target),
                            egui::Event::PointerButton {
                                pos: target,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                    ));
                }
                output
            };
            tap(&mut hub, &view, "Game");
            assert_eq!(hub.console_source, 1);
            hub.console_filter = "AUTO".into();
            let output = tap(&mut hub, &view, "Copy lines");
            assert!(output.platform_output.commands.iter().any(|cmd| {
                matches!(cmd, egui::OutputCommand::CopyText(text) if text.contains("Autosave completed: Copper") && !text.contains("Installed") && !text.contains("timed out"))
            }));
            tap(&mut hub, &view, "Diagnostics");
            tap(&mut hub, &view, "Frame timing");
            let mut offline = view.clone();
            offline.link = Link::Offline;
            tap(&mut hub, &offline, "Run diagnostic");
            assert!(rx.try_recv().is_err());
            hub.pending = Some(0);
            tap(&mut hub, &view, "Run diagnostic");
            assert!(rx.try_recv().is_err(), "a different pending action must not receive a diagnostic");
            hub.pending = None;
            tap(&mut hub, &view, "Run diagnostic");
            assert!(matches!(rx.try_recv(), Ok(Action::Console(cmd)) if cmd == "stat unit"));
            let mut failed = view;
            failed.completed = 1;
            failed.error = true;
            let rendered = draw(&mut hub, &failed, Vec::new());
            find(&rendered, "Frame timing did not complete");
        }
    }

    #[test]
    fn activity_filters_keep_offscreen_matches_and_redact_worker_secrets() {
        let log = crate::process::Log::default();
        for i in 0..1802 {
            log.add("SERVER", format!("Connection message {i}"));
        }
        log.add("API CONSOLE", "password=NotForExport");
        let entries = log.recent(1800);
        let all = matching(&entries, 0, "");
        assert_eq!(all.len(), 1800);
        let hits = matching(&entries, 1, "CONNECTION MESSAGE");
        assert_eq!(hits.len(), 1799);
        let output = activity_text(&entries, &hits);
        assert!(output.contains("Connection message 3\n"));
        assert!(output.contains("Connection message 1801\n"));
        assert!(!activity_text(&entries, &all).contains("NotForExport"));
        assert_eq!(matching(&entries, 0, "   "), all);
    }
    #[test]
    fn confirms_utf8_export_replaces_only_selected_file() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let selected = dir.path().join("SatisHost activity.txt");
        let sibling = dir.path().join("settings.json");
        std::fs::write(&selected, "previous export")?;
        std::fs::write(&sibling, "keep")?;
        let text = "18:37:08 UTC [SERVER] Copper · мир\n";
        write_export(&selected, text)?;
        assert_eq!(std::fs::read_to_string(selected)?, text);
        assert_eq!(std::fs::read_to_string(sibling)?, "keep");
        assert_eq!(dir.path().read_dir()?.count(), 2);
        Ok(())
    }

    #[test]
    fn diagnostics_only_include_text_of_latest_check() {
        let log = crate::process::Log::default();
        log.add("API COMMAND", "stat fps");
        log.add("API CONSOLE", "previous value");
        log.add("API COMMAND", "stat net");
        log.add("SERVER", "not diagnostic data");
        log.add("API CONSOLE", "Output: 44 ms");
        log.add("API CONSOLE", "stat levels");
        let entries = log.recent(1800);
        assert_eq!(
            diagnostic_result(&entries),
            Some((2, vec!["Output: 44 ms", "stat levels"]))
        );
        assert_eq!(metric("Output: 44 ms"), Some(("Output", "44 ms")));
        assert_eq!(metric("Warning: a long command result"), None);
        log.add("API COMMAND", "stat none");
        assert_eq!(diagnostic_result(&log.recent(1800)), Some((3, vec![])));
        log.add("API REJECTED", "stat fps");
        assert!(diagnostic_result(&log.recent(1800)).is_none());
    }
}

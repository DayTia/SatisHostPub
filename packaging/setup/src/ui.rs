use crate::{
    deploy::{self, ExistingInstall, Layout, MaintenanceAction, Package},
    launch, shell,
};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsStr,
    mem::zeroed,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{DRAWITEMSTRUCT, EM_GETLINECOUNT, EM_GETRECT, EM_SETMARGINS, ShowScrollBar},
        HiDpi::*,
        Input::KeyboardAndMouse::{EnableWindow, SetFocus},
        WindowsAndMessaging::*,
    },
};
#[path = "ui/art.rs"]
mod art;

type C = (u8, u8, u8);
// Match the native hub's graphite surfaces and warm industrial accent.
const BG: C = (23, 23, 23);
const RAIL: C = (29, 29, 29);
const CARD: C = (36, 36, 36);
const WELL: C = (26, 26, 26);
const CONTROL: C = (47, 47, 47);
const MUTED: C = (174, 172, 169);
const TEXT: C = (237, 236, 229);
const HOT: C = (255, 155, 69);
const HOVER: C = (255, 174, 105);
const BLUE: C = (139, 192, 216);
const GREEN: C = (142, 207, 170);
const DANGER: C = (255, 144, 124);
const STEP_OFF: C = (32, 32, 32);
const REVIEW_PATHS: usize = 8;
const BACK: usize = 9;
const FULL: usize = 10;
const ACK: usize = 11;
const UPDATE: usize = 12;
const REPAIR: usize = 13;
const MAINT_REMOVE: usize = 14;
const PURGE_VISUAL_LABEL: &str = "Delete folders";
const PURGE_ACCESSIBLE_LABEL: &str = "Permanently delete folders";

const fn compiled_as_uninstaller() -> bool {
    cfg!(any(
        feature = "installed-uninstaller",
        feature = "legacy-uninstaller"
    ))
}

fn window_icon(module: HMODULE, remove: bool) -> HICON {
    unsafe {
        let id = if remove && !compiled_as_uninstaller() {
            102
        } else {
            101
        };
        let icon = LoadIconW(module, id as *const u16);
        if icon.is_null() && id != 101 {
            LoadIconW(module, 101usize as *const u16)
        } else {
            icon
        }
    }
}
fn col(c: C) -> u32 {
    c.0 as u32 | ((c.1 as u32) << 8) | ((c.2 as u32) << 16)
}
fn mix(a: C, b: C, v: f32) -> C {
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * v) as u8;
    (ch(a.0, b.0), ch(a.1, b.1), ch(a.2, b.2))
}
fn ww(s: impl AsRef<OsStr>) -> Vec<u16> {
    shell::wide(s)
}
pub fn error_box(msg: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            ww(msg).as_ptr(),
            ww("SatisHost Setup").as_ptr(),
            MB_ICONERROR,
        );
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Ready,
    Working,
    Done,
    Error,
}
enum Msg {
    Progress(f32),
    ServerProgress(Option<f32>, String),
    End(Result<Vec<String>>),
}
struct State {
    l: Layout,
    pkg: Option<Package>,
    existing: Option<ExistingInstall>,
    maintenance: Option<MaintenanceAction>,
    app_update: bool,
    reopen_at: Option<Instant>,
    remove: bool,
    remove_from_setup: bool,
    phase: Phase,
    desk: bool,
    menu: bool,
    prep: bool,
    server: bool,
    cleanup: bool,
    cleanup_hint: String,
    can_cleanup: bool,
    inventory: Option<crate::cleanup::Inventory>,
    review: bool,
    targets: Vec<String>,
    purge: Option<crate::cleanup::Purge>,
    purge_selected: bool,
    recovery_only: bool,
    acknowledged: bool,
    review_font: HFONT,
    review_font_size: i32,
    progress: f32,
    visual: f32,
    server_step: Option<(Option<f32>, String)>,
    note: String,
    rx: Option<Receiver<Msg>>,
    buttons: [HWND; COUNT],
    hover: [f32; COUNT],
    pushed: [f32; COUNT],
    slides: [f32; COUNT],
    started: Instant,
    scale: f32,
    last: Instant,
    animate: bool,
    motion: PageMotion,
}
const COUNT: usize = 15;
const LABELS: [&str; COUNT] = [
    "Install SatisHost",
    "Change",
    "Desktop shortcut",
    "SteamCMD",
    "Close",
    "Start menu shortcut",
    "Dedicated server",
    "Remove verified managed components",
    "Folders and components selected for removal",
    "Back",
    "Full cleanup: erase both SatisHost folders",
    "I understand that all files in those folders will be deleted",
    "Update SatisHost",
    "Repair SatisHost",
    "Remove SatisHost",
];
const PAGE_DURATION: Duration = Duration::from_millis(220);

#[derive(Clone, Copy, PartialEq, Eq)]
struct PageScene {
    phase: Phase,
    review: bool,
    remove: bool,
    maintenance: Option<MaintenanceAction>,
    existing: bool,
    server_step: bool,
}

#[derive(Default)]
struct PageMotion {
    scene: Option<PageScene>,
    started: Option<Instant>,
    previous: Option<PaintSurface>,
    drawn: Option<PaintSurface>,
}

fn page_fraction(elapsed: Duration, animate: bool) -> f32 {
    if !animate {
        return 1.;
    }
    let t = (elapsed.as_secs_f32() / PAGE_DURATION.as_secs_f32()).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl PageMotion {
    fn value(&self, now: Instant, animate: bool) -> f32 {
        self.started.map_or(1., |s| {
            page_fraction(now.saturating_duration_since(s), animate)
        })
    }

    fn finish(&mut self) {
        self.started = None;
        self.previous = None;
    }
}

fn observe_page(s: &mut State, now: Instant) {
    let scene = PageScene {
        phase: s.phase,
        review: s.review,
        remove: s.remove,
        maintenance: s.maintenance,
        existing: s.existing.is_some(),
        server_step: s.server_step.is_some(),
    };
    if s.motion.scene != Some(scene) {
        let had_scene = s.motion.scene.replace(scene).is_some();
        s.motion.finish();
        if s.animate
            && had_scene
            && let Some(previous) = s.motion.drawn.take()
        {
            s.motion.previous = Some(previous);
            s.motion.started = Some(now);
        }
    }
}

fn motion_enabled() -> bool {
    let mut animate: BOOL = 1;
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut animate as *mut BOOL).cast(),
            0,
        );
    }
    animate != 0
}

struct PaintSurface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    width: i32,
    height: i32,
}
impl PaintSurface {
    fn new(target: HDC, width: i32, height: i32) -> Option<Self> {
        let width = width.max(1);
        let height = height.max(1);
        unsafe {
            let dc = CreateCompatibleDC(target);
            if dc.is_null() {
                return None;
            }
            let bitmap = CreateCompatibleBitmap(target, width, height);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            if old.is_null() {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                old,
                width,
                height,
            })
        }
    }
}

impl Drop for PaintSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn opacity(alpha: f32) -> BLENDFUNCTION {
    BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: (alpha.clamp(0., 1.) * 255.).round() as u8,
        AlphaFormat: 0,
    }
}

fn wash_button(c: &Canvas, width: i32, height: i32, fill: C, amount: f32) {
    if amount <= 0. {
        return;
    }
    if let Some(tile) = PaintSurface::new(c.dc, 1, 1) {
        let unit = Canvas { dc: tile.dc, s: 1. };
        unit.fill(0, 0, 1, 1, fill, 0);
        unsafe {
            AlphaBlend(
                c.dc,
                0,
                0,
                c.n(width),
                c.n(height),
                tile.dc,
                0,
                0,
                1,
                1,
                opacity(amount),
            );
        }
    }
}

struct Canvas {
    dc: HDC,
    s: f32,
}
impl Canvas {
    fn n(&self, v: i32) -> i32 {
        (v as f32 * self.s).round() as i32
    }
    fn rect(&self, x: i32, y: i32, w: i32, h: i32) -> RECT {
        RECT {
            left: self.n(x),
            top: self.n(y),
            right: self.n(x + w),
            bottom: self.n(y + h),
        }
    }
    fn fill(&self, x: i32, y: i32, w: i32, h: i32, c: C, r: i32) {
        unsafe {
            let q = self.rect(x, y, w, h);
            let b = CreateSolidBrush(col(c));
            let ob = SelectObject(self.dc, b as _);
            let op = SelectObject(self.dc, GetStockObject(NULL_PEN));
            if r > 0 {
                RoundRect(
                    self.dc,
                    q.left,
                    q.top,
                    q.right,
                    q.bottom,
                    self.n(r * 2),
                    self.n(r * 2),
                );
            } else {
                FillRect(self.dc, &q, b);
            }
            SelectObject(self.dc, op);
            SelectObject(self.dc, ob);
            DeleteObject(b as _);
        }
    }
    #[allow(clippy::too_many_arguments)] // Coordinates, typography and alignment belong at each Win32 draw site.
    fn text(
        &self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        s: &str,
        size: i32,
        bold: bool,
        color: C,
        flags: u32,
    ) {
        unsafe {
            let font = CreateFontW(
                -self.n(size),
                0,
                0,
                0,
                if bold { 600 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET as _,
                0,
                0,
                CLEARTYPE_QUALITY as _,
                0,
                ww("Segoe UI").as_ptr(),
            );
            let old = SelectObject(self.dc, font as _);
            SetTextColor(self.dc, col(color));
            SetBkMode(self.dc, TRANSPARENT as _);
            let mut q = self.rect(x, y, w, h);
            let s = ww(s);
            DrawTextW(
                self.dc,
                s.as_ptr(),
                (s.len() - 1) as i32,
                &mut q,
                flags | DT_NOPREFIX,
            );
            SelectObject(self.dc, old);
            DeleteObject(font as _);
        }
    }
    fn poly(&self, p: &[(i32, i32)], c: C) {
        unsafe {
            let pts: Vec<POINT> = p
                .iter()
                .map(|&(x, y)| POINT {
                    x: self.n(x),
                    y: self.n(y),
                })
                .collect();
            let brush = CreateSolidBrush(col(c));
            let old = SelectObject(self.dc, brush as _);
            let op = SelectObject(self.dc, GetStockObject(NULL_PEN));
            Polygon(self.dc, pts.as_ptr(), pts.len() as i32);
            SelectObject(self.dc, op);
            SelectObject(self.dc, old);
            DeleteObject(brush as _);
        }
    }
    fn line(&self, a: (i32, i32), b: (i32, i32), width: i32, c: C) {
        unsafe {
            let p = CreatePen(PS_SOLID, self.n(width).max(1), col(c));
            let old = SelectObject(self.dc, p as _);
            MoveToEx(self.dc, self.n(a.0), self.n(a.1), null_mut());
            LineTo(self.dc, self.n(b.0), self.n(b.1));
            SelectObject(self.dc, old);
            DeleteObject(p as _);
        }
    }
}
const SINGLE: u32 = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Folder,
    Package,
    Download,
    Check,
    Warning,
    Back,
    Close,
    Open,
    Trash,
    ServicePanel,
    UpdateLayer,
    Wrench,
    PackageUp,
    Toolbox,
    Forward,
    Restore,
    LaunchApp,
    Eject,
}

impl Mark {
    fn glyph(self) -> Option<art::Glyph> {
        Some(match self {
            Self::Folder => art::Glyph::Folder,
            Self::Package => art::Glyph::Server,
            Self::Download => art::Glyph::Download,
            Self::Check => art::Glyph::Verified,
            Self::Warning => art::Glyph::Error,
            _ => return None,
        })
    }
}

fn mark(c: &Canvas, icon: Mark, x: i32, y: i32, color: C) {
    if icon
        .glyph()
        .is_some_and(|glyph| glyph.paint(c, x, y, 17, 255))
    {
        return;
    }
    let point = |x0, y0| (x + x0, y + y0);
    let path = |points: &[(i32, i32)]| {
        for segment in points.windows(2) {
            c.line(
                point(segment[0].0, segment[0].1),
                point(segment[1].0, segment[1].1),
                1,
                color,
            );
        }
    };
    match icon {
        Mark::Folder => path(&[
            (-7, -4),
            (-3, -4),
            (-1, -2),
            (7, -2),
            (7, 5),
            (-7, 5),
            (-7, -4),
        ]),
        Mark::Package => {
            path(&[
                (-6, -4),
                (0, -7),
                (6, -4),
                (6, 4),
                (0, 7),
                (-6, 4),
                (-6, -4),
                (0, -1),
                (6, -4),
            ]);
            path(&[(0, -1), (0, 7)]);
        }
        Mark::Download => {
            path(&[(0, -7), (0, 3), (-4, -1)]);
            path(&[(0, 3), (4, -1)]);
            path(&[(-6, 3), (-6, 6), (6, 6), (6, 3)]);
        }
        Mark::Check => path(&[(-5, 0), (-1, 4), (6, -4)]),
        Mark::Warning => {
            let outline = [point(0, -8), point(8, 6), point(-8, 6)];
            c.poly(&outline, color);
            c.line(point(0, -3), point(0, 1), 1, BG);
            c.fill(x, y + 3, 1, 1, BG, 0);
        }
        Mark::Back => path(&[(2, -5), (-3, 0), (2, 5)]),
        Mark::Close => {
            path(&[(-4, -4), (4, 4)]);
            path(&[(-4, 4), (4, -4)]);
        }
        Mark::Open => {
            path(&[(-6, 0), (-6, 6), (0, 6), (0, 3)]);
            path(&[(-1, 1), (6, -6), (6, 0)]);
            path(&[(6, -6), (0, -6)]);
        }
        Mark::ServicePanel => {
            path(&[(-7, -6), (7, -6), (7, 6), (-7, 6), (-7, -6)]);
            path(&[(-4, -2), (4, -2)]);
            path(&[(-4, 2), (1, 2)]);
            c.fill(x + 3, y + 1, 2, 2, color, 0);
        }
        Mark::UpdateLayer => {
            path(&[(-7, 0), (0, 4), (7, 0)]);
            path(&[(-7, 3), (0, 7), (7, 3)]);
            path(&[(-4, -3), (0, -7), (4, -3)]);
            path(&[(0, -7), (0, -1)]);
        }
        Mark::Wrench => path(&[
            (-7, 5),
            (-4, 7),
            (2, 1),
            (4, 1),
            (7, -2),
            (7, -6),
            (3, -3),
            (1, -5),
            (4, -8),
            (0, -8),
            (-3, -5),
            (-3, -1),
            (-7, 5),
        ]),
        Mark::PackageUp => {
            path(&[(-7, -1), (-7, 6), (7, 6), (7, -1)]);
            path(&[(-4, -3), (0, -7), (4, -3)]);
            path(&[(0, -7), (0, 2)]);
        }
        Mark::Toolbox => {
            path(&[(-8, -3), (8, -3), (8, 6), (-8, 6), (-8, -3)]);
            path(&[(-3, -3), (-3, -7), (3, -7), (3, -3)]);
            path(&[(-8, 0), (-2, 0), (-2, 2), (2, 2), (2, 0), (8, 0)]);
        }
        Mark::Forward => {
            path(&[(-6, 0), (6, 0)]);
            path(&[(1, -5), (6, 0), (1, 5)]);
        }
        Mark::Restore => {
            path(&[
                (6, -2),
                (4, -5),
                (0, -7),
                (-4, -5),
                (-6, -2),
                (-6, 2),
                (-3, 6),
                (2, 6),
                (5, 3),
            ]);
            path(&[(2, -2), (6, -2), (6, -6)]);
        }
        Mark::Eject => {
            c.poly(&[point(-6, 1), point(0, -5), point(6, 1)], color);
            path(&[(-6, 5), (6, 5)]);
        }
        Mark::LaunchApp => {
            path(&[(-8, -6), (8, -6), (8, 6), (-8, 6), (-8, -6)]);
            c.poly(&[point(-2, -3), point(4, 0), point(-2, 3)], color);
        }
        Mark::Trash => {
            path(&[(-6, -4), (6, -4)]);
            path(&[(-4, -4), (-3, 6), (3, 6), (4, -4)]);
            path(&[(-2, -6), (2, -6)]);
        }
    }
}

fn icon_title(c: &Canvas, x: i32, y: i32, w: i32, title: &str, icon: Mark, ink: C) {
    let glyph = if matches!(icon, Mark::Open) {
        Some(art::Glyph::Shortcut)
    } else {
        icon.glyph()
    };
    if !glyph.is_some_and(|glyph| glyph.paint(c, x + 10, y + 12, 20, 255)) {
        mark(c, icon, x + 10, y + 12, ink);
    }
    c.text(x + 26, y, w - 26, 26, title, 16, true, TEXT, SINGLE);
}

const STEP_LEFT: i32 = 27;
const STEP_WIDTH: i32 = 144;
const STEP_GAP: i32 = 10;
const STEP_TEXT_X: i32 = 32;
const STEP_TEXT_WIDTH: i32 = STEP_WIDTH - STEP_TEXT_X - 9;

fn step_labels(remove: bool, existing: bool) -> [&'static str; 3] {
    if remove {
        ["Review", "Removing", "Complete"]
    } else if existing {
        ["Choose", "Maintenance", "Complete"]
    } else {
        ["Configure", "Installing", "Complete"]
    }
}

fn steps(c: &Canvas, s: &State) {
    let labels = step_labels(s.remove, s.existing.is_some());
    let current = match s.phase {
        Phase::Ready => 0,
        Phase::Working | Phase::Error => 1,
        Phase::Done => 2,
    };
    for (i, name) in labels.into_iter().enumerate() {
        let x = STEP_LEFT + i as i32 * (STEP_WIDTH + STEP_GAP);
        let active = i == current;
        let finished = i < current;
        let accent = if active && s.phase == Phase::Error {
            DANGER
        } else if active && s.phase == Phase::Done {
            GREEN
        } else if active {
            HOT
        } else if finished {
            GREEN
        } else {
            MUTED
        };
        let tint = if active {
            mix(CARD, accent, 0.19)
        } else {
            STEP_OFF
        };
        c.fill(x, 64, STEP_WIDTH, 33, tint, 8);
        c.fill(
            x + 8,
            71,
            18,
            18,
            mix(BG, accent, if active || finished { 0.21 } else { 0.09 }),
            5,
        );
        let glyph = match (i, active, &s.phase) {
            (_, true, Phase::Error) => art::Glyph::Error,
            (0, _, _) => {
                if s.remove {
                    art::Glyph::Offline
                } else {
                    art::Glyph::Available
                }
            }
            (1, _, _) => art::Glyph::Working,
            _ => art::Glyph::Complete,
        };
        let opacity = if active {
            255
        } else if finished {
            205
        } else {
            158
        };
        if !glyph.paint(c, x + 17, 80, 21, opacity) {
            c.text(
                x + 8,
                71,
                18,
                18,
                &(i + 1).to_string(),
                12,
                true,
                accent,
                SINGLE | DT_CENTER,
            );
        }
        c.text(
            x + STEP_TEXT_X,
            64,
            STEP_TEXT_WIDTH,
            33,
            name,
            13,
            active,
            accent,
            SINGLE,
        );
    }
}

fn hazard_progress(c: &Canvas, x: i32, y: i32, width: i32, height: i32) {
    if width <= 0 {
        return;
    }
    let radius = (height / 2).min(width / 2);
    c.fill(x, y, width, height, (35, 30, 25), radius);
    let bounds = c.rect(x, y, width, height);
    // Keep the stripe ends inside the measured, rounded fill. A stripe may
    // never paint past the reported edge or the travelling segment.
    unsafe {
        let saved = SaveDC(c.dc);
        if saved == 0 {
            c.fill(x, y, width, height, HOT, radius);
            return;
        }
        let clip = CreateRoundRectRgn(
            bounds.left,
            bounds.top,
            bounds.right,
            bounds.bottom,
            c.n(radius * 2).max(1),
            c.n(radius * 2).max(1),
        );
        if clip.is_null() || ExtSelectClipRgn(c.dc, clip, RGN_AND) == 0 {
            if !clip.is_null() {
                DeleteObject(clip);
            }
            RestoreDC(c.dc, saved);
            c.fill(x, y, width, height, HOT, radius);
            return;
        }
        DeleteObject(clip);
        let mut points = Vec::new();
        for a in (x - height..x + width).step_by(16) {
            for (px, py) in [
                (a + height, y),
                (a + height + 9, y),
                (a + 9, y + height),
                (a, y + height),
            ] {
                points.push(POINT {
                    x: c.n(px),
                    y: c.n(py),
                });
            }
        }
        let mut quads = [4; 64]; // a 632-point track contains at most 41 stripes
        let quad_count = (points.len() / 4).min(quads.len());
        let brush = CreateSolidBrush(col(HOT));
        if !brush.is_null() {
            SelectObject(c.dc, brush);
            SelectObject(c.dc, GetStockObject(NULL_PEN));
            PolyPolygon(
                c.dc,
                points.as_ptr(),
                quads[..quad_count].as_mut_ptr(),
                quad_count as i32,
            );
        }
        RestoreDC(c.dc, saved);
        if !brush.is_null() {
            DeleteObject(brush);
        }
    }
}

fn hero(c: &Canvas, s: &State) {
    let glyph = match (&s.phase, s.remove) {
        (Phase::Ready, true) => art::Glyph::Offline,
        (Phase::Ready, false) => art::Glyph::Available,
        (Phase::Working, _) => art::Glyph::Working,
        (Phase::Done, true) => art::Glyph::Offline,
        (Phase::Done, false) => art::Glyph::Complete,
        (Phase::Error, _) => art::Glyph::Error,
    };
    // Same factory plate as Updates in the hub, not a second illustration style.
    c.fill(512, 66, 180, 141, RAIL, 14);
    c.fill(526, 76, 152, 121, WELL, 12);
    if !glyph.paint(c, 602, 137, 118, 255) {
        mark(c, Mark::Download, 602, 137, HOT);
    }
}

fn friendly_dir(dir: &std::path::Path) -> String {
    if let Some(root) = std::env::var_os("LOCALAPPDATA")
        && let Ok(part) = dir.strip_prefix(root)
        && !part.as_os_str().is_empty()
    {
        return format!(
            "%LocalAppData%{}{}",
            std::path::MAIN_SEPARATOR,
            part.display()
        );
    }
    dir.display().to_string()
}

fn server_status_copy(raw: &str, has_percent: bool) -> &'static str {
    // The worker's original status remains in the accessibility and diagnostic
    // streams. The visible row only names the activity, never logs a sentence.
    let status = raw.to_ascii_lowercase();
    if status.starts_with("existing dedicated server") {
        "Keeping your existing server"
    } else if status.starts_with("dedicated server ready") {
        "Server ready"
    } else if status.starts_with("steamcmd is still running")
        || status.starts_with("waiting for steam")
    {
        "Waiting for Steam"
    } else if status.contains("verif") || status.starts_with("checking the downloaded") {
        if status.contains("steamcmd") || status.contains("bootstrap") {
            "Checking SteamCMD"
        } else {
            "Checking server files"
        }
    } else if status.starts_with("checking") {
        "Checking setup"
    } else if status.contains("steamcmd") {
        if status.contains("download") {
            "Downloading SteamCMD"
        } else {
            "Setting up SteamCMD"
        }
    } else if status.starts_with("downloading") {
        "Downloading server files"
    } else if status.starts_with("reserving") {
        "Making room for server files"
    } else if status.starts_with("finishing") {
        "Finishing server setup"
    } else if status.starts_with("installing") || has_percent {
        "Installing server files"
    } else {
        "Preparing the server"
    }
}

fn paint(c: &Canvas, s: &State) {
    c.fill(0, 0, WIDTH, HEIGHT, BG, 0);
    c.fill(0, 0, WIDTH, 52, RAIL, 0);
    unsafe {
        let h = GetModuleHandleW(null());
        let icon = window_icon(h, s.remove);
        if !icon.is_null() {
            DrawIconEx(
                c.dc,
                c.n(19),
                c.n(13),
                icon,
                c.n(26),
                c.n(26),
                0,
                null_mut(),
                DI_NORMAL,
            );
        }
    }
    c.text(58, 7, 96, 38, "SatisHost", 17, true, TEXT, SINGLE);
    c.text(
        154,
        7,
        210,
        38,
        if s.remove || compiled_as_uninstaller() {
            "UNINSTALLER"
        } else {
            "SETUP"
        },
        12,
        false,
        MUTED,
        SINGLE,
    );
    let (title, sub) = match (&s.phase, s.remove) {
        (Phase::Ready, false) if s.existing.is_some() => (
            "SatisHost is already installed",
            "Update, repair or remove the app without touching your server or worlds.",
        ),
        (Phase::Ready, false) => (
            "Install SatisHost",
            "Set up your Satisfactory server manager.",
        ),
        (Phase::Ready, true) if s.review && s.purge_selected => (
            "Confirm full cleanup",
            "The folders listed below will be permanently deleted.",
        ),
        (Phase::Ready, true) if s.review => ("Review removal", "Check what setup will remove."),
        (Phase::Ready, true) if s.recovery_only => (
            "Clean up SatisHost leftovers",
            "The app is already removed. Enable Full cleanup to review the remaining folders.",
        ),
        (Phase::Ready, true) => (
            "Remove SatisHost?",
            "Uninstall the desktop app and its shortcuts. You choose what else to remove.",
        ),
        (Phase::Working, false) if s.server_step.is_some() => {
            ("Setting up your server", "SatisHost is already installed.")
        }
        (Phase::Working, false) if s.maintenance == Some(MaintenanceAction::Update) => (
            "Updating SatisHost",
            "Setup is replacing app files. Your server and worlds stay put.",
        ),
        (Phase::Working, false) if s.maintenance == Some(MaintenanceAction::Repair) => (
            "Repairing SatisHost",
            "Setup is restoring the app files from your installed build.",
        ),
        (Phase::Working, false) => (
            "Installing SatisHost",
            "Setup is copying the app to your chosen folder.",
        ),
        (Phase::Working, true) => (
            "Removing SatisHost",
            "Setup is removing the files you selected.",
        ),
        (Phase::Done, false) if s.server && s.maintenance.is_none() => (
            "Your server is installed",
            "SatisHost and the dedicated server are ready. Open the hub to select a world and start playing.",
        ),
        (Phase::Done, false) if s.maintenance == Some(MaintenanceAction::Update) => (
            "SatisHost is up to date",
            "Your server, worlds, mods and settings were kept.",
        ),
        (Phase::Done, false) if s.maintenance == Some(MaintenanceAction::Repair) => (
            "SatisHost is repaired",
            "The app files were restored. Your server, worlds, mods and settings were kept.",
        ),
        (Phase::Done, false) => (
            "SatisHost is installed",
            "You're ready to manage your server, worlds and mods.",
        ),
        (Phase::Done, true) if s.purge_selected => (
            "SatisHost removed",
            "The reviewed folders were erased, including the default server and SteamCMD if present.",
        ),
        (Phase::Done, true) => ("SatisHost removed", "Your saved worlds have been kept."),
        (Phase::Error, _) => (
            "Setup needs attention",
            "Review the details below before trying again.",
        ),
    };
    steps(c, s);
    let title_mark = if !s.remove && s.existing.is_some() {
        match (s.phase, s.maintenance) {
            (Phase::Ready, _) => Some(Mark::ServicePanel),
            (Phase::Working, Some(MaintenanceAction::Update)) => Some(Mark::PackageUp),
            (Phase::Working, Some(MaintenanceAction::Repair)) => Some(Mark::Toolbox),
            (Phase::Done, _) => Some(Mark::Check),
            _ => None,
        }
    } else {
        None
    };
    if let Some(icon) = title_mark {
        c.fill(27, 111, 32, 32, mix(CARD, HOT, 0.09), 9);
        mark(c, icon, 43, 127, HOT);
    }
    let centered = s.review || s.phase == Phase::Error;
    let alignment = if centered { DT_CENTER } else { 0 };
    c.text(
        if title_mark.is_some() { 69 } else { 27 },
        103,
        if centered {
            666
        } else if title_mark.is_some() {
            425
        } else {
            467
        },
        48,
        title,
        32,
        true,
        TEXT,
        SINGLE | alignment,
    );
    let (body_x, body_width) = if centered { (72, 576) } else { (29, 448) };
    c.text(
        body_x,
        156,
        body_width,
        56,
        sub,
        16,
        false,
        MUTED,
        DT_WORDBREAK | alignment,
    );
    if !centered {
        hero(c, s);
    }
    if s.phase == Phase::Ready && s.review {
        c.fill(26, 223, 668, 186, CARD, 12);
        let (label, icon, color) = if s.purge_selected {
            ("Folders to erase", Mark::Warning, DANGER)
        } else {
            ("Components to remove", Mark::Package, HOT)
        };
        icon_title(c, 44, 231, 625, label, icon, color);
        c.text(
            44,
            382,
            625,
            20,
            "Scroll if needed. You can select and copy any path.",
            13,
            false,
            MUTED,
            SINGLE,
        );
        if s.purge_selected {
            c.text(39, 416, 640, 37, "Worlds, backups, settings, mods and files you added in these folders will be lost. This cannot be undone.", 15, false, DANGER, DT_WORDBREAK);
        } else {
            c.text(
                35,
                430,
                650,
                53,
                "Saved worlds, backups, unverified copies and unrelated files stay on this PC.",
                15,
                false,
                MUTED,
                DT_WORDBREAK,
            );
        }
    } else if s.phase == Phase::Ready
        && !s.remove
        && let Some(existing) = &s.existing
    {
        c.fill(26, 223, 668, 68, CARD, 12);
        let version = existing.version.as_deref().unwrap_or("unknown");
        icon_title(
            c,
            42,
            229,
            634,
            &format!(
                "Installed: {version}     |     This package: {}",
                env!("SATISHOST_VERSION_DISPLAY")
            ),
            Mark::Folder,
            HOT,
        );
        c.text(
            68,
            256,
            607,
            23,
            &friendly_dir(&s.l.dir),
            14,
            false,
            MUTED,
            SINGLE,
        );
        for (x, action, title, icon, description) in [
            (
                26,
                Some(MaintenanceAction::Update),
                "Update",
                Mark::UpdateLayer,
                "Switch to the app build in this package.",
            ),
            (
                253,
                Some(MaintenanceAction::Repair),
                "Repair",
                Mark::Wrench,
                "Restore missing or damaged app files.",
            ),
            (
                480,
                None,
                "Remove",
                Mark::Trash,
                "Uninstall the app and its shortcuts. Your server stays.",
            ),
        ] {
            c.fill(x, 305, 214, 149, CARD, 12);
            icon_title(
                c,
                x + 13,
                313,
                190,
                title,
                icon,
                if action.is_none() { DANGER } else { HOT },
            );
            let reason = match action {
                Some(action) => existing.reason(action),
                None if !existing.intact => Some("Repair the app first to verify its files."),
                None => None,
            };
            c.text(
                x + 14,
                343,
                184,
                55,
                reason.unwrap_or(description),
                14,
                false,
                MUTED,
                DT_WORDBREAK,
            );
        }
        c.text(
            31,
            460,
            657,
            32,
            if existing.intact {
                "Your worlds, mods, settings and shortcuts stay as they are."
            } else {
                "Some app files are missing or damaged. Server data is not affected."
            },
            15,
            false,
            MUTED,
            DT_WORDBREAK,
        );
    } else if s.phase == Phase::Ready {
        c.fill(26, 223, 668, 68, CARD, 12);
        let label = if s.remove {
            "Application to remove"
        } else {
            "Application folder"
        };
        icon_title(c, 42, 229, 498, label, Mark::Folder, HOT);
        c.text(
            68,
            256,
            if s.remove { 602 } else { 479 },
            23,
            &friendly_dir(&s.l.dir),
            14,
            false,
            MUTED,
            SINGLE,
        );
        if s.remove {
            c.fill(26, 305, 668, 79, CARD, 12);
            c.fill(26, 394, 668, 94, CARD, 12);
            c.text(
                43,
                347,
                633,
                30,
                &s.cleanup_hint,
                13,
                false,
                MUTED,
                DT_WORDBREAK,
            );
            let risk = if s.purge.is_some() {
                "Erases the app, its data and the verified default server, including files and worlds stored there."
            } else {
                "Full cleanup is unavailable because the registered folders could not be safely verified."
            };
            c.text(
                43,
                437,
                632,
                39,
                risk,
                14,
                false,
                if s.purge.is_some() { DANGER } else { MUTED },
                DT_WORDBREAK,
            );
        } else {
            c.fill(26, 305, 289, 132, CARD, 12);
            c.fill(325, 305, 369, 132, CARD, 12);
            icon_title(c, 44, 312, 245, "Shortcuts", Mark::Open, HOT);
            icon_title(c, 343, 312, 325, "Optional downloads", Mark::Download, HOT);
            let hint = match (s.server, s.prep) {
                (true, _) => "Setup will install SteamCMD if needed and download the server.",
                (false, true) => "SatisHost will download SteamCMD after setup.",
                _ => "You can install SteamCMD and the server later in SatisHost.",
            };
            c.text(33, 450, 653, 43, hint, 15, false, MUTED, DT_WORDBREAK);
        }
    } else if s.phase == Phase::Working {
        c.fill(26, 242, 668, 167, CARD, 12);
        let status = if let Some((value, label)) = &s.server_step {
            server_status_copy(label, value.is_some())
        } else if s.remove {
            if s.purge_selected {
                "Deleting selected folders"
            } else if s.cleanup {
                "Cleaning up server files"
            } else {
                "Removing the app"
            }
        } else if s.progress < 0.85 {
            "Unpacking SatisHost"
        } else if s.progress < 0.93 {
            "Checking app files"
        } else {
            "Finishing setup"
        };
        let percent = if s.remove {
            None
        } else if let Some((value, _)) = &s.server_step {
            *value
        } else {
            Some(s.progress.clamp(0., 1.))
        };
        c.text(44, 257, 487, 37, status, 19, true, TEXT, SINGLE);
        if let Some(value) = percent {
            c.text(
                580,
                257,
                95,
                37,
                &format!("{:.0}%", value * 100.),
                22,
                true,
                HOT,
                SINGLE | DT_RIGHT,
            );
        } else {
            c.text(
                540,
                257,
                135,
                37,
                "In progress",
                14,
                false,
                MUTED,
                SINGLE | DT_RIGHT,
            );
        }
        c.fill(44, 311, 632, 12, WELL, 6);
        if percent.is_none() {
            let slide = if s.animate {
                ((s.started.elapsed().as_secs_f32() * 2.6).sin() * 0.5 + 0.5) * 490.0
            } else {
                0.
            };
            hazard_progress(c, 44 + slide as i32, 311, 142, 12);
        } else if s.visual > 0. {
            hazard_progress(
                c,
                44,
                311,
                (632. * s.visual.clamp(0., 1.)).round().max(1.) as i32,
                12,
            );
        }
        let next = if s.server_step.is_some() && percent.is_none() {
            "Steam does not report a percentage for this step."
        } else if s.server_step.is_some() {
            "Some steps can take several minutes."
        } else if s.purge_selected {
            "This includes files you added to the selected folders."
        } else if s.remove {
            "Your saved worlds will be kept."
        } else if s.server {
            "The server download starts after the app is installed."
        } else if s.prep {
            "SatisHost will open to finish setting up SteamCMD."
        } else {
            ""
        };
        c.text(44, 335, 630, 58, next, 16, false, MUTED, DT_WORDBREAK);
    } else {
        c.fill(26, 239, 668, 218, CARD, 12);
        let (status, ink, icon) = if s.phase == Phase::Error {
            ("What happened", DANGER, Mark::Warning)
        } else if s.note.is_empty() {
            ("All set", GREEN, Mark::Check)
        } else {
            ("Completed with a note", HOT, Mark::Warning)
        };
        icon_title(c, 44, 254, 624, status, icon, ink);
        let note = if !s.note.is_empty() {
            &s.note
        } else if s.purge_selected {
            "The reviewed SatisHost folders have been removed."
        } else if s.remove {
            "You can close this window."
        } else if s.maintenance.is_some() {
            "Open SatisHost below or use your existing shortcut."
        } else if s.menu && s.desk {
            "Open SatisHost below or use the new desktop or Start menu shortcut."
        } else if s.menu {
            "Open SatisHost below or find it in the Start menu."
        } else if s.desk {
            "Open SatisHost below or use the desktop shortcut."
        } else {
            "Open SatisHost below or run SatisHost.exe in your chosen application folder."
        };
        c.text(
            44,
            304,
            628,
            141,
            note,
            16,
            false,
            TEXT,
            DT_WORDBREAK | DT_END_ELLIPSIS,
        );
    }
    c.fill(0, FOOTER, WIDTH, HEIGHT - FOOTER, RAIL, 0);
    c.text(
        32,
        FOOTER + 12,
        334,
        40,
        match &s.phase {
            _ if s.review || (s.remove_from_setup && s.remove && s.phase == Phase::Ready) => "",
            Phase::Ready => "For this Windows account",
            Phase::Working => "Keep this window open",
            Phase::Done => "",
            Phase::Error => "",
        },
        14,
        false,
        MUTED,
        SINGLE,
    );
}

const WIDTH: i32 = 720;
const HEIGHT: i32 = 574;
const FOOTER: i32 = 501;
type Bounds = (i32, i32, i32, i32);
fn positions() -> [Bounds; COUNT] {
    [
        (457, FOOTER + 14, 237, 44), // Main action
        (569, 238, 105, 38),         // Browse
        (35, 340, 272, 40),          // Desktop
        (334, 340, 351, 40),         // SteamCMD
        (662, 9, 36, 34),            // Close
        (35, 384, 272, 40),          // Start
        (334, 384, 351, 40),         // Server
        (35, 307, 648, 40),          // Remove managed files
        (44, 262, 632, 114),         // Scrollable exact removal paths
        (29, FOOTER + 14, 107, 44),  // Return without removing
        (35, 396, 648, 40),          // Full cleanup choice
        (35, 459, 648, 36),          // Destructive acknowledgment
        (39, 402, 188, 38),          // Update installed app
        (266, 402, 188, 38),         // Repair installed app
        (493, 402, 188, 38),         // Remove installed app
    ]
}
fn button_bounds(ix: usize, review: bool, centered: bool) -> Bounds {
    let (x, y, w, h) = positions()[ix];
    const REVIEW_ACTION_W: i32 = 263;
    const BACK_W: i32 = 107;
    const GAP: i32 = 14;
    const PAIR_LEFT: i32 = (WIDTH - (BACK_W + GAP + REVIEW_ACTION_W)) / 2;
    let x = match ix {
        0 if review => PAIR_LEFT + BACK_W + GAP,
        BACK if review => PAIR_LEFT,
        0 if centered => (WIDTH - w) / 2,
        _ => x,
    };
    let w = if ix == 0 && review {
        REVIEW_ACTION_W
    } else {
        w
    };
    (x, y, w, h)
}

fn state_button_bounds(ix: usize, s: &State) -> Bounds {
    button_bounds(
        ix,
        s.review,
        s.phase == Phase::Error || s.phase == Phase::Done && s.remove,
    )
}

fn main_label(s: &State) -> &'static str {
    match (&s.phase, s.remove) {
        (Phase::Ready, false) => "Install SatisHost",
        (Phase::Ready, true) if (s.cleanup || s.purge_selected) && !s.review => "Review removal",
        (Phase::Ready, true) if s.review && s.purge_selected => PURGE_ACCESSIBLE_LABEL,
        (Phase::Ready, true) if s.review => "Uninstall and clean up",
        (Phase::Ready, true) if s.recovery_only => "Select Full cleanup",
        (Phase::Ready, true) => "Remove SatisHost",
        (Phase::Working, _) => "Working...",
        (Phase::Done, false) => "Open SatisHost",
        (Phase::Done, true) => "Close setup",
        (Phase::Error, false) if s.server_step.is_some() || s.app_update => "Open installed SatisHost",
        (Phase::Error, false) if s.pkg.is_none() => "Close setup",
        (Phase::Error, _) => "Back to setup",
    }
}
fn maintenance_button(ix: usize) -> Option<MaintenanceAction> {
    match ix {
        UPDATE => Some(MaintenanceAction::Update),
        REPAIR => Some(MaintenanceAction::Repair),
        _ => None,
    }
}

fn toggle(s: &State, ix: usize) -> Option<bool> {
    match ix {
        2 => Some(s.desk),
        3 => Some(s.prep || s.server),
        5 => Some(s.menu),
        6 => Some(s.server),
        7 => Some(s.cleanup),
        FULL => Some(s.purge_selected),
        ACK => Some(s.acknowledged),
        _ => None,
    }
}
unsafe fn button_draw(item: &DRAWITEMSTRUCT, s: &State) {
    let ix = item.CtlID.wrapping_sub(100) as usize;
    if ix >= COUNT {
        return;
    }
    let c = Canvas {
        dc: item.hDC,
        s: s.scale,
    };
    // Use exactly the same bounds as the HWND, including the expanded review
    // width. The native name remains the full safety wording.
    let (_, _, w, h) = state_button_bounds(ix, s);
    let destructive = s.phase == Phase::Ready && s.review && s.purge_selected;
    let enabled = item.itemState & 4 == 0;
    let active = s.phase != Phase::Working && enabled;
    c.fill(
        0,
        0,
        w,
        h,
        if ix == 0 || ix == 4 || ix == BACK {
            RAIL
        } else if ix == ACK {
            BG
        } else {
            CARD
        },
        0,
    );
    let hover = s.hover[ix];
    let press = s.pushed[ix];
    let label = if ix == 0 && destructive {
        PURGE_VISUAL_LABEL
    } else if ix == 0 {
        main_label(s)
    } else if ix == 3 && s.server {
        "SteamCMD (required)"
    } else {
        LABELS[ix]
    };
    if toggle(s, ix).is_some() {
        c.fill(
            0,
            0,
            w,
            h,
            mix(
                if ix == ACK { BG } else { CARD },
                CONTROL,
                hover * 0.64 + press * 0.20,
            ),
            8,
        );
        let v = s.slides[ix];
        let accent = if ix == FULL || ix == ACK { DANGER } else { HOT };
        let on_color = if enabled {
            accent
        } else {
            mix((86, 80, 75), accent, 0.50)
        };
        c.fill(8, (h - 22) / 2, 38, 22, mix((77, 75, 72), on_color, v), 11);
        c.fill(
            11 + (16. * v).round() as i32,
            (h - 16) / 2,
            16,
            16,
            mix(TEXT, BG, v),
            8,
        );
        c.text(
            57,
            0,
            w - 64,
            h,
            label,
            16,
            false,
            if !enabled { MUTED } else { TEXT },
            SINGLE,
        );
    } else if ix == 4 {
        c.fill(
            0,
            0,
            w,
            h,
            mix(
                RAIL,
                (117, 61, 51),
                if active { hover + press * 0.1 } else { 0. },
            ),
            7,
        );
        mark(
            &c,
            Mark::Close,
            w / 2,
            h / 2,
            if active { TEXT } else { MUTED },
        );
    } else {
        let accent = active
            && (maintenance_button(ix).is_some()
                || ix == MAINT_REMOVE
                || ix == 0 && !(s.remove && s.phase == Phase::Done));
        let danger =
            destructive || ix == MAINT_REMOVE || (ix == 0 && s.remove && s.phase == Phase::Ready);
        let base = if accent {
            if danger {
                DANGER
            } else if ix == REPAIR {
                BLUE
            } else {
                HOT
            }
        } else if !enabled {
            CARD
        } else {
            CONTROL
        };
        c.fill(
            0,
            0,
            w,
            h,
            mix(
                mix(
                    base,
                    if accent && danger {
                        (255, 164, 148)
                    } else if accent && ix == REPAIR {
                        (166, 214, 233)
                    } else if accent {
                        HOVER
                    } else {
                        (67, 65, 62)
                    },
                    if active { hover } else { 0. },
                ),
                BG,
                press * 0.11,
            ),
            9,
        );
        let icon = match ix {
            0 if s.phase == Phase::Working && s.remove => Some(Mark::Trash),
            0 if s.phase == Phase::Working && s.maintenance == Some(MaintenanceAction::Repair) => {
                Some(Mark::Restore)
            }
            0 if s.phase == Phase::Working => Some(Mark::Download),
            0 if s.phase == Phase::Ready && s.remove => Some(if destructive {
                Mark::Trash
            } else {
                Mark::Package
            }),
            0 if s.phase == Phase::Ready => Some(Mark::Download),
            0 if s.phase == Phase::Done && !s.remove => Some(Mark::LaunchApp),
            1 => Some(Mark::Folder),
            UPDATE => Some(Mark::Forward),
            REPAIR => Some(Mark::Restore),
            MAINT_REMOVE => Some(Mark::Eject),
            BACK => Some(Mark::Back),
            _ => None,
        };
        let ink = if accent {
            BG
        } else if enabled {
            TEXT
        } else {
            MUTED
        };
        let shift = i32::from(press > 0.5);
        if let Some(icon) = icon {
            if accent && icon.glyph().is_some() {
                c.fill(8, h / 2 + shift - 12, 22, 22, WELL, 6);
            }
            mark(&c, icon, 19, h / 2 + shift - 1, ink);
        }
        c.text(
            if icon.is_some() { 34 } else { 6 },
            shift,
            if icon.is_some() { w - 43 } else { w - 12 },
            h,
            label,
            if ix == 0 { 16 } else { 14 },
            true,
            ink,
            SINGLE | if icon.is_none() { DT_CENTER } else { 0 },
        );
    }
    if ix != 4 {
        let fill = if ix == 0 || ix == BACK {
            RAIL
        } else if ix == ACK {
            BG
        } else {
            CARD
        };
        wash_button(
            &c,
            w,
            h,
            fill,
            (1. - s.motion.value(Instant::now(), s.animate)) * 0.58,
        );
    }
    if item.itemState & 0x10 != 0 && item.itemState & 0x200 == 0 {
        c.fill(2, (h - 12) / 2, 3, 12, if ix == 0 { BG } else { BLUE }, 1);
    }
}
unsafe fn sync(hwnd: HWND, s: &mut State) {
    observe_page(s, Instant::now());
    unsafe {
        arrange_buttons(s);
        for (i, b) in s.buttons.iter().enumerate() {
            let visible = match i {
                0 => !(s.phase == Phase::Ready && !s.remove && s.existing.is_some()),
                4 => true,
                UPDATE | REPAIR | MAINT_REMOVE => {
                    s.phase == Phase::Ready && !s.remove && s.existing.is_some()
                }
                REVIEW_PATHS => s.phase == Phase::Ready && s.review,
                ACK => s.phase == Phase::Ready && s.review && s.purge_selected,
                1 => s.phase == Phase::Ready && !s.remove && s.existing.is_none(),
                7 | FULL => s.phase == Phase::Ready && s.remove && !s.review,
                BACK => s.phase == Phase::Ready && (s.review || (s.remove_from_setup && s.remove)),
                _ => s.phase == Phase::Ready && !s.remove && s.existing.is_none(),
            };
            let maintenance_allowed = s.existing.as_ref().is_some_and(|existing| {
                maintenance_button(i).is_some_and(|action| existing.reason(action).is_none())
            });
            ShowWindow(*b, if visible { SW_SHOW } else { SW_HIDE });
            EnableWindow(
                *b,
                (s.phase != Phase::Working
                    && (maintenance_button(i).is_none() || maintenance_allowed)
                    && (i != MAINT_REMOVE
                        || s.existing.as_ref().is_some_and(|existing| existing.intact))
                    && !(i == 3 && s.server)
                    && (i != 7 || s.can_cleanup)
                    && (i != FULL || s.purge.is_some())
                    && !(i == 0 && s.phase == Phase::Ready && s.recovery_only && !s.purge_selected)
                    && !(i == 0 && s.review && s.purge_selected && !s.acknowledged))
                    as _,
            );
            if i == 0 {
                SetWindowTextW(*b, ww(main_label(s)).as_ptr());
            } else if let Some(on) = toggle(s, i) {
                let value = if i == 3 && s.server {
                    "required"
                } else if on {
                    "on"
                } else {
                    "off"
                };
                SetWindowTextW(*b, ww(format!("{}: {value}", LABELS[i])).as_ptr());
            }
        }
        sync_review_scrollbar(s);
        InvalidateRect(hwnd, null(), 0);
        for b in s.buttons {
            InvalidateRect(b, null(), 0);
        }
    }
}

unsafe fn arrange_buttons(s: &State) {
    unsafe {
        let canvas = Canvas {
            dc: null_mut(),
            s: s.scale,
        };
        for (ix, &button) in s.buttons.iter().enumerate() {
            let (x, y, w, h) = state_button_bounds(ix, s);
            let q = canvas.rect(x, y, w, h);
            MoveWindow(button, q.left, q.top, q.right - q.left, q.bottom - q.top, 1);
        }
    }
}

fn review_overflows(line_count: i32, line_height: i32, viewport: i32) -> bool {
    line_count.saturating_mul(line_height) > viewport
}

unsafe fn sync_review_scrollbar(s: &State) {
    let edit = s.buttons[REVIEW_PATHS];
    if edit.is_null() || !s.review || s.review_font.is_null() {
        return;
    }
    unsafe {
        let dc = GetDC(edit);
        if dc.is_null() {
            return;
        }
        let old = SelectObject(dc, s.review_font);
        let mut font: TEXTMETRICW = zeroed();
        let measured = GetTextMetricsW(dc, &mut font) != 0;
        SelectObject(dc, old);
        ReleaseDC(edit, dc);
        if !measured || font.tmHeight <= 0 {
            return;
        }
        let mut viewport: RECT = zeroed();
        SendMessageW(edit, EM_GETRECT, 0, (&mut viewport as *mut RECT) as _);
        let lines = SendMessageW(edit, EM_GETLINECOUNT, 0, 0) as i32;
        let height = viewport.bottom - viewport.top;
        if lines > 0 && height > 0 {
            // Never hide scrolling if wrapped paths don't fit. Keyboard,
            // selection and the native scrollbar stay available for long lists.
            ShowScrollBar(
                edit,
                SB_VERT,
                i32::from(review_overflows(lines, font.tmHeight, height)),
            );
        }
    }
}

// Keep the whole panel, including both buttons and their focus rings, inside
// the work area. On a smaller/high-DPI monitor we fit, never crop the footer.
fn fit(work: RECT, preferred: f32) -> (i32, i32) {
    let w = (work.right - work.left).max(1);
    let h = (work.bottom - work.top).max(1);
    let margin = (12. * preferred).round() as i32;
    let scale = preferred
        .min((w - 2 * margin).max(1) as f32 / WIDTH as f32)
        .min((h - 2 * margin).max(1) as f32 / HEIGHT as f32);
    (
        (WIDTH as f32 * scale).floor().max(1.) as i32,
        (HEIGHT as f32 * scale).floor().max(1.) as i32,
    )
}

unsafe fn align(hwnd: HWND, s: &mut State) {
    unsafe {
        let mut r: RECT = zeroed();
        GetClientRect(hwnd, &mut r);
        s.scale = (r.right as f32 / WIDTH as f32)
            .min(r.bottom as f32 / HEIGHT as f32)
            .max(0.001);
        arrange_buttons(s);
        let font_size = (15. * s.scale).round() as i32;
        if font_size != s.review_font_size && !s.buttons[REVIEW_PATHS].is_null() {
            let font = CreateFontW(
                -font_size,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET as _,
                0,
                0,
                CLEARTYPE_QUALITY as _,
                0,
                ww("Segoe UI").as_ptr(),
            );
            if !font.is_null() {
                SendMessageW(s.buttons[REVIEW_PATHS], WM_SETFONT, font as _, 1);
                if !s.review_font.is_null() {
                    DeleteObject(s.review_font as _);
                }
                s.review_font = font;
                s.review_font_size = font_size;
            }
        }
        let margin = (6. * s.scale).round() as u16;
        SendMessageW(
            s.buttons[REVIEW_PATHS],
            EM_SETMARGINS,
            (EC_LEFTMARGIN | EC_RIGHTMARGIN) as _,
            (margin as isize) | ((margin as isize) << 16),
        );
        sync_review_scrollbar(s);
        let edge = (16. * s.scale).round() as i32;
        let region = CreateRoundRectRgn(0, 0, r.right + 1, r.bottom + 1, edge, edge);
        if !region.is_null() && SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region as _);
        }
    }
}
// Never infer download percentages from elapsed time. SteamCMD may only emit
// stage names while preparing disks, authenticating or finalizing a depot.
fn progress_line(line: &str) -> Option<(Option<f32>, String)> {
    let (raw, stage) = line.trim_end_matches(['\r', '\n']).split_once('\t')?;
    let stage: String = stage
        .chars()
        .filter(|ch| !ch.is_control())
        .take(300)
        .collect();
    if stage.trim().is_empty() {
        return None;
    }
    let pct = if raw.is_empty() {
        None
    } else {
        Some(raw.parse::<u8>().ok().filter(|n| *n <= 100)? as f32 / 100.)
    };
    Some((pct, stage))
}
/// A QA-only input to the same progress view. The production layout never
/// enters this branch; the fixture cannot start a real process or a download.
fn isolated_server_fixture(tx: &std::sync::mpsc::Sender<Msg>) -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        args.len() == 3 && args[0] == "--qa-ui" && args[1] == "--qa-server-fixture",
        "An isolated setup cannot download a real server."
    );
    ensure!(
        args[2] == "server-success" || args[2] == "server-failure",
        "Unknown QA fixture."
    );
    for line in [
        "\tPreparing SteamCMD",
        "37\tDownloading server files",
        "\tVerifying server files",
    ] {
        let (percent, label) = progress_line(line).expect("valid fixture event");
        let _ = tx.send(Msg::ServerProgress(percent, label));
        std::thread::sleep(std::time::Duration::from_millis(1300));
    }
    ensure!(
        args[2] == "server-success",
        "SteamCMD could not verify the downloaded files (isolated fixture)."
    );
    Ok(())
}
fn prepare_server(dir: &std::path::Path, tx: &std::sync::mpsc::Sender<Msg>) -> Result<()> {
    use std::io::{BufRead, BufReader};
    let _ = tx.send(Msg::ServerProgress(
        None,
        "Checking SteamCMD and the server folder".into(),
    ));
    let mut child = crate::launch_server_setup(dir)?;
    let pipe = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("The download worker did not provide a progress stream."))?;
    let mut last = String::new();
    let mut stream_ok = Ok(());
    for row in BufReader::new(pipe).lines() {
        match row {
            Ok(row) => {
                if let Some((n, stage)) = progress_line(&row) {
                    last = stage.clone();
                    let _ = tx.send(Msg::ServerProgress(n, stage));
                }
            }
            Err(error) => {
                stream_ok = Err(error);
                break;
            }
        }
    }
    let finished = child.wait()?;
    stream_ok?;
    ensure!(
        finished.success(),
        "Download worker exited with {finished}. Last stage: {last}"
    );
    Ok(())
}
fn review_description(s: &State) -> std::ffi::OsString {
    let mut message = std::ffi::OsString::new();
    if let Some(purge) = &s.purge
        && s.purge_selected
    {
        for (i, path) in purge.roots.iter().enumerate() {
            if i > 0 {
                message.push("\r\n");
            }
            // Keep the real UTF-16 path rather than replacing it with an alias or lossy text.
            message.push(path.as_os_str());
        }
    }
    if s.cleanup {
        if !message.is_empty() {
            message.push("\r\n\r\nAdditional verified cleanup (items inside those folders are already included):\r\n");
        }
        message.push(s.targets.join("\r\n"));
    }
    message
}

fn action_package<T>(remove: bool, package: Option<T>) -> Option<T> {
    if remove { None } else { package }
}

fn removal_inventory(
    l: &Layout,
    recovery: bool,
) -> (bool, String, Option<crate::cleanup::Inventory>, Vec<String>) {
    if recovery {
        return (
            false,
            "Only the reviewed SatisHost folders are eligible in recovery mode.".into(),
            None,
            Vec::new(),
        );
    }
    if !l.register {
        return (false, "No eligible managed components found. External installs and saved worlds stay on this PC.".into(), None, Vec::new());
    }
    let Ok(items) = crate::cleanup::inspect(&l.dir) else {
        return (false, "Component ownership could not be verified. Only the app and its shortcuts will be removed.".into(), None, Vec::new());
    };
    let mut parts = Vec::new();
    let mut targets = Vec::new();
    if !items.servers.is_empty() {
        parts.push("dedicated server files");
        for server in &items.servers {
            targets.push(format!("Dedicated server files in {}", server.display()));
        }
    }
    if items.steamcmd {
        parts.push("SteamCMD");
        targets.push("SteamCMD installed by SatisHost in its managed tools folder.".into());
    }
    if items.cache {
        parts.push("download cache");
        targets.push("Verified download cache belonging to SatisHost.".into());
    }
    let can_cleanup = !parts.is_empty();
    let hint = if can_cleanup {
        format!(
            "Found: {}. Saved worlds, backups and external installations stay on this PC.",
            parts.join(", ")
        )
    } else {
        "No eligible managed components found. External installs and saved worlds stay on this PC."
            .into()
    };
    (can_cleanup, hint, Some(items), targets)
}

unsafe fn command(hwnd: HWND, s: &mut State, i: usize) {
    unsafe {
        if s.phase == Phase::Working || (s.app_update && !matches!(i, 0 | 4 | UPDATE)) {
            return;
        }
        let mut focus_back = false;
        let requested = maintenance_button(i);
        if let Some(action) = requested
            && (s.remove
                || s.phase != Phase::Ready
                || !s
                    .existing
                    .as_ref()
                    .is_some_and(|existing| existing.reason(action).is_none()))
        {
            return;
        }
        match i {
            4 => {
                DestroyWindow(hwnd);
                return;
            }
            1 => {
                if let Ok(Some(p)) = shell::select_parent() {
                    s.l.dir = p;
                    if let Some(pkg) = &s.pkg {
                        match deploy::existing_install(pkg, &s.l.dir) {
                            Ok(existing) => s.existing = existing,
                            Err(e) => {
                                s.existing = None;
                                s.phase = Phase::Error;
                                s.note = format!("{e:#}");
                            }
                        }
                    }
                }
            }
            2 => s.desk = !s.desk,
            3 if !s.server => s.prep = !s.prep,
            5 => s.menu = !s.menu,
            6 => s.server = !s.server,
            7 if s.can_cleanup && !s.review && s.phase == Phase::Ready => s.cleanup = !s.cleanup,
            FULL if s.purge.is_some() && !s.review && s.phase == Phase::Ready => {
                s.purge_selected = !s.purge_selected;
                s.acknowledged = false;
            }
            ACK if s.review && s.purge_selected && s.phase == Phase::Ready => {
                s.acknowledged = !s.acknowledged
            }
            BACK if s.review => {
                s.review = false;
                s.acknowledged = false;
            }
            BACK if s.remove_from_setup && s.remove && s.phase == Phase::Ready => {
                s.remove = false;
                s.remove_from_setup = false;
                s.cleanup = false;
                s.purge_selected = false;
                s.acknowledged = false;
            }
            MAINT_REMOVE if !s.remove && s.phase == Phase::Ready => {
                if s.existing.as_ref().is_none_or(|existing| !existing.intact) {
                    return;
                }
                let verified = s
                    .pkg
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("This setup package is unavailable."))
                    .and_then(|p| deploy::existing_install(p, &s.l.dir))
                    .and_then(|existing| {
                        ensure!(
                            existing.is_some_and(|existing| existing.intact),
                            "The installed files changed. Repair the app before removing it."
                        );
                        Ok(())
                    });
                if let Err(error) = verified {
                    s.phase = Phase::Error;
                    s.note = format!("{error:#}");
                } else {
                    s.remove = true;
                    s.remove_from_setup = true;
                    s.maintenance = None;
                    s.cleanup = false;
                    s.purge_selected = false;
                    s.acknowledged = false;
                    let (can_cleanup, cleanup_hint, inventory, targets) =
                        removal_inventory(&s.l, false);
                    s.can_cleanup = can_cleanup;
                    s.cleanup_hint = cleanup_hint;
                    s.inventory = inventory;
                    s.targets = targets;
                    s.purge = if s.l.register {
                        crate::cleanup::review_purge(&s.l.dir).ok()
                    } else {
                        None
                    };
                }
            }
            0 | UPDATE | REPAIR => match s.phase {
                Phase::Ready if s.remove && (s.cleanup || s.purge_selected) && !s.review => {
                    s.review = true;
                    s.acknowledged = false;
                    let review = ww(review_description(s));
                    SetWindowTextW(s.buttons[REVIEW_PATHS], review.as_ptr());
                    focus_back = true;
                }
                Phase::Ready if s.remove && s.purge_selected && !s.acknowledged => return,
                Phase::Ready => {
                    if !s.remove && s.existing.is_some() && requested.is_none() {
                        return;
                    }
                    s.review = false;
                    s.maintenance = requested;
                    let l = Layout {
                        dir: s.l.dir.clone(),
                        menu: s.l.menu.clone(),
                        desk: s.l.desk.clone(),
                        register: s.l.register,
                    };
                    // Keep the package for Back, but the confirmed removal page
                    // must dispatch the managed uninstaller, never the installer.
                    let src = action_package(s.remove, s.pkg.as_ref().map(|p| p.src.clone()));
                    let (desk, menu, server) =
                        (s.desk, s.menu, !s.remove && s.server && requested.is_none());
                    let app_update = s.app_update;
                    let inventory = s.inventory.as_ref().filter(|_| s.cleanup).cloned();
                    let purge = s
                        .purge
                        .as_ref()
                        .filter(|_| s.purge_selected && s.acknowledged && l.register)
                        .cloned();
                    s.started = Instant::now();
                    let (tx, rx) = mpsc::channel();
                    s.phase = Phase::Working;
                    s.rx = Some(rx);
                    s.visual = 0.;
                    s.server_step = None;
                    s.progress = 0.;
                    std::thread::spawn(move || {
                        if src.is_none()
                            && !l.register
                            && std::env::args_os().skip(1).eq([
                                "--qa-remove-ui",
                                "--qa-progress-fixture",
                            ]
                            .map(std::ffi::OsString::from))
                        {
                            // Let the existing temporary-layout QA capture the
                            // actual Working view before the real removal runs.
                            std::thread::sleep(Duration::from_millis(1400));
                        }
                        let outcome = match src {
                            Some(path) => Package::open(&path).and_then(|p| {
                                let mut progress = |value| {
                                    let _ = tx.send(Msg::Progress(value));
                                };
                                if let Some(action) = requested {
                                    if app_update {
                                        wait_for_hub_exit(&l.dir)?;
                                    }
                                    deploy::maintain(&p, &l, action, &mut progress)
                                } else {
                                    deploy::install(&p, &l, desk, menu, &mut progress)
                                }
                            }),
                            None => deploy::uninstall(&l, inventory.as_ref(), purge.as_ref()),
                        };
                        let outcome = outcome.and_then(|notes| {
                            if server {
                                let result = if l.register { prepare_server(&l.dir, &tx) }
                                    else { isolated_server_fixture(&tx) };
                                result
                                    .map_err(|e| anyhow::anyhow!("SatisHost was installed, but server setup did not finish. Open the hub and retry the installation there. {e:#}"))?;
                            }
                            Ok(notes)
                        });
                        let _ = tx.send(Msg::End(outcome));
                    });
                }
                Phase::Done => {
                    if !s.remove
                        && let Err(e) = launch(
                            &s.l.dir,
                            s.maintenance.is_none() && s.prep && !s.server,
                            false,
                        )
                    {
                        s.note = e.to_string();
                        s.phase = Phase::Error;
                        sync(hwnd, s);
                        return;
                    }
                    DestroyWindow(hwnd);
                    return;
                }
                Phase::Error if (s.server_step.is_some() || s.app_update) && !s.remove => {
                    if let Err(e) = launch(&s.l.dir, false, false) {
                        s.note = format!("Could not open the installed hub. {e:#}");
                    } else {
                        DestroyWindow(hwnd);
                        return;
                    }
                }
                Phase::Error => {
                    if s.pkg.is_none() && !s.remove {
                        DestroyWindow(hwnd);
                        return;
                    }
                    if !s.remove
                        && let Some(pkg) = &s.pkg
                    {
                        match deploy::existing_install(pkg, &s.l.dir) {
                            Ok(existing) => s.existing = existing,
                            Err(e) => {
                                s.note = format!("{e:#}");
                                sync(hwnd, s);
                                return;
                            }
                        }
                    }
                    s.phase = Phase::Ready;
                    s.note.clear();
                    s.acknowledged = false;
                }
                _ => {}
            },
            _ => {}
        }
        sync(hwnd, s);
        if focus_back {
            SetFocus(s.buttons[BACK]);
        }
    }
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return 0;
        }
        if msg == WM_NCCREATE {
            let create = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as _);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const std::cell::RefCell<State>;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let Ok(mut guard) = (*ptr).try_borrow_mut() else {
            return DefWindowProcW(hwnd, msg, w, l);
        };
        let s = &mut *guard;
        match msg {
            WM_CREATE => {
                for (i, title) in LABELS.iter().enumerate() {
                    let edit = i == REVIEW_PATHS;
                    let (class, content, style) = if edit {
                        (
                            "EDIT",
                            "",
                            WS_VSCROLL
                                | ES_MULTILINE as u32
                                | ES_READONLY as u32
                                | ES_AUTOVSCROLL as u32,
                        )
                    } else {
                        ("BUTTON", *title, BS_OWNERDRAW as u32)
                    };
                    s.buttons[i] = CreateWindowExW(
                        0,
                        ww(class).as_ptr(),
                        ww(content).as_ptr(),
                        WS_CHILD | WS_TABSTOP | style,
                        0,
                        0,
                        1,
                        1,
                        hwnd,
                        (100 + i) as _,
                        null_mut(),
                        null(),
                    );
                }
                align(hwnd, s);
                sync(hwnd, s);
                SetTimer(hwnd, 1, 25, None);
                0
            }
            WM_SIZE => {
                align(hwnd, s);
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_DPICHANGED => {
                let wanted = &*(l as *const RECT);
                let monitor = MonitorFromRect(wanted, MONITOR_DEFAULTTONEAREST);
                let mut mi: MONITORINFO = zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                let (x, y, width, height) = if GetMonitorInfoW(monitor, &mut mi) != 0 {
                    let work = mi.rcWork;
                    let (width, height) = fit(work, (w & 0xffff) as f32 / 96.);
                    (
                        wanted
                            .left
                            .clamp(work.left, (work.right - width).max(work.left)),
                        wanted
                            .top
                            .clamp(work.top, (work.bottom - height).max(work.top)),
                        width,
                        height,
                    )
                } else {
                    (
                        wanted.left,
                        wanted.top,
                        wanted.right - wanted.left,
                        wanted.bottom - wanted.top,
                    )
                };
                SetWindowPos(hwnd, null_mut(), x, y, width, height, SWP_NOZORDER);
                // WM_SIZE was sent synchronously while our state was borrowed.
                align(hwnd, s);
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_NCHITTEST => {
                let mut p = POINT {
                    x: l as i16 as i32,
                    y: (l >> 16) as i16 as i32,
                };
                ScreenToClient(hwnd, &mut p);
                if p.y < (52. * s.scale) as i32 && p.x < (650. * s.scale) as i32 {
                    HTCAPTION as _
                } else {
                    HTCLIENT as _
                }
            }
            WM_COMMAND => {
                let i = w & 0xffff;
                if (100..100 + COUNT).contains(&i) {
                    command(hwnd, s, i - 100);
                }
                0
            }
            WM_CLOSE => {
                if s.phase != Phase::Working {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_SETTINGCHANGE => {
                s.animate = motion_enabled();
                if !s.animate {
                    s.motion.finish();
                }
                sync(hwnd, s);
                0
            }
            WM_TIMER => {
                let now = Instant::now();
                let t = if s.animate {
                    (1. - (-18. * now.duration_since(s.last).as_secs_f32()).exp()).clamp(0., 1.)
                } else {
                    1.
                };
                s.last = now;
                let mut p: POINT = zeroed();
                GetCursorPos(&mut p);
                let under = WindowFromPoint(p);
                for (i, b) in s.buttons.iter().copied().enumerate() {
                    let h = if b == under { 1. } else { 0. };
                    let ps = if SendMessageW(b, BM_GETSTATE, 0, 0) & BST_PUSHED as isize != 0 {
                        1.
                    } else {
                        0.
                    };
                    let prev = (s.hover[i], s.pushed[i], s.slides[i]);
                    if let Some(on) = toggle(s, i) {
                        let dest = if on { 1. } else { 0. };
                        s.slides[i] += (dest - s.slides[i]) * t;
                    }
                    s.hover[i] += (h - s.hover[i]) * t;
                    s.pushed[i] += (ps - s.pushed[i]) * t;
                    if (prev.0 - s.hover[i]).abs() > 0.002
                        || (prev.1 - s.pushed[i]).abs() > 0.002
                        || (prev.2 - s.slides[i]).abs() > 0.002
                    {
                        InvalidateRect(b, null(), 0);
                    }
                }
                let mut end = None;
                if let Some(rx) = &s.rx {
                    while let Ok(msg) = rx.try_recv() {
                        match msg {
                            Msg::Progress(v) => s.progress = v,
                            Msg::ServerProgress(percent, label) => {
                                if let Some(v) = percent {
                                    if s.server_step.is_none()
                                        || s.server_step.as_ref().is_some_and(|t| t.0.is_none())
                                        || v < s.visual
                                    {
                                        s.visual = v;
                                    }
                                    s.progress = v;
                                }
                                let accessible = if let Some(v) = percent {
                                    format!("{label}: {:.0}%", v * 100.)
                                } else {
                                    label.clone()
                                };
                                SetWindowTextW(s.buttons[0], ww(accessible).as_ptr());
                                s.server_step = Some((percent, label));
                            }
                            Msg::End(res) => end = Some(res),
                        }
                    }
                }
                if let Some(done) = end {
                    s.rx = None;
                    match done {
                        Ok(warnings) => {
                            s.phase = Phase::Done;
                            s.note = warnings.join(" ");
                            if s.app_update {
                                s.reopen_at = Some(now + Duration::from_millis(650));
                            }
                        }
                        Err(e) => {
                            s.phase = Phase::Error;
                            s.note = format!("{e:#}");
                        }
                    }
                    sync(hwnd, s);
                    if s.prep
                        && s.maintenance.is_none()
                        && !s.server
                        && s.phase == Phase::Done
                        && !s.remove
                        && s.note.is_empty()
                    {
                        if let Err(e) = launch(&s.l.dir, true, false) {
                            s.phase = Phase::Error;
                            s.note = e.to_string();
                            sync(hwnd, s)
                        } else {
                            DestroyWindow(hwnd);
                        }
                    }
                }
                if s.reopen_at.is_some_and(|at| now >= at) {
                    s.reopen_at = None;
                    if let Err(error) = launch(&s.l.dir, false, false) {
                        s.phase = Phase::Error;
                        s.note = format!("Updated, but could not reopen SatisHost. {error:#}");
                        sync(hwnd, s);
                    } else {
                        DestroyWindow(hwnd);
                        return 0;
                    }
                }
                observe_page(s, Instant::now());
                if s.phase == Phase::Working {
                    s.visual += (s.progress - s.visual) * t;
                    InvalidateRect(hwnd, null(), 0);
                }
                if s.motion.started.is_some() {
                    if s.motion.value(Instant::now(), s.animate) >= 1. {
                        s.motion.finish();
                    }
                    InvalidateRect(hwnd, null(), 0);
                    for (i, b) in s.buttons.iter().copied().enumerate() {
                        if i != 4 && i != REVIEW_PATHS && IsWindowVisible(b) != 0 {
                            InvalidateRect(b, null(), 0);
                        }
                    }
                }
                0
            }
            WM_CTLCOLORSTATIC if l as HWND == s.buttons[REVIEW_PATHS] => {
                let dc = w as HDC;
                SetTextColor(dc, col(TEXT));
                SetBkColor(dc, col(WELL));
                SetDCBrushColor(dc, col(WELL));
                GetStockObject(DC_BRUSH) as _
            }
            WM_DRAWITEM => {
                button_draw(&*(l as *const DRAWITEMSTRUCT), s);
                1
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r: RECT = zeroed();
                GetClientRect(hwnd, &mut r);
                if let Some(frame) = PaintSurface::new(dc, r.right, r.bottom) {
                    let cv = Canvas {
                        dc: frame.dc,
                        s: s.scale,
                    };
                    paint(&cv, s);
                    let alpha = 1. - s.motion.value(Instant::now(), s.animate);
                    // The window bar (and its close control) stays still; only the
                    // actual previous content page is blended into the new one.
                    if alpha > 0.
                        && let Some(previous) = &s.motion.previous
                        && previous.width == frame.width
                        && previous.height == frame.height
                    {
                        let y = cv.n(52).min(frame.height);
                        let height = frame.height - y;
                        if height > 0 {
                            AlphaBlend(
                                frame.dc,
                                0,
                                y,
                                frame.width,
                                height,
                                previous.dc,
                                0,
                                y,
                                previous.width,
                                height,
                                opacity(alpha),
                            );
                        }
                    }
                    BitBlt(dc, 0, 0, r.right, r.bottom, frame.dc, 0, 0, SRCCOPY);
                    // Store the frame actually displayed. If Working finishes
                    // during its animation, Done blends from the visible frame.
                    s.motion.drawn = Some(frame);
                } else {
                    paint(&Canvas { dc, s: s.scale }, s);
                    s.motion.drawn = None;
                }
                EndPaint(hwnd, &ps);
                0
            }
            _ => {
                // DefWindowProc handles WM_WINDOWPOSCHANGED by synchronously
                // sending WM_SIZE. Do not starve that nested layout message.
                drop(guard);
                DefWindowProcW(hwnd, msg, w, l)
            }
        }
    }
}
pub(crate) fn wait_for_hub_exit(dir: &std::path::Path) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match deploy::preflight_idle(dir) {
            Ok(()) => return Ok(()),
            Err(error) if Instant::now() >= deadline => {
                return Err(error.context("SatisHost did not close. No update was installed."));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(150)),
        }
    }
}

pub fn run(l: Layout, pkg: Option<Package>, remove: bool, error: Option<String>) -> Result<()> {
    run_inner(l, pkg, remove, error, false)
}

pub fn run_app_update(l: Layout, pkg: Package) -> Result<()> {
    run_inner(l, Some(pkg), false, None, true)
}

fn run_inner(l: Layout, pkg: Option<Package>, remove: bool, error: Option<String>, app_update: bool) -> Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = ww("SatisHostNativeInstaller1");
        let h = GetModuleHandleW(null());
        let mut wc: WNDCLASSW = zeroed();
        wc.hInstance = h;
        wc.lpfnWndProc = Some(proc);
        wc.hIcon = window_icon(h, remove);
        wc.lpszClassName = class.as_ptr();
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        RegisterClassW(&wc);
        let existing = if let Some(package) = &pkg {
            deploy::existing_install(package, &l.dir)?
        } else {
            None
        };
        if app_update {
            let existing = existing.as_ref().context("No managed SatisHost installation found.")?;
            ensure!(existing.update_reason.is_none(), "{}", existing.update_reason.unwrap_or_default());
        }
        let selected = |folder: &std::path::Path| {
            existing.is_none()
                || shell::points_to(&folder.join("SatisHost.lnk"), &l.dir.join("SatisHost.exe"))
                    .unwrap_or(false)
        };
        let (desk, menu) = (selected(&l.desk), selected(&l.menu));
        let recovery_only = remove && deploy::recovery_only(&l)?;
        let (can_cleanup, cleanup_hint, inventory, targets) = if remove {
            removal_inventory(&l, recovery_only)
        } else {
            (false, String::new(), None, Vec::new())
        };
        let purge = if remove && l.register {
            crate::cleanup::review_purge(&l.dir).ok()
        } else if remove
            && std::env::args_os()
                .skip(1)
                .eq(["--qa-remove-ui", "--qa-purge-fixture"]
                    .into_iter()
                    .map(std::ffi::OsString::from))
        {
            l.dir.parent().map(|root| crate::cleanup::Purge {
                roots: vec![l.dir.clone(), root.join("Simulated LocalAppData/SatisHost")],
            })
        } else {
            None
        };
        let mut s = Box::new(std::cell::RefCell::new(State {
            l,
            pkg,
            existing,
            maintenance: None,
            app_update,
            reopen_at: None,
            remove,
            remove_from_setup: false,
            phase: if error.is_some() {
                Phase::Error
            } else {
                Phase::Ready
            },
            desk,
            menu,
            prep: false,
            server: false,
            cleanup: false,
            can_cleanup,
            cleanup_hint,
            inventory,
            targets,
            review: false,
            purge,
            purge_selected: false,
            recovery_only,
            acknowledged: false,
            review_font: null_mut(),
            review_font_size: 0,
            progress: 0.,
            visual: 0.,
            server_step: None,
            note: error.unwrap_or_default(),
            rx: None,
            buttons: [null_mut(); COUNT],
            hover: [0.; COUNT],
            pushed: [0.; COUNT],
            slides: std::array::from_fn(|i| {
                if (i == 2 && desk) || (i == 5 && menu) {
                    1.
                } else {
                    0.
                }
            }),
            started: Instant::now(),
            scale: 1.,
            last: Instant::now(),
            animate: motion_enabled(),
            motion: PageMotion::default(),
        }));
        let sc = GetDpiForSystem() as f32 / 96.;
        let mut area: RECT = zeroed();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0) == 0 {
            area.right = GetSystemMetrics(SM_CXSCREEN);
            area.bottom = GetSystemMetrics(SM_CYSCREEN);
        }
        let (w, hg) = fit(area, sc);
        let wnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class.as_ptr(),
            ww("SatisHost Setup").as_ptr(),
            WS_POPUP | WS_CLIPCHILDREN,
            area.left + (area.right - area.left - w) / 2,
            area.top + (area.bottom - area.top - hg) / 2,
            w,
            hg,
            null_mut(),
            null_mut(),
            h,
            (&mut *s as *mut std::cell::RefCell<State>).cast(),
        );
        ensure!(!wnd.is_null(), "Could not open the setup window.");
        ShowWindow(wnd, SW_SHOWNORMAL);
        if app_update {
            // Start the installer only after the application confirmed the handoff.
            // The normal maintenance worker waits for the old executable to unlock.
            SendMessageW(wnd, WM_COMMAND, (100 + UPDATE) as _, 0);
        }
        UpdateWindow(wnd);
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == WM_KEYDOWN && msg.wParam == 27 {
                let go_back = {
                    let view = s.borrow();
                    view.review
                        || (view.remove_from_setup && view.remove && view.phase == Phase::Ready)
                };
                if go_back {
                    SendMessageW(wnd, WM_COMMAND, (100 + BACK) as _, 0);
                } else {
                    SendMessageW(wnd, WM_CLOSE, 0, 0);
                }
                continue;
            }
            if IsDialogMessageW(wnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let font = s.borrow().review_font;
        if !font.is_null() {
            DeleteObject(font as _);
        }
        Ok(())
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    #[test]
    fn all_controls_stay_on_screen_at_supported_and_compact_sizes() {
        for (width, height, dpi) in [
            (1920, 1040, 1.0),
            (1366, 720, 1.5),
            (1024, 676, 2.0),
            (800, 548, 1.25),
            (640, 420, 1.5),
            (2560, 1392, 2.5),
        ] {
            let work = RECT {
                left: -2100,
                top: 30,
                right: width - 2100,
                bottom: height + 30,
            };
            let (w, h) = fit(work, dpi);
            assert!(w <= width && h <= height && w > 0 && h > 0);
            let c = Canvas {
                dc: null_mut(),
                s: (w as f32 / WIDTH as f32).min(h as f32 / HEIGHT as f32),
            };
            for (x, y, bw, bh) in positions() {
                let q = c.rect(x, y, bw, bh);
                assert!(
                    q.left >= 0 && q.top >= 0 && q.right <= w && q.bottom <= h,
                    "control outside {w} x {h}"
                );
            }
            let (x, y, bw, bh) = positions()[0];
            assert!(c.rect(x, y, bw, bh).bottom <= h - c.n(12));
        }
    }
    #[test]
    fn server_progress_only_accepts_reported_percentages() {
        assert_eq!(
            progress_line("\tConnecting"),
            Some((None, "Connecting".into()))
        );
        assert_eq!(
            progress_line("62\tDownloading files"),
            Some((Some(0.62), "Downloading files".into()))
        );
        for s in ["122\tVerifying", "-1\tfetching", "57\t", "not a stage"] {
            assert!(progress_line(s).is_none());
        }
    }

    #[test]
    fn shown_stage_is_short_and_distinct_from_worker_diagnostics() {
        assert_eq!(
            server_status_copy("Downloading server files", true),
            "Downloading server files"
        );
        assert_eq!(
            server_status_copy("Verifying server files", false),
            "Checking server files"
        );
        assert_eq!(
            server_status_copy("SteamCMD is still running; waited 60 s / build 123", false),
            "Waiting for Steam"
        );
        assert_eq!(
            server_status_copy("Saving the verified SteamCMD copy", false),
            "Checking SteamCMD"
        );
        assert_eq!(
            server_status_copy("Raw worker diagnostic", false),
            "Preparing the server"
        );
    }

    #[test]
    fn destructive_footer_groups_actions_and_done_removal_centers_close() {
        let (back_x, back_y, back_w, back_h) = button_bounds(BACK, true, false);
        let (action_x, action_y, action_w, action_h) = button_bounds(0, true, false);
        assert_eq!(back_y, action_y);
        assert_eq!(back_h, action_h);
        assert_eq!(action_x - back_x - back_w, 14);
        assert_eq!(back_x + action_x + action_w, WIDTH);
        assert!(action_w > positions()[0].2);
        let (close_x, _, close_w, _) = button_bounds(0, false, true);
        assert!((close_x * 2 + close_w - WIDTH).abs() <= 1);
        assert!(action_y + action_h <= HEIGHT - 12);
    }

    #[test]
    fn destructive_caption_fits_with_icon_at_compact_and_high_dpi() {
        assert!(
            PURGE_ACCESSIBLE_LABEL
                .to_lowercase()
                .contains(&PURGE_VISUAL_LABEL.to_lowercase())
        );
        let (_, _, width, _) = button_bounds(0, true, false);
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            for s in [0.65, 0.8, 1., 1.25, 1.5, 2.] {
                let canvas = Canvas { dc, s };
                let font = CreateFontW(
                    -canvas.n(16),
                    0,
                    0,
                    0,
                    600,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as _,
                    0,
                    0,
                    CLEARTYPE_QUALITY as _,
                    0,
                    ww("Segoe UI").as_ptr(),
                );
                assert!(!font.is_null());
                let old = SelectObject(dc, font);
                let label = ww(PURGE_VISUAL_LABEL);
                let mut ink: RECT = zeroed();
                DrawTextW(
                    dc,
                    label.as_ptr(),
                    (label.len() - 1) as i32,
                    &mut ink,
                    DT_CALCRECT | DT_NOPREFIX | DT_SINGLELINE,
                );
                SelectObject(dc, old);
                DeleteObject(font);
                assert!(
                    ink.right - ink.left + canvas.n(12) <= canvas.n(width - 43),
                    "DPI scale {s}"
                );
            }
            DeleteDC(dc);
        }
    }

    #[test]
    fn maintenance_steps_and_all_three_actions_fit() {
        assert!(STEP_LEFT + 3 * STEP_WIDTH + 2 * STEP_GAP < 512);
        let (x1, y, w, h) = positions()[UPDATE];
        let (x2, y2, w2, h2) = positions()[REPAIR];
        let (x3, y3, w3, h3) = positions()[MAINT_REMOVE];
        assert_eq!((y, w, h), (y2, w2, h2));
        assert_eq!((y, w, h), (y3, w3, h3));
        assert!(x1 + w < x2 && x2 + w2 < x3 && x3 + w3 <= WIDTH - 26);
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            for s in [0.58, 0.8, 1., 1.25, 1.5, 2.] {
                let c = Canvas { dc, s };
                let font = CreateFontW(
                    -c.n(13),
                    0,
                    0,
                    0,
                    600,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as _,
                    0,
                    0,
                    CLEARTYPE_QUALITY as _,
                    0,
                    ww("Segoe UI").as_ptr(),
                );
                assert!(!font.is_null());
                let old = SelectObject(dc, font);
                for (remove, existing) in [(false, false), (false, true), (true, false)] {
                    for label in step_labels(remove, existing) {
                        let label_wide = ww(label);
                        let mut ink: RECT = zeroed();
                        DrawTextW(
                            dc,
                            label_wide.as_ptr(),
                            (label_wide.len() - 1) as i32,
                            &mut ink,
                            DT_CALCRECT | DT_NOPREFIX | DT_SINGLELINE,
                        );
                        assert!(
                            ink.right - ink.left + c.n(4) <= c.n(STEP_TEXT_WIDTH),
                            "Step {label:?} clipped at scale {s}"
                        );
                    }
                }
                SelectObject(dc, old);
                DeleteObject(font);
            }
            DeleteDC(dc);
        }
    }

    #[test]
    fn real_page_transition_eases_but_reduced_motion_is_immediate() {
        let at = |n| page_fraction(Duration::from_millis(n), true);
        assert_eq!((at(0), at(110), at(220), at(500)), (0., 0.5, 1., 1.));
        assert!(0. < at(40) && at(40) < at(100) && at(100) < at(140) && at(140) < 1.);
        assert_eq!(page_fraction(Duration::ZERO, false), 1.);
    }

    #[test]
    fn removing_from_setup_does_not_use_the_retained_install_payload() {
        assert_eq!(action_package(true, Some("retained for Back")), None);
        assert_eq!(
            action_package(false, Some("update payload")),
            Some("update payload")
        );
    }

    #[test]
    fn review_scrollbar_is_kept_when_any_wrapped_line_would_be_hidden() {
        assert!(!review_overflows(2, 18, 100));
        assert!(!review_overflows(5, 20, 100));
        assert!(review_overflows(6, 20, 100));
        assert!(review_overflows(31, 15, 72));
    }
}

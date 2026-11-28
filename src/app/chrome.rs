use super::*;
use egui::{Align, Align2, Layout, Pos2, Rect, Sense, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, collections::BTreeSet, ffi::c_void, ptr::null_mut, sync::OnceLock};
use windows_sys::Win32::{
    Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{
        DefWindowProcW, EnumThreadWindows, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect,
        GetWindowTextW, IsIconic, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongPtrW,
        WM_DWMCOLORIZATIONCOLORCHANGED, WM_DWMCOMPOSITIONCHANGED, WM_ERASEBKGND, WM_EXITSIZEMOVE,
        WM_NCACTIVATE, WM_NCDESTROY, WM_NCPAINT, WM_SIZING, WM_THEMECHANGED, WS_EX_LAYERED,
    },
};

pub(super) fn show(ctx: &egui::Context, frame: &eframe::Frame) {
    let (maximized, fullscreen) = ctx.input(|i| {
        let v = i.viewport();
        (v.maximized.unwrap_or(false), v.fullscreen.unwrap_or(false))
    });
    title_bar(
        ctx,
        maximized,
        fullscreen,
        "FACTORY SERVER",
        "Close SatisHost",
    );
    if let Ok(handle) = frame.window_handle()
        && let RawWindowHandle::Win32(raw) = handle.as_raw()
    {
        chrome_window(ctx, raw.hwnd.get() as HWND, maximized || fullscreen);
    }
}

// Immediate child viewports have their own HWND; only policy for that window
// is installed here. eframe's Frame handle is only available on the root pass.
pub(super) fn quick(ctx: &egui::Context, opacity: Option<f32>) -> bool {
    let (maximized, fullscreen) = ctx.input(|i| {
        (
            i.viewport().maximized.unwrap_or(false),
            i.viewport().fullscreen.unwrap_or(false),
        )
    });
    title_bar(
        ctx,
        maximized,
        fullscreen,
        "QUICK START",
        "Close Quick Start",
    );
    if let Some(hwnd) = quick_window_handle() {
        chrome_window(ctx, hwnd, maximized || fullscreen);
        return quick_fade(ctx, hwnd, opacity);
    }
    false
}

fn quick_fade(ctx: &egui::Context, hwnd: HWND, opacity: Option<f32>) -> bool {
    const LAYERED: isize = WS_EX_LAYERED as isize;
    let key = egui::Id::new(("quick-departure-window", ctx.viewport_id()));
    let own_layer = ctx.data(|d| d.get_temp::<usize>(key)) == Some(hwnd as usize);
    if opacity.is_none() && !own_layer {
        return false;
    }
    // The HWND was found on this UI thread with the exact child viewport title.
    // Preserve unrelated extended flags and never touch the dashboard window.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    if let Some(opacity) = opacity {
        if !own_layer && style & LAYERED != 0 {
            // An already layered window belongs to a different policy (e.g.
            // mouse pass-through); fall back to the in-app fade, don't alter it.
            return false;
        }
        if style & LAYERED == 0 {
            unsafe {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | LAYERED);
            }
        }
        let alpha = (opacity.clamp(0., 1.) * 255.).round() as u8;
        if unsafe { SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA) } != 0 {
            ctx.data_mut(|d| d.insert_temp(key, hwnd as usize));
            return true;
        }
    }
    // A reused child viewport, or failure during animation, must be opaque.
    // A normally completed fade destroys the layer with its own native HWND.
    if own_layer || style & LAYERED == 0 {
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            if current & LAYERED != 0 {
                SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, current & !LAYERED);
            }
        }
        ctx.data_mut(|d| d.remove::<usize>(key));
    }
    false
}

fn title_bar(
    ctx: &egui::Context,
    maximized: bool,
    fullscreen: bool,
    subtitle: &str,
    close_text: &str,
) {
    resize_edges(ctx, maximized || fullscreen);
    egui::TopBottomPanel::top("window-chrome")
        .exact_height(49.0)
        .frame(
            Frame::new()
                .fill(RAIL)
                .inner_margin(Margin::symmetric(10, 5)),
        )
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if control(ui, close_text, Control::Close).clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    if control(
                        ui,
                        if maximized {
                            "Restore down"
                        } else {
                            "Maximize"
                        },
                        if maximized {
                            Control::Restore
                        } else {
                            Control::Maximize
                        },
                    )
                    .clicked()
                    {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    }
                    if control(ui, "Minimize", Control::Minimize).clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                    let (rect, drag) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width().max(0.0), 32.0),
                        Sense::click_and_drag(),
                    );
                    if drag.double_clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                    } else if drag.drag_started() {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    let size = rect.width();
                    if size > 106.0 {
                        let origin = rect.left_center() + egui::vec2(7.0, 0.0);
                        let painter = ui.painter_at(rect);
                        let badge = Rect::from_center_size(
                            origin + egui::vec2(10.0, 0.0),
                            Vec2::splat(24.0),
                        );
                        if let Some(icon) = title_icon(ctx) {
                            painter.image(
                                icon.id(),
                                badge,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }
                        painter.text(
                            origin + egui::vec2(31.0, 0.0),
                            Align2::LEFT_CENTER,
                            "SatisHost",
                            FontId::new(16.0, heading_font()),
                            TEXT,
                        );
                        if size > 260.0 {
                            painter.text(
                                origin + egui::vec2(112.0, 0.0),
                                Align2::LEFT_CENTER,
                                subtitle,
                                FontId::proportional(10.5),
                                MUTED,
                            );
                        }
                    }
                });
            });
        });
}

fn title_icon(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let key = egui::Id::new("satishost-title-icon");
    if let Some(texture) = ctx.data(|data| data.get_temp::<egui::TextureHandle>(key)) {
        return Some(texture);
    }
    let icon = super::tray::icon_data()?;
    let texture = ctx.load_texture(
        "SatisHost icon",
        egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        ),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|data| data.insert_temp(key, texture.clone()));
    Some(texture)
}

#[derive(Clone, Copy)]
enum Control {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn control(ui: &mut egui::Ui, label: &str, kind: Control) -> egui::Response {
    let (r, res) = ui.allocate_exact_size(egui::vec2(33.0, 30.0), Sense::click());
    res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let amount = eased(
        ui.ctx(),
        res.id.with("chrome-hover"),
        res.hovered() || res.has_focus(),
    );
    let press = eased(
        ui.ctx(),
        res.id.with("chrome-press"),
        res.is_pointer_button_down_on(),
    );
    let close = matches!(kind, Control::Close);
    let fill = RAIL
        .lerp_to_gamma(
            if close {
                Color32::from_rgb(170, 58, 51)
            } else {
                STEEL
            },
            amount,
        )
        .lerp_to_gamma(if close { RED } else { BLUE }, press * 0.22);
    ui.painter().rect_filled(r, 8.0, fill);
    let c = r.center();
    let ink = MUTED.lerp_to_gamma(TEXT, amount);
    let line = |a: (f32, f32), b: (f32, f32)| {
        ui.painter().line_segment(
            [c + egui::vec2(a.0, a.1), c + egui::vec2(b.0, b.1)],
            Stroke::new(1.35_f32, ink),
        );
    };
    match kind {
        Control::Minimize => line((-5., 2.), (5., 2.)),
        Control::Close => {
            line((-4., -4.), (4., 4.));
            line((4., -4.), (-4., 4.));
        }
        Control::Maximize => {
            line((-4., -4.), (4., -4.));
            line((4., -4.), (4., 4.));
            line((4., 4.), (-4., 4.));
            line((-4., 4.), (-4., -4.));
        }
        Control::Restore => {
            line((-4., -2.), (2., -2.));
            line((2., -2.), (2., 4.));
            line((2., 4.), (-4., 4.));
            line((-4., 4.), (-4., -2.));
            line((-2., -4.), (4., -4.));
            line((4., -4.), (4., 2.));
        }
    }
    res.on_hover_text(label)
}

// Logical points, so the drag target follows Windows display scaling. Give
// bottom resize its own strip instead of stealing clicks from the Details button.
const BOTTOM_GRIP: f32 = 16.0;
const BOTTOM_CORNER: f32 = 30.0;
const OTHER_EDGE: f32 = 5.0;

fn edge_at(bounds: Rect, pos: Pos2) -> Option<(egui::ResizeDirection, egui::CursorIcon)> {
    use egui::{CursorIcon as C, ResizeDirection as R};
    if !bounds.contains(pos) {
        return None;
    }
    let bottom = pos.y >= bounds.bottom() - BOTTOM_GRIP;
    let side = if bottom { BOTTOM_CORNER } else { OTHER_EDGE };
    let h = if pos.x <= bounds.left() + side {
        -1
    } else if pos.x >= bounds.right() - side {
        1
    } else {
        0
    };
    let v = if pos.y <= bounds.top() + OTHER_EDGE {
        -1
    } else if bottom {
        1
    } else {
        0
    };
    Some(match (h, v) {
        (-1, -1) => (R::NorthWest, C::ResizeNwSe),
        (1, 1) => (R::SouthEast, C::ResizeNwSe),
        (1, -1) => (R::NorthEast, C::ResizeNeSw),
        (-1, 1) => (R::SouthWest, C::ResizeNeSw),
        (-1, 0) => (R::West, C::ResizeHorizontal),
        (1, 0) => (R::East, C::ResizeHorizontal),
        (0, -1) => (R::North, C::ResizeVertical),
        (0, 1) => (R::South, C::ResizeVertical),
        _ => return None,
    })
}

fn resize_edges(ctx: &egui::Context, skip: bool) {
    if skip {
        return;
    }
    egui::TopBottomPanel::bottom("window-resize-grip")
        .exact_height(BOTTOM_GRIP)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().fill(RAIL))
        .show(ctx, |ui| {
            let rect = ui.max_rect();
            ui.painter().rect_filled(
                Rect::from_center_size(rect.center(), egui::vec2(32.0, 2.5)),
                2.0,
                RAIL.lerp_to_gamma(MUTED, 0.42),
            );
        });
    let (pos, pressed) = ctx.input(|i| (i.pointer.hover_pos(), i.pointer.primary_pressed()));
    if let Some((direction, cursor)) = pos.and_then(|p| edge_at(ctx.screen_rect(), p)) {
        ctx.set_cursor_icon(cursor);
        if pressed {
            // Arm before the native size loop; let the current OpenGL paint
            // cover the full client area instead of exposing a stale region.
            let id = resize_armed_id(ctx);
            ctx.data_mut(|data| data.insert_temp(id, true));
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}

#[cfg(test)]
mod resize_tests {
    use super::*;
    use egui::ResizeDirection as R;

    #[test]
    fn bottom_band_and_corners_do_not_capture_footer_at_different_scales() {
        // Feed physical mouse offsets back through the same points-per-pixel
        // conversion the renderer uses. Check both compact and desktop widths.
        for (w, h) in [(640.0, 450.0), (1220.0, 800.0)] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let bounds = Rect::from_min_size(Pos2::ZERO, egui::vec2(w, h));
                let hit = |x_px: f32, from_bottom_px: f32| {
                    edge_at(bounds, Pos2::new(x_px / scale, h - from_bottom_px / scale))
                        .map(|p| p.0)
                };
                assert_eq!(hit(w * scale / 2.0, 15.0 * scale), Some(R::South));
                assert_eq!(hit(24.0 * scale, 12.0 * scale), Some(R::SouthWest));
                assert_eq!(hit((w - 24.0) * scale, 12.0 * scale), Some(R::SouthEast));
                assert_eq!(hit((w - 24.0) * scale, 18.0 * scale), None);
                assert_eq!(hit(w * scale / 2.0, -1.0), None);
            }
        }
    }

    #[test]
    fn bottom_strip_reserves_its_exact_hit_area_only_in_windowed_mode() {
        for (skip, expected) in [(false, BOTTOM_GRIP), (true, 0.0)] {
            let ctx = egui::Context::default();
            let _ = ctx.run(Default::default(), |ctx| {
                let bottom = ctx.available_rect().bottom();
                resize_edges(ctx, skip);
                assert_eq!(bottom - ctx.available_rect().bottom(), expected);
            });
        }
    }
}

#[link(name = "gdi32")]
unsafe extern "system" {
    #[link_name = "CreateRoundRectRgn"]
    fn create_round_region(
        x: i32,
        y: i32,
        right: i32,
        bottom: i32,
        width: i32,
        height: i32,
    ) -> *mut c_void;
    #[link_name = "DeleteObject"]
    fn delete_region(region: *mut c_void) -> i32;
}
#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "SetWindowRgn"]
    fn set_window_region(window: HWND, region: *mut c_void, redraw: BOOL) -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    #[link_name = "DwmSetWindowAttribute"]
    fn set_dwm_attribute(
        window: *mut c_void,
        attribute: u32,
        value: *const c_void,
        size: u32,
    ) -> i32;
}

const CHROME_SUBCLASS: usize = 0x5348_4348; // SHCH
const DWMWA_NCRENDERING_POLICY: u32 = 2;
const DWMNCRP_DISABLED: u32 = 1;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_COLOR_NONE: u32 = 0xffff_fffe;

pub(super) fn apply_compositor_frame(hwnd: HWND) {
    // Non-client rendering is disabled only for this custom-painted window;
    // this does not turn off desktop composition. BorderColor explicitly opts
    // out of the Windows 11 focus/accent outline, independent of system theme.
    // Windows 10 does not support BorderColor and will ignore that second call.
    for (attribute, value) in [
        (DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED),
        (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE),
    ] {
        unsafe {
            set_dwm_attribute(
                hwnd,
                attribute,
                (&value as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum NonClient {
    Pass,
    SuppressPaint,
    RendererOwnsBackground,
    SizeDrag,
    EndSizeDrag,
    Activation,
    Refresh,
    Destroy,
}

fn non_client(message: u32, iconic: bool) -> NonClient {
    match message {
        WM_NCPAINT if !iconic => NonClient::SuppressPaint,
        WM_ERASEBKGND if !iconic => NonClient::RendererOwnsBackground,
        WM_SIZING => NonClient::SizeDrag,
        WM_EXITSIZEMOVE => NonClient::EndSizeDrag,
        WM_NCACTIVATE if !iconic => NonClient::Activation,
        WM_THEMECHANGED | WM_DWMCOMPOSITIONCHANGED | WM_DWMCOLORIZATIONCOLORCHANGED => {
            NonClient::Refresh
        }
        WM_NCDESTROY => NonClient::Destroy,
        _ => NonClient::Pass,
    }
}

type SubclassProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM, usize, usize) -> LRESULT;
type SetSubclass = unsafe extern "system" fn(HWND, SubclassProc, usize, usize) -> BOOL;
type RemoveSubclass = unsafe extern "system" fn(HWND, SubclassProc, usize) -> BOOL;
type DefSubclass = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

struct SubclassApi {
    set: SetSubclass,
    remove: RemoveSubclass,
    next: DefSubclass,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "LoadLibraryExW"]
    fn load_library_ex(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    #[link_name = "GetProcAddress"]
    fn get_proc_address(
        module: *mut c_void,
        symbol: *const u8,
    ) -> Option<unsafe extern "system" fn() -> isize>;
}

static SUBCLASS_API: OnceLock<Option<SubclassApi>> = OnceLock::new();

fn subclass_api() -> Option<&'static SubclassApi> {
    SUBCLASS_API
        .get_or_init(|| {
            const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
            // Common Controls exports differ by Windows activation context.
            // Do not require them during process loading. Restrict to System32
            // and keep the module alive for all registered callbacks.
            let module = unsafe {
                load_library_ex(
                    windows_sys::w!("comctl32.dll"),
                    null_mut(),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            if module.is_null() {
                return None;
            }
            let set = unsafe { get_proc_address(module, c"SetWindowSubclass".as_ptr().cast()) }?;
            let remove =
                unsafe { get_proc_address(module, c"RemoveWindowSubclass".as_ptr().cast()) }?;
            let next = unsafe { get_proc_address(module, c"DefSubclassProc".as_ptr().cast()) }?;
            Some(SubclassApi {
                set: unsafe { std::mem::transmute::<_, SetSubclass>(set) },
                remove: unsafe { std::mem::transmute::<_, RemoveSubclass>(remove) },
                next: unsafe { std::mem::transmute::<_, DefSubclass>(next) },
            })
        })
        .as_ref()
}

thread_local! {
    // WM_SIZING is sent only for edge resize, unlike WM_ENTERSIZEMOVE
    // which also starts an ordinary caption move. Keep HWNDs separate.
    static NATIVE_SIZING: RefCell<BTreeSet<usize>> = const { RefCell::new(BTreeSet::new()) };
}

fn end_native_sizing(hwnd: HWND) {
    NATIVE_SIZING.with_borrow_mut(|sizing| sizing.remove(&(hwnd as usize)));
}

unsafe extern "system" fn chrome_subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _reference: usize,
) -> LRESULT {
    let Some(api) = SUBCLASS_API.get().and_then(Option::as_ref) else {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    };
    let iconic = matches!(message, WM_NCPAINT | WM_NCACTIVATE | WM_ERASEBKGND)
        && unsafe { IsIconic(hwnd) } != 0;
    match non_client(message, iconic) {
        NonClient::SuppressPaint => 0,
        // The opaque GPU pass owns background paint. Don't erase the previous
        // frame between Windows moving the boundary and the new GPU swap.
        NonClient::RendererOwnsBackground => 1,
        NonClient::SizeDrag => {
            NATIVE_SIZING.with_borrow_mut(|sizing| sizing.insert(hwnd as usize));
            unsafe { (api.next)(hwnd, message, wparam, lparam) }
        }
        NonClient::EndSizeDrag => {
            end_native_sizing(hwnd);
            unsafe { (api.next)(hwnd, message, wparam, lparam) }
        }
        NonClient::Activation => {
            apply_compositor_frame(hwnd);
            // -1 is the documented DefWindowProc opt-out from repainting the
            // non-client area on activation. Still go through winit (and any
            // tray subclass) so that keyboard focus and Alt+Tab are preserved.
            unsafe { (api.next)(hwnd, message, wparam, -1) }
        }
        NonClient::Refresh => {
            let result = unsafe { (api.next)(hwnd, message, wparam, lparam) };
            apply_compositor_frame(hwnd);
            result
        }
        NonClient::Destroy => {
            end_native_sizing(hwnd);
            unsafe { (api.remove)(hwnd, chrome_subclass, id) };
            unsafe { (api.next)(hwnd, message, wparam, lparam) }
        }
        NonClient::Pass => unsafe { (api.next)(hwnd, message, wparam, lparam) },
    }
}

fn install_chrome(hwnd: HWND) -> bool {
    // Both the root and Quick Start call this on their owning UI thread.
    subclass_api()
        .is_some_and(|api| unsafe { (api.set)(hwnd, chrome_subclass, CHROME_SUBCLASS, 0) != 0 })
}

fn quick_window_handle() -> Option<HWND> {
    // There is no eframe Frame/RawWindowHandle in an immediate viewport
    // callback. The root passes a different title, and winit runs this child
    // on the same thread. Only enumerate this thread, never foreign windows.
    const TITLE: &str = "SatisHost | Quick Start"; // quick_window.rs
    unsafe extern "system" fn find(hwnd: HWND, result: LPARAM) -> BOOL {
        let mut buf = [0u16; 80];
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if n > 0 && TITLE.encode_utf16().eq(buf[..n as usize].iter().copied()) {
            unsafe { *(result as *mut HWND) = hwnd };
            0
        } else {
            1
        }
    }
    let mut hwnd: HWND = null_mut();
    unsafe {
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(find),
            (&mut hwnd as *mut HWND) as LPARAM,
        );
    }
    (!hwnd.is_null()).then_some(hwnd)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Corners {
    Flat,
    Round {
        width: i32,
        height: i32,
        diameter: i32,
    },
}

impl Corners {
    fn for_window(flat: bool, width: i32, height: i32, scale: f32) -> Option<Self> {
        if flat {
            Some(Self::Flat)
        } else if width > 0 && height > 0 {
            let diameter = (20.0 * scale).round() as i32;
            Some(Self::Round {
                width,
                height,
                diameter: diameter.clamp(1, width.min(height)),
            })
        } else {
            None
        }
    }

    fn apply(self, hwnd: HWND) -> bool {
        // Called inside eframe's paint cycle. A synchronous native redraw
        // here would compete with the resized surface and briefly expose it.
        match self {
            Self::Flat => unsafe { set_window_region(hwnd, null_mut(), 0) != 0 },
            Self::Round {
                width,
                height,
                diameter,
            } => {
                let region =
                    unsafe { create_round_region(0, 0, width, height, diameter, diameter) };
                if region.is_null() {
                    return false;
                }
                // Only a successful SetWindowRgn transfers ownership to Windows.
                if unsafe { set_window_region(hwnd, region, 0) } != 0 {
                    true
                } else {
                    unsafe { delete_region(region) };
                    false
                }
            }
        }
    }
}

const RESIZE_SETTLE_SECS: f64 = 0.085;

fn resize_armed_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::new(("native-resize-armed", ctx.viewport_id()))
}

#[derive(Clone, Copy, Default)]
struct ResizeSettling {
    bounds: Option<(i32, i32)>,
    deadline: f64,
}

impl ResizeSettling {
    fn update(&mut self, size: (i32, i32), time: f64, armed: bool, native_drag: bool) -> bool {
        if armed || native_drag || self.bounds.is_some_and(|previous| previous != size) {
            self.deadline = time + RESIZE_SETTLE_SECS;
        }
        self.bounds = Some(size);
        native_drag || time < self.deadline
    }
}

#[derive(Clone, Copy)]
struct FrameState {
    hwnd: usize,
    focused: bool,
    subclassed: bool,
    corners: Option<Corners>,
    resize: ResizeSettling,
}

fn chrome_window(ctx: &egui::Context, hwnd: HWND, flat: bool) {
    let id = egui::Id::new(("native-corner-state", ctx.viewport_id()));
    let focused = ctx.input(|i| i.viewport().focused.unwrap_or(i.focused));
    let previous = ctx
        .data(|d| d.get_temp::<FrameState>(id))
        .filter(|state| state.hwnd == hwnd as usize);
    let mut state = previous.unwrap_or_else(|| {
        let subclassed = install_chrome(hwnd);
        apply_compositor_frame(hwnd);
        FrameState {
            hwnd: hwnd as usize,
            focused,
            subclassed,
            corners: None,
            resize: ResizeSettling::default(),
        }
    });
    if !state.subclassed && state.focused != focused {
        // Legacy Common Controls may not expose subclass helpers. Reapply
        // the compositor policy on activation without blocking app startup.
        apply_compositor_frame(hwnd);
    }
    state.focused = focused;

    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // Ignore surrogate iconic bounds. Rounded geometry uses monitor DPI.
    if unsafe { IsIconic(hwnd) == 0 && GetWindowRect(hwnd, &mut rect) != 0 } {
        let (scale, time) = ctx.input(|i| {
            (
                i.viewport()
                    .native_pixels_per_point
                    .unwrap_or(i.pixels_per_point),
                i.time,
            )
        });
        let armed_id = resize_armed_id(ctx);
        let armed = ctx.data_mut(|d| d.remove_temp::<bool>(armed_id).unwrap_or(false));
        let native_drag = NATIVE_SIZING.with_borrow(|sizing| sizing.contains(&(hwnd as usize)));
        let size = (rect.right - rect.left, rect.bottom - rect.top);
        let resizing = state.resize.update(size, time, armed, native_drag);
        if resizing && !flat {
            ctx.request_repaint_after(Duration::from_secs_f64(
                (state.resize.deadline - time).max(0.001),
            ));
        }
        // A drag may last hundreds of WM_SIZE messages. Clear the old region
        // once, keep that flat region throughout, then restore DPI rounding
        // only after the last resize. Moving alone never clears the corners.
        if let Some(corners) = Corners::for_window(flat || resizing, size.0, size.1, scale)
            && state.corners != Some(corners)
            && corners.apply(hwnd)
        {
            state.corners = Some(corners);
        }
    }
    ctx.data_mut(|d| d.insert_temp(id, state));
}

#[cfg(test)]
mod native_frame_tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WM_CLOSE, WM_NCCALCSIZE, WM_NCHITTEST, WM_SETFOCUS,
    };

    #[test]
    fn native_quick_departure_fades_only_the_child_and_reused_hwnd_is_opaque() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetLayeredWindowAttributes, WS_POPUP,
        };
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }
        let hidden = || {
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    windows_sys::w!("STATIC"),
                    windows_sys::w!("SatisHost compositor opacity test"),
                    WS_POPUP,
                    0,
                    0,
                    80,
                    80,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            assert!(!hwnd.is_null(), "create hidden Win32 test surface");
            Window(hwnd)
        };
        let dashboard = hidden();
        let child = hidden();
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            let style = |hwnd| unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
            let original = style(child.0);
            let original_dashboard = style(dashboard.0);
            for opacity in [1., 0.72, 0.38, 0.] {
                assert!(quick_fade(ctx, child.0, Some(opacity)));
                let mut alpha = 255;
                let mut flags = 0;
                assert!(unsafe {
                    GetLayeredWindowAttributes(child.0, null_mut(), &mut alpha, &mut flags)
                } != 0);
                assert_eq!(alpha, (opacity * 255.).round() as u8);
                assert_eq!(flags, LWA_ALPHA);
                assert_eq!(style(dashboard.0), original_dashboard);
            }
            assert!(!quick_fade(ctx, child.0, None));
            assert_eq!(style(child.0), original);
        });
    }

    #[test]
    fn custom_outline_is_suppressed_without_eating_focus_or_native_resize() {
        assert_eq!(non_client(WM_NCACTIVATE, false), NonClient::Activation);
        assert_eq!(non_client(WM_NCPAINT, false), NonClient::SuppressPaint);
        assert_eq!(non_client(WM_NCACTIVATE, true), NonClient::Pass);
        assert_eq!(non_client(WM_NCPAINT, true), NonClient::Pass);
        assert_eq!(non_client(WM_ERASEBKGND, true), NonClient::Pass);
        assert_eq!(
            non_client(WM_ERASEBKGND, false),
            NonClient::RendererOwnsBackground
        );
        assert_eq!(non_client(WM_SIZING, false), NonClient::SizeDrag);
        assert_eq!(non_client(WM_EXITSIZEMOVE, false), NonClient::EndSizeDrag);
        for msg in [WM_SETFOCUS, WM_NCHITTEST, WM_NCCALCSIZE, WM_CLOSE] {
            assert_eq!(non_client(msg, false), NonClient::Pass);
        }
        for msg in [
            WM_THEMECHANGED,
            WM_DWMCOMPOSITIONCHANGED,
            WM_DWMCOLORIZATIONCOLORCHANGED,
        ] {
            assert_eq!(non_client(msg, false), NonClient::Refresh);
        }
        assert_eq!(non_client(WM_NCDESTROY, false), NonClient::Destroy);
    }

    #[test]
    fn resizes_keep_one_flat_region_until_geometry_stops_changing() {
        let mut state = ResizeSettling::default();
        assert!(!state.update((900, 600), 0., false, false));
        assert!(!state.update((900, 600), 0.2, false, false)); // Moving.
        assert!(state.update((900, 600), 0.3, true, false)); // Edge press.
        assert!(state.update((960, 640), 0.4, false, true)); // Native WM_SIZING.
        assert!(state.update((960, 640), 2., false, true)); // Holding still.
        assert!(state.update((970, 650), 2.02, false, false)); // Final geometry.
        assert!(!state.update((970, 650), 2.12, false, false));

        // The no-subclass fallback, used on older Common Controls builds.
        assert!(state.update((980, 660), 3., false, false));
        assert!(state.update((990, 670), 3.04, false, false));
        assert!(state.update((990, 670), 3.08, false, false));
        assert!(!state.update((990, 670), 3.14, false, false));
    }

    #[test]
    fn maximized_geometry_stays_flat_and_windowed_diameter_matches_dpi() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let (width, height) = (900, 600);
            let expected = Corners::Round {
                width,
                height,
                diameter: (20.0_f32 * scale).round() as i32,
            };
            assert_eq!(
                Corners::for_window(false, width, height, scale),
                Some(expected)
            );
            assert_eq!(
                Corners::for_window(true, width, height, scale),
                Some(Corners::Flat)
            );
        }
        assert_eq!(Corners::for_window(false, 0, 0, 1.0), None);
        assert_eq!(
            Corners::for_window(false, 1, 1, 2.0),
            Some(Corners::Round {
                width: 1,
                height: 1,
                diameter: 1
            })
        );
    }
}

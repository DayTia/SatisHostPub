use eframe::{CreationContext, egui};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::Cell,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    ptr::{null, null_mut},
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        CLEARTYPE_QUALITY, CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DC_BRUSH,
        DEFAULT_CHARSET, DEFAULT_GUI_FONT, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE,
        DT_VCENTER, DeleteObject, DrawTextW, FillRect, GetMonitorInfoW, GetStockObject,
        MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, SelectObject, SetBkMode,
        SetDCBrushColor, SetTextColor, SetWindowRgn, TRANSPARENT,
    },
    UI::{
        Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_SELECTED, ODT_LISTBOX},
        HiDpi::GetDpiForWindow,
        Shell::{
            DefSubclassProc, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
            NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
            NOTIFYICONIDENTIFIER, RemoveWindowSubclass, SetWindowSubclass, Shell_NotifyIconGetRect,
            Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            CreateIconFromResourceEx, CreateWindowExW, DestroyIcon, DestroyWindow, EnumWindows,
            GWL_STYLE, GWLP_HINSTANCE, GetCursorPos, GetPropW, GetWindowLongPtrW, HICON,
            HWND_TOPMOST, IsIconic, LB_ADDSTRING, LB_GETCURSEL, LB_ITEMFROMPOINT, LB_SETCURSEL,
            LB_SETITEMHEIGHT, LBS_HASSTRINGS, LBS_NOINTEGRALHEIGHT, LBS_OWNERDRAWFIXED,
            PostMessageW, RegisterWindowMessageW, RemovePropW, STYLESTRUCT, SW_HIDE, SW_RESTORE,
            SW_SHOW, SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow, SetPropW, SetWindowPos,
            ShowWindow, WINDOWPOS, WM_ACTIVATE, WM_APP, WM_CANCELMODE, WM_CLOSE, WM_CONTEXTMENU,
            WM_CTLCOLORLISTBOX, WM_DRAWITEM, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS,
            WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MEASUREITEM, WM_MOUSEMOVE, WM_NCDESTROY,
            WM_RBUTTONDOWN, WM_RBUTTONUP, WM_STYLECHANGING, WM_WINDOWPOSCHANGING, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
        },
    },
};

const ICON: &[u8] = include_bytes!("../../packaging/setup/resources/app.ico");
const CALLBACK: u32 = WM_APP + 104;
const ICON_ID: u32 = 101;
const MENU_CHOSEN: u32 = WM_APP + 105;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

pub(super) fn icon_data() -> Option<egui::IconData> {
    static DECODED: OnceLock<Option<egui::IconData>> = OnceLock::new();
    DECODED
        .get_or_init(|| {
            let rgba = image::load_from_memory_with_format(ICON, image::ImageFormat::Ico)
                .ok()?
                .into_rgba8();
            let (width, height) = rgba.dimensions();
            Some(egui::IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            })
        })
        .clone()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn instance_property(data: &Path) -> Vec<u16> {
    let full = data.canonicalize().unwrap_or_else(|_| data.to_path_buf());
    let text = full.as_os_str().to_string_lossy().replace('/', "\\");
    let mut h = DefaultHasher::new();
    text.strip_prefix(r"\\?\")
        .unwrap_or(&text)
        .to_lowercase()
        .hash(&mut h);
    wide(&format!("SatisHost.Manager.Window.{:016x}", h.finish()))
}

fn restore_message() -> u32 {
    unsafe { RegisterWindowMessageW(wide("SatisHost.Manager.Restore.v1").as_ptr()) }
}

pub(super) fn restore_existing(data: &Path) -> bool {
    struct Search {
        property: Vec<u16>,
        hwnd: HWND,
    }
    unsafe extern "system" fn find(hwnd: HWND, param: LPARAM) -> BOOL {
        let state = unsafe { &mut *(param as *mut Search) };
        if unsafe { GetPropW(hwnd, state.property.as_ptr()) }.is_null() {
            1
        } else {
            state.hwnd = hwnd;
            0
        }
    }
    let mut state = Search {
        property: instance_property(data),
        hwnd: null_mut(),
    };
    let message = restore_message();
    if message == 0 {
        return false;
    }
    unsafe {
        EnumWindows(Some(find), (&mut state as *mut Search) as LPARAM);
        !state.hwnd.is_null() && PostMessageW(state.hwnd, message, 0, 0) != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Request {
    Show,
    Logs,
    Settings,
    Exit,
}

struct State {
    hwnd: HWND,
    icon: HICON,
    property: Vec<u16>,
    explorer: u32,
    restore: u32,
    ctx: egui::Context,
    request: Cell<Option<Request>>,
    added: Cell<bool>,
    hidden: Cell<bool>,
    popup: Cell<HWND>,
    pressed_row: Cell<Option<usize>>,
    version4: Cell<bool>,
}

pub(super) struct Tray {
    state: Box<State>,
}

impl Tray {
    pub(super) fn new(cc: &CreationContext<'_>, data: &Path, hidden: bool) -> Option<Self> {
        let RawWindowHandle::Win32(handle) = cc.window_handle().ok()?.as_raw() else {
            return None;
        };
        let hwnd = handle.hwnd.get() as HWND;
        let icon = native_icon()?;
        let state = Box::new(State {
            hwnd,
            icon,
            property: instance_property(data),
            explorer: unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) },
            restore: restore_message(),
            ctx: cc.egui_ctx.clone(),
            request: Cell::new(None),
            added: Cell::new(false),
            hidden: Cell::new(hidden),
            popup: Cell::new(null_mut()),
            pressed_row: Cell::new(None),
            version4: Cell::new(false),
        });
        let subclassed = unsafe {
            SetWindowSubclass(
                hwnd,
                Some(callback),
                ICON_ID as usize,
                &*state as *const State as usize,
            ) != 0
        };
        if !subclassed {
            unsafe { DestroyIcon(icon) };
            return None;
        }
        let tray = Self { state };
        if !tray.state.add_icon() {
            return None;
        }
        unsafe { SetPropW(hwnd, tray.state.property.as_ptr(), 1usize as _) };
        Some(tray)
    }

    pub(super) fn available(&self) -> bool {
        self.state.added.get()
    }

    pub(super) fn hide(&self) -> bool {
        if !self.state.added.get() {
            return false;
        }
        self.state.hidden.set(true);
        unsafe { ShowWindow(self.state.hwnd, SW_HIDE) };
        true
    }

    pub(super) fn is_hidden(&self) -> bool {
        self.state.hidden.get()
    }

    pub(super) fn take_request(&self) -> Option<Request> {
        self.state.request.take()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let state = &self.state;
        unsafe {
            if !state.popup.get().is_null() {
                DestroyWindow(state.popup.get());
            }
            RemovePropW(state.hwnd, state.property.as_ptr());
            RemoveWindowSubclass(state.hwnd, Some(callback), ICON_ID as usize);
            if state.added.get() {
                Shell_NotifyIconW(NIM_DELETE, &state.icon_data());
            }
            DestroyIcon(state.icon);
        }
    }
}

impl State {
    fn icon_data(&self) -> NOTIFYICONDATAW {
        let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.hwnd;
        data.uID = ICON_ID;
        data
    }

    fn add_icon(&self) -> bool {
        let mut data = self.icon_data();
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = CALLBACK;
        data.hIcon = self.icon;
        let name = wide("SatisHost");
        data.szTip[..name.len()].copy_from_slice(&name);
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) != 0 };
        self.added.set(added);
        if added {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            self.version4
                .set(unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) } != 0);
        }
        added
    }

    fn request(&self, value: Request) {
        self.request.set(Some(value));
        // Native visibility wakes even a fully hidden winit window, which may
        // not be drawing. The egui request then delivers the optional dialog.
        self.hidden.set(false);
        unsafe {
            ShowWindow(
                self.hwnd,
                if IsIconic(self.hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            SetForegroundWindow(self.hwnd);
        }
        self.ctx.request_repaint();
    }

    fn menu(&self, anchor: Option<POINT>) {
        if !self.popup.get().is_null() {
            unsafe { DestroyWindow(self.popup.get()) };
            return;
        }
        // A native list box keeps real names, keyboard navigation and type-to-find
        // for accessibility. WS_POPUP has no OS menu/non-client border.
        unsafe {
            let point = anchor.unwrap_or_else(|| {
                let id = NOTIFYICONIDENTIFIER {
                    cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                    hWnd: self.hwnd,
                    uID: ICON_ID,
                    ..std::mem::zeroed()
                };
                let mut rect = std::mem::zeroed();
                if Shell_NotifyIconGetRect(&id, &mut rect) >= 0 {
                    return POINT {
                        x: rect.right,
                        y: rect.top,
                    };
                }
                let mut cursor = POINT { x: 0, y: 0 };
                GetCursorPos(&mut cursor);
                cursor
            });
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..std::mem::zeroed()
            };
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return;
            }
            let popup = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                wide("LISTBOX").as_ptr(),
                wide("SatisHost tray menu").as_ptr(),
                WS_POPUP | (LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT) as u32,
                point.x,
                point.y,
                1,
                1,
                self.hwnd,
                null_mut(),
                GetWindowLongPtrW(self.hwnd, GWLP_HINSTANCE) as _,
                null(),
            );
            if popup.is_null() {
                return;
            }
            self.pressed_row.set(None);
            self.popup.set(popup);
            if SetWindowSubclass(
                popup,
                Some(popup_callback),
                ICON_ID as usize,
                self as *const State as usize,
            ) == 0
            {
                self.popup.set(null_mut());
                DestroyWindow(popup);
                return;
            }
            super::chrome::apply_compositor_frame(popup);
            let width = pixels(popup, 246);
            let row = pixels(popup, 44);
            let height = row * MENU_ROWS.len() as i32;
            let x = place_axis(point.x, width, info.rcWork.left, info.rcWork.right);
            let y = place_axis(point.y, height, info.rcWork.top, info.rcWork.bottom);
            for (name, _) in MENU_ROWS {
                if SendMessageW(popup, LB_ADDSTRING, 0, wide(name).as_ptr() as LPARAM) < 0 {
                    DestroyWindow(popup);
                    return;
                }
            }
            SendMessageW(popup, LB_SETITEMHEIGHT, 0, row as LPARAM);
            SendMessageW(popup, LB_SETCURSEL, 0, 0);
            let radius = pixels(popup, 14);
            let clip = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius);
            if !clip.is_null() && SetWindowRgn(popup, clip, 0) == 0 {
                DeleteObject(clip);
            }
            SetWindowPos(popup, HWND_TOPMOST, x, y, width, height, SWP_SHOWWINDOW);
            SetForegroundWindow(popup);
        }
    }
}

unsafe extern "system" fn callback(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    reference: usize,
) -> LRESULT {
    let state = unsafe { &*(reference as *const State) };
    match message {
        CALLBACK => {
            match lparam as u32 & 0xffff {
                NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP => state.request(Request::Show),
                WM_CONTEXTMENU => {
                    let x = wparam as u16 as i16 as i32;
                    let y = (wparam >> 16) as u16 as i16 as i32;
                    let anchor =
                        (state.version4.get() && (x, y) != (-1, -1)).then_some(POINT { x, y });
                    state.menu(anchor);
                }
                WM_RBUTTONUP if !state.version4.get() => state.menu(None),
                _ => {}
            }
            0
        }
        MENU_CHOSEN => {
            if let Some((_, request)) = MENU_ROWS.get(wparam) {
                state.request(*request);
            }
            0
        }
        WM_CTLCOLORLISTBOX
            if lparam as HWND == state.popup.get() && !state.popup.get().is_null() =>
        unsafe {
            SetDCBrushColor(wparam as _, rgb(27, 28, 31));
            GetStockObject(DC_BRUSH) as LRESULT
        },
        WM_MEASUREITEM if lparam != 0 => {
            let item = unsafe { &mut *(lparam as *mut MEASUREITEMSTRUCT) };
            if item.CtlType == ODT_LISTBOX && item.CtlID == 0 {
                item.itemHeight = pixels(hwnd, 44) as u32;
                return 1;
            }
            unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
        }
        WM_DRAWITEM if lparam != 0 && !state.popup.get().is_null() => {
            let item = unsafe { &*(lparam as *const DRAWITEMSTRUCT) };
            if item.CtlType == ODT_LISTBOX
                && item.hwndItem == state.popup.get()
                && let Some((label, request)) = MENU_ROWS.get(item.itemID as usize)
            {
                paint_menu_row(item.hwndItem, item, label, *request);
                return 1;
            }
            unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
        }
        WM_STYLECHANGING if state.hidden.get() && wparam as i32 == GWL_STYLE && lparam != 0 => {
            // Winit also writes WS_VISIBLE directly after its ShowWindow call.
            let style = unsafe { &mut *(lparam as *mut STYLESTRUCT) };
            style.styleNew &= !WS_VISIBLE;
            unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
        }
        WM_WINDOWPOSCHANGING if state.hidden.get() && lparam != 0 => {
            // eframe 0.31 unconditionally shows its main window after the
            // first paint. Catch that show before it reaches the compositor.
            let position = unsafe { &mut *(lparam as *mut WINDOWPOS) };
            position.flags &= !SWP_SHOWWINDOW;
            unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
        }
        msg if msg != 0 && msg == state.explorer => {
            if !state.add_icon() && state.hidden.get() {
                state.request(Request::Show);
            }
            0
        }
        msg if msg != 0 && msg == state.restore => {
            state.request(Request::Show);
            0
        }
        _ => unsafe { DefSubclassProc(hwnd, message, wparam, lparam) },
    }
}

// Keep the popup on the clicked taskbar's monitor, including secondary
// displays with negative physical coordinates.
fn place_axis(at: i32, size: i32, lo: i32, hi: i32) -> i32 {
    let candidate = if at + size <= hi { at } else { at - size };
    candidate.clamp(lo, (hi - size).max(lo))
}

unsafe extern "system" fn popup_callback(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    reference: usize,
) -> LRESULT {
    let state = unsafe { &*(reference as *const State) };
    let selected = || unsafe {
        let result = SendMessageW(hwnd, LB_GETCURSEL, 0, 0);
        (0..MENU_ROWS.len() as isize)
            .contains(&result)
            .then_some(result as usize)
    };
    let row_under_cursor = || unsafe {
        let hit = SendMessageW(hwnd, LB_ITEMFROMPOINT, 0, lparam) as u32;
        ((hit >> 16) == 0 && (hit as usize) < MENU_ROWS.len()).then_some(hit as usize)
    };
    let choose = |row| unsafe {
        PostMessageW(state.hwnd, MENU_CHOSEN, row, 0);
        DestroyWindow(hwnd);
    };
    match message {
        WM_MOUSEMOVE | WM_LBUTTONDOWN => {
            let row = row_under_cursor();
            if message == WM_LBUTTONDOWN {
                state.pressed_row.set(row);
            }
            if let Some(row) = row
                && Some(row) != selected()
            {
                unsafe {
                    SendMessageW(hwnd, LB_SETCURSEL, row, 0);
                    windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, null(), 0)
                };
            }
            0
        }
        WM_LBUTTONUP => {
            if let Some(row) = state.pressed_row.take()
                && Some(row) == row_under_cursor()
            {
                choose(row);
            }
            0
        }
        WM_KEYDOWN if wparam == 0x0d || wparam == 0x20 => {
            if let Some(row) = selected() {
                choose(row);
            }
            0
        }
        WM_CLOSE | WM_CANCELMODE | WM_RBUTTONDOWN => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_KEYDOWN if wparam == 0x1b || wparam == 0x09 => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_ACTIVATE if wparam & 0xffff == 0 => {
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
            0
        }
        WM_KILLFOCUS => unsafe {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
            DefSubclassProc(hwnd, message, wparam, lparam)
        },
        windows_sys::Win32::UI::WindowsAndMessaging::WM_PAINT => {
            use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            unsafe {
                let dc = BeginPaint(hwnd, &mut ps);
                if !dc.is_null() {
                    paint_popup(hwnd, dc);
                }
                EndPaint(hwnd, &ps);
            }
            0
        }
        windows_sys::Win32::UI::WindowsAndMessaging::WM_PRINTCLIENT => {
            if wparam != 0 {
                paint_popup(hwnd, wparam as _);
            }
            0
        }

        WM_KEYDOWN | windows_sys::Win32::UI::WindowsAndMessaging::WM_CHAR => unsafe {
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, null(), 0);
            result
        },
        WM_ERASEBKGND => 1,
        WM_NCDESTROY => {
            state.popup.set(null_mut());
            state.pressed_row.set(None);
            unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
        }
        _ => unsafe { DefSubclassProc(hwnd, message, wparam, lparam) },
    }
}

const MENU_ROWS: [(&str, Request); 4] = [
    ("Open SatisHost", Request::Show),
    ("Server logs", Request::Logs),
    ("Settings", Request::Settings),
    ("Exit SatisHost", Request::Exit),
];

fn pixels(hwnd: HWND, logical: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    (logical * dpi.max(96) as i32 + 48) / 96
}

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

fn paint_popup(hwnd: HWND, dc: windows_sys::Win32::Graphics::Gdi::HDC) {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let mut client: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(hwnd, &mut client) };
    let selected = unsafe { SendMessageW(hwnd, LB_GETCURSEL, 0, 0) };
    let row_height = pixels(hwnd, 44);
    for (index, &(label, request)) in MENU_ROWS.iter().enumerate() {
        let mut item: DRAWITEMSTRUCT = unsafe { std::mem::zeroed() };
        item.hDC = dc;
        item.rcItem = RECT {
            left: client.left,
            right: client.right,
            top: index as i32 * row_height,
            bottom: (index as i32 + 1) * row_height,
        };
        item.itemState = if index as isize == selected {
            ODS_SELECTED
        } else {
            0
        };
        paint_menu_row(hwnd, &item, label, request);
    }
}

fn paint_menu_row(hwnd: HWND, item: &DRAWITEMSTRUCT, label: &str, request: Request) {
    let chosen = item.itemState & ODS_SELECTED != 0;
    let rect = item.rcItem;
    let canvas = item.hDC;
    let px = |n| pixels(hwnd, n);
    let fill = |r: &RECT, color| unsafe {
        let brush = CreateSolidBrush(color);
        if !brush.is_null() {
            FillRect(canvas, r, brush);
            DeleteObject(brush);
        }
    };
    fill(
        &rect,
        if chosen {
            rgb(62, 46, 35)
        } else {
            rgb(27, 28, 31)
        },
    );
    if chosen {
        let accent = RECT {
            left: rect.left,
            right: rect.left + px(3),
            top: rect.top,
            bottom: rect.bottom,
        };
        fill(&accent, rgb(245, 153, 72));
    }
    if request == Request::Exit {
        let rule = RECT {
            left: rect.left + px(12),
            right: rect.right - px(12),
            top: rect.top,
            bottom: rect.top + px(1),
        };
        fill(&rule, rgb(65, 62, 61));
    }
    // Segoe MDL2 Assets ships with Windows 10/11. The glyph gets its own
    // 25-DIP font rather than inheriting the tiny system menu-label size.
    let icon = match request {
        Request::Show => "\u{e80f}",
        Request::Logs => "\u{e8a5}",
        Request::Settings => "\u{e713}",
        Request::Exit => "\u{e8ac}",
    };
    let mut icon_rect = RECT {
        left: rect.left + px(10),
        right: rect.left + px(48),
        ..rect
    };
    let mut label_rect = RECT {
        left: rect.left + px(57),
        right: rect.right - px(12),
        ..rect
    };
    let style = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;
    unsafe {
        let draw = |text: &str, face: &str, size, weight, color, rect: &mut RECT, flags| {
            let font = CreateFontW(
                -px(size),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                CLEARTYPE_QUALITY.into(),
                0,
                wide(face).as_ptr(),
            );
            let old_font = SelectObject(
                canvas,
                if font.is_null() {
                    GetStockObject(DEFAULT_GUI_FONT)
                } else {
                    font
                },
            );
            SetTextColor(canvas, color);
            DrawTextW(canvas, wide(text).as_ptr(), -1, rect, flags);
            if !old_font.is_null() {
                SelectObject(canvas, old_font);
            }
            if !font.is_null() {
                DeleteObject(font);
            }
        };
        let old_mode = SetBkMode(canvas, TRANSPARENT as i32);
        let old_color = SetTextColor(canvas, rgb(245, 239, 231));
        draw(
            icon,
            "Segoe MDL2 Assets",
            25,
            400,
            if request == Request::Exit {
                rgb(245, 163, 148)
            } else {
                rgb(245, 165, 98)
            },
            &mut icon_rect,
            style | DT_CENTER,
        );
        draw(
            label,
            "Segoe UI",
            16,
            if chosen { 600 } else { 400 },
            rgb(245, 239, 231),
            &mut label_rect,
            style,
        );
        SetTextColor(canvas, old_color);
        if old_mode != 0 {
            SetBkMode(canvas, old_mode);
        }
    }
}

#[cfg(test)]
mod popup_tests {
    use super::place_axis;
    #[test]
    fn popup_follows_clicked_monitor() {
        assert_eq!(place_axis(1900, 246, 0, 1920), 1654);
        assert_eq!(place_axis(-30, 246, -1920, 0), -276);
        assert_eq!(place_axis(-1915, 246, -1920, 0), -1915);
        assert_eq!(place_axis(1048, 176, 0, 1040), 864);
        assert_eq!(place_axis(100, 246, 0, 200), 0);
    }
}
fn native_icon() -> Option<HICON> {
    // Windows consumes the image section of the same ICO used by the setup,
    // not the ICO directory itself. Pick an actual frame near tray size.
    let count = u16::from_le_bytes(ICON.get(4..6)?.try_into().ok()?) as usize;
    let entry = ICON
        .get(6..6 + 16 * count)?
        .as_chunks::<16>()
        .0
        .iter()
        .min_by_key(|entry| {
            let width: i32 = if entry[0] == 0 { 256 } else { entry[0].into() };
            (width - 32).abs()
        })?;
    let len = u32::from_le_bytes(entry[8..12].try_into().ok()?);
    let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
    let image = ICON.get(offset..offset.checked_add(len as usize)?)?;
    // CreateIconFromResourceEx requires a DWORD-aligned byte buffer.
    let mut aligned = vec![0u32; image.len().div_ceil(4)];
    unsafe {
        std::ptr::copy_nonoverlapping(image.as_ptr(), aligned.as_mut_ptr().cast(), image.len());
        let icon = CreateIconFromResourceEx(aligned.as_ptr().cast(), len, 1, 0x30000, 0, 0, 0);
        (!icon.is_null()).then_some(icon)
    }
}

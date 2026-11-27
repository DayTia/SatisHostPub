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
    Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, WPARAM},
    UI::{
        Shell::{
            DefSubclassProc, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
            NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
            RemoveWindowSubclass, SetWindowSubclass, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, DestroyIcon, DestroyMenu,
            EnumWindows, GWL_STYLE, GetCursorPos, GetPropW, HICON, IsIconic, MF_SEPARATOR,
            MF_STRING, PostMessageW, RegisterWindowMessageW, RemovePropW, STYLESTRUCT, SW_HIDE,
            SW_RESTORE, SW_SHOW, SWP_SHOWWINDOW, SetForegroundWindow, SetPropW, ShowWindow,
            TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WINDOWPOS, WM_APP,
            WM_CONTEXTMENU, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_STYLECHANGING,
            WM_WINDOWPOSCHANGING, WS_VISIBLE,
        },
    },
};

const ICON: &[u8] = include_bytes!("../../packaging/setup/resources/app.ico");
const CALLBACK: u32 = WM_APP + 104;
const ICON_ID: u32 = 101;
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
    menu_open: Cell<bool>,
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
            menu_open: Cell::new(false),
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
            unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) };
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

    fn menu(&self) {
        if self.menu_open.replace(true) {
            return;
        }
        // Keep the ordinary application window tucked away while its tray
        // menu is open. Foreground and WM_NULL let Explorer dismiss the menu.
        let chosen = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                0
            } else {
                AppendMenuW(menu, MF_STRING, 1, wide("Show SatisHost").as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                AppendMenuW(menu, MF_STRING, 2, wide("Exit SatisHost").as_ptr());
                let mut cursor = POINT { x: 0, y: 0 };
                GetCursorPos(&mut cursor);
                SetForegroundWindow(self.hwnd);
                let picked = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                    cursor.x,
                    cursor.y,
                    0,
                    self.hwnd,
                    null(),
                );
                DestroyMenu(menu);
                PostMessageW(self.hwnd, WM_NULL, 0, 0);
                picked
            }
        };
        self.menu_open.set(false);
        match chosen {
            1 => self.request(Request::Show),
            2 => self.request(Request::Exit),
            _ => {}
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
                WM_CONTEXTMENU | WM_RBUTTONUP => state.menu(),
                _ => {}
            }
            0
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

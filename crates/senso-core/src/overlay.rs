//! Our own notification overlay.
//!
//! Windows notifications can be turned off per app or for the whole user,
//! so the engine shows its messages (profile changes, anti-cheat,
//! controllers, low battery) in a small window of its own: bottom right of
//! the primary screen, above the taskbar, for a few seconds. It never takes
//! the focus; a click hides it. Messages about a controller show its
//! picture (see `picture`).

use std::ptr::{null, null_mut};

use senso_proto::Model;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_NOPREFIX,
    DT_SINGLELINE, DeleteDC, DeleteObject, DrawTextW, EndPaint, FW_NORMAL, FW_SEMIBOLD, FillRect,
    GetMonitorInfoW, HDC, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetWindowLongPtrW, HWND_TOPMOST, KillTimer, MA_NOACTIVATE, RegisterClassExW, SW_HIDE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::icon;
use crate::log::log;
use crate::win::wide;

const TIMER_HIDE: usize = 1;
const SHOW_MS: u32 = 4000;
/// Size and margin at 96 DPI.
const WIDTH: i32 = 360;
const HEIGHT: i32 = 72;
const MARGIN: i32 = 12;

struct State {
    title: Vec<u16>,
    body: Vec<u16>,
    picture: Option<Model>,
    light: bool,
    scale: f32,
}

pub struct Overlay {
    hwnd: HWND,
    state: Box<State>,
}

/// `RGB()` from wingdi.h.
const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

impl Overlay {
    pub fn new() -> Option<Self> {
        // SAFETY: class registration and window creation with valid
        // arguments; the state pointer lives as long as the window.
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = wide("Senso.Core.Overlay");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                wide("Senso").as_ptr(),
                WS_POPUP,
                0,
                0,
                WIDTH,
                HEIGHT,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                log!("overlay window failed");
                return None;
            }
            let round = DWMWCP_ROUND;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &round as *const _ as *const _,
                size_of_val(&round) as u32,
            );
            let mut state = Box::new(State {
                title: Vec::new(),
                body: Vec::new(),
                picture: None,
                light: false,
                scale: 1.0,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *state as *mut State as isize);
            Some(Self { hwnd, state })
        }
    }

    /// Shows `title` and `body` for a few seconds, replacing what is shown,
    /// with the picture of `picture` on the left.
    pub fn show(&mut self, title: &str, body: &str, picture: Option<Model>) {
        log!("overlay: {title} · {body}");
        let light = icon::taskbar_is_light();
        // SAFETY: plain window calls on our own window.
        unsafe {
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..std::mem::zeroed()
            };
            let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            GetMonitorInfoW(monitor, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let scale = dx as f32 / 96.0;
            let px = |v: i32| (v as f32 * scale).round() as i32;

            self.state.title = wide(title);
            self.state.body = wide(body);
            self.state.picture = picture;
            self.state.light = light;
            self.state.scale = scale;

            let dark: i32 = (!light).into();
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                &dark as *const _ as *const _,
                size_of_val(&dark) as u32,
            );
            let (w, h) = (px(WIDTH), px(HEIGHT));
            let work = mi.rcWork;
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                work.right - w - px(MARGIN),
                work.bottom - h - px(MARGIN),
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            InvalidateRect(self.hwnd, null(), 1);
            SetTimer(self.hwnd, TIMER_HIDE, SHOW_MS, None);
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        // SAFETY: our window; the state it points to is dropped after this.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
        }
    }
}

unsafe fn paint(hwnd: HWND, s: &State) {
    // SAFETY: standard paint sequence; GDI objects are deleted after use.
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        // Windows 11 flyout colours.
        let (bg, fg, fg2) = if s.light {
            (
                rgb(0xF9, 0xF9, 0xF9),
                rgb(0x1A, 0x1A, 0x1A),
                rgb(0x5C, 0x5C, 0x5C),
            )
        } else {
            (
                rgb(0x2C, 0x2C, 0x2C),
                rgb(0xFF, 0xFF, 0xFF),
                rgb(0xC5, 0xC5, 0xC5),
            )
        };
        let brush = CreateSolidBrush(bg);
        FillRect(dc, &rc, brush);
        DeleteObject(brush);

        let px = |v: f32| (v * s.scale).round() as i32;
        let font = |size: f32, weight: i32| {
            CreateFontW(
                -px(size),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                OUT_DEFAULT_PRECIS.into(),
                CLIP_DEFAULT_PRECIS.into(),
                CLEARTYPE_QUALITY.into(),
                0,
                wide("Segoe UI Variable Text").as_ptr(),
            )
        };
        let title_font = font(14.0, FW_SEMIBOLD as i32);
        let body_font = font(13.0, FW_NORMAL as i32);
        SetBkMode(dc, TRANSPARENT as i32);
        let pad = px(16.0);
        let flags = DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
        let mut text_left = pad;
        if let Some(model) = s.picture {
            let (w, h) = (px(66.0), px(44.0));
            let top = (rc.bottom - h) / 2;
            draw_picture(dc, model, pad, top, w, h);
            text_left = pad + w + px(12.0);
        }

        let old = SelectObject(dc, title_font);
        SetTextColor(dc, fg);
        let mut r = RECT {
            left: text_left,
            top: px(14.0),
            right: rc.right - pad,
            bottom: px(36.0),
        };
        let title = &s.title[..s.title.len().saturating_sub(1)];
        DrawTextW(dc, title.as_ptr(), title.len() as i32, &mut r, flags);

        SelectObject(dc, body_font);
        SetTextColor(dc, fg2);
        r.top = px(38.0);
        r.bottom = rc.bottom - px(8.0);
        let body = &s.body[..s.body.len().saturating_sub(1)];
        DrawTextW(dc, body.as_ptr(), body.len() as i32, &mut r, flags);

        SelectObject(dc, old);
        DeleteObject(title_font);
        DeleteObject(body_font);
        EndPaint(hwnd, &ps);
    }
}

/// Blends the picture of `model` onto `dc` at `(x, y)`, `w` x `h` pixels.
unsafe fn draw_picture(dc: HDC, model: Model, x: i32, y: i32, w: i32, h: i32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let pic = crate::picture::draw(model, w as usize, h as usize);
    // SAFETY: a top-down 32-bit DIB of exactly the picture's size, filled
    // from it, then blended and freed.
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            },
            ..std::mem::zeroed()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            return;
        }
        std::ptr::copy_nonoverlapping(pic.as_ptr(), bits as *mut u8, pic.len());
        let mem = CreateCompatibleDC(dc);
        let old = SelectObject(mem, bitmap);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        AlphaBlend(dc, x, y, w, h, mem, 0, 0, w, h, blend);
        SelectObject(mem, old);
        DeleteDC(mem);
        DeleteObject(bitmap);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA holds the State owned by the Overlay, or null.
    unsafe {
        let state = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State).as_ref();
        match msg {
            WM_PAINT => match state {
                Some(s) => {
                    paint(hwnd, s);
                    0
                }
                None => DefWindowProcW(hwnd, msg, wparam, lparam),
            },
            WM_TIMER if wparam == TIMER_HIDE => {
                KillTimer(hwnd, TIMER_HIDE);
                ShowWindow(hwnd, SW_HIDE);
                0
            }
            WM_LBUTTONDOWN => {
                KillTimer(hwnd, TIMER_HIDE);
                ShowWindow(hwnd, SW_HIDE);
                0
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

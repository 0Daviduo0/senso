//! Our own notification overlay.
//!
//! Windows notifications can be turned off per app or for the whole user,
//! so the engine shows its messages (profile changes, anti-cheat,
//! controllers, battery, signal, power) in a small window of its own:
//! bottom right of the primary screen, above the taskbar. It never takes
//! the focus; a click hides it. Messages about a controller show its
//! picture (see `picture`), the others a glyph of the icon font.
//!
//! Messages queue up and show one after the other. Each one slides in and
//! fades out, as Windows' own flyouts do. The power-off countdown takes the
//! place of any message while PS is held, with a ring that runs out.
//!
//! It costs nothing at rest: timers run only while it animates or counts
//! down, frames are drawn with GDI into one buffer, and the window is
//! hidden, not destroyed, between messages.

use std::collections::VecDeque;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use senso_proto::Model;
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    BeginPaint, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, EndPaint, FW_NORMAL, FW_SEMIBOLD, FillRect, GetMonitorInfoW, HDC,
    HFONT, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetWindowLongPtrW, HWND_TOPMOST, KillTimer, LWA_ALPHA, MA_NOACTIVATE, RegisterClassExW,
    SW_HIDE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetLayeredWindowAttributes,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_ERASEBKGND, WM_LBUTTONDOWN,
    WM_MOUSEACTIVATE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::icon;
use crate::log::log;
use crate::win::wide;

/// Ends the time a message stays.
const TIMER_DWELL: usize = 1;
/// Frames of the slide and fade.
const TIMER_ANIM: usize = 2;
/// Frames of the countdown ring.
const TIMER_COUNT: usize = 3;

/// How long a message stays, without the animations.
const SHOW: Duration = Duration::from_millis(3500);
/// Windows' "fast" and "faster" motion durations.
const ENTER: Duration = Duration::from_millis(250);
const EXIT: Duration = Duration::from_millis(167);
/// About 60 frames per second while sliding, 30 while counting down: the
/// ring moves 72° per second, which 30 frames already make smooth.
const ANIM_MS: u32 = 16;
const COUNT_MS: u32 = 33;
/// Messages waiting beyond this many are dropped, oldest first.
const QUEUE: usize = 4;

/// Size and margin at 96 DPI.
const WIDTH: i32 = 360;
const HEIGHT: i32 = 72;
const MARGIN: i32 = 12;
/// How far a message slides up as it enters.
const SLIDE: f32 = 16.0;

/// What a message shows on its left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Art {
    None,
    /// The picture of a controller.
    Controller(Model),
    /// A glyph of Segoe Fluent Icons, in the accent colour.
    Glyph(char),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub art: Art,
}

/// The power-off countdown.
#[derive(Debug, Clone)]
struct Countdown {
    title: String,
    body: String,
    /// When the ring starts and when it runs out.
    from: Instant,
    to: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Hidden,
    Entering(Instant),
    Shown,
    Leaving(Instant),
}

struct State {
    hwnd: HWND,
    current: Option<Notice>,
    queue: VecDeque<Notice>,
    countdown: Option<Countdown>,
    phase: Phase,
    light: bool,
    accent: COLORREF,
    scale: f32,
    /// Resting top-left corner of the window.
    x: i32,
    y: i32,
}

pub struct Overlay {
    state: Box<State>,
}

/// `RGB()` from wingdi.h.
const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

fn channels(c: COLORREF) -> (u8, u8, u8) {
    (c as u8, (c >> 8) as u8, (c >> 16) as u8)
}

/// The accent colour Windows uses for text and strokes on this theme:
/// lighter on dark, darker on light, from the system accent palette.
fn accent(light: bool) -> COLORREF {
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent");
    let name = wide("AccentPalette");
    let mut palette = [0u8; 32];
    let mut size = palette.len() as u32;
    // SAFETY: the buffer holds the 32 bytes asked for.
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_BINARY,
            null_mut(),
            palette.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if r != 0 || size < 32 {
        return if light {
            rgb(0x00, 0x5F, 0xB8)
        } else {
            rgb(0x60, 0xCD, 0xFF)
        };
    }
    // RGBA entries: light 3, light 2, light 1, base, dark 1, dark 2...
    let i = if light { 4 } else { 1 } * 4;
    rgb(palette[i], palette[i + 1], palette[i + 2])
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn ease_in(t: f32) -> f32 {
    t * t * t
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
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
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
                hwnd,
                current: None,
                queue: VecDeque::new(),
                countdown: None,
                phase: Phase::Hidden,
                light: false,
                accent: 0,
                scale: 1.0,
                x: 0,
                y: 0,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *state as *mut State as isize);
            Some(Self { state })
        }
    }

    /// Shows `n` now, or after the messages before it.
    pub fn show(&mut self, n: Notice) {
        log!("overlay: {} · {}", n.title, n.body);
        let s = &mut *self.state;
        if s.countdown.is_none() && s.phase == Phase::Hidden {
            s.current = Some(n);
            s.enter();
            return;
        }
        if s.current.as_ref() == Some(&n) || s.queue.contains(&n) {
            return;
        }
        if s.queue.len() == QUEUE {
            s.queue.pop_front();
        }
        s.queue.push_back(n);
    }

    /// Shows the power-off countdown until `to`, the ring starting full at
    /// `from`, in place of any message.
    pub fn countdown(&mut self, title: &str, body: &str, from: Instant, to: Instant) {
        let s = &mut *self.state;
        let same = s
            .countdown
            .as_ref()
            .is_some_and(|c| c.to == to && c.title == title);
        if same {
            return;
        }
        log!("overlay: {title} · countdown");
        s.countdown = Some(Countdown {
            title: title.into(),
            body: body.into(),
            from,
            to,
        });
        // SAFETY: timers and painting on our own window.
        unsafe {
            KillTimer(s.hwnd, TIMER_DWELL);
            SetTimer(s.hwnd, TIMER_COUNT, COUNT_MS, None);
        }
        match s.phase {
            Phase::Hidden | Phase::Leaving(_) => s.enter(),
            _ => s.repaint(),
        }
    }

    /// Ends the countdown: the next message takes its place, or it leaves.
    pub fn end_countdown(&mut self) {
        let s = &mut *self.state;
        if s.countdown.take().is_none() {
            return;
        }
        // SAFETY: timer of our own window.
        unsafe { KillTimer(s.hwnd, TIMER_COUNT) };
        s.current = None;
        if let Some(n) = s.queue.pop_front() {
            s.current = Some(n);
            s.repaint();
            s.dwell();
        } else {
            s.leave();
        }
    }
}

impl State {
    /// Places the window for the current theme and DPI, then slides it in.
    fn enter(&mut self) {
        self.light = icon::taskbar_is_light();
        self.accent = accent(self.light);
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
            self.scale = dx as f32 / 96.0;
            let px = |v: i32| (v as f32 * self.scale).round() as i32;

            let dark: i32 = (!self.light).into();
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                &dark as *const _ as *const _,
                size_of_val(&dark) as u32,
            );
            let (w, h) = (px(WIDTH), px(HEIGHT));
            let work = mi.rcWork;
            self.x = work.right - w - px(MARGIN);
            self.y = work.bottom - h - px(MARGIN);
            self.phase = Phase::Entering(Instant::now());
            SetLayeredWindowAttributes(self.hwnd, 0, 0, LWA_ALPHA);
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                self.x,
                self.y + px(SLIDE as i32),
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            InvalidateRect(self.hwnd, null(), 0);
            SetTimer(self.hwnd, TIMER_ANIM, ANIM_MS, None);
        }
    }

    fn leave(&mut self) {
        if matches!(self.phase, Phase::Hidden | Phase::Leaving(_)) {
            return;
        }
        self.phase = Phase::Leaving(Instant::now());
        // SAFETY: timers of our own window.
        unsafe {
            KillTimer(self.hwnd, TIMER_DWELL);
            SetTimer(self.hwnd, TIMER_ANIM, ANIM_MS, None);
        }
    }

    /// Starts the time the current message stays.
    fn dwell(&self) {
        // SAFETY: timer of our own window.
        unsafe { SetTimer(self.hwnd, TIMER_DWELL, SHOW.as_millis() as u32, None) };
    }

    fn repaint(&self) {
        // SAFETY: our own window.
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    /// One frame of the slide and fade.
    fn animate(&mut self) {
        let (t, entering) = match self.phase {
            Phase::Entering(at) => (at.elapsed().as_secs_f32() / ENTER.as_secs_f32(), true),
            Phase::Leaving(at) => (at.elapsed().as_secs_f32() / EXIT.as_secs_f32(), false),
            _ => {
                // SAFETY: timer of our own window.
                unsafe { KillTimer(self.hwnd, TIMER_ANIM) };
                return;
            }
        };
        let t = t.min(1.0);
        let (alpha, offset) = if entering {
            let e = ease_out(t);
            (e, (1.0 - e) * SLIDE)
        } else {
            let e = ease_in(t);
            (1.0 - e, e * SLIDE / 2.0)
        };
        // SAFETY: plain window calls on our own window.
        unsafe {
            SetLayeredWindowAttributes(self.hwnd, 0, (alpha * 255.0).round() as u8, LWA_ALPHA);
            SetWindowPos(
                self.hwnd,
                null_mut(),
                self.x,
                self.y + (offset * self.scale).round() as i32,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
            );
            if t < 1.0 {
                return;
            }
            KillTimer(self.hwnd, TIMER_ANIM);
        }
        if entering {
            self.phase = Phase::Shown;
            if self.countdown.is_none() {
                self.dwell();
            }
            return;
        }
        // SAFETY: our own window.
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.phase = Phase::Hidden;
        self.current = None;
        if let Some(n) = self.queue.pop_front() {
            self.current = Some(n);
            self.enter();
        }
    }

    /// The message's time is up: the next one replaces it, or it leaves.
    fn expire(&mut self) {
        // SAFETY: timer of our own window.
        unsafe { KillTimer(self.hwnd, TIMER_DWELL) };
        if self.countdown.is_some() {
            return;
        }
        self.leave();
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        // SAFETY: our window; the state it points to is dropped after this.
        unsafe {
            SetWindowLongPtrW(self.state.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.state.hwnd);
        }
    }
}

/// Owned GDI font.
struct Font(HFONT);

impl Font {
    fn new(face: &str, px: i32, weight: i32) -> Self {
        // SAFETY: valid arguments; the font is deleted on drop.
        Self(unsafe {
            CreateFontW(
                -px,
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
                wide(face).as_ptr(),
            )
        })
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: font created by CreateFontW, no longer selected.
        unsafe { DeleteObject(self.0) };
    }
}

/// Draws `text` in `r` of `dc`.
unsafe fn text(dc: HDC, s: &str, r: &mut RECT, flags: u32) {
    let w: Vec<u16> = s.encode_utf16().collect();
    // SAFETY: a valid DC and buffer.
    unsafe { DrawTextW(dc, w.as_ptr(), w.len() as i32, r, flags) };
}

unsafe fn paint(hwnd: HWND, s: &State) {
    // SAFETY: standard paint sequence into a memory bitmap, copied to the
    // window in one go so the countdown does not flicker; GDI objects are
    // deleted after use.
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let screen = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, rc.right, rc.bottom);
        let old_bitmap = SelectObject(dc, bitmap);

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
        let title_font = Font::new("Segoe UI Variable Text", px(14.0), FW_SEMIBOLD as i32);
        let body_font = Font::new("Segoe UI Variable Text", px(13.0), FW_NORMAL as i32);
        SetBkMode(dc, TRANSPARENT as i32);
        let pad = px(16.0);
        let flags = DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
        // The art sits in a 66 x 44 box on the left.
        let (art_w, art_h) = (px(66.0), px(44.0));
        let art_top = (rc.bottom - art_h) / 2;

        let (title, body, art) = match (&s.countdown, &s.current) {
            (Some(c), _) => {
                draw_countdown(dc, s, c, pad, art_w, fg, bg);
                (c.title.as_str(), c.body.as_str(), true)
            }
            (None, Some(n)) => {
                match n.art {
                    Art::Controller(model) => draw_picture(dc, model, pad, art_top, art_w, art_h),
                    Art::Glyph(g) => {
                        let font = Font::new("Segoe Fluent Icons", px(28.0), FW_NORMAL as i32);
                        let old = SelectObject(dc, font.0);
                        SetTextColor(dc, s.accent);
                        let mut r = RECT {
                            left: pad,
                            top: art_top,
                            right: pad + art_w,
                            bottom: art_top + art_h,
                        };
                        text(
                            dc,
                            &g.to_string(),
                            &mut r,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                        SelectObject(dc, old);
                    }
                    Art::None => {}
                }
                (n.title.as_str(), n.body.as_str(), n.art != Art::None)
            }
            (None, None) => ("", "", false),
        };
        let text_left = if art { pad + art_w + px(12.0) } else { pad };

        let old = SelectObject(dc, title_font.0);
        SetTextColor(dc, fg);
        let mut r = RECT {
            left: text_left,
            top: px(14.0),
            right: rc.right - pad,
            bottom: px(36.0),
        };
        text(dc, title, &mut r, flags);
        SelectObject(dc, body_font.0);
        SetTextColor(dc, fg2);
        r.top = px(38.0);
        r.bottom = rc.bottom - px(8.0);
        text(dc, body, &mut r, flags);
        SelectObject(dc, old);

        BitBlt(screen, 0, 0, rc.right, rc.bottom, dc, 0, 0, SRCCOPY);
        SelectObject(dc, old_bitmap);
        DeleteObject(bitmap);
        DeleteDC(dc);
        EndPaint(hwnd, &ps);
    }
}

/// The ring of the countdown, centred in the art box, with the seconds
/// left inside it, or the power glyph once it runs out.
unsafe fn draw_countdown(
    dc: HDC,
    s: &State,
    c: &Countdown,
    pad: i32,
    art_w: i32,
    fg: COLORREF,
    bg: COLORREF,
) {
    let px = |v: f32| (v * s.scale).round() as i32;
    let size = px(48.0);
    let mut rc: RECT = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: GetClientRect on our own window.
    unsafe { GetClientRect(s.hwnd, &mut rc) };
    let x = pad + (art_w - size) / 2;
    let y = (rc.bottom - size) / 2;
    let total =
        c.to.saturating_duration_since(c.from)
            .as_secs_f32()
            .max(0.001);
    let left = c.to.saturating_duration_since(Instant::now()).as_secs_f32();
    let frac = (left / total).clamp(0.0, 1.0);
    // The track: the text colour faded into the background.
    let mix = |a: COLORREF, b: COLORREF, t: f32| {
        let (ar, ag, ab) = channels(a);
        let (br, bg_, bb) = channels(b);
        let m = |x: u8, y: u8| (x as f32 * t + y as f32 * (1.0 - t)).round() as u8;
        rgb(m(ar, br), m(ag, bg_), m(ab, bb))
    };
    let track = mix(fg, bg, 0.18);
    let pixels = ring(size as usize, 4.0 * s.scale, frac, track, s.accent);
    // SAFETY: a premultiplied BGRA buffer of size x size.
    unsafe { blend(dc, &pixels, x, y, size, size) };

    let (label, face, height) = if left > 0.0 {
        (
            format!("{}", left.ceil() as u32),
            "Segoe UI Variable Display",
            px(18.0),
        )
    } else {
        // Segoe Fluent Icons "PowerButton".
        ("\u{E7E8}".to_string(), "Segoe Fluent Icons", px(18.0))
    };
    let font = Font::new(face, height, FW_SEMIBOLD as i32);
    // SAFETY: text drawn on a valid DC with a font selected and restored.
    unsafe {
        let old = SelectObject(dc, font.0);
        SetTextColor(dc, fg);
        let mut r = RECT {
            left: x,
            top: y,
            right: x + size,
            bottom: y + size,
        };
        text(
            dc,
            &label,
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(dc, old);
    }
}

/// A ring of `size` pixels and `stroke` width, premultiplied BGRA, top
/// down: the track all round, and over it the arc still to run, `frac` of
/// the circle ending at 12 o'clock, so the empty part grows clockwise.
/// Edges are anti-aliased and the arc has round caps.
fn ring(size: usize, stroke: f32, frac: f32, track: COLORREF, arc: COLORREF) -> Vec<u8> {
    use std::f32::consts::TAU;
    let mut out = vec![0u8; size * size * 4];
    let outer = size as f32 / 2.0 - 0.5;
    let inner = outer - stroke;
    let mid = (outer + inner) / 2.0;
    let c = size as f32 / 2.0;
    let start = (1.0 - frac) * TAU;
    // Cap centres at the two ends of the arc.
    let cap = |a: f32| (c + mid * a.sin(), c - mid * a.cos());
    let caps = [cap(start), cap(TAU)];
    let half = stroke / 2.0;
    for py in 0..size {
        for px in 0..size {
            let (dx, dy) = (px as f32 + 0.5 - c, py as f32 + 0.5 - c);
            let r = (dx * dx + dy * dy).sqrt();
            let band = ((outer - r + 0.5).clamp(0.0, 1.0)) * ((r - inner + 0.5).clamp(0.0, 1.0));
            // Angle clockwise from 12 o'clock.
            let mut a = dx.atan2(-dy);
            if a < 0.0 {
                a += TAU;
            }
            let mut on_arc = if frac > 0.0 && a >= start { band } else { 0.0 };
            if frac > 0.0 {
                for (cx, cy) in caps {
                    let d =
                        ((px as f32 + 0.5 - cx).powi(2) + (py as f32 + 0.5 - cy).powi(2)).sqrt();
                    on_arc = on_arc.max((half - d + 0.5).clamp(0.0, 1.0));
                }
            }
            // Arc over track, both opaque colours with coverage as alpha.
            let (tr, tg, tb) = channels(track);
            let (ar, ag, ab) = channels(arc);
            let ta = band * (1.0 - on_arc);
            let alpha = on_arc + ta;
            let px_ = |t: u8, a_: u8| (t as f32 * ta + a_ as f32 * on_arc).round() as u8;
            let i = (py * size + px) * 4;
            out[i] = px_(tb, ab);
            out[i + 1] = px_(tg, ag);
            out[i + 2] = px_(tr, ar);
            out[i + 3] = (alpha * 255.0).round() as u8;
        }
    }
    out
}

/// Blends the picture of `model` onto `dc` at `(x, y)`, `w` x `h` pixels.
unsafe fn draw_picture(dc: HDC, model: Model, x: i32, y: i32, w: i32, h: i32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let pic = crate::picture::draw(model, w as usize, h as usize);
    // SAFETY: the picture is premultiplied BGRA of exactly w x h.
    unsafe { blend(dc, &pic, x, y, w, h) };
}

/// Blends premultiplied BGRA `pixels`, `w` x `h`, top down, onto `dc`.
unsafe fn blend(dc: HDC, pixels: &[u8], x: i32, y: i32, w: i32, h: i32) {
    // SAFETY: a top-down 32-bit DIB of exactly the buffer's size, filled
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
        let len = pixels.len().min((w * h * 4) as usize);
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, len);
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
    // SAFETY: GWLP_USERDATA holds the State owned by the Overlay, or null;
    // the overlay and its window live on one thread.
    unsafe {
        let state = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State).as_mut();
        let Some(s) = state else {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        };
        match msg {
            WM_PAINT => {
                paint(hwnd, s);
                0
            }
            // Painted whole in WM_PAINT.
            WM_ERASEBKGND => 1,
            WM_TIMER => {
                match wparam {
                    TIMER_ANIM => s.animate(),
                    TIMER_DWELL => s.expire(),
                    TIMER_COUNT => s.repaint(),
                    _ => {}
                }
                0
            }
            WM_LBUTTONDOWN => {
                // A click dismisses a message, not the countdown.
                if s.countdown.is_none() {
                    s.leave();
                }
                0
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (b, g, r, a) of the pixel at `(x, y)`.
    fn at(p: &[u8], size: usize, x: usize, y: usize) -> (u8, u8, u8, u8) {
        let i = (y * size + x) * 4;
        (p[i], p[i + 1], p[i + 2], p[i + 3])
    }

    const TRACK: COLORREF = rgb(10, 20, 30);
    const ARC: COLORREF = rgb(200, 100, 50);

    #[test]
    fn half_ring_keeps_the_left_half() {
        let size = 48;
        let p = ring(size, 4.0, 0.5, TRACK, ARC);
        // 3 o'clock already ran out, 9 o'clock still to run.
        assert_eq!(at(&p, size, 45, 24), (30, 20, 10, 255));
        assert_eq!(at(&p, size, 2, 24), (50, 100, 200, 255));
        // Inside and outside the band nothing is drawn.
        assert_eq!(at(&p, size, 24, 24).3, 0);
        assert_eq!(at(&p, size, 0, 0).3, 0);
    }

    #[test]
    fn empty_ring_is_all_track() {
        let size = 48;
        let p = ring(size, 4.0, 0.0, TRACK, ARC);
        for (x, y) in [(45, 24), (2, 24), (24, 2), (24, 45)] {
            assert_eq!(at(&p, size, x, y), (30, 20, 10, 255));
        }
    }

    #[test]
    fn full_ring_is_all_arc() {
        let size = 48;
        let p = ring(size, 4.0, 1.0, TRACK, ARC);
        for (x, y) in [(45, 24), (2, 24), (24, 2), (24, 45)] {
            assert_eq!(at(&p, size, x, y), (50, 100, 200, 255));
        }
    }
}

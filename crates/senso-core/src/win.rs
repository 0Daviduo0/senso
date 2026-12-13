//! Small Win32 helpers shared by the engine and the tray.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Device interfaces changed: rescan soon.
pub const WM_APP_DEVICES: u32 = WM_APP + 1;
/// A controller's status changed: refresh the tray.
pub const WM_APP_STATUS: u32 = WM_APP + 2;
/// Tray icon callback.
pub const WM_APP_TRAY: u32 = WM_APP + 3;

/// NUL-terminated UTF-16 copy of `s`.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Posts messages to the tray window from any thread.
#[derive(Clone, Copy)]
pub struct Notifier(usize);

impl Notifier {
    pub fn new(hwnd: HWND) -> Self {
        Self(hwnd as usize)
    }

    pub fn status_changed(self) {
        self.post(WM_APP_STATUS);
    }

    pub fn devices_changed(self) {
        self.post(WM_APP_DEVICES);
    }

    fn post(self, msg: u32) {
        // SAFETY: PostMessageW is thread-safe; a stale handle only fails.
        unsafe { PostMessageW(self.0 as HWND, msg, 0, 0) };
    }
}

//! Tray icon, context menu and the engine's message loop.
//!
//! A hidden top-level window owns the tray icon and receives device,
//! status and theme notifications. It is not message-only, because
//! message-only windows miss broadcasts such as `TaskbarCreated` and
//! `WM_SETTINGCHANGE`.

use std::path::PathBuf;
use std::ptr::{null, null_mut};

use senso_proto::Transport;
use senso_proto::input::Battery;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, KillTimer, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SW_SHOWNORMAL, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    TPM_BOTTOMALIGN, TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage,
    WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_ENDSESSION, WM_NULL, WM_SETTINGCHANGE, WM_TIMER,
    WNDCLASSEXW, WS_OVERLAPPED,
};

use crate::engine::{DeviceStatus, Engine};
use crate::hotplug::Hotplug;
use crate::icon::{self, Icon};
use crate::log::log;
use crate::settings::Settings;
use crate::win::{Notifier, WM_APP_DEVICES, WM_APP_STATUS, WM_APP_TRAY, wide};

const TIMER_RESCAN: usize = 1;
/// Coalesces bursts of device notifications into one rescan.
const RESCAN_DELAY_MS: u32 = 300;
const RETRY_DELAY_MS: u32 = 2100;
/// Checks `core.ini` for new shaping settings.
const TIMER_SETTINGS: usize = 2;
const SETTINGS_POLL_MS: u32 = 1000;

const CMD_OPEN: usize = 1;
const CMD_EXIT: usize = 2;
const CMD_VIRTUAL: usize = 3;

const TRAY_ID: u32 = 1;
/// Keyboard selection of the tray icon (`NIN_SELECT | NINF_KEY`).
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

struct App {
    hwnd: HWND,
    engine: Engine,
    _hotplug: Option<Hotplug>,
    icon_on: Option<Icon>,
    icon_off: Option<Icon>,
    taskbar_created: u32,
    settings: Settings,
}

/// Runs the engine until the user picks "Exit" or the session ends.
pub fn run() -> i32 {
    allow_dark_menus();
    // SAFETY: standard window class registration and creation; the App
    // pointer stored in GWLP_USERDATA lives until WM_DESTROY.
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = wide("Senso.Core.Tray");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        if RegisterClassExW(&wc) == 0 {
            log!("RegisterClassExW failed");
            return 1;
        }
        let title = wide("Senso");
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            log!("CreateWindowExW failed");
            return 1;
        }

        let notify = Notifier::new(hwnd);
        let hotplug = Hotplug::register(notify);
        if hotplug.is_none() {
            log!("device notifications unavailable");
        }
        let light = icon::taskbar_is_light();
        let app = Box::new(App {
            hwnd,
            engine: Engine::new(notify),
            _hotplug: hotplug,
            icon_on: icon::tray_icon(light, false),
            icon_off: icon::tray_icon(light, true),
            taskbar_created: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
            settings: Settings::load(),
        });
        let app = Box::into_raw(app);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize);
        if (*app).settings.virtual_pad
            && let Err(why) = (*app).engine.set_virtual_mode(true)
        {
            log!("virtual mode unavailable: {why}");
        }
        (*app).add_icon();
        (*app).rescan();
        SetTimer(hwnd, TIMER_SETTINGS, SETTINGS_POLL_MS, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        msg.wParam as i32
    }
}

impl App {
    fn tray_data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        }
    }

    fn add_icon(&mut self) {
        let mut nid = self.tray_data();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        self.fill_icon_and_tip(&mut nid);
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: nid is fully initialised.
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &nid);
            Shell_NotifyIconW(NIM_SETVERSION, &nid);
        }
    }

    fn refresh(&mut self) {
        let mut nid = self.tray_data();
        nid.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        self.fill_icon_and_tip(&mut nid);
        // SAFETY: nid is fully initialised.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }

    fn fill_icon_and_tip(&self, nid: &mut NOTIFYICONDATAW) {
        let statuses = self.engine.statuses();
        let icon = if statuses.is_empty() {
            &self.icon_off
        } else {
            &self.icon_on
        };
        nid.hIcon = icon.as_ref().map_or(null_mut(), |i| i.0);
        let mut tip = String::from("Senso");
        if statuses.is_empty() {
            tip.push_str("\nNessun controller");
        }
        for s in &statuses {
            tip.push('\n');
            tip.push_str(&describe(s));
        }
        let wide_tip: Vec<u16> = tip.encode_utf16().take(nid.szTip.len() - 1).collect();
        nid.szTip[..wide_tip.len()].copy_from_slice(&wide_tip);
    }

    fn remove_icon(&self) {
        let nid = self.tray_data();
        // SAFETY: identifies the icon added by add_icon.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
    }

    fn rescan(&mut self) {
        let retry = self.engine.rescan();
        self.refresh();
        if retry {
            // SAFETY: timer owned by this window.
            unsafe { SetTimer(self.hwnd, TIMER_RESCAN, RETRY_DELAY_MS, None) };
        }
    }

    fn reload_icons(&mut self) {
        let light = icon::taskbar_is_light();
        self.icon_on = icon::tray_icon(light, false);
        self.icon_off = icon::tray_icon(light, true);
        self.refresh();
    }

    fn show_menu(&mut self, x: i32, y: i32) {
        // SAFETY: menu created, tracked and destroyed here.
        unsafe {
            let menu = CreatePopupMenu();
            let statuses = self.engine.statuses();
            if statuses.is_empty() {
                AppendMenuW(
                    menu,
                    MF_STRING | MF_GRAYED,
                    0,
                    wide("Nessun controller").as_ptr(),
                );
            }
            for s in &statuses {
                AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&describe(s)).as_ptr());
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            match Engine::virtual_unavailable() {
                Some(why) if !self.engine.virtual_mode() => {
                    let text = format!("DualSense virtuale: {why}");
                    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&text).as_ptr());
                }
                _ => {
                    let check = if self.engine.virtual_mode() {
                        MF_CHECKED
                    } else {
                        0
                    };
                    let text = wide("DualSense virtuale");
                    AppendMenuW(menu, MF_STRING | check, CMD_VIRTUAL, text.as_ptr());
                }
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, CMD_OPEN, wide("Apri Senso").as_ptr());
            AppendMenuW(menu, MF_STRING, CMD_EXIT, wide("Esci").as_ptr());
            // Required so the menu closes when the user clicks elsewhere.
            SetForegroundWindow(self.hwnd);
            TrackPopupMenuEx(
                menu,
                TPM_RIGHTBUTTON | TPM_RIGHTALIGN | TPM_BOTTOMALIGN,
                x,
                y,
                self.hwnd,
                null(),
            );
            PostMessageW(self.hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
        }
    }

    fn toggle_virtual(&mut self) {
        let on = !self.engine.virtual_mode();
        match self.engine.set_virtual_mode(on) {
            Ok(()) => {
                self.settings.virtual_pad = on;
                self.settings.save();
            }
            Err(why) => log!("virtual mode unavailable: {why}"),
        }
        self.refresh();
    }

    fn open_app(&self) {
        let Some(path) = app_path() else {
            log!("Senso.exe not found next to the engine");
            return;
        };
        let file = wide(&path.to_string_lossy());
        // SAFETY: valid NUL-terminated strings.
        let r = unsafe {
            ShellExecuteW(
                null_mut(),
                wide("open").as_ptr(),
                file.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        if (r as isize) <= 32 {
            log!("could not start {}: code {}", path.display(), r as isize);
        }
    }
}

/// One-line description of a controller for the tooltip and menu.
fn describe(s: &DeviceStatus) -> String {
    let link = match s.transport {
        Transport::Usb => "USB",
        Transport::Bluetooth => "Bluetooth",
    };
    let battery = match s.battery {
        Some(Battery::Charging(p)) => format!("{p}% in carica"),
        Some(Battery::Full) => "carica completa".into(),
        Some(b) => b.percent().map_or("batteria ?".into(), |p| format!("{p}%")),
        None => "batteria ?".into(),
    };
    let name = if s.product.contains("Edge") {
        "DualSense Edge"
    } else {
        "DualSense"
    };
    let mode = if s.virtual_pad { " · virtuale" } else { "" };
    format!("{name} · {link} · {battery}{mode}")
}

/// The WinUI app: next to the engine when installed, or in the app's build
/// output during development.
fn app_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let mut candidates = vec![dir.join("Senso.exe")];
    if let Some(root) = dir.parent().and_then(|p| p.parent()) {
        for config in ["Release", "Debug"] {
            candidates.push(
                root.join("app/Senso/bin")
                    .join(config)
                    .join("net10.0-windows10.0.26100.0/win-x64/Senso.exe"),
            );
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Lets Win32 popup menus follow the dark theme. Uses the uxtheme exports
/// SetPreferredAppMode (ordinal 135) and FlushMenuThemes (136), which
/// shell components use for the same purpose; skipped if absent.
fn allow_dark_menus() {
    // SAFETY: the ordinals are looked up and only called when present.
    unsafe {
        let lib = LoadLibraryW(wide("uxtheme.dll").as_ptr());
        if lib.is_null() {
            return;
        }
        if let Some(set_mode) = GetProcAddress(lib, 135 as *const u8) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            set_mode(1); // AllowDark: follow the system setting.
        }
        if let Some(flush) = GetProcAddress(lib, 136 as *const u8) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            flush();
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA holds the App pointer set in run(), or null
    // before it is set.
    unsafe {
        let app = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
        let Some(app) = app.as_mut() else {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        };
        match msg {
            WM_APP_DEVICES => {
                SetTimer(hwnd, TIMER_RESCAN, RESCAN_DELAY_MS, None);
                0
            }
            WM_TIMER if wparam == TIMER_SETTINGS => {
                app.engine.reload_shaping();
                0
            }
            WM_TIMER if wparam == TIMER_RESCAN => {
                KillTimer(hwnd, TIMER_RESCAN);
                app.rescan();
                0
            }
            WM_APP_STATUS => {
                app.refresh();
                0
            }
            WM_APP_TRAY => {
                let event = (lparam & 0xFFFF) as u32;
                let x = (wparam & 0xFFFF) as i16 as i32;
                let y = ((wparam >> 16) & 0xFFFF) as i16 as i32;
                match event {
                    WM_CONTEXTMENU => app.show_menu(x, y),
                    NIN_SELECT | NIN_KEYSELECT => app.open_app(),
                    _ => {}
                }
                0
            }
            WM_COMMAND => {
                match wparam & 0xFFFF {
                    CMD_OPEN => app.open_app(),
                    CMD_VIRTUAL => app.toggle_virtual(),
                    CMD_EXIT => {
                        DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_SETTINGCHANGE => {
                if !(lparam as *const u16).is_null()
                    && wide_eq(lparam as *const u16, "ImmersiveColorSet")
                {
                    allow_dark_menus();
                    app.reload_icons();
                }
                0
            }
            WM_ENDSESSION if wparam != 0 => {
                app.remove_icon();
                app.engine.shutdown();
                0
            }
            WM_DESTROY => {
                app.remove_icon();
                app.engine.shutdown();
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(app as *mut App));
                log!("engine stopped");
                PostQuitMessage(0);
                0
            }
            m if m == app.taskbar_created && m != 0 => {
                // Explorer restarted: the icon must be added again.
                app.add_icon();
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Compares a NUL-terminated UTF-16 string with `s`.
unsafe fn wide_eq(p: *const u16, s: &str) -> bool {
    let mut i = 0;
    for c in s.encode_utf16() {
        // SAFETY: stops at the first mismatch, including the terminator.
        if unsafe { *p.add(i) } != c {
            return false;
        }
        i += 1;
    }
    // SAFETY: index i is within the string or at its terminator.
    unsafe { *p.add(i) == 0 }
}

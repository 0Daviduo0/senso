//! Tray icon, context menu and the engine's message loop.
//!
//! A hidden top-level window owns the tray icon and receives device,
//! status and theme notifications. It is not message-only, because
//! message-only windows miss broadcasts such as `TaskbarCreated` and
//! `WM_SETTINGCHANGE`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::Arc;

use senso_proto::input::Battery;
use senso_proto::{Model, Transport};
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

use crate::engine::{DeviceStatus, Engine, HOLD_OFF, HOLD_SHOW};
use crate::hotplug::Hotplug;
use crate::icon::{self, Icon};
use crate::ipc::{self, IpcState, json_str};
use crate::log::log;
use crate::overlay::{Art, Notice, Overlay};
use crate::profiles::{self, Active, ProfileDir};
use crate::settings::Settings;
use crate::win::{Notifier, WM_APP_DEVICES, WM_APP_STATUS, WM_APP_TRAY, wide};
use crate::{anticheat, procs};

const TIMER_RESCAN: usize = 1;
/// Coalesces bursts of device notifications into one rescan.
const RESCAN_DELAY_MS: u32 = 300;
const RETRY_DELAY_MS: u32 = 2100;
/// Looks at running processes and settings files to pick the profile.
const TIMER_TICK: usize = 2;
const TICK_MS: u32 = 1000;
/// Battery level that shows a warning.
/// Battery levels that warn, highest first. Levels arrive in steps of
/// ten (5, 15, 25...), so 10 and 5 fire together at 5%.
const LOW_BATTERY: [u8; 3] = [20, 10, 5];

/// Bluetooth signal, in bars of four, that shows a warning.
const WEAK_SIGNAL: u8 = 1;

/// Segoe Fluent Icons glyphs of the messages without a controller.
const GLYPH_GAME: char = '\u{E7FC}';
const GLYPH_SHIELD: char = '\u{EA18}';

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
    profiles: ProfileDir,
    /// Settings of single controllers.
    controllers: ProfileDir,
    /// Profile in use; `None` before the first tick.
    active: Option<Active>,
    problems: Vec<String>,
    overlay: Option<Overlay>,
    ipc: Arc<IpcState>,
    /// Controllers already warned about a low battery.
    /// Lowest warning given per controller, until it charges.
    low_battery: HashMap<String, u8>,
    /// Controllers already warned about a weak Bluetooth signal.
    weak_signal: HashSet<String>,
    /// Controllers seen charging, to tell when the charge completes.
    charging: HashSet<String>,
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
            profiles: ProfileDir::default(),
            controllers: ProfileDir::default(),
            active: None,
            problems: Vec::new(),
            overlay: Overlay::new(),
            ipc: Arc::new(IpcState::default()),
            low_battery: HashMap::new(),
            weak_signal: HashSet::new(),
            charging: HashSet::new(),
        });
        let app = Box::into_raw(app);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize);
        ipc::start((*app).ipc.clone());
        // The mode is chosen before the first controller is opened.
        (*app).tick();
        (*app).add_icon();
        (*app).rescan();
        SetTimer(hwnd, TIMER_TICK, TICK_MS, None);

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

    /// Shows a message with a glyph of the icon font.
    fn notify(&mut self, title: &str, body: &str, glyph: char) {
        self.show(title, body, Art::Glyph(glyph));
    }

    /// Shows a message with the picture of a controller model.
    fn notify_with(&mut self, title: &str, body: &str, model: Model) {
        self.show(title, body, Art::Controller(model));
    }

    fn show(&mut self, title: &str, body: &str, art: Art) {
        if let Some(o) = &mut self.overlay {
            o.show(Notice {
                title: title.into(),
                body: body.into(),
                art,
            });
        }
    }

    /// Chooses the profile from the running processes and the settings
    /// files, and applies it when it changed.
    fn tick(&mut self) {
        self.profiles.refresh();
        self.controllers
            .refresh_from(profiles::controllers_dir(), "controller settings");
        let exes: HashSet<&str> = self
            .profiles
            .profiles
            .iter()
            .flat_map(|p| p.exes.iter().map(String::as_str))
            .collect();
        let procs = procs::snapshot(|n| exes.contains(n));
        let core = senso_shape::config::read();
        let (active, problems) = profiles::resolve(
            &core,
            &self.profiles.profiles,
            &self.controllers.profiles,
            &procs,
        );
        if problems != self.problems {
            for p in &problems {
                log!("settings: {p}");
            }
            self.problems = problems;
        }
        let prev = self.active.take();
        if prev.as_ref() != Some(&active) {
            self.apply(prev.as_ref(), &active);
        }
        self.active = Some(active);
        self.publish_status();
    }

    fn apply(&mut self, prev: Option<&Active>, a: &Active) {
        if a.virtual_mode != self.engine.virtual_mode()
            && let Err(why) = self.engine.set_virtual_mode(a.virtual_mode)
        {
            log!("virtual mode unavailable: {why}");
        }
        if prev.is_none_or(|p| p.base != a.base || p.controllers != a.controllers) {
            self.engine.publish(a);
            for (serial, t) in &a.controllers {
                if prev.is_none_or(|p| !p.controllers.iter().any(|(s, o)| s == serial && o == t)) {
                    log!(
                        "controller {serial}: own settings, {}",
                        t.config.to_lines().join(", ")
                    );
                }
            }
            let lines = a.base.config.to_lines();
            log!(
                "shaping: {}",
                if lines.is_empty() {
                    "off".into()
                } else {
                    lines.join(", ")
                }
            );
        }
        if let Some(p) = prev {
            let name = a.profile.as_deref().unwrap_or("Predefinito");
            let mode = if self.engine.virtual_mode() {
                "Controller virtuale"
            } else {
                "Passthrough"
            };
            if p.forced_by != a.forced_by {
                match &a.forced_by {
                    Some(f) => self.notify(
                        &format!("Anti-cheat: {}", anticheat::product(f)),
                        "Passthrough finché il gioco resta aperto",
                        GLYPH_SHIELD,
                    ),
                    None => self.notify(
                        "Anti-cheat chiuso",
                        &format!("{name} · {mode}"),
                        GLYPH_SHIELD,
                    ),
                }
            } else if p.profile != a.profile || p.virtual_mode != a.virtual_mode {
                self.notify(&format!("Profilo: {name}"), mode, GLYPH_GAME);
            }
        }
        if prev.is_none_or(|p| p.profile != a.profile) {
            log!("profile: {}", a.profile.as_deref().unwrap_or("default"));
        }
        self.refresh();
    }

    /// Hands the current status to app clients.
    fn publish_status(&self) {
        let opt = |s: Option<&str>| s.map_or("null".to_string(), json_str);
        let a = self.active.as_ref();
        let mut devices = Vec::new();
        for d in self.engine.statuses() {
            let (level, charging) = match d.battery {
                Some(Battery::Charging(p)) => (Some(p), true),
                Some(Battery::Full) => (Some(100), true),
                Some(b) => (b.percent(), false),
                None => (None, false),
            };
            devices.push(format!(
                "{{\"serial\":{},\"product\":{},\"transport\":\"{}\",\"battery\":{},\"charging\":{},\"rate\":{},\"virtual\":{},\"signal\":{}}}",
                json_str(&d.serial),
                json_str(&d.product),
                match d.transport {
                    Transport::Usb => "usb",
                    Transport::Bluetooth => "bluetooth",
                },
                level.map_or("null".into(), |l| l.to_string()),
                charging,
                d.rate,
                d.virtual_pad,
                d.signal.map_or("null".into(), |b| b.to_string())
            ));
        }
        let status = format!(
            "{{\"type\":\"status\",\"version\":\"{}\",\"profile\":{},\"virtual\":{},\"defaultVirtual\":{},\"virtualUnavailable\":{},\"forcedBy\":{},\"devices\":[{}]}}",
            env!("CARGO_PKG_VERSION"),
            opt(a.and_then(|a| a.profile.as_deref())),
            self.engine.virtual_mode(),
            Settings::load().virtual_pad,
            opt(Engine::virtual_unavailable().as_deref()),
            opt(a
                .and_then(|a| a.forced_by.as_deref())
                .map(anticheat::product)),
            devices.join(",")
        );
        self.ipc.set(status, self.engine.live());
    }

    fn refresh(&mut self) {
        let statuses = self.engine.statuses();
        // The power-off countdown first: the message that the controller
        // turned off follows it.
        if let Some(o) = &mut self.overlay {
            match statuses.iter().find_map(|s| s.power_hold.map(|t| (s, t))) {
                Some((s, since)) => o.countdown(
                    &format!("Spegnimento di {}", s.product),
                    "Rilascia il tasto PS per annullare",
                    since + HOLD_SHOW,
                    since + HOLD_OFF,
                ),
                None => o.end_countdown(),
            }
        }
        for (title, body, model) in self.engine.take_events() {
            self.notify_with(&title, &body, model);
        }

        let mut warn = Vec::new();
        let mut weak = Vec::new();
        let mut charged = Vec::new();
        for s in statuses {
            // Warn once at one bar; warn again only after it got good.
            match s.signal {
                Some(b) if b <= WEAK_SIGNAL => {
                    if self.weak_signal.insert(s.serial.clone()) {
                        weak.push((s.product.clone(), s.model));
                    }
                }
                Some(b) if b >= 3 => {
                    self.weak_signal.remove(&s.serial);
                }
                _ => {}
            }
            match s.battery {
                Some(Battery::Discharging(p)) => {
                    let Some(&step) = LOW_BATTERY.iter().rev().find(|&&t| p <= t) else {
                        continue;
                    };
                    let warned = self.low_battery.get(&s.serial).copied().unwrap_or(u8::MAX);
                    if step < warned {
                        self.low_battery.insert(s.serial.clone(), step);
                        warn.push((s.product.clone(), s.model, p));
                    }
                }
                Some(Battery::Charging(_)) => {
                    self.low_battery.remove(&s.serial);
                    self.charging.insert(s.serial.clone());
                }
                Some(Battery::Full) => {
                    self.low_battery.remove(&s.serial);
                    // Only a charge seen happening: not a full controller
                    // that was just plugged in.
                    if self.charging.remove(&s.serial) {
                        charged.push((s.product.clone(), s.model));
                    }
                }
                _ => {}
            }
            if !matches!(s.battery, Some(Battery::Charging(_) | Battery::Full)) {
                self.charging.remove(&s.serial);
            }
        }
        for (name, model) in charged {
            self.notify_with("Carica completata", &format!("{name} · 100%"), model);
        }
        for (name, model, p) in warn {
            let title = if p <= 5 {
                "Batteria quasi esaurita"
            } else {
                "Batteria scarica"
            };
            self.notify_with(title, &format!("{name} · {p}%"), model);
        }
        for (name, model) in weak {
            self.notify_with(
                "Segnale Bluetooth debole",
                &format!("{name} · avvicinalo al PC o usa il cavo"),
                model,
            );
        }
        self.publish_status();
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
            if let Some(a) = &self.active {
                let name = a.profile.as_deref().unwrap_or("Predefinito");
                let mode = match &a.forced_by {
                    Some(f) => format!("passthrough ({})", anticheat::product(f)),
                    None if self.engine.virtual_mode() => "virtuale".into(),
                    None => "passthrough".into(),
                };
                let text = format!("Profilo: {name} · {mode}");
                AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&text).as_ptr());
            }
            let default_virtual = Settings::load().virtual_pad;
            match Engine::virtual_unavailable() {
                Some(why) if !default_virtual => {
                    let text = format!("Controller virtuale: {why}");
                    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&text).as_ptr());
                }
                _ => {
                    let check = if default_virtual { MF_CHECKED } else { 0 };
                    let text = wide("Controller virtuale");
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

    /// Flips the default mode; a game profile or an anti-cheat may still
    /// override it.
    fn toggle_virtual(&mut self) {
        let mut settings = Settings::load();
        settings.virtual_pad = !settings.virtual_pad;
        settings.save();
        self.tick();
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
    let name = &s.product;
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
            WM_TIMER if wparam == TIMER_TICK => {
                app.tick();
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

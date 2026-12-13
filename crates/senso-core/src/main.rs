//! Senso engine. Runs in the user session as a tray process.
//!
//! The engine follows controllers as they connect and disconnect, reads
//! their input at high priority and shows status in the tray.
//!
//! - Passthrough mode: it never writes to the controller, so games keep
//!   full control.
//! - Virtual mode: a virtual wired DualSense stands in for each controller
//!   and the physical one is hidden from games (see `engine`).
//!
//! Per-game profiles pick the mode, deadzones and light (see `profiles`);
//! the app talks to the engine through a named pipe (see `ipc`).
//!
//! Pass `--console` to also log to the terminal that started it.

#![windows_subsystem = "windows"]

mod anticheat;
mod default_output;
mod engine;
mod forward;
mod haptics;
mod hidhide;
mod hotplug;
mod icon;
mod ipc;
mod log;
mod overlay;
mod picture;
mod procs;
mod profiles;
mod settings;
mod shaping;
mod signal;
mod speaker;
mod tray;
mod virt;
mod win;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

use crate::log::log;

fn main() {
    let console = std::env::args().any(|a| a == "--console");
    // SAFETY: plain process setup calls.
    unsafe {
        if console {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    log::init(console);

    // One engine per user session. The handle stays open until exit.
    let name = win::wide(r"Local\Senso.Core");
    // SAFETY: valid NUL-terminated name.
    let _mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        log!("another engine is already running");
        return;
    }

    std::panic::set_hook(Box::new(|info| log!("panic: {info}")));
    log!("senso-core {} started", env!("CARGO_PKG_VERSION"));
    default_output::start();
    std::process::exit(tray::run());
}

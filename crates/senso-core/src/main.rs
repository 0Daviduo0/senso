//! Senso engine. Runs in the user session as a tray process.
//!
//! Phase 2: passthrough. The engine follows controllers as they connect and
//! disconnect, reads their input at high priority and shows status in the
//! tray. It never writes to the controller, so games keep full control.
//!
//! Pass `--console` to also log to the terminal that started it.

#![windows_subsystem = "windows"]

mod engine;
mod hotplug;
mod icon;
mod log;
mod tray;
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
    std::process::exit(tray::run());
}

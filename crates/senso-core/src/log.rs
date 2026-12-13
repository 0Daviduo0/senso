//! Minimal file logger.
//!
//! Writes to `%LOCALAPPDATA%\Senso\logs\core.log` and, when the engine runs
//! with `--console`, to stderr too. The file is cleared at start once it
//! grows past 1 MiB.

use std::fmt::Arguments;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::System::SystemInformation::GetLocalTime;

static FILE: Mutex<Option<File>> = Mutex::new(None);
static ECHO: AtomicBool = AtomicBool::new(false);

const MAX_SIZE: u64 = 1024 * 1024;

/// Log directory, created on demand.
pub fn dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let dir = PathBuf::from(base).join("Senso").join("logs");
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// True when started with `--console`: enables periodic diagnostics.
pub fn verbose() -> bool {
    ECHO.load(Ordering::Relaxed)
}

pub fn init(echo: bool) {
    ECHO.store(echo, Ordering::Relaxed);
    let Some(path) = dir().map(|d| d.join("core.log")) else {
        return;
    };
    let truncate = fs::metadata(&path).is_ok_and(|m| m.len() > MAX_SIZE);
    let file = OpenOptions::new()
        .create(true)
        .append(!truncate)
        .write(true)
        .truncate(truncate)
        .open(path)
        .ok();
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = file;
}

pub fn write(args: Arguments) {
    // SAFETY: GetLocalTime only fills the struct.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {}\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, args
    );
    if ECHO.load(Ordering::Relaxed) {
        eprint!("{line}");
    }
    if let Some(f) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = f.write_all(line.as_bytes());
    }
}

macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(format_args!($($arg)*)) };
}
pub(crate) use log;

//! Named pipe `\\.\pipe\senso` for the app.
//!
//! The engine writes JSON lines; the app only reads. Settings travel the
//! other way through files (`core.ini`, `profiles\*.ini`), which the
//! engine reads again within a second.
//!
//! - `{"type":"status",...}`: controllers, active profile and mode. Sent on
//!   connect, on change and at least once a second.
//! - `{"type":"live","serial":...,"raw":[6],"shaped":[6]}`: sticks and
//!   triggers as `[lx, ly, rx, ry, l2, r2]`, before and after shaping, up
//!   to 60 times a second while they change.

use std::fmt::Write as _;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{PIPE_ACCESS_OUTBOUND, WriteFile};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

use crate::engine::LiveValues;
use crate::log::log;
use crate::win::{Handle, wide};

pub const PIPE_NAME: &str = r"\\.\pipe\senso";
const FRAME: Duration = Duration::from_millis(16);

/// What the tray thread publishes for clients.
#[derive(Default)]
pub struct IpcState {
    status: Mutex<String>,
    live: Mutex<Vec<(String, Arc<LiveValues>)>>,
}

impl IpcState {
    pub fn set(&self, status: String, live: Vec<(String, Arc<LiveValues>)>) {
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = status;
        *self.live.lock().unwrap_or_else(|e| e.into_inner()) = live;
    }
}

/// `s` as a JSON string literal.
pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Starts the listener thread.
pub fn start(state: Arc<IpcState>) {
    let spawned = std::thread::Builder::new()
        .name("senso-ipc".into())
        .spawn(move || listen(&state));
    if let Err(e) = spawned {
        log!("IPC thread failed: {e}");
    }
}

fn listen(state: &Arc<IpcState>) {
    let name = wide(PIPE_NAME);
    loop {
        // SAFETY: valid name; the handle is owned by `Handle` below.
        let h = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_OUTBOUND,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                0,
                0,
                null(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            log!("IPC pipe failed: {}", std::io::Error::last_os_error());
            std::thread::sleep(Duration::from_secs(5));
            continue;
        }
        let pipe = Handle(h);
        // SAFETY: valid pipe handle, synchronous connect.
        let connected = unsafe {
            ConnectNamedPipe(pipe.0, null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED
        };
        if !connected {
            continue;
        }
        let state = state.clone();
        let spawned = std::thread::Builder::new()
            .name("senso-ipc-client".into())
            .spawn(move || serve(&pipe, &state));
        if let Err(e) = spawned {
            log!("IPC client thread failed: {e}");
        }
    }
}

fn write_all(pipe: &Handle, data: &[u8]) -> bool {
    let mut done = 0usize;
    while done < data.len() {
        let mut n = 0u32;
        // SAFETY: buffer valid for the given length.
        let ok = unsafe {
            WriteFile(
                pipe.0,
                data[done..].as_ptr(),
                (data.len() - done) as u32,
                &mut n,
                null_mut(),
            )
        };
        if ok == 0 {
            return false;
        }
        done += n as usize;
    }
    true
}

fn serve(pipe: &Handle, state: &IpcState) {
    let mut last_status = String::new();
    let mut status_at = Instant::now() - Duration::from_secs(10);
    let mut last_live: Vec<(String, [u8; 6], [u8; 6])> = Vec::new();
    let mut out = String::new();
    loop {
        out.clear();
        let status = state
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if status != last_status || status_at.elapsed() >= Duration::from_secs(1) {
            out.push_str(&status);
            out.push('\n');
            last_status = status;
            status_at = Instant::now();
        }
        let live = state.live.lock().unwrap_or_else(|e| e.into_inner()).clone();
        last_live.retain(|(s, _, _)| live.iter().any(|(l, _)| l == s));
        for (serial, values) in &live {
            let (raw, shaped) = values.get();
            let known = last_live.iter_mut().find(|(s, _, _)| s == serial);
            match known {
                Some(k) if k.1 == raw && k.2 == shaped => continue,
                Some(k) => (k.1, k.2) = (raw, shaped),
                None => last_live.push((serial.clone(), raw, shaped)),
            }
            let _ = writeln!(
                out,
                "{{\"type\":\"live\",\"serial\":{},\"raw\":{:?},\"shaped\":{:?}}}",
                json_str(serial),
                raw,
                shaped
            );
        }
        if !out.is_empty() && !write_all(pipe, out.as_bytes()) {
            break;
        }
        std::thread::sleep(FRAME);
    }
    // SAFETY: our pipe handle; closed by `Handle` afterwards.
    unsafe { DisconnectNamedPipe(pipe.0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_escaping() {
        assert_eq!(json_str(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(json_str("x\u{1}"), r#""x\u0001""#);
    }
}

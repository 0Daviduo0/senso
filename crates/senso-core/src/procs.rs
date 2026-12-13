//! Running processes, for profile matching.

use std::mem::size_of;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::win::from_wide;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    /// Executable file name, lower case.
    pub name: String,
    /// Creation time in 100 ns units, 0 when unknown or not asked for.
    pub started: u64,
}

fn creation_time(pid: u32) -> u64 {
    // SAFETY: the handle is checked and closed; out pointers are valid.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return 0;
        }
        let mut t = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut t;
        let ok = GetProcessTimes(h, created, exited, kernel, user);
        CloseHandle(h);
        if ok == 0 {
            return 0;
        }
        (u64::from(t[0].dwHighDateTime) << 32) | u64::from(t[0].dwLowDateTime)
    }
}

/// Every running process. The creation time is read only for the names
/// `wanted` accepts, since it costs a handle per process.
pub fn snapshot(wanted: impl Fn(&str) -> bool) -> Vec<Process> {
    let mut out = Vec::new();
    // SAFETY: snapshot handle checked and closed; the entry has its size set.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..std::mem::zeroed()
        };
        let mut ok = Process32FirstW(snap, &mut e);
        while ok != 0 {
            let name = from_wide(&e.szExeFile).to_lowercase();
            let started = if wanted(&name) {
                creation_time(e.th32ProcessID)
            } else {
                0
            };
            out.push(Process { name, started });
            ok = Process32NextW(snap, &mut e);
        }
        CloseHandle(snap);
    }
    out
}

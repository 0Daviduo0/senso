//! HidHide client: hides the physical controller from games while the
//! virtual one stands in for it.
//!
//! Talks to the driver's control device `\\.\HidHide` with the IOCTLs from
//! its public API documentation (docs.nefarius.at/projects/HidHide). Lists
//! travel as UTF-16 multi-strings.
//!
//! Every change is first written to a journal file. If the engine dies
//! with the controller hidden, the next start reads the journal and undoes
//! the changes, so the controller never stays invisible to everything.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, GENERIC_READ};

use crate::log::log;
use crate::win::{self, Handle, ctl_code};

const DEVICE_TYPE: u32 = 32769;
const METHOD_BUFFERED: u32 = 0;
const FILE_READ_DATA: u32 = 1;

const fn code(function: u32) -> u32 {
    ctl_code(DEVICE_TYPE, function, METHOD_BUFFERED, FILE_READ_DATA)
}

const GET_WHITELIST: u32 = code(2048);
const SET_WHITELIST: u32 = code(2049);
const GET_BLACKLIST: u32 = code(2050);
const SET_BLACKLIST: u32 = code(2051);
const GET_ACTIVE: u32 = code(2052);
const SET_ACTIVE: u32 = code(2053);
const GET_WLINVERSE: u32 = code(2054);

/// The control device admits one handle at a time: wait briefly for
/// whoever holds it (the HidHide configuration app, for instance).
fn open() -> io::Result<Handle> {
    let start = std::time::Instant::now();
    loop {
        match Handle::open(r"\\.\HidHide", GENERIC_READ) {
            Err(e)
                if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
                    && start.elapsed().as_millis() < 500 =>
            {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            r => return r,
        }
    }
}

/// Why hiding cannot work, or `None` when HidHide is usable.
pub fn unavailable() -> Option<String> {
    match open() {
        Ok(_) => None,
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
            Some("HidHide è occupato da un altro programma".into())
        }
        Err(_) => Some("HidHide non è installato".into()),
    }
}

fn get_list(h: &Handle, code: u32) -> io::Result<Vec<String>> {
    // Without an output buffer the driver reports the size it needs.
    let need = h.ioctl(code, &[], &mut [])?;
    if need == 0 {
        return Ok(Vec::new());
    }
    let mut buf = vec![0u8; need];
    let n = h.ioctl(code, &[], &mut buf)?;
    let w: Vec<u16> = buf[..n]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    Ok(String::from_utf16_lossy(&w)
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}

fn set_list(h: &Handle, code: u32, items: &[String]) -> io::Result<()> {
    let mut w: Vec<u16> = Vec::new();
    for s in items {
        w.extend(s.encode_utf16());
        w.push(0);
    }
    w.push(0);
    let bytes: Vec<u8> = w.iter().flat_map(|c| c.to_le_bytes()).collect();
    h.ioctl(code, &bytes, &mut [])?;
    Ok(())
}

fn get_bool(h: &Handle, code: u32) -> io::Result<bool> {
    let mut b = [0u8; 1];
    h.ioctl(code, &[], &mut b)?;
    Ok(b[0] != 0)
}

fn set_bool(h: &Handle, code: u32, v: bool) -> io::Result<()> {
    h.ioctl(code, &[v as u8], &mut [])?;
    Ok(())
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// One change the engine made, as recorded in the journal.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    Device(String),
    App(String),
    Active,
}

impl Change {
    fn line(&self) -> String {
        match self {
            Change::Device(id) => format!("device {id}"),
            Change::App(path) => format!("app {path}"),
            Change::Active => "active".into(),
        }
    }

    fn parse(line: &str) -> Option<Self> {
        match line.split_once(' ') {
            Some(("device", id)) => Some(Change::Device(id.to_owned())),
            Some(("app", path)) => Some(Change::App(path.to_owned())),
            None if line == "active" => Some(Change::Active),
            _ => None,
        }
    }
}

fn journal_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let dir = PathBuf::from(base).join("Senso");
    fs::create_dir_all(&dir).ok()?;
    Some(dir.join("hidhide.journal"))
}

/// Appends `change` to the journal and flushes it to disk.
fn record(change: &Change) -> io::Result<()> {
    let path = journal_path().ok_or_else(|| io::Error::other("no journal location"))?;
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(f, "{}", change.line())?;
    f.sync_all()
}

fn read_journal() -> Vec<Change> {
    journal_path()
        .and_then(|p| fs::read_to_string(p).ok())
        .map(|s| s.lines().filter_map(Change::parse).collect())
        .unwrap_or_default()
}

/// Hides devices from every process except this one. Changes are
/// journaled before they are made, and only what was not already set is
/// changed and recorded.
pub struct Hider {
    exe: Option<String>,
}

impl Hider {
    pub fn new() -> Self {
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| win::dos_device_path(&p.to_string_lossy()));
        Self { exe }
    }

    /// Hides the devices `ids` (instance ids) and turns hiding on.
    pub fn hide(&self, ids: &[String]) -> io::Result<()> {
        let h = open()?;
        // Allow ourselves first, or we would lose the controller too. With
        // the inverse mode on, the list names who may NOT see hidden devices.
        if let Some(exe) = &self.exe
            && !get_bool(&h, GET_WLINVERSE).unwrap_or(false)
        {
            let mut apps = get_list(&h, GET_WHITELIST)?;
            if !apps.iter().any(|a| same(a, exe)) {
                record(&Change::App(exe.clone()))?;
                apps.push(exe.clone());
                set_list(&h, SET_WHITELIST, &apps)?;
            }
        }
        let mut devices = get_list(&h, GET_BLACKLIST)?;
        let mut added = false;
        for id in ids {
            if !devices.iter().any(|d| same(d, id)) {
                record(&Change::Device(id.clone()))?;
                devices.push(id.clone());
                added = true;
            }
        }
        if added {
            set_list(&h, SET_BLACKLIST, &devices)?;
        }
        if !get_bool(&h, GET_ACTIVE)? {
            record(&Change::Active)?;
            set_bool(&h, SET_ACTIVE, true)?;
        }
        if added {
            log!("hidden from games: {}", ids.join(", "));
        }
        Ok(())
    }
}

/// Undoes every journaled change and deletes the journal. Safe to call at
/// any time; does nothing without a journal.
pub fn restore() -> io::Result<()> {
    let changes = read_journal();
    if changes.is_empty() {
        if let Some(p) = journal_path() {
            let _ = fs::remove_file(p);
        }
        return Ok(());
    }
    let h = open()?;
    let is_device = |d: &str| {
        changes
            .iter()
            .any(|c| matches!(c, Change::Device(id) if same(id, d)))
    };
    let devices: Vec<String> = get_list(&h, GET_BLACKLIST)?
        .into_iter()
        .filter(|d| !is_device(d))
        .collect();
    set_list(&h, SET_BLACKLIST, &devices)?;
    let is_app = |a: &str| {
        changes
            .iter()
            .any(|c| matches!(c, Change::App(p) if same(p, a)))
    };
    let apps: Vec<String> = get_list(&h, GET_WHITELIST)?
        .into_iter()
        .filter(|a| !is_app(a))
        .collect();
    set_list(&h, SET_WHITELIST, &apps)?;
    if changes.contains(&Change::Active) {
        set_bool(&h, SET_ACTIVE, false)?;
    }
    if let Some(p) = journal_path() {
        fs::remove_file(p)?;
    }
    log!("HidHide restored ({} changes undone)", changes.len());
    Ok(())
}

/// Instance ids to hide for the HID collection at `path`: the collection
/// and its parent (the Bluetooth or USB device node).
pub fn ids_for(path: &str) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(id) = win::interface_instance_id(path) {
        if let Some(parent) = win::parent_instance_id(&id) {
            ids.push(parent);
        }
        ids.push(id);
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_lines_round_trip() {
        for c in [
            Change::Device(
                r"HID\{00001124-0000-1000-8000-00805f9b34fb}_VID&0002054c_PID&0ce6\9&1".into(),
            ),
            Change::App(r"\Device\HarddiskVolume3\Senso\senso-core.exe".into()),
            Change::Active,
        ] {
            assert_eq!(Change::parse(&c.line()), Some(c));
        }
        assert_eq!(Change::parse("garbage"), None);
    }

    #[test]
    fn ioctl_codes() {
        // Values from HidHide's API documentation.
        assert_eq!(GET_WHITELIST, 0x8001_6000);
        assert_eq!(SET_ACTIVE, 0x8001_6014);
    }
}

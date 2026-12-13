//! Attaching the virtual controller through the usbip-win2 client driver.
//!
//! The driver's control interface takes `PLUGIN_HARDWARE_ONCE` with the
//! server's host, port and bus id; it connects, imports the device and
//! completes the request with the virtual hub port. `PLUGOUT_HARDWARE`
//! with that port removes the device again.
//!
//! The request layout changed between releases (see `include/usbip/vhci.h`
//! in usbip-win2), and the driver rejects a request whose size field is not
//! its own `sizeof`. The layout is picked from the installed package's
//! version; `usbip.exe attach` is the fallback when the version is unknown
//! or the request is refused.

use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows_sys::core::GUID;

use crate::log::log;
use crate::win::{self, Handle, ctl_code};

/// `GUID_DEVINTERFACE_USBIP_VHCI`.
const GUID_VHCI: GUID = GUID::from_u128(0xB4030C06_DC5F_4FCC_87EB_E5515A0935C0);

const FILE_DEVICE_UNKNOWN: u32 = 0x22;
const METHOD_BUFFERED: u32 = 0;
const FILE_READ_WRITE_DATA: u32 = 3;
const PLUGOUT_HARDWARE: u32 = ctl_code(
    FILE_DEVICE_UNKNOWN,
    0x801,
    METHOD_BUFFERED,
    FILE_READ_WRITE_DATA,
);
const PLUGIN_HARDWARE_ONCE: u32 = ctl_code(
    FILE_DEVICE_UNKNOWN,
    0x806,
    METHOD_BUFFERED,
    FILE_READ_WRITE_DATA,
);

/// Known to corrupt memory: never used.
const BROKEN: [u16; 4] = [0, 9, 7, 8];

/// One release's `vhci::ioctl::plugin_hardware`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    size: usize,
    /// Offset of `busid[32]`; `service[32]` and `host[1025]` follow.
    busid: usize,
    /// Offset of `wsk_events`, when the release has it.
    wsk_events: Option<usize>,
}

/// 0.9.8.1: `size`, `port`, `location_hash`, strings, `serial[16]`,
/// `wsk_events`. The location struct is padded to 1100 bytes.
const V0_9_8_1: Layout = Layout {
    size: 1124,
    busid: 12,
    wsk_events: Some(1120),
};
/// 0.9.8.0: no `location_hash`.
const V0_9_8_0: Layout = Layout {
    size: 1120,
    busid: 8,
    wsk_events: Some(1116),
};
/// 0.9.7.7 and earlier 0.9.7: no serial, no `wsk_events`.
const V0_9_7: Layout = Layout {
    size: 1100,
    busid: 8,
    wsk_events: None,
};

fn layout_for(version: [u16; 4]) -> Option<Layout> {
    match version {
        [0, 9, 8, 1] => Some(V0_9_8_1),
        [0, 9, 8, 0] => Some(V0_9_8_0),
        [0, 9, 7, r] if r < BROKEN[3] => Some(V0_9_7),
        _ => None,
    }
}

fn plugin_request(layout: Layout, host: &str, service: &str, busid: &str) -> Vec<u8> {
    let mut r = vec![0u8; layout.size];
    r[..4].copy_from_slice(&(layout.size as u32).to_le_bytes());
    let mut put = |at: usize, len: usize, s: &str| {
        let b = s.as_bytes();
        let n = b.len().min(len - 1);
        r[at..at + n].copy_from_slice(&b[..n]);
    };
    put(layout.busid, 32, busid);
    put(layout.busid + 32, 32, service);
    put(layout.busid + 64, 1025, host);
    // Low-latency receive: small reports at a high rate, as for a HID pad.
    if let Some(at) = layout.wsk_events {
        r[at] = 1;
    }
    r
}

/// Version of the installed usbip-win2 package. The driver binary carries
/// no version resource, so it is read from `usbip.exe`, which ships with it.
pub fn driver_version() -> Option<[u16; 4]> {
    static VERSION: OnceLock<Option<[u16; 4]>> = OnceLock::new();
    *VERSION.get_or_init(|| win::file_version(&usbip_exe().to_string_lossy()))
}

/// Why the virtual controller cannot be used, or `None` when it can.
pub fn unavailable() -> Option<String> {
    let Some(v) = driver_version() else {
        return Some("usbip-win2 non è installato".into());
    };
    if v == BROKEN {
        return Some(format!(
            "usbip-win2 {}.{}.{}.{} ha un bug noto: aggiornalo",
            v[0], v[1], v[2], v[3]
        ));
    }
    if win::interface_paths(&GUID_VHCI).is_empty() {
        return Some("il driver usbip-win2 non è attivo".into());
    }
    None
}

fn open() -> io::Result<Handle> {
    let path = win::interface_paths(&GUID_VHCI)
        .into_iter()
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "usbip-win2 not present"))?;
    Handle::open(&path, GENERIC_READ | GENERIC_WRITE)
}

/// Attaches the device served at `127.0.0.1:port` under `busid`. Blocks
/// until the driver has imported it. Returns the virtual hub port.
pub fn attach(port: u16, busid: &str) -> io::Result<i32> {
    let service = port.to_string();
    let version = driver_version();
    if let Some(layout) = version.and_then(layout_for) {
        let dev = open()?;
        let req = plugin_request(layout, "127.0.0.1", &service, busid);
        let mut out = req.clone();
        match dev.ioctl(PLUGIN_HARDWARE_ONCE, &req, &mut out) {
            Ok(_) => {
                let hub_port = i32::from_le_bytes([out[4], out[5], out[6], out[7]]);
                if hub_port > 0 {
                    return Ok(hub_port);
                }
                log!("usbip attach returned no port, trying usbip.exe");
            }
            Err(e) => log!("usbip attach ioctl failed ({e}), trying usbip.exe"),
        }
    } else {
        log!("usbip-win2 version {version:?} not known, using usbip.exe");
    }
    attach_with_cli(&service, busid)
}

fn usbip_exe() -> PathBuf {
    let base = std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
    PathBuf::from(base).join("USBip").join("usbip.exe")
}

fn attach_with_cli(service: &str, busid: &str) -> io::Result<i32> {
    let out = Command::new(usbip_exe())
        .args(["--tcp-port", service, "attach", "--terse", "--once"])
        .args([
            "--receive-mode",
            "low-latency",
            "-r",
            "127.0.0.1",
            "-b",
            busid,
        ])
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    match text.trim().parse::<i32>() {
        Ok(p) if out.status.success() && p > 0 => Ok(p),
        _ => Err(io::Error::other(format!(
            "usbip.exe attach failed: {} {}",
            text.trim(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}

/// Removes the device on virtual hub port `port`.
pub fn detach(port: i32) -> io::Result<()> {
    let dev = open()?;
    let mut req = [0u8; 8];
    req[..4].copy_from_slice(&8u32.to_le_bytes());
    req[4..].copy_from_slice(&port.to_le_bytes());
    dev.ioctl(PLUGOUT_HARDWARE, &req, &mut [])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_by_version() {
        assert_eq!(layout_for([0, 9, 8, 1]), Some(V0_9_8_1));
        assert_eq!(layout_for([0, 9, 8, 0]), Some(V0_9_8_0));
        assert_eq!(layout_for([0, 9, 7, 7]), Some(V0_9_7));
        assert_eq!(layout_for([0, 9, 7, 8]), None);
        assert_eq!(layout_for([0, 9, 9, 0]), None);
    }

    #[test]
    fn request_0_9_8_1() {
        let r = plugin_request(V0_9_8_1, "127.0.0.1", "50000", "1-1");
        assert_eq!(r.len(), 1124);
        assert_eq!(u32::from_le_bytes([r[0], r[1], r[2], r[3]]), 1124);
        assert_eq!(&r[12..16], b"1-1\0");
        assert_eq!(&r[44..50], b"50000\0");
        assert_eq!(&r[76..86], b"127.0.0.1\0");
        // serial[16] at 1104 stays empty: the device's own serial is used.
        assert!(r[1104..1120].iter().all(|&b| b == 0));
        assert_eq!(r[1120], 1);
    }

    #[test]
    fn ioctl_codes() {
        // CTL_CODE(FILE_DEVICE_UNKNOWN, 0x806, METHOD_BUFFERED, FILE_READ_DATA | FILE_WRITE_DATA)
        assert_eq!(PLUGIN_HARDWARE_ONCE, 0x0022_E018);
        assert_eq!(PLUGOUT_HARDWARE, 0x0022_E004);
    }
}

//! Device manager.
//!
//! One reader thread per controller. In passthrough mode a thread only
//! reads: it never writes output reports, so the game that also has the
//! controller open stays in full control of triggers, lights and motors.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use senso_hid::{DeviceInfo, HidDevice};
use senso_proto::Transport;
use senso_proto::feature;
use senso_proto::input::{Battery, Format, InputState, ParseError};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};

use crate::log::log;
use crate::win::{Notifier, wide};

/// What the UI needs to know about one controller.
#[derive(Debug, Clone)]
pub struct DeviceStatus {
    pub product: String,
    pub transport: Transport,
    pub connected: bool,
    pub battery: Option<Battery>,
    /// Input reports per second, measured over the last second.
    pub rate: u32,
}

struct Slot {
    status: Arc<Mutex<DeviceStatus>>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    started: Instant,
}

pub struct Engine {
    slots: HashMap<String, Slot>,
    notify: Notifier,
}

/// A reader that dies sooner than this is not restarted at once, to avoid
/// a tight loop on a device that keeps failing.
const RESTART_BACKOFF: Duration = Duration::from_secs(2);

impl Engine {
    pub fn new(notify: Notifier) -> Self {
        Self {
            slots: HashMap::new(),
            notify,
        }
    }

    /// Matches reader threads to the controllers present. Returns true when
    /// a failed reader is waiting for its backoff, so the caller retries.
    pub fn rescan(&mut self) -> bool {
        let devices = match senso_hid::enumerate() {
            Ok(d) => d,
            Err(e) => {
                log!("enumerate failed: {e}");
                return true;
            }
        };
        let mut retry = false;

        // Forget readers whose device is gone or whose thread ended. A
        // reader that failed quickly keeps its slot until the backoff ends,
        // which blocks an immediate restart.
        self.slots.retain(|path, slot| {
            let present = devices.iter().any(|d| &d.path == path);
            if !present {
                slot.stop.store(true, Ordering::Relaxed);
            }
            if !slot.thread.is_finished() {
                // A detached reader of a removed device ends on its own.
                return present;
            }
            if present && slot.started.elapsed() < RESTART_BACKOFF {
                retry = true;
                return true;
            }
            false
        });

        for info in devices {
            if self.slots.contains_key(&info.path) {
                continue;
            }
            log!(
                "controller found: {} via {:?} ({})",
                info.product,
                info.transport,
                info.serial
            );
            let slot = self.spawn(info.clone());
            self.slots.insert(info.path, slot);
        }
        retry
    }

    fn spawn(&self, info: DeviceInfo) -> Slot {
        let status = Arc::new(Mutex::new(DeviceStatus {
            product: info.product.clone(),
            transport: info.transport,
            connected: true,
            battery: None,
            rate: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (status, stop, notify) = (status.clone(), stop.clone(), self.notify);
            std::thread::Builder::new()
                .name("senso-reader".into())
                .spawn(move || {
                    reader(info, &status, &stop, notify);
                    lock(&status).connected = false;
                    notify.status_changed();
                })
                .expect("spawn reader thread")
        };
        Slot {
            status,
            stop,
            thread,
            started: Instant::now(),
        }
    }

    /// Connected controllers, in no particular order.
    pub fn statuses(&self) -> Vec<DeviceStatus> {
        self.slots
            .values()
            .map(|s| lock(&s.status).clone())
            .filter(|s| s.connected)
            .collect()
    }

    pub fn shutdown(&mut self) {
        for slot in self.slots.values() {
            slot.stop.store(true, Ordering::Relaxed);
        }
        for (_, slot) in self.slots.drain() {
            let _ = slot.thread.join();
        }
    }
}

fn lock(m: &Mutex<DeviceStatus>) -> std::sync::MutexGuard<'_, DeviceStatus> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Raises the calling thread to the MMCSS "Games" class for its lifetime.
struct MmcssGuard(HANDLE);

impl MmcssGuard {
    fn games() -> Option<Self> {
        let task = wide("Games");
        let mut index = 0u32;
        // SAFETY: valid NUL-terminated string and out pointer.
        let h = unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index) };
        (!h.is_null()).then_some(Self(h))
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        // SAFETY: handle returned by AvSetMmThreadCharacteristicsW.
        unsafe { AvRevertMmThreadCharacteristics(self.0) };
    }
}

/// How long a Bluetooth controller may stay silent before the full-report
/// request is repeated.
const SILENCE: Duration = Duration::from_secs(1);

fn reader(info: DeviceInfo, status: &Mutex<DeviceStatus>, stop: &AtomicBool, notify: Notifier) {
    let mut device = match HidDevice::open(&info) {
        Ok(d) => d,
        Err(e) => {
            log!("open failed for {}: {e}", info.serial);
            return;
        }
    };
    let bluetooth = info.transport == Transport::Bluetooth;
    let request_full = |d: &HidDevice| {
        if let Err(e) = d.get_feature(feature::CALIBRATION_ID) {
            log!("feature 0x05 failed: {e}");
        }
    };
    if bluetooth {
        request_full(&device);
    }
    let _mmcss = MmcssGuard::games();
    if _mmcss.is_none() {
        log!("MMCSS unavailable, reading at normal priority");
    }
    log!("controller {}: reading", info.serial);

    let mut buf = vec![0u8; info.input_len];
    let mut last_report = Instant::now();
    let mut last_request = Instant::now();
    let mut window = Instant::now();
    let mut count = 0u32;
    let mut crc_errors = 0u32;
    let mut last_battery: Option<Battery> = None;
    let mut seconds = 0u32;

    while !stop.load(Ordering::Relaxed) {
        let n = match device.read_timeout(&mut buf, 250) {
            Ok(Some(n)) => n,
            Ok(None) => {
                if bluetooth
                    && last_report.elapsed() > SILENCE
                    && last_request.elapsed() > SILENCE * 2
                {
                    request_full(&device);
                    last_request = Instant::now();
                }
                continue;
            }
            Err(e) => {
                log!("controller {} disconnected: {e}", info.serial);
                return;
            }
        };
        last_report = Instant::now();
        count += 1;

        match InputState::parse(&buf[..n], bluetooth) {
            Ok(state) if state.format == Format::Full => {
                if Some(state.battery) != last_battery {
                    log!("controller {}: battery {:?}", info.serial, state.battery);
                    last_battery = Some(state.battery);
                    lock(status).battery = Some(state.battery);
                    notify.status_changed();
                }
            }
            Ok(_) => {
                // Reduced Bluetooth report: ask again for full reports.
                if bluetooth && last_request.elapsed() > SILENCE {
                    request_full(&device);
                    last_request = Instant::now();
                }
            }
            Err(ParseError::BadCrc) => crc_errors += 1,
            Err(e) => log!("unexpected report: {e:?}"),
        }

        if window.elapsed() >= Duration::from_secs(1) {
            lock(status).rate = count;
            seconds += 1;
            if crate::log::verbose() && seconds.is_multiple_of(5) {
                log!("controller {}: {count} reports/s", info.serial);
            }
            if crc_errors > 0 {
                log!("{crc_errors} reports with a bad CRC in the last second");
            }
            count = 0;
            crc_errors = 0;
            window = Instant::now();
        }
    }
}

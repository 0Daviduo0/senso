//! Device manager.
//!
//! One reader thread per controller. In passthrough mode a thread only
//! reads: it never writes output reports, so the game that also has the
//! controller open stays in full control of triggers, lights and motors.
//!
//! In virtual mode each controller gets a virtual wired DualSense (see
//! `virt`), the physical one is hidden from games with HidHide, input is
//! forwarded to the virtual pad, after the deadzones and curves of
//! `shaping`, and the game's output comes back to the physical controller
//! (see `forward`).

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

use crate::forward::Link;
use crate::hidhide::{self, Hider};
use crate::log::log;
use crate::shaping::ShapeStore;
use crate::virt::{self, SERIAL_PREFIX};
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
    /// A virtual controller stands in for this one and the driver uses it.
    pub virtual_pad: bool,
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
    /// Virtual mode, read by every reader thread.
    virtual_mode: Arc<AtomicBool>,
    hider: Hider,
    /// Deadzones and curves applied to the virtual controller's input.
    shaping: Arc<ShapeStore>,
}

/// A reader that dies sooner than this is not restarted at once, to avoid
/// a tight loop on a device that keeps failing.
const RESTART_BACKOFF: Duration = Duration::from_secs(2);

impl Engine {
    pub fn new(notify: Notifier) -> Self {
        // Undo what a previous run left hidden, e.g. after a crash.
        if let Err(e) = hidhide::restore() {
            log!("HidHide restore failed: {e}");
        }
        Self {
            slots: HashMap::new(),
            notify,
            virtual_mode: Arc::new(AtomicBool::new(false)),
            hider: Hider::new(),
            shaping: Arc::new(ShapeStore::load()),
        }
    }

    /// Picks up changes to the shaping settings in `core.ini`.
    pub fn reload_shaping(&self) {
        self.shaping.reload_if_changed();
    }

    /// Why virtual mode cannot run, or `None` when it can.
    pub fn virtual_unavailable() -> Option<String> {
        virt::vhci::unavailable().or_else(hidhide::unavailable)
    }

    pub fn virtual_mode(&self) -> bool {
        self.virtual_mode.load(Ordering::Relaxed)
    }

    /// Turns virtual mode on or off. Fails, leaving it off, when usbip-win2
    /// or HidHide is missing.
    pub fn set_virtual_mode(&mut self, on: bool) -> Result<(), String> {
        if on {
            if let Some(why) = Self::virtual_unavailable() {
                return Err(why);
            }
            self.virtual_mode.store(true, Ordering::Relaxed);
            let paths: Vec<String> = self.slots.keys().cloned().collect();
            for path in paths {
                self.hide(&path);
            }
            log!("virtual mode on");
        } else {
            self.virtual_mode.store(false, Ordering::Relaxed);
            if let Err(e) = hidhide::restore() {
                log!("HidHide restore failed: {e}");
            }
            log!("virtual mode off");
        }
        Ok(())
    }

    fn hide(&self, path: &str) {
        let ids = hidhide::ids_for(path);
        if ids.is_empty() {
            log!("no instance id for {path}");
            return;
        }
        if let Err(e) = self.hider.hide(&ids) {
            log!("HidHide: {e}");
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
            if self.slots.contains_key(&info.path) || info.serial.starts_with(SERIAL_PREFIX) {
                continue;
            }
            log!(
                "controller found: {} via {:?} ({})",
                info.product,
                info.transport,
                info.serial
            );
            if self.virtual_mode() {
                self.hide(&info.path);
            }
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
            virtual_pad: false,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (status, stop, notify) = (status.clone(), stop.clone(), self.notify);
            let virtual_mode = self.virtual_mode.clone();
            let shaping = self.shaping.clone();
            std::thread::Builder::new()
                .name("senso-reader".into())
                .spawn(move || {
                    reader(info, &status, &stop, &virtual_mode, &shaping, notify);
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
        // Virtual pads are gone with their readers: show the controllers
        // to games again.
        if let Err(e) = hidhide::restore() {
            log!("HidHide restore failed: {e}");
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

/// A virtual pad the driver has not taken within this time is recreated.
const ATTACH_TIMEOUT: Duration = Duration::from_secs(10);

fn reader(
    info: DeviceInfo,
    status: &Mutex<DeviceStatus>,
    stop: &AtomicBool,
    virtual_mode: &AtomicBool,
    shaping: &ShapeStore,
    notify: Notifier,
) {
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
    let mut link: Option<(Link, Instant)> = None;
    let mut next_attempt = Instant::now();
    let mut usb = [0u8; senso_proto::input::USB_LEN];
    let mut shaper = (0, Arc::new(senso_shape::Shaper::new(&Default::default())));

    while !stop.load(Ordering::Relaxed) {
        if virtual_mode.load(Ordering::Relaxed) {
            let stale = link
                .as_ref()
                .is_some_and(|(l, since)| !l.pad.connected() && since.elapsed() > ATTACH_TIMEOUT);
            if stale {
                log!(
                    "controller {}: virtual controller lost, recreating",
                    info.serial
                );
                link = None;
            }
            if link.is_none() && Instant::now() >= next_attempt {
                match Link::create(&device) {
                    Ok(l) => link = Some((l, Instant::now())),
                    Err(e) => log!("controller {}: virtual controller failed: {e}", info.serial),
                }
                next_attempt = Instant::now() + ATTACH_TIMEOUT;
            }
        } else if link.take().is_some() {
            set_virtual(status, false, notify);
            next_attempt = Instant::now();
        }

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

        if let Some((l, _)) = &link
            && senso_proto::bridge::usb_input(&buf[..n], bluetooth, &mut usb).is_ok()
        {
            shaping.refresh(&mut shaper);
            shaper.1.apply(&mut usb);
            l.pad.push_input(&usb);
        }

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
            let attached = link.as_ref().is_some_and(|(l, _)| l.pad.connected());
            if lock(status).virtual_pad != attached {
                set_virtual(status, attached, notify);
            }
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

fn set_virtual(status: &Mutex<DeviceStatus>, on: bool, notify: Notifier) {
    lock(status).virtual_pad = on;
    notify.status_changed();
}

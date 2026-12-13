//! Device manager.
//!
//! One reader thread per controller. In passthrough mode a thread only
//! reads: it never writes output reports, so the game that also has the
//! controller open stays in full control of triggers, lights and motors.
//!
//! In virtual mode each controller gets a virtual wired controller of its
//! own model, DualSense or DualShock 4 (see `virt`), the physical one is hidden from games with HidHide, input is
//! forwarded to the virtual pad, after the deadzones and curves of
//! `shaping`, and the game's output comes back to the physical controller
//! (see `forward`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use senso_hid::{DeviceInfo, HidDevice};
use senso_proto::feature;
use senso_proto::input::{Battery, Format, InputState, ParseError};
use senso_proto::{Model, Transport, bridge, ds4};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};

use crate::forward::Link;
use crate::hidhide::{self, Hider};
use crate::log::log;
use crate::profiles::Active;
use crate::settings::Settings;
use crate::shaping::ShapeStore;
use crate::virt::{self, SERIAL_PREFIX};
use crate::win::{Notifier, wide};

/// What the UI needs to know about one controller.
#[derive(Debug, Clone)]
pub struct DeviceStatus {
    pub serial: String,
    /// Display name: "DualSense", "DualSense Edge" or "DualShock 4".
    pub product: String,
    pub transport: Transport,
    pub connected: bool,
    pub battery: Option<Battery>,
    /// Input reports per second, measured over the last second.
    pub rate: u32,
    /// A virtual controller stands in for this one and the driver uses it.
    pub virtual_pad: bool,
}

/// Latest stick and trigger values of one controller, for the app's live
/// preview: `[lx, ly, rx, ry, l2, r2]` packed little-endian.
#[derive(Default)]
pub struct LiveValues {
    raw: AtomicU64,
    shaped: AtomicU64,
}

fn pack(v: [u8; 6]) -> u64 {
    let mut b = [0u8; 8];
    b[..6].copy_from_slice(&v);
    u64::from_le_bytes(b)
}

fn unpack(v: u64) -> [u8; 6] {
    let b = v.to_le_bytes();
    [b[0], b[1], b[2], b[3], b[4], b[5]]
}

impl LiveValues {
    /// (raw, shaped).
    pub fn get(&self) -> ([u8; 6], [u8; 6]) {
        (
            unpack(self.raw.load(Ordering::Relaxed)),
            unpack(self.shaped.load(Ordering::Relaxed)),
        )
    }

    fn set(&self, raw: [u8; 6], shaped: [u8; 6]) {
        self.raw.store(pack(raw), Ordering::Relaxed);
        self.shaped.store(pack(shaped), Ordering::Relaxed);
    }
}

struct Slot {
    status: Arc<Mutex<DeviceStatus>>,
    live: Arc<LiveValues>,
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
    /// Deadzones, curves and light of the active profile.
    shaping: Arc<ShapeStore>,
    /// Messages for the overlay, such as a controller connecting.
    events: Vec<(String, String)>,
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
            shaping: Arc::new(ShapeStore::new()),
            events: Vec::new(),
        }
    }

    /// Hands the active profile's shaping and light to the readers.
    pub fn publish(&self, active: &Active) {
        self.shaping.publish(&active.config, active.light);
    }

    /// Overlay messages gathered since the last call.
    pub fn take_events(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.events)
    }

    /// Live values of each connected controller, by serial.
    pub fn live(&self) -> Vec<(String, Arc<LiveValues>)> {
        self.slots
            .values()
            .filter(|s| lock(&s.status).connected)
            .map(|s| (lock(&s.status).serial.clone(), s.live.clone()))
            .collect()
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
            let name = display_name(&info);
            let link = match info.transport {
                Transport::Usb => "USB",
                Transport::Bluetooth => "Bluetooth",
            };
            self.events
                .push((format!("{name} collegato"), link.to_string()));
            let slot = self.spawn(info.clone());
            self.slots.insert(info.path, slot);
        }
        retry
    }

    fn spawn(&self, info: DeviceInfo) -> Slot {
        let status = Arc::new(Mutex::new(DeviceStatus {
            serial: info.serial.clone(),
            product: display_name(&info).to_string(),
            transport: info.transport,
            connected: true,
            battery: None,
            rate: 0,
            virtual_pad: false,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let live = Arc::new(LiveValues::default());
        let thread = {
            let (status, stop, notify) = (status.clone(), stop.clone(), self.notify);
            let live = live.clone();
            let virtual_mode = self.virtual_mode.clone();
            let shaping = self.shaping.clone();
            std::thread::Builder::new()
                .name("senso-reader".into())
                .spawn(move || {
                    let ctx = Reader {
                        status: &status,
                        stop: &stop,
                        virtual_mode: &virtual_mode,
                        shaping: &shaping,
                        live: &live,
                        notify,
                    };
                    reader(info, &ctx);
                    lock(&status).connected = false;
                    notify.status_changed();
                })
                .expect("spawn reader thread")
        };
        Slot {
            status,
            live,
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

/// The controller's name as the user knows it.
fn display_name(info: &DeviceInfo) -> &'static str {
    match info.model {
        Model::DualShock4 => "DualShock 4",
        Model::DualSense if info.product.contains("Edge") => "DualSense Edge",
        Model::DualSense => "DualSense",
    }
}

fn lock(m: &Mutex<DeviceStatus>) -> std::sync::MutexGuard<'_, DeviceStatus> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Raises the calling thread to the MMCSS "Games" class for its lifetime.
pub(crate) struct MmcssGuard(HANDLE);

impl MmcssGuard {
    pub(crate) fn games() -> Option<Self> {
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

/// What a reader thread shares with the engine.
struct Reader<'a> {
    status: &'a Mutex<DeviceStatus>,
    stop: &'a AtomicBool,
    virtual_mode: &'a AtomicBool,
    shaping: &'a ShapeStore,
    live: &'a LiveValues,
    notify: Notifier,
}

fn reader(info: DeviceInfo, ctx: &Reader) {
    let Reader {
        status,
        stop,
        virtual_mode,
        shaping,
        live,
        notify,
    } = *ctx;
    let mut device = match HidDevice::open(&info) {
        Ok(d) => d,
        Err(e) => {
            log!("open failed for {}: {e}", info.serial);
            return;
        }
    };
    let bluetooth = info.transport == Transport::Bluetooth;
    let model = info.model;
    let axes = model.axes();
    // Reading calibration over Bluetooth switches both models to full
    // reports; 0x05 is its Bluetooth id on both.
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
    let mut published = ShapeStore::stale();
    // Light last sent to the current virtual pad.
    let mut light_sent = None;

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
                match Link::create(&device, Settings::load().audio) {
                    Ok(l) => {
                        link = Some((l, Instant::now()));
                        light_sent = None;
                    }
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

        shaping.refresh(&mut published);
        if let Some((l, _)) = &link {
            let light = published.1.light;
            if light.is_set() && light_sent != Some(light) {
                if let Some(r) = light.report_for(model) {
                    l.push_output(&r);
                }
                light_sent = Some(light);
            }
        }
        if model == Model::DualSense
            && bluetooth
            && let Some(opus) = senso_proto::input::mic_frame(&buf[..n])
        {
            if let Some((l, _)) = &link {
                l.push_mic(opus);
            }
            continue;
        }
        let read = match model {
            Model::DualSense => {
                let converted = bridge::usb_input(&buf[..n], bluetooth, &mut usb).is_ok();
                match InputState::parse(&buf[..n], bluetooth) {
                    Ok(s) if s.format == Format::Full && converted => Ok(s.battery),
                    Ok(_) => Err(ParseError::UnknownReport(buf[0])),
                    Err(e) => Err(e),
                }
            }
            Model::DualShock4 => {
                ds4::usb_input(&buf[..n], bluetooth, &mut usb).map(|()| ds4::battery(&usb))
            }
        };
        match read {
            Ok(battery) => {
                let raw = axes.read(&usb);
                published.1.shaper.apply_at(&mut usb, &axes);
                live.set(raw, axes.read(&usb));
                if let Some((l, _)) = &link {
                    l.pad.push_input(&usb);
                    l.on_input(&usb);
                }
                if Some(battery) != last_battery {
                    log!("controller {}: battery {battery:?}", info.serial);
                    last_battery = Some(battery);
                    lock(status).battery = Some(battery);
                    notify.status_changed();
                }
            }
            Err(ParseError::BadCrc) => crc_errors += 1,
            // Reduced Bluetooth report: ask again for full reports.
            Err(ParseError::UnknownReport(_)) if bluetooth => {
                if last_request.elapsed() > SILENCE {
                    request_full(&device);
                    last_request = Instant::now();
                }
            }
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

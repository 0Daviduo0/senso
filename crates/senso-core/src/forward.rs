//! Link between one physical controller and its virtual stand-in.
//!
//! Input: the reader thread converts each physical report to the wired
//! layout and pushes it to the virtual pad.
//! Output: what the game writes to the virtual pad (wired `0x02` on a
//! DualSense, `0x05` on a DualShock 4) is queued here and written to the
//! physical controller by a thread of its own, through a second handle, so
//! a slow Bluetooth write never holds up input. Bluetooth gets the report
//! translated (`0x31` or `0x11`) with its CRC.
//! Identical consecutive reports are dropped: Steam and many games resend
//! the same state about 100 times a second.
//! Haptics: with a Bluetooth DualSense and audio on, the virtual pad gets
//! its speaker and the audio goes to [`Haptics`], which shares the output
//! sequence counter with the writer.
//! Microphone: the controller's Opus frames, which the reader finds among
//! the input reports, are decoded here and queued on the virtual pad. The
//! controller's mute button mutes them, as on a console, and its LED shows
//! that mute or the one set in Windows.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use opus_pure::OpusDecoder;
use senso_hid::{DeviceInfo, HidDevice};
use senso_proto::output::{MuteLed, Output};
use senso_proto::{Model, Transport, bridge, ds4, feature, input, output};

use crate::haptics::Haptics;
use crate::log::log;
use crate::virt::{Features, VirtualPad};

/// Reports waiting beyond this are dropped, oldest first.
const QUEUE_MAX: usize = 32;

#[derive(Default)]
struct Queue {
    reports: VecDeque<Vec<u8>>,
    last: Vec<u8>,
    dropped: u32,
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    stop: AtomicBool,
}

impl Shared {
    fn push(&self, report: &[u8]) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if q.last == report {
            return;
        }
        q.last.clear();
        q.last.extend_from_slice(report);
        if q.reports.len() >= QUEUE_MAX {
            q.reports.pop_front();
            q.dropped += 1;
        }
        q.reports.push_back(report.to_vec());
        drop(q);
        self.ready.notify_one();
    }
}

/// A live virtual pad plus the thread forwarding its output.
pub struct Link {
    // Field order is drop order: the pad goes first, so no audio reaches a
    // stopped haptics sender.
    pub pad: VirtualPad,
    _haptics: Option<Haptics>,
    /// Decoder for the microphone, with the haptics only.
    mic: Option<Mutex<OpusDecoder>>,
    /// Muted with the controller's button.
    mic_muted: AtomicBool,
    /// The mute button was down in the last input report.
    mute_held: AtomicBool,
    /// Mute LED last sent: 0 off, 1 on, 2 never sent.
    led_sent: AtomicU8,
    shared: Arc<Shared>,
    writer: Option<JoinHandle<()>>,
}

impl Link {
    /// Reads the feature reports the virtual pad mirrors, then creates it.
    /// `audio` asks for HD haptics, which only Bluetooth needs: a wired
    /// controller would be served by its own speaker.
    pub fn create(device: &HidDevice, audio: bool) -> std::io::Result<Self> {
        let info = &device.info;
        let bluetooth = info.transport == Transport::Bluetooth;
        let model = info.model;
        let mut features = Features::default();
        let ids = match model {
            Model::DualSense => [
                feature::CALIBRATION_ID,
                feature::PAIRING_ID,
                feature::FIRMWARE_ID,
            ],
            Model::DualShock4 => ds4::features_to_read(bluetooth),
        };
        for id in ids {
            let mut usb = [0u8; 64];
            let converted = |raw: &[u8], usb: &mut [u8; 64]| match model {
                Model::DualSense => bridge::usb_feature(raw, bluetooth, usb),
                Model::DualShock4 => ds4::usb_feature(raw, usb),
            };
            match device.get_feature(id) {
                Ok(raw) => match converted(&raw, &mut usb) {
                    Some(n) => features.insert(&usb[..n]),
                    None => log!("feature {id:#04x}: unexpected reply"),
                },
                Err(e) => log!("feature {id:#04x} failed: {e}"),
            }
        }

        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            ready: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let seq = Arc::new(AtomicU8::new(0));
        let writer = {
            let (shared, info, seq) = (shared.clone(), info.clone(), seq.clone());
            std::thread::Builder::new()
                .name("senso-writer".into())
                .spawn(move || writer(&info, &shared, &seq))?
        };
        let sink = {
            let shared = shared.clone();
            Box::new(move |report: &[u8]| shared.push(report))
        };
        let haptics = if audio && bluetooth && model == Model::DualSense {
            match Haptics::start(info, seq) {
                Ok(h) => Some(h),
                Err(e) => {
                    log!("controller {}: haptics failed: {e}", info.serial);
                    None
                }
            }
        } else {
            None
        };
        if haptics.is_some() {
            // The pad brings a speaker: keep Windows' default output.
            crate::default_output::guard();
        }
        let pad =
            match VirtualPad::create(model, features, sink, haptics.as_ref().map(Haptics::sink)) {
                Ok(p) => p,
                Err(e) => {
                    drop(haptics);
                    stop(&shared, writer);
                    return Err(e);
                }
            };
        let mic = haptics
            .as_ref()
            .and_then(|_| match OpusDecoder::new(48_000, 1) {
                Ok(d) => Some(Mutex::new(d)),
                Err(e) => {
                    log!("controller {}: microphone decoder failed: {e}", info.serial);
                    None
                }
            });
        Ok(Self {
            pad,
            _haptics: haptics,
            mic,
            mic_muted: AtomicBool::new(false),
            mute_held: AtomicBool::new(false),
            led_sent: AtomicU8::new(2),
            shared,
            writer: Some(writer),
        })
    }
}

impl Link {
    /// Queues a wired output report of the engine's own, such as the
    /// profile's light, for the physical controller.
    pub fn push_output(&self, report: &[u8]) {
        self.shared.push(report);
    }

    /// Decodes one Opus frame from the controller's microphone for the
    /// virtual pad.
    pub fn push_mic(&self, opus: &[u8]) {
        let Some(decoder) = &self.mic else { return };
        if self.mic_muted.load(Ordering::Relaxed) {
            return; // the queue runs dry and the host hears silence
        }
        // Room for 20 ms; the controller sends 10 ms frames.
        let mut pcm = [0i16; 960];
        let n = {
            let mut d = decoder.lock().unwrap_or_else(|e| e.into_inner());
            d.decode_s16(opus, pcm.len(), &mut pcm)
        };
        match n {
            Ok(n) => self.pad.push_mic(&pcm[..n]),
            Err(e) => log!("microphone frame not decoded: {e}"),
        }
    }
}

impl Link {
    /// Watches the mute button in each wired input report: a press mutes
    /// or unmutes the microphone. Keeps the mute LED on while the
    /// microphone is muted here or in Windows.
    pub fn on_input(&self, usb: &[u8; input::USB_LEN]) {
        if self.mic.is_none() {
            return;
        }
        let at = input::USB_BODY + input::body::BUTTONS + 2;
        let down = usb[at] & (input::button::MUTE >> 16) as u8 != 0;
        if down && !self.mute_held.swap(true, Ordering::Relaxed) {
            self.mic_muted.fetch_xor(true, Ordering::Relaxed);
        } else if !down {
            self.mute_held.store(false, Ordering::Relaxed);
        }
        let on = self.mic_muted.load(Ordering::Relaxed) || self.pad.mic_muted();
        if self.led_sent.swap(u8::from(on), Ordering::Relaxed) != u8::from(on) {
            let out = Output {
                mute_led: Some(if on { MuteLed::On } else { MuteLed::Off }),
                ..Output::default()
            };
            let mut r = vec![0u8; output::USB_MIN_LEN];
            r[0] = output::USB_ID;
            r[output::USB_COMMON..].copy_from_slice(&out.common());
            self.push_output(&r);
        }
    }
}

fn stop(shared: &Shared, thread: JoinHandle<()>) {
    shared.stop.store(true, Ordering::Release);
    shared.ready.notify_all();
    let _ = thread.join();
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Some(t) = self.writer.take() {
            stop(&self.shared, t);
        }
    }
}

fn writer(info: &DeviceInfo, shared: &Shared, seq: &AtomicU8) {
    let device = match HidDevice::open(info) {
        Ok(d) => d,
        Err(e) => {
            log!("controller {}: cannot open for output: {e}", info.serial);
            return;
        }
    };
    let bluetooth = info.transport == Transport::Bluetooth;
    let usb_id = match info.model {
        Model::DualSense => output::USB_ID,
        Model::DualShock4 => ds4::USB_OUTPUT_ID,
    };
    let mut out = vec![0u8; info.output_len.max(output::BT_LEN)];
    let mut bt = [0u8; output::BT_LEN];
    let mut failures = 0u32;
    loop {
        let report = {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if shared.stop.load(Ordering::Acquire) {
                    return;
                }
                if q.dropped > 0 {
                    log!(
                        "controller {}: {} output reports dropped",
                        info.serial,
                        q.dropped
                    );
                    q.dropped = 0;
                }
                if let Some(r) = q.reports.pop_front() {
                    break r;
                }
                q = shared
                    .ready
                    .wait_timeout(q, Duration::from_millis(500))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        };
        // Windows wants every write padded to the collection's output
        // length: 547 bytes on Bluetooth, 48 (DualSense) or 32 on USB.
        let len = info.output_len;
        out[..len].fill(0);
        if bluetooth {
            let sent = match info.model {
                Model::DualSense => {
                    let s = seq.fetch_add(1, Ordering::Relaxed) & 0x0F;
                    output::usb_to_bt(&report, s, &mut bt)
                }
                Model::DualShock4 => ds4::usb_to_bt(&report, &mut bt),
            };
            if sent.is_none() {
                continue;
            }
            out[..output::BT_LEN].copy_from_slice(&bt);
        } else {
            if report.first() != Some(&usb_id) {
                continue;
            }
            let n = report.len().min(len);
            out[..n].copy_from_slice(&report[..n]);
        }
        match device.write(&out[..len]) {
            Ok(()) => failures = 0,
            Err(e) => {
                failures += 1;
                if failures == 1 {
                    log!("controller {}: output write failed: {e}", info.serial);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> Shared {
        Shared {
            queue: Mutex::new(Queue::default()),
            ready: Condvar::new(),
            stop: AtomicBool::new(false),
        }
    }

    #[test]
    fn identical_reports_are_dropped() {
        let s = shared();
        s.push(&[2, 1]);
        s.push(&[2, 1]);
        s.push(&[2, 2]);
        s.push(&[2, 1]);
        let q = s.queue.lock().unwrap();
        assert_eq!(q.reports.len(), 3);
    }

    #[test]
    fn queue_is_bounded() {
        let s = shared();
        for i in 0..(QUEUE_MAX as u8 + 5) {
            s.push(&[2, i]);
        }
        let q = s.queue.lock().unwrap();
        assert_eq!(q.reports.len(), QUEUE_MAX);
        assert_eq!(q.dropped, 5);
        assert_eq!(q.reports[0], [2, 5]);
    }
}

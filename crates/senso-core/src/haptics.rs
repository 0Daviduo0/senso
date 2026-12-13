//! HD haptics for a Bluetooth controller.
//!
//! Games drive a wired DualSense's voice coils through channels 3-4 of its
//! USB speaker. The virtual pad hands that audio here; it is reduced to
//! 3 kHz (see `senso_proto::haptics::Downsampler`) and a thread of its own
//! sends one frame of 32 samples every 32/3000 s (10.7 ms) as report `0x32`,
//! through a handle of its own.
//!
//! - **Jitter buffer.** Audio arrives in bursts, one URB at a time. Sending
//!   starts once two frames are buffered and pauses after an underrun until
//!   two are buffered again. More than [`MAX_FRAMES`] buffered means the
//!   stream got ahead; the oldest samples go, keeping latency bounded.
//! - **Silence is sent too.** Windows streams zeros whenever the speaker
//!   is open, and they go out like any other frame: a controller whose
//!   haptic stream has stopped did not start again when frames resumed,
//!   even after the audio control block (verified). Reports stop only when
//!   the audio does, as when the host closes the speaker.
//! - **Reopening.** After a few seconds without haptic reports the
//!   controller closes its haptic path and ignores frames until the audio
//!   control block comes again (verified: a 6 s pause, then frames alone,
//!   stays still). So any pause longer than [`REOPEN_AFTER`] is followed by
//!   that block before the first frame.
//! - **Speaker.** Channels 1-2 go to [`Speaker`]. While it has Opus frames,
//!   each haptic frame leaves with one of them in report `0x36` instead of
//!   `0x32`. The Windows volume and mute of the virtual speaker go to the
//!   controller in report `0x31`, which also mutes the speaker and the
//!   headphone jack while nothing plays: an open amplifier hisses quietly.
//! - **Microphone.** While the host has the virtual microphone open, every
//!   control block asks the controller for its microphone, and opening or
//!   closing it sends the audio control block again. The sound itself comes
//!   back in input reports, handled by the reader.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI16, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use senso_hid::{DeviceInfo, HidDevice};
use senso_proto::haptics::{self, Downsampler, FRAME_BYTES, FRAME_SAMPLES};
use senso_proto::output;

use crate::engine::MmcssGuard;
use crate::log::log;
use crate::speaker::Speaker;
use crate::virt::{AudioEvent, AudioSink};

/// Frames buffered before sending starts or resumes.
const PRIME_FRAMES: usize = 2;
/// Frames beyond which the oldest samples are dropped.
const MAX_FRAMES: usize = 6;
/// A pause in sending longer than this reopens the haptic path first.
const REOPEN_AFTER: Duration = Duration::from_millis(50);

#[derive(Default)]
struct Ring {
    down: Downsampler,
    samples: VecDeque<[i8; 2]>,
    dropped: u32,
}

struct Shared {
    ring: Mutex<Ring>,
    /// `None` when the encoder could not start: haptics only.
    speaker: Option<Mutex<Speaker>>,
    /// Windows volume of the virtual speaker, 1/256 dB, and its mute.
    volume: AtomicI16,
    mute: AtomicBool,
    /// The host has the virtual microphone open.
    mic: AtomicBool,
    stop: AtomicBool,
}

impl Shared {
    fn ring(&self) -> std::sync::MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn speaker(&self) -> Option<std::sync::MutexGuard<'_, Speaker>> {
        let s = self.speaker.as_ref()?;
        Some(s.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

pub struct Haptics {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Haptics {
    /// Starts the sending thread. `seq` is the output sequence shared with
    /// the thread that writes report `0x31`.
    pub fn start(info: &DeviceInfo, seq: Arc<AtomicU8>) -> std::io::Result<Self> {
        let speaker = if info.output_len < haptics::SPEAKER_LEN {
            log!(
                "controller {}: output reports of {} bytes, no room for the speaker",
                info.serial,
                info.output_len
            );
            None
        } else {
            match Speaker::new() {
                Ok(s) => Some(Mutex::new(s)),
                Err(e) => {
                    log!("controller {}: speaker encoder failed: {e}", info.serial);
                    None
                }
            }
        };
        let shared = Arc::new(Shared {
            ring: Mutex::new(Ring {
                samples: VecDeque::with_capacity(MAX_FRAMES * FRAME_SAMPLES * 2),
                ..Default::default()
            }),
            speaker,
            volume: AtomicI16::new(0),
            mute: AtomicBool::new(false),
            mic: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let thread = {
            let (shared, info) = (shared.clone(), info.clone());
            std::thread::Builder::new()
                .name("senso-haptics".into())
                .spawn(move || sender(&info, &shared, &seq))?
        };
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// The virtual pad's audio sink, feeding this sender.
    pub fn sink(&self) -> AudioSink {
        let shared = self.shared.clone();
        Box::new(move |event| match event {
            AudioEvent::Speaker(pcm) => {
                {
                    let mut r = shared.ring();
                    let Ring { down, samples, .. } = &mut *r;
                    down.push(pcm, |s| samples.push_back(s));
                    let max = MAX_FRAMES * FRAME_SAMPLES;
                    if r.samples.len() > max {
                        let extra = r.samples.len() - PRIME_FRAMES * FRAME_SAMPLES;
                        r.samples.drain(..extra);
                        r.dropped += extra as u32;
                    }
                }
                if let Some(mut s) = shared.speaker() {
                    s.push(pcm);
                }
            }
            AudioEvent::SpeakerStopped => {
                {
                    let mut r = shared.ring();
                    r.down.reset();
                    r.samples.clear();
                }
                if let Some(mut s) = shared.speaker() {
                    s.reset();
                }
            }
            AudioEvent::SpeakerVolume { volume, mute } => {
                shared.volume.store(volume, Ordering::Relaxed);
                shared.mute.store(mute, Ordering::Relaxed);
            }
            AudioEvent::Mic(open) => shared.mic.store(open, Ordering::Relaxed),
        })
    }
}

impl Drop for Haptics {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// What the sender does on one tick.
#[derive(Debug, PartialEq, Eq)]
enum Tick {
    /// Send this frame.
    Send([i8; FRAME_BYTES]),
    /// Nothing to send: buffering or underrun.
    Wait,
}

/// The sender's decisions, apart from timing and I/O.
#[derive(Default)]
struct Gate {
    primed: bool,
}

impl Gate {
    fn tick(&mut self, samples: &mut VecDeque<[i8; 2]>) -> Tick {
        if !self.primed {
            if samples.len() < PRIME_FRAMES * FRAME_SAMPLES {
                return Tick::Wait;
            }
            self.primed = true;
        }
        if samples.len() < FRAME_SAMPLES {
            self.primed = false;
            return Tick::Wait;
        }
        let mut frame = [0i8; FRAME_BYTES];
        for (pair, s) in frame
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(samples.drain(..FRAME_SAMPLES))
        {
            pair.copy_from_slice(&s);
        }
        Tick::Send(frame)
    }
}

fn sender(info: &DeviceInfo, shared: &Shared, seq: &AtomicU8) {
    let device = match HidDevice::open(info) {
        Ok(d) => d,
        Err(e) => {
            log!("controller {}: cannot open for haptics: {e}", info.serial);
            return;
        }
    };
    let _mmcss = MmcssGuard::games();
    let mut out = vec![0u8; info.output_len.max(haptics::SPEAKER_LEN)];
    let mut report = [0u8; haptics::BT_LEN];
    let mut speaker_report = [0u8; haptics::SPEAKER_LEN];
    let mut state = [0u8; output::BT_LEN];
    let mut write = |report: &[u8]| {
        // Padded to the collection's output length, as every write must be.
        out.fill(0);
        out[..report.len()].copy_from_slice(report);
        device.write(&out[..info.output_len])
    };
    let next_seq = || seq.fetch_add(1, Ordering::Relaxed) & 0x0F;

    let mut mic = shared.mic.load(Ordering::Relaxed);
    haptics::write_audio_control(next_seq(), mic, &mut report);
    if let Err(e) = write(&report) {
        log!("controller {}: haptics unavailable: {e}", info.serial);
        return;
    }
    if shared.speaker.is_some() {
        haptics::write_speaker_init(next_seq(), &mut state);
        if let Err(e) = write(&state) {
            log!("controller {}: speaker init failed: {e}", info.serial);
        }
    }
    // Volume and mute last sent to the controller.
    let mut sent_volume: Option<(u8, bool)> = None;

    let period = Duration::from_secs_f64(FRAME_SAMPLES as f64 / f64::from(haptics::SAMPLE_RATE));
    let mut gate = Gate::default();
    let mut counter = 0u8;
    let mut failures = 0u32;
    let mut next = Instant::now();
    let mut last_sent = Instant::now();
    while !shared.stop.load(Ordering::Acquire) {
        next += period;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > period * 4 {
            next = now; // fell behind, as after a long write: do not burst
        }
        let tick = {
            let mut r = shared.ring();
            if r.dropped > 0 {
                log!(
                    "controller {}: haptics ahead, {} samples dropped",
                    info.serial,
                    r.dropped
                );
                r.dropped = 0;
            }
            gate.tick(&mut r.samples)
        };
        let (playing, opus) = match shared.speaker() {
            Some(mut s) => {
                let opus = if matches!(tick, Tick::Send(_)) {
                    s.take()
                } else {
                    None
                };
                (s.active(), opus)
            }
            None => (false, None),
        };
        if shared.speaker.is_some() {
            let volume = haptics::volume_from_usb(shared.volume.load(Ordering::Relaxed));
            let want = (volume, shared.mute.load(Ordering::Relaxed) || !playing);
            if sent_volume != Some(want) {
                sent_volume = Some(want);
                haptics::write_volume(next_seq(), want.0, want.1, &mut state);
                if let Err(e) = write(&state) {
                    log!("controller {}: speaker volume failed: {e}", info.serial);
                }
            }
        }
        let mic_now = shared.mic.load(Ordering::Relaxed);
        if mic_now != mic {
            mic = mic_now;
            haptics::write_audio_control(next_seq(), mic, &mut report);
            if let Err(e) = write(&report) {
                log!("controller {}: microphone switch failed: {e}", info.serial);
            }
        }
        let Tick::Send(frame) = tick else { continue };
        if last_sent.elapsed() > REOPEN_AFTER {
            haptics::write_audio_control(next_seq(), mic, &mut report);
            let _ = write(&report);
            counter = 0;
        }
        last_sent = Instant::now();
        let sent = match &opus {
            Some(opus) => {
                haptics::write_speaker(
                    next_seq(),
                    counter,
                    &frame,
                    opus,
                    false,
                    mic,
                    &mut speaker_report,
                );
                write(&speaker_report)
            }
            None => {
                haptics::write(next_seq(), counter, &frame, mic, &mut report);
                write(&report)
            }
        };
        counter = counter.wrapping_add(1);
        match sent {
            Ok(()) => failures = 0,
            Err(e) => {
                failures += 1;
                if failures == 1 {
                    log!("controller {}: haptics write failed: {e}", info.serial);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(q: &mut VecDeque<[i8; 2]>, n: usize, v: i8) {
        q.extend(std::iter::repeat_n([v, v], n));
    }

    #[test]
    fn waits_for_two_frames_then_sends() {
        let mut g = Gate::default();
        let mut q = VecDeque::new();
        fill(&mut q, FRAME_SAMPLES + 5, 20);
        assert_eq!(g.tick(&mut q), Tick::Wait);
        fill(&mut q, FRAME_SAMPLES, 20);
        assert!(matches!(g.tick(&mut q), Tick::Send(f) if f[0] == 20));
        assert!(matches!(g.tick(&mut q), Tick::Send(_)));
        // Five samples left: underrun, then buffering again.
        assert_eq!(g.tick(&mut q), Tick::Wait);
        fill(&mut q, FRAME_SAMPLES, 20);
        assert_eq!(g.tick(&mut q), Tick::Wait);
    }

    #[test]
    fn silence_is_sent() {
        let mut g = Gate::default();
        let mut q = VecDeque::new();
        fill(&mut q, FRAME_SAMPLES * 100, 0);
        let sent = (0..100)
            .filter(|_| matches!(g.tick(&mut q), Tick::Send(_)))
            .count();
        assert_eq!(sent, 100);
    }
}

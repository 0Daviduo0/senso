//! The controller's speaker over Bluetooth.
//!
//! Games and Windows play sound for a wired DualSense's speaker on channels
//! 1-2 of its USB speaker. Over Bluetooth it travels as Opus inside report
//! `0x36`, one 10 ms frame beside each haptic frame. A haptic frame lasts
//! 32/3000 s, which is 512 samples at 48 kHz, so each block of 512 input
//! frames is squeezed to 480 and encoded as one Opus frame: the controller
//! plays it in step with the haptics. Settings as DS5Dongle and
//! ds5-bt-haptics use them: CELT only (restricted low delay), constant
//! 160 kbit/s for 200-byte frames, lowest complexity.
//!
//! Nothing is encoded while the input is silent, so a speaker left open
//! costs no CPU and the haptics go out alone in report `0x32`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use opus_pure::{Application, OpusEncoder, RateControl};
use senso_proto::haptics::{OPUS_FRAME_BYTES, USB_FRAME_BYTES};

const IN_FRAMES: usize = 512;
const OUT_FRAMES: usize = 480;
/// Opus frames kept ready; beyond this the oldest go.
const MAX_QUEUED: usize = 4;
/// A sample above this (about -72 dBFS) counts as sound.
const AUDIBLE: i16 = 8;
/// How long the speaker counts as playing after the last sound.
const HOLD: Duration = Duration::from_millis(500);

pub type OpusFrame = [u8; OPUS_FRAME_BYTES];

pub struct Speaker {
    encoder: OpusEncoder,
    input: Vec<f32>,
    frames_in: usize,
    output: Vec<f32>,
    partial: [u8; USB_FRAME_BYTES],
    partial_len: usize,
    queue: VecDeque<OpusFrame>,
    primed: bool,
    last_audible: Option<Instant>,
}

impl Speaker {
    pub fn new() -> opus_pure::Result<Self> {
        let mut encoder = OpusEncoder::new(48_000, 2, Application::RestrictedLowDelay)?;
        encoder.bitrate_bps = (OPUS_FRAME_BYTES * 8 * 100) as i32;
        encoder.rate_control = RateControl::Cbr;
        encoder.complexity = 0;
        Ok(Self {
            encoder,
            input: vec![0.0; IN_FRAMES * 2],
            frames_in: 0,
            output: vec![0.0; OUT_FRAMES * 2],
            partial: [0; USB_FRAME_BYTES],
            partial_len: 0,
            queue: VecDeque::with_capacity(MAX_QUEUED + 1),
            primed: false,
            last_audible: None,
        })
    }

    /// True while sound came in during the last half second.
    pub fn active(&self) -> bool {
        self.last_audible.is_some_and(|t| t.elapsed() < HOLD)
    }

    /// Feeds raw USB PCM (4 channels, 16-bit LE); channels 1-2 are kept.
    pub fn push(&mut self, mut pcm: &[u8]) {
        if self.partial_len > 0 {
            let take = (USB_FRAME_BYTES - self.partial_len).min(pcm.len());
            self.partial[self.partial_len..self.partial_len + take].copy_from_slice(&pcm[..take]);
            self.partial_len += take;
            pcm = &pcm[take..];
            if self.partial_len < USB_FRAME_BYTES {
                return;
            }
            self.partial_len = 0;
            let f = self.partial;
            self.frame(&f);
        }
        let (frames, rest) = pcm.as_chunks::<USB_FRAME_BYTES>();
        for f in frames {
            self.frame(f);
        }
        self.partial[..rest.len()].copy_from_slice(rest);
        self.partial_len = rest.len();
    }

    fn frame(&mut self, f: &[u8; USB_FRAME_BYTES]) {
        let l = i16::from_le_bytes([f[0], f[1]]);
        let r = i16::from_le_bytes([f[2], f[3]]);
        if l.unsigned_abs() > AUDIBLE as u16 || r.unsigned_abs() > AUDIBLE as u16 {
            self.last_audible = Some(Instant::now());
        }
        self.input[2 * self.frames_in] = f32::from(l) / 32768.0;
        self.input[2 * self.frames_in + 1] = f32::from(r) / 32768.0;
        self.frames_in += 1;
        if self.frames_in < IN_FRAMES {
            return;
        }
        self.frames_in = 0;
        if self.active() {
            self.encode();
        } else {
            self.queue.clear();
            self.primed = false;
        }
    }

    fn encode(&mut self) {
        squeeze(&self.input, &mut self.output);
        let mut packet = [0u8; OPUS_FRAME_BYTES];
        // Constant bitrate fills the frame; a shorter packet stays padded.
        if self
            .encoder
            .encode(&self.output, OUT_FRAMES, &mut packet)
            .is_ok_and(|n| n > 0)
        {
            self.queue.push_back(packet);
            while self.queue.len() > MAX_QUEUED {
                self.queue.pop_front();
            }
        }
    }

    /// The next Opus frame for a report, or `None` to send haptics alone.
    /// After running dry it waits for one spare frame, so timing jitter
    /// does not leave a gap in every other report.
    pub fn take(&mut self) -> Option<OpusFrame> {
        if !self.primed && self.queue.len() < 2 {
            return None;
        }
        let frame = self.queue.pop_front();
        self.primed = frame.is_some();
        frame
    }

    /// Forgets buffered sound, as when the stream stops.
    pub fn reset(&mut self) {
        self.frames_in = 0;
        self.partial_len = 0;
        self.queue.clear();
        self.primed = false;
        self.last_audible = None;
        let _ = self.encoder.reset_state();
    }
}

/// Linear resample of 512 interleaved stereo frames to 480, spanning the
/// same time.
fn squeeze(input: &[f32], output: &mut [f32]) {
    let step = IN_FRAMES as f64 / OUT_FRAMES as f64;
    for j in 0..OUT_FRAMES {
        let t = j as f64 * step;
        let i = t as usize;
        let f = (t - i as f64) as f32;
        let n = (i + 1).min(IN_FRAMES - 1);
        for c in 0..2 {
            let a = input[2 * i + c];
            output[2 * j + c] = a + (input[2 * n + c] - a) * f;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb(frames: usize, l: impl Fn(usize) -> i16) -> Vec<u8> {
        let mut v = vec![0u8; frames * USB_FRAME_BYTES];
        for (i, f) in v
            .as_chunks_mut::<USB_FRAME_BYTES>()
            .0
            .iter_mut()
            .enumerate()
        {
            f[0..2].copy_from_slice(&l(i).to_le_bytes());
            f[2..4].copy_from_slice(&l(i).to_le_bytes());
            f[4..6].copy_from_slice(&i16::MAX.to_le_bytes()); // haptics, ignored
        }
        v
    }

    #[test]
    fn squeeze_keeps_ends_and_ramps() {
        let input: Vec<f32> = (0..IN_FRAMES)
            .flat_map(|i| [i as f32, -(i as f32)])
            .collect();
        let mut out = vec![0.0; OUT_FRAMES * 2];
        squeeze(&input, &mut out);
        assert_eq!(out[0], 0.0);
        let step = IN_FRAMES as f32 / OUT_FRAMES as f32;
        assert!((out[2 * 240] - 240.0 * step).abs() < 1e-3);
        assert!((out[2 * 240 + 1] + 240.0 * step).abs() < 1e-3);
    }

    #[test]
    fn silence_encodes_nothing() {
        let mut s = Speaker::new().unwrap();
        s.push(&usb(IN_FRAMES * 4, |_| 0));
        assert!(!s.active());
        assert_eq!(s.take(), None);
    }

    #[test]
    fn sound_gives_full_frames_after_priming() {
        let mut s = Speaker::new().unwrap();
        let tone = |i: usize| ((i as f32 * 0.06).sin() * 8000.0) as i16;
        // Uneven chunks, splitting frames.
        for chunk in usb(IN_FRAMES, tone).chunks(389) {
            s.push(chunk);
        }
        assert!(s.active());
        assert_eq!(s.take(), None, "one frame is not enough to start");
        s.push(&usb(IN_FRAMES, tone));
        let f = s.take().expect("frame");
        assert!(f.iter().any(|&b| b != 0));
        assert!(s.take().is_some());
        assert_eq!(s.take(), None);
        // Dry: needs two again.
        s.push(&usb(IN_FRAMES, tone));
        assert_eq!(s.take(), None);
    }

    #[test]
    fn queue_is_bounded() {
        let mut s = Speaker::new().unwrap();
        s.push(&usb(
            IN_FRAMES * 10,
            |i| if i % 2 == 0 { 3000 } else { -3000 },
        ));
        let n = std::iter::from_fn(|| s.take()).count();
        assert_eq!(n, MAX_QUEUED);
    }
}

//! Samples for the virtual microphone.
//!
//! The controller's microphone arrives in bursts, one 10 ms Opus frame at
//! a time over Bluetooth, while the host takes 1 ms per isochronous packet.
//! A mono queue sits between them: reading starts once [`TARGET`] samples
//! are buffered, an underrun gives silence until the queue fills again,
//! and more than [`MAX`] drops the oldest down to [`TARGET`], so latency
//! stays bounded when the two clocks drift.

use std::collections::VecDeque;

/// 50 ms at 48 kHz, as DS5Dongle aims for.
const TARGET: usize = 2400;
/// About 128 ms.
const MAX: usize = 6144;

#[derive(Default)]
pub struct MicQueue {
    samples: VecDeque<i16>,
    primed: bool,
}

impl MicQueue {
    pub fn push(&mut self, mono: &[i16]) {
        self.samples.extend(mono);
        if self.samples.len() > MAX {
            let extra = self.samples.len() - TARGET;
            self.samples.drain(..extra);
        }
    }

    /// Fills `out` with 16-bit LE stereo frames, the mono sample on both
    /// channels, scaled by `gain`.
    pub fn fill(&mut self, out: &mut [u8], gain: f32) {
        let frames = out.len() / 4;
        if !self.primed && self.samples.len() >= TARGET {
            self.primed = true;
        }
        if self.primed && self.samples.len() < frames {
            self.primed = false;
        }
        for f in out.as_chunks_mut::<4>().0 {
            let s = if self.primed {
                self.samples.pop_front().unwrap_or(0)
            } else {
                0
            };
            let v = (f32::from(s) * gain).clamp(-32768.0, 32767.0) as i16;
            let b = v.to_le_bytes();
            *f = [b[0], b[1], b[0], b[1]];
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.primed = false;
    }
}

/// Linear gain of a USB audio volume in 1/256 dB; 0 when muted.
pub fn gain(volume: i16, mute: bool) -> f32 {
    if mute {
        0.0
    } else {
        10f32.powf(f32::from(volume) / 256.0 / 20.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(out: &[u8]) -> Vec<(i16, i16)> {
        out.as_chunks::<4>()
            .0
            .iter()
            .map(|f| {
                (
                    i16::from_le_bytes([f[0], f[1]]),
                    i16::from_le_bytes([f[2], f[3]]),
                )
            })
            .collect()
    }

    #[test]
    fn silent_until_primed_then_duplicated() {
        let mut q = MicQueue::default();
        q.push(&vec![100; TARGET - 1]);
        let mut out = [0u8; 48 * 4];
        q.fill(&mut out, 1.0);
        assert!(frames(&out).iter().all(|&f| f == (0, 0)));
        q.push(&[100]);
        q.fill(&mut out, 0.5);
        assert!(frames(&out).iter().all(|&f| f == (50, 50)));
    }

    #[test]
    fn underrun_waits_for_target_again() {
        let mut q = MicQueue::default();
        q.push(&vec![7; TARGET + 10]);
        let mut out = [0u8; 48 * 4];
        for _ in 0..TARGET / 48 {
            q.fill(&mut out, 1.0);
        }
        q.fill(&mut out, 1.0); // 10 left, 48 wanted
        assert!(frames(&out).iter().all(|&f| f == (0, 0)));
        q.push(&[7; 100]);
        q.fill(&mut out, 1.0);
        assert!(frames(&out).iter().all(|&f| f == (0, 0)));
    }

    #[test]
    fn overflow_trims_to_target() {
        let mut q = MicQueue::default();
        q.push(&vec![1; MAX + 1]);
        assert_eq!(q.samples.len(), TARGET);
    }

    #[test]
    fn gain_from_decibels() {
        assert_eq!(gain(0, false), 1.0);
        assert!((gain(-20 * 256, false) - 0.1).abs() < 1e-6);
        assert_eq!(gain(0, true), 0.0);
    }
}

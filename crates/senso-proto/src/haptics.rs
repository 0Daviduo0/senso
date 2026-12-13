//! HD haptics over Bluetooth: output report `0x32`.
//!
//! A wired DualSense receives haptics as audio, channels 3 and 4 of its
//! four-channel 48 kHz USB speaker. Over Bluetooth the same signal travels
//! as signed 8-bit stereo PCM at 3 kHz inside report `0x32`, which is built
//! from tagged blocks (`tag | 1 << 7` with bit 6 set for a double block,
//! then a length byte):
//!
//! ```text
//! [0x32][seq << 4][0x91][4][flags][buffer][buffer][counter]
//! [0x92][64][32 stereo samples, int8, L R L R ...] ... [CRC32 LE]
//! ```
//!
//! Block `0x11` configures the audio path and carries a packet counter;
//! block `0x12` carries one frame of 32 stereo samples. The report is 142
//! bytes, CRC included.
//!
//! With sound for the speaker, report `0x36` carries the same haptic frame
//! plus one 10 ms Opus frame of 200 bytes in block `0x13` (speaker) or
//! `0x16` (headphone jack):
//!
//! ```text
//! [0x36][seq << 4][0x91][7][flags][buffer x5][counter]
//! [0x92][64][haptic frame][0x93][200][Opus frame] ... [CRC32 LE]
//! ```
//!
//! The speaker also needs volume and audio control in report `0x31`; see
//! [`write_volume`] and [`write_speaker_init`]. Layouts from ds5-bt-haptics
//! (yyusvf), itself based on DS5Dongle; no code is copied.

use crate::crc;
use crate::output::{self, COMMON_LEN, common, flag};

pub const BT_ID: u8 = 0x32;
/// Length of a haptics-only report, CRC included.
pub const BT_LEN: usize = 142;
/// Haptic sample rate on Bluetooth.
pub const SAMPLE_RATE: u32 = 3000;
/// Stereo samples per frame.
pub const FRAME_SAMPLES: usize = 32;
/// Bytes per frame: interleaved left and right, one byte each.
pub const FRAME_BYTES: usize = FRAME_SAMPLES * 2;

const TAG_CONTROL: u8 = 0x11 | 0x80;
const TAG_HAPTICS: u8 = 0x12 | 0x80;
/// Flags of the control block: haptics on. Bit 0 of every control block
/// turns the controller's microphone on; it then streams Opus in input
/// report `0x31` (see [`crate::input::mic_frame`]).
const CONTROL_FLAGS: u8 = 0b0110_0110;

/// Controller-side buffer, in samples, as DS5Dongle sends it.
const BUFFER: u8 = 48;
const SAMPLES_AT: usize = 10;

/// Builds a haptics report carrying one frame. `seq` is the 4-bit output
/// sequence shared with report `0x31`; `counter` goes up by one per frame;
/// `mic` keeps the microphone on.
pub fn write(seq: u8, counter: u8, frame: &[i8; FRAME_BYTES], mic: bool, out: &mut [u8; BT_LEN]) {
    out.fill(0);
    out[..10].copy_from_slice(&[
        BT_ID,
        (seq & 0x0F) << 4,
        TAG_CONTROL,
        4,
        CONTROL_FLAGS | u8::from(mic),
        BUFFER,
        BUFFER,
        counter,
        TAG_HAPTICS,
        FRAME_BYTES as u8,
    ]);
    for (o, &s) in out[SAMPLES_AT..SAMPLES_AT + FRAME_BYTES]
        .iter_mut()
        .zip(frame)
    {
        *o = s as u8;
    }
    crc::seal(crc::SEED_OUTPUT, out);
}

/// The audio control block DS5Dongle sends after connecting and whenever
/// the microphone opens or closes: speaker path on, microphone as `mic`.
/// Same report, no samples.
pub fn write_audio_control(seq: u8, mic: bool, out: &mut [u8; BT_LEN]) {
    out.fill(0);
    out[..5].copy_from_slice(&[
        BT_ID,
        (seq & 0x0F) << 4,
        0x11 | 0x80,
        1,
        0b10 | u8::from(mic),
    ]);
    crc::seal(crc::SEED_OUTPUT, out);
}

pub const SPEAKER_ID: u8 = 0x36;
/// Length of a haptics-and-speaker report, CRC included.
pub const SPEAKER_LEN: usize = 398;
/// One Opus frame: 10 ms of 48 kHz stereo at a constant 160 kbit/s.
pub const OPUS_FRAME_BYTES: usize = 200;
const TAG_SPEAKER: u8 = 0x13 | 0x80;
const TAG_HEADPHONES: u8 = 0x16 | 0x80;
/// Flags of the control block in `0x36`: speaker on, microphone bit clear.
const SPEAKER_CONTROL_FLAGS: u8 = 0b1111_1110;

/// Builds report `0x36`: one haptic frame and one Opus frame. `counter`
/// is the same packet counter as in [`write`]; `headphones` sends the
/// sound to the headphone jack instead of the speaker.
pub fn write_speaker(
    seq: u8,
    counter: u8,
    frame: &[i8; FRAME_BYTES],
    opus: &[u8; OPUS_FRAME_BYTES],
    headphones: bool,
    mic: bool,
    out: &mut [u8; SPEAKER_LEN],
) {
    out.fill(0);
    out[..13].copy_from_slice(&[
        SPEAKER_ID,
        (seq & 0x0F) << 4,
        TAG_CONTROL,
        7,
        SPEAKER_CONTROL_FLAGS | u8::from(mic),
        BUFFER,
        BUFFER,
        BUFFER,
        BUFFER,
        BUFFER,
        counter,
        TAG_HAPTICS,
        FRAME_BYTES as u8,
    ]);
    let mut at = 13;
    for (o, &s) in out[at..at + FRAME_BYTES].iter_mut().zip(frame) {
        *o = s as u8;
    }
    at += FRAME_BYTES;
    out[at] = if headphones {
        TAG_HEADPHONES
    } else {
        TAG_SPEAKER
    };
    out[at + 1] = OPUS_FRAME_BYTES as u8;
    out[at + 2..at + 2 + OPUS_FRAME_BYTES].copy_from_slice(opus);
    crc::seal(crc::SEED_OUTPUT, out);
}

/// Report `0x31` that enables audio control with noise cancelling on, as
/// DS5Dongle sends on connect: without it the controller attenuates its
/// speaker.
pub fn write_speaker_init(seq: u8, out: &mut [u8; output::BT_LEN]) {
    let mut c = [0u8; COMMON_LEN];
    c[common::FLAGS0] = flag::AUDIO_CONTROL;
    c[common::AUDIO_CONTROL] = 0x08;
    output::write_bt(&c, seq, out);
}

/// Speaker and headphone mute bits of the power-save byte.
const MUTE_OUTPUTS: u8 = 0x60;

/// Report `0x31` with speaker and headphone volume, 0 to 100, and mute.
/// The controller stays silent until it gets one.
pub fn write_volume(seq: u8, volume: u8, muted: bool, out: &mut [u8; output::BT_LEN]) {
    let mut c = [0u8; COMMON_LEN];
    c[common::FLAGS0] = flag::VOLUME_HEADPHONES | flag::VOLUME_SPEAKER;
    c[common::FLAGS1] = flag::POWER_SAVE;
    c[common::VOLUME_HEADPHONES] = volume;
    c[common::VOLUME_SPEAKER] = volume;
    c[common::POWER_SAVE] = if muted { MUTE_OUTPUTS } else { 0 };
    output::write_bt(&c, seq, out);
}

/// Controller volume for a USB audio volume in 1/256 dB, as DS5Dongle maps
/// the Windows slider: 100 plus the decibels, within 0 to 100.
pub fn volume_from_usb(db_256: i16) -> u8 {
    (100 + i32::from(db_256) / 256).clamp(0, 100) as u8
}

/// USB speaker format of a wired DualSense: 4 channels, 16-bit LE, 48 kHz.
pub const USB_RATE: u32 = 48_000;
pub const USB_CHANNELS: usize = 4;
pub const USB_FRAME_BYTES: usize = USB_CHANNELS * 2;
const DECIMATION: u32 = USB_RATE / SAMPLE_RATE;

/// Turns the USB speaker stream into 3 kHz haptic samples: channels 3 and
/// 4, averaged over each group of 16 input frames. The average is a box
/// filter whose first zero sits at 3 kHz, enough to keep the strongest
/// aliasing out of a signal meant for voice coils.
#[derive(Default)]
pub struct Downsampler {
    sum: [i32; 2],
    n: u32,
    /// Bytes of an input frame split across two calls.
    partial: [u8; USB_FRAME_BYTES],
    partial_len: usize,
}

impl Downsampler {
    /// Feeds raw USB PCM; `emit` gets each finished stereo sample.
    pub fn push(&mut self, mut pcm: &[u8], mut emit: impl FnMut([i8; 2])) {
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
            self.frame(&f, &mut emit);
        }
        let (frames, rest) = pcm.as_chunks::<USB_FRAME_BYTES>();
        for f in frames {
            self.frame(f, &mut emit);
        }
        self.partial[..rest.len()].copy_from_slice(rest);
        self.partial_len = rest.len();
    }

    fn frame(&mut self, f: &[u8; USB_FRAME_BYTES], emit: &mut impl FnMut([i8; 2])) {
        self.sum[0] += i16::from_le_bytes([f[4], f[5]]) as i32;
        self.sum[1] += i16::from_le_bytes([f[6], f[7]]) as i32;
        self.n += 1;
        if self.n == DECIMATION {
            // Mean over 16 frames, then 16-bit to 8-bit with rounding.
            let out = self
                .sum
                .map(|s| ((s / DECIMATION as i32 + 128) >> 8).clamp(-128, 127) as i8);
            self.sum = [0; 2];
            self.n = 0;
            emit(out);
        }
    }

    /// Drops any half-collected sample, as when the stream stops.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb_frames(n: usize, ch3: i16, ch4: i16) -> [u8; 16 * 8 * 2] {
        let mut v = [0u8; 16 * 8 * 2];
        for f in v.as_chunks_mut::<8>().0.iter_mut().take(n) {
            f[0..2].copy_from_slice(&1000i16.to_le_bytes()); // speaker, ignored
            f[4..6].copy_from_slice(&ch3.to_le_bytes());
            f[6..8].copy_from_slice(&ch4.to_le_bytes());
        }
        v
    }

    #[test]
    fn downsampler_takes_channels_3_and_4() {
        let pcm = usb_frames(32, 0x4000, -0x8000);
        let mut d = Downsampler::default();
        let mut got = [[0i8; 2]; 4];
        let mut n = 0;
        // Uneven chunks, splitting frames.
        for chunk in pcm.chunks(37) {
            d.push(chunk, |s| {
                got[n] = s;
                n += 1;
            });
        }
        assert_eq!(n, 2);
        assert_eq!(got[0], [64, -128]);
        assert_eq!(got[1], [64, -128]);
    }

    #[test]
    fn downsampler_rounds_small_values_to_zero() {
        let pcm = usb_frames(16, 100, -100);
        let mut d = Downsampler::default();
        let mut got = None;
        d.push(&pcm[..16 * 8], |s| got = Some(s));
        assert_eq!(got, Some([0, 0]));
    }

    #[test]
    fn layout() {
        let mut frame = [0i8; FRAME_BYTES];
        frame[0] = -1;
        frame[1] = 127;
        frame[63] = -128;
        let mut out = [0u8; BT_LEN];
        write(3, 9, &frame, false, &mut out);
        assert_eq!(out[..10], [0x32, 0x30, 0x91, 4, 0x66, 48, 48, 9, 0x92, 64]);
        assert_eq!(out[10..12], [0xFF, 0x7F]);
        assert_eq!(out[73], 0x80);
        assert!(out[74..138].iter().all(|&b| b == 0));
        assert!(crc::verify(crc::SEED_OUTPUT, &out));
        write(3, 9, &frame, true, &mut out);
        assert_eq!(out[4], 0x67);
    }

    #[test]
    fn speaker_layout() {
        let mut frame = [0i8; FRAME_BYTES];
        frame[0] = -1;
        frame[63] = 5;
        let mut opus = [0u8; OPUS_FRAME_BYTES];
        opus[0] = 0xAB;
        opus[199] = 0xCD;
        let mut out = [0u8; SPEAKER_LEN];
        write_speaker(2, 7, &frame, &opus, false, false, &mut out);
        assert_eq!(
            out[..13],
            [0x36, 0x20, 0x91, 7, 0xFE, 48, 48, 48, 48, 48, 7, 0x92, 64]
        );
        assert_eq!(out[13], 0xFF);
        assert_eq!(out[76], 5);
        assert_eq!(out[77..80], [0x93, 200, 0xAB]);
        assert_eq!(out[278], 0xCD);
        assert!(out[279..394].iter().all(|&b| b == 0));
        assert!(crc::verify(crc::SEED_OUTPUT, &out));
        write_speaker(2, 7, &frame, &opus, true, true, &mut out);
        assert_eq!((out[4], out[77]), (0xFF, 0x96));
    }

    #[test]
    fn volume_and_init() {
        let mut out = [0u8; output::BT_LEN];
        write_volume(1, 70, true, &mut out);
        assert_eq!(out[..5], [0x31, 0x10, 0x10, 0x30, 0x02]);
        assert_eq!((out[7], out[8], out[12]), (70, 70, 0x60));
        assert!(crc::verify(crc::SEED_OUTPUT, &out));
        write_speaker_init(0, &mut out);
        assert_eq!((out[3], out[10]), (0x80, 0x08));
        assert!(crc::verify(crc::SEED_OUTPUT, &out));
    }

    #[test]
    fn volume_mapping() {
        assert_eq!(volume_from_usb(0), 100);
        assert_eq!(volume_from_usb(-30 * 256), 70);
        assert_eq!(volume_from_usb(-60 * 256), 40);
        assert_eq!(volume_from_usb(i16::MIN), 0);
    }

    #[test]
    fn audio_control() {
        let mut out = [0u8; BT_LEN];
        write_audio_control(0, false, &mut out);
        assert_eq!(out[..5], [0x32, 0x00, 0x91, 1, 2]);
        assert!(crc::verify(crc::SEED_OUTPUT, &out));
        write_audio_control(0, true, &mut out);
        assert_eq!(out[4], 3);
    }
}

//! Output reports (host to controller).
//!
//! USB uses report 0x02. Bluetooth uses report 0x31 with a sequence byte,
//! a fixed tag and a CRC. Both carry the same 47-byte "common" block, which
//! holds every setting a game controls: motors, trigger effects, LEDs.
//! Translating a game's USB report to Bluetooth is therefore a copy of that
//! block plus a new header and CRC.

use crate::crc;
use crate::trigger::{EFFECT_LEN, TriggerEffect};

pub const USB_ID: u8 = 0x02;
/// Minimum USB output length (id + common). Windows may report a larger
/// OutputReportByteLength; the rest stays zero.
pub const USB_MIN_LEN: usize = 1 + COMMON_LEN;
pub const BT_ID: u8 = 0x31;
pub const BT_LEN: usize = 78;
/// Fixed value of the Bluetooth tag byte.
pub const BT_TAG: u8 = 0x10;
pub const COMMON_LEN: usize = 47;
/// Offset of the common block inside a USB report.
pub const USB_COMMON: usize = 1;
/// Offset of the common block inside a Bluetooth report.
pub const BT_COMMON: usize = 3;

/// Byte offsets inside the 47-byte common block.
pub mod common {
    pub const FLAGS0: usize = 0;
    pub const FLAGS1: usize = 1;
    pub const MOTOR_RIGHT: usize = 2;
    pub const MOTOR_LEFT: usize = 3;
    pub const VOLUME_HEADPHONES: usize = 4;
    pub const VOLUME_SPEAKER: usize = 5;
    pub const AUDIO_CONTROL: usize = 7;
    pub const MUTE_LED: usize = 8;
    pub const POWER_SAVE: usize = 9;
    pub const TRIGGER_RIGHT: usize = 10;
    pub const TRIGGER_LEFT: usize = 21;
    pub const FLAGS2: usize = 38;
    pub const LIGHTBAR_SETUP: usize = 41;
    pub const LED_BRIGHTNESS: usize = 42;
    pub const PLAYER_LEDS: usize = 43;
    pub const LIGHTBAR_RGB: usize = 44;
}

/// Validity flags: a field is applied only when its flag is set.
pub mod flag {
    // flags0
    pub const COMPATIBLE_VIBRATION: u8 = 1 << 0;
    pub const HAPTICS_SELECT: u8 = 1 << 1;
    pub const TRIGGER_RIGHT: u8 = 1 << 2;
    pub const TRIGGER_LEFT: u8 = 1 << 3;
    pub const VOLUME_HEADPHONES: u8 = 1 << 4;
    pub const VOLUME_SPEAKER: u8 = 1 << 5;
    pub const AUDIO_CONTROL: u8 = 1 << 7;
    // flags1
    pub const MUTE_LED: u8 = 1 << 0;
    /// Also covers the audio mute bits of the power-save byte.
    pub const POWER_SAVE: u8 = 1 << 1;
    pub const LIGHTBAR: u8 = 1 << 2;
    pub const RELEASE_LEDS: u8 = 1 << 3;
    pub const PLAYER_LEDS: u8 = 1 << 4;
    // flags2
    pub const LIGHTBAR_SETUP: u8 = 1 << 1;
    pub const COMPATIBLE_VIBRATION2: u8 = 1 << 2;
}

/// Value for the lightbar setup byte that ends the firmware's blue
/// pairing animation so the host colour shows.
pub const LIGHTBAR_SETUP_LIGHT_OUT: u8 = 1 << 1;

/// Player indicator patterns (five LEDs under the touchpad).
pub const PLAYER_PATTERNS: [u8; 5] = [0b00100, 0b01010, 0b10101, 0b11011, 0b11111];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// Mic mute LED.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MuteLed {
    Off = 0,
    On = 1,
    Pulse = 2,
}

/// Settings to send. Fields left as `None` are not touched on the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Output {
    /// (left, right) motor strength for classic rumble.
    pub rumble: Option<(u8, u8)>,
    /// Use the newer rumble flag (firmware update version >= 2.21, Edge).
    pub vibration_v2: bool,
    pub left_trigger: Option<TriggerEffect>,
    pub right_trigger: Option<TriggerEffect>,
    pub lightbar: Option<Rgb>,
    /// End the firmware's own lightbar animation.
    pub release_lightbar: bool,
    /// Raw 5-bit LED mask, see [`PLAYER_PATTERNS`].
    pub player_leds: Option<u8>,
    pub mute_led: Option<MuteLed>,
}

impl Output {
    /// Builds the 47-byte common block.
    pub fn common(&self) -> [u8; COMMON_LEN] {
        let mut c = [0u8; COMMON_LEN];
        if let Some((left, right)) = self.rumble {
            c[common::FLAGS0] |= flag::HAPTICS_SELECT;
            if self.vibration_v2 {
                c[common::FLAGS2] |= flag::COMPATIBLE_VIBRATION2;
            } else {
                c[common::FLAGS0] |= flag::COMPATIBLE_VIBRATION;
            }
            c[common::MOTOR_LEFT] = left;
            c[common::MOTOR_RIGHT] = right;
        }
        if let Some(e) = self.right_trigger {
            c[common::FLAGS0] |= flag::TRIGGER_RIGHT;
            c[common::TRIGGER_RIGHT..common::TRIGGER_RIGHT + EFFECT_LEN].copy_from_slice(&e.0);
        }
        if let Some(e) = self.left_trigger {
            c[common::FLAGS0] |= flag::TRIGGER_LEFT;
            c[common::TRIGGER_LEFT..common::TRIGGER_LEFT + EFFECT_LEN].copy_from_slice(&e.0);
        }
        if let Some(rgb) = self.lightbar {
            c[common::FLAGS1] |= flag::LIGHTBAR;
            c[common::LIGHTBAR_RGB] = rgb.r;
            c[common::LIGHTBAR_RGB + 1] = rgb.g;
            c[common::LIGHTBAR_RGB + 2] = rgb.b;
        }
        if self.release_lightbar {
            c[common::FLAGS2] |= flag::LIGHTBAR_SETUP;
            c[common::LIGHTBAR_SETUP] = LIGHTBAR_SETUP_LIGHT_OUT;
        }
        if let Some(mask) = self.player_leds {
            c[common::FLAGS1] |= flag::PLAYER_LEDS;
            c[common::PLAYER_LEDS] = mask & 0x1F;
        }
        if let Some(m) = self.mute_led {
            c[common::FLAGS1] |= flag::MUTE_LED;
            c[common::MUTE_LED] = m as u8;
        }
        c
    }
}

/// Output buffer too small for the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferTooSmall;

/// Writes a USB report into `buf` (sized to the device's output length).
pub fn write_usb(common: &[u8; COMMON_LEN], buf: &mut [u8]) -> Result<(), BufferTooSmall> {
    if buf.len() < USB_MIN_LEN {
        return Err(BufferTooSmall);
    }
    buf.fill(0);
    buf[0] = USB_ID;
    buf[USB_COMMON..USB_COMMON + COMMON_LEN].copy_from_slice(common);
    Ok(())
}

/// Writes a Bluetooth report. `seq` is a 4-bit counter the caller advances
/// for every report sent.
pub fn write_bt(common: &[u8; COMMON_LEN], seq: u8, buf: &mut [u8; BT_LEN]) {
    buf.fill(0);
    buf[0] = BT_ID;
    buf[1] = (seq & 0x0F) << 4;
    buf[2] = BT_TAG;
    buf[BT_COMMON..BT_COMMON + COMMON_LEN].copy_from_slice(common);
    crc::seal(crc::SEED_OUTPUT, buf);
}

/// Extracts the common block from a report a game wrote for USB.
pub fn common_from_usb(report: &[u8]) -> Option<&[u8; COMMON_LEN]> {
    if report.first() != Some(&USB_ID) || report.len() < USB_MIN_LEN {
        return None;
    }
    report[USB_COMMON..USB_COMMON + COMMON_LEN].try_into().ok()
}

/// Translates a game's USB output report into a Bluetooth one.
pub fn usb_to_bt(report: &[u8], seq: u8, out: &mut [u8; BT_LEN]) -> Option<()> {
    let common = common_from_usb(report)?;
    write_bt(common, seq, out);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lightbar_and_leds() {
        let out = Output {
            lightbar: Some(Rgb { r: 1, g: 2, b: 3 }),
            release_lightbar: true,
            player_leds: Some(PLAYER_PATTERNS[0]),
            ..Default::default()
        };
        let mut usb = [0u8; 48];
        write_usb(&out.common(), &mut usb).unwrap();
        assert_eq!(usb[0], 0x02);
        assert_eq!(usb[2], flag::LIGHTBAR | flag::PLAYER_LEDS);
        assert_eq!(usb[39], flag::LIGHTBAR_SETUP);
        assert_eq!(usb[42], LIGHTBAR_SETUP_LIGHT_OUT);
        assert_eq!(usb[44], 0b00100);
        assert_eq!(usb[45..48], [1, 2, 3]);
    }

    #[test]
    fn trigger_offsets_match_usb_layout() {
        let out = Output {
            right_trigger: Some(TriggerEffect::feedback(0, 8).unwrap()),
            left_trigger: Some(TriggerEffect::weapon(2, 5, 8).unwrap()),
            ..Default::default()
        };
        let mut usb = [0u8; 48];
        write_usb(&out.common(), &mut usb).unwrap();
        assert_eq!(usb[1], flag::TRIGGER_RIGHT | flag::TRIGGER_LEFT);
        assert_eq!(usb[11], 0x21);
        assert_eq!(usb[22], 0x25);
    }

    #[test]
    fn usb_to_bt_keeps_common_and_seals() {
        let out = Output {
            rumble: Some((10, 20)),
            ..Default::default()
        };
        let mut usb = [0u8; 48];
        write_usb(&out.common(), &mut usb).unwrap();
        let mut bt = [0u8; BT_LEN];
        usb_to_bt(&usb, 3, &mut bt).unwrap();
        assert_eq!(bt[..3], [0x31, 0x30, 0x10]);
        assert_eq!(
            bt[BT_COMMON..BT_COMMON + COMMON_LEN],
            usb[USB_COMMON..USB_COMMON + COMMON_LEN]
        );
        assert!(crc::verify(crc::SEED_OUTPUT, &bt));
        assert!(usb_to_bt(&bt, 0, &mut [0u8; BT_LEN]).is_none());
    }
}

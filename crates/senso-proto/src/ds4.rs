//! DualShock 4 protocol.
//!
//! The virtual controller for a DualShock 4 is a wired DualShock 4, so
//! this module turns what the physical one sends, over USB or Bluetooth,
//! into the wired reports, and the game's wired output back into what the
//! physical one expects.
//!
//! - Input: USB `0x01` (64 bytes). Bluetooth starts with a reduced `0x01`
//!   and sends the full `0x11` (78 bytes, CRC seed `0xA1`) once feature
//!   `0x05` or `0x02` is read; its body is the USB report from byte 1 on,
//!   two bytes later.
//! - Output: USB `0x05` (32 bytes). Bluetooth `0x11` (78 bytes) carries the
//!   same fields two bytes later, after a control byte, with a CRC (seed
//!   `0xA2`).
//! - Features: calibration (USB `0x02`, Bluetooth `0x05` with CRC; the
//!   gyro ranges are ordered differently), pairing (USB `0x12`, Bluetooth
//!   `0x09`, same fields) and firmware (`0xA3` on both).
//!
//! Layouts are documented from public sources (the Linux `hid-playstation`
//! driver, the eleccelerator.com DualShock 4 wiki) and checked against a
//! CUH-ZCT2 over Bluetooth. No code is copied from them.

use crate::crc;
use crate::input::{Axes, Battery, ParseError};

/// DualShock 4, first model (CUH-ZCT1).
pub const PID_V1: u16 = 0x05C4;
/// DualShock 4, second model (CUH-ZCT2).
pub const PID_V2: u16 = 0x09CC;
/// Sony's USB wireless adapter, which presents a DualShock 4 as wired.
pub const PID_DONGLE: u16 = 0x0BA0;

pub const USB_INPUT_ID: u8 = 0x01;
pub const USB_INPUT_LEN: usize = 64;
pub const BT_INPUT_ID: u8 = 0x11;
pub const BT_LEN: usize = 78;
/// Where the wired report's byte 1 sits in a Bluetooth `0x11`.
const BT_SHIFT: usize = 2;
/// Bytes of the wired input report carried by a Bluetooth one.
const BODY_LEN: usize = USB_INPUT_LEN - 1;

pub const USB_OUTPUT_ID: u8 = 0x05;
pub const USB_OUTPUT_LEN: usize = 32;
pub const BT_OUTPUT_ID: u8 = 0x11;
/// Bluetooth output control byte: HID report, CRC present.
const BT_HW_CONTROL: u8 = 0xC0;

/// Byte offsets of the wired input report.
pub mod usb {
    pub const LX: usize = 1;
    pub const LY: usize = 2;
    pub const RX: usize = 3;
    pub const RY: usize = 4;
    /// D-pad hat in the low nibble, face buttons in the high one.
    pub const BUTTONS0: usize = 5;
    /// L1 R1 L2 R2 Share Options L3 R3, bit 0 first.
    pub const BUTTONS1: usize = 6;
    /// PS, touchpad click, then a 6-bit counter.
    pub const BUTTONS2: usize = 7;
    pub const L2: usize = 8;
    pub const R2: usize = 9;
    /// Three little-endian i16: pitch, yaw, roll.
    pub const GYRO: usize = 13;
    /// Three little-endian i16: x, y, z.
    pub const ACCEL: usize = 19;
    /// Battery level in the low nibble, cable bit 4.
    pub const STATUS: usize = 30;
    /// Two touch points of four bytes, as on a DualSense.
    pub const TOUCH: usize = 35;
}

/// Sticks and triggers of the wired input report.
pub const AXES: Axes = Axes {
    lx: usb::LX,
    rx: usb::RX,
    l2: usb::L2,
    r2: usb::R2,
    l2_r2_buttons: usb::BUTTONS1,
    gyro: usb::GYRO,
    accel: usb::ACCEL,
};

/// Byte offsets of the wired output report.
pub mod out {
    pub const FLAGS0: usize = 1;
    pub const FLAGS1: usize = 2;
    /// Weak (right) motor.
    pub const MOTOR_RIGHT: usize = 4;
    /// Strong (left) motor.
    pub const MOTOR_LEFT: usize = 5;
    pub const LIGHTBAR_RGB: usize = 6;
    pub const FLASH_ON: usize = 9;
    pub const FLASH_OFF: usize = 10;
}

/// Bits of [`out::FLAGS0`].
pub mod flag {
    pub const MOTOR: u8 = 1 << 0;
    pub const LIGHTBAR: u8 = 1 << 1;
    pub const FLASH: u8 = 1 << 2;
}

pub const CALIBRATION_USB_ID: u8 = 0x02;
pub const CALIBRATION_BT_ID: u8 = 0x05;
pub const CALIBRATION_LEN: usize = 37;
pub const PAIRING_USB_ID: u8 = 0x12;
pub const PAIRING_BT_ID: u8 = 0x09;
pub const PAIRING_LEN: usize = 16;
pub const FIRMWARE_ID: u8 = 0xA3;
pub const FIRMWARE_LEN: usize = 49;

/// Offset of the six gyro range values in the calibration report.
const GYRO_RANGE: usize = 7;

/// Feature reports to read from the physical controller, by transport.
pub const fn features_to_read(bluetooth: bool) -> [u8; 3] {
    if bluetooth {
        [CALIBRATION_BT_ID, PAIRING_BT_ID, FIRMWARE_ID]
    } else {
        [CALIBRATION_USB_ID, PAIRING_USB_ID, FIRMWARE_ID]
    }
}

/// Builds the wired input report from a full physical one. The reduced
/// Bluetooth report gives an error: it lacks the sensors and touchpad.
pub fn usb_input(
    physical: &[u8],
    bluetooth: bool,
    out: &mut [u8; USB_INPUT_LEN],
) -> Result<(), ParseError> {
    match physical.first() {
        Some(&USB_INPUT_ID) if !bluetooth => {
            let src = physical.get(..USB_INPUT_LEN).ok_or(ParseError::TooShort)?;
            out.copy_from_slice(src);
            Ok(())
        }
        Some(&BT_INPUT_ID) if bluetooth => {
            let report = physical.get(..BT_LEN).ok_or(ParseError::TooShort)?;
            if !crc::verify(crc::SEED_INPUT, report) {
                return Err(ParseError::BadCrc);
            }
            out[0] = USB_INPUT_ID;
            out[1..].copy_from_slice(&report[1 + BT_SHIFT..1 + BT_SHIFT + BODY_LEN]);
            Ok(())
        }
        Some(&id) => Err(ParseError::UnknownReport(id)),
        None => Err(ParseError::TooShort),
    }
}

/// Wired input report with nothing to report: sticks centred, no buttons,
/// no touch.
pub fn idle_input() -> [u8; USB_INPUT_LEN] {
    let mut r = [0u8; USB_INPUT_LEN];
    r[0] = USB_INPUT_ID;
    r[usb::LX..=usb::RY].fill(0x80);
    r[usb::BUTTONS0] = 0x08; // hat released
    // Bit 7 of each contact id byte means "not touching".
    r[usb::TOUCH] = 0x80;
    r[usb::TOUCH + 4] = 0x80;
    r
}

/// Battery state of a wired input report. The level counts 0-10; on cable
/// 11 means full.
pub fn battery(usb: &[u8; USB_INPUT_LEN]) -> Battery {
    let status = usb[usb::STATUS];
    let level = status & 0x0F;
    let percent = (level * 10 + 5).min(100);
    match (status & 0x10 != 0, level) {
        (false, _) => Battery::Discharging(percent),
        (true, 0..=10) => Battery::Charging(percent),
        (true, 11) => Battery::Full,
        _ => Battery::Unknown,
    }
}

/// Turns the game's wired output report (`0x05`) into the Bluetooth one.
pub fn usb_to_bt(usb: &[u8], out: &mut [u8; BT_LEN]) -> Option<()> {
    if usb.first() != Some(&USB_OUTPUT_ID) {
        return None;
    }
    out.fill(0);
    out[0] = BT_OUTPUT_ID;
    out[1] = BT_HW_CONTROL;
    let fields = &usb[1..usb.len().min(USB_OUTPUT_LEN)];
    out[1 + BT_SHIFT..1 + BT_SHIFT + fields.len()].copy_from_slice(fields);
    crc::seal(crc::SEED_OUTPUT, out);
    Some(())
}

/// Wired output report that sets the light bar only.
pub fn light_report(r: u8, g: u8, b: u8) -> [u8; USB_OUTPUT_LEN] {
    let mut o = [0u8; USB_OUTPUT_LEN];
    o[0] = USB_OUTPUT_ID;
    o[out::FLAGS0] = flag::LIGHTBAR;
    o[out::LIGHTBAR_RGB..out::LIGHTBAR_RGB + 3].copy_from_slice(&[r, g, b]);
    o
}

/// Turns a feature report read from the physical controller into the
/// wired one the virtual controller answers with. Returns its length, or
/// `None` for reports not mirrored.
///
/// - Calibration: Bluetooth lists the gyro ranges as three plus then three
///   minus values, USB as plus/minus pairs; the CRC is dropped.
/// - Pairing: the controller's address gets the locally administered bit,
///   as on the virtual DualSense, so it never matches a real device.
pub fn usb_feature(physical: &[u8], out: &mut [u8; 64]) -> Option<usize> {
    let id = *physical.first()?;
    let (usb_id, len) = match id {
        CALIBRATION_USB_ID | CALIBRATION_BT_ID => (CALIBRATION_USB_ID, CALIBRATION_LEN),
        PAIRING_USB_ID | PAIRING_BT_ID => (PAIRING_USB_ID, PAIRING_LEN),
        FIRMWARE_ID => (FIRMWARE_ID, FIRMWARE_LEN),
        _ => return None,
    };
    let src = physical.get(..len)?;
    out.fill(0);
    out[..len].copy_from_slice(src);
    out[0] = usb_id;
    match id {
        CALIBRATION_BT_ID => {
            let at = |i: usize| [src[GYRO_RANGE + 2 * i], src[GYRO_RANGE + 2 * i + 1]];
            // Bluetooth: pitch+, yaw+, roll+, pitch-, yaw-, roll-.
            for axis in 0..3 {
                let o = GYRO_RANGE + 4 * axis;
                out[o..o + 2].copy_from_slice(&at(axis));
                out[o + 2..o + 4].copy_from_slice(&at(axis + 3));
            }
        }
        PAIRING_USB_ID | PAIRING_BT_ID => {
            // Address stored least significant byte first: byte 6 is the
            // first octet.
            out[6] = (out[6] | 0x02) & !0x01;
        }
        _ => {}
    }
    Some(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bluetooth_input_becomes_usb() {
        // A real CUH-ZCT2 report, head only; the rest stays zero.
        let mut bt = [0u8; BT_LEN];
        bt[..12].copy_from_slice(&[
            0x11, 0xC0, 0x00, 0x80, 0x81, 0x81, 0x79, 0x08, 0x00, 0xC0, 0x00, 0x00,
        ]);
        crc::seal(crc::SEED_INPUT, &mut bt);
        let mut usb = [0u8; USB_INPUT_LEN];
        usb_input(&bt, true, &mut usb).unwrap();
        assert_eq!(
            &usb[..9],
            &[0x01, 0x80, 0x81, 0x81, 0x79, 0x08, 0x00, 0xC0, 0x00]
        );
        assert_eq!(&usb[1..], &bt[3..3 + BODY_LEN]);
    }

    #[test]
    fn bad_crc_and_reduced_reports_are_rejected() {
        let mut usb = [0u8; USB_INPUT_LEN];
        let mut bt = [0u8; BT_LEN];
        bt[0] = BT_INPUT_ID;
        assert_eq!(usb_input(&bt, true, &mut usb), Err(ParseError::BadCrc));
        let reduced = [0x01u8, 0x80, 0x81, 0x81, 0x79, 0x08, 0, 0, 0, 0];
        assert_eq!(
            usb_input(&reduced, true, &mut usb),
            Err(ParseError::UnknownReport(0x01))
        );
    }

    #[test]
    fn usb_input_passes_through() {
        let mut r = [7u8; USB_INPUT_LEN];
        r[0] = USB_INPUT_ID;
        let mut usb = [0u8; USB_INPUT_LEN];
        usb_input(&r, false, &mut usb).unwrap();
        assert_eq!(usb, r);
    }

    #[test]
    fn output_moves_two_bytes_and_is_sealed() {
        let mut usb = [0u8; USB_OUTPUT_LEN];
        usb[0] = USB_OUTPUT_ID;
        usb[out::FLAGS0] = flag::MOTOR | flag::LIGHTBAR;
        usb[out::MOTOR_RIGHT] = 0x40;
        usb[out::MOTOR_LEFT] = 0xFF;
        usb[out::LIGHTBAR_RGB..out::LIGHTBAR_RGB + 3].copy_from_slice(&[1, 2, 3]);
        let mut bt = [0u8; BT_LEN];
        usb_to_bt(&usb, &mut bt).unwrap();
        assert_eq!(&bt[..3], &[0x11, 0xC0, 0x00]);
        assert_eq!(bt[3], flag::MOTOR | flag::LIGHTBAR);
        assert_eq!(bt[6], 0x40);
        assert_eq!(bt[7], 0xFF);
        assert_eq!(&bt[8..11], &[1, 2, 3]);
        assert!(crc::verify(crc::SEED_OUTPUT, &bt));
        assert!(usb_to_bt(&[0x02, 0], &mut bt).is_none());
    }

    #[test]
    fn bluetooth_calibration_is_reordered() {
        // Read from a CUH-ZCT2 over Bluetooth (feature 0x05, CRC included).
        let bt: [u8; 41] = [
            0x05, 0x05, 0x00, 0x03, 0x00, 0x0E, 0x00, 0x3D, 0x22, 0x7C, 0x22, 0xAA, 0x23, 0xD2,
            0xDD, 0x93, 0xDD, 0x75, 0xDC, 0x1C, 0x02, 0x1C, 0x02, 0x99, 0x1F, 0x67, 0xE0, 0x92,
            0x20, 0x6D, 0xDF, 0xEE, 0x1F, 0x12, 0xE0, 0xFF, 0xFF, 0xF8, 0x16, 0x39, 0xB7,
        ];
        let mut out = [0u8; 64];
        assert_eq!(usb_feature(&bt, &mut out), Some(CALIBRATION_LEN));
        assert_eq!(out[0], CALIBRATION_USB_ID);
        assert_eq!(&out[1..7], &bt[1..7]);
        // pitch+ pitch- yaw+ yaw- roll+ roll-
        assert_eq!(
            &out[7..19],
            &[
                0x3D, 0x22, 0xD2, 0xDD, 0x7C, 0x22, 0x93, 0xDD, 0xAA, 0x23, 0x75, 0xDC
            ]
        );
        assert_eq!(&out[19..CALIBRATION_LEN], &bt[19..CALIBRATION_LEN]);
        assert!(out[CALIBRATION_LEN..].iter().all(|&b| b == 0));
    }

    #[test]
    fn bluetooth_pairing_becomes_usb() {
        let bt: [u8; 16] = [
            0x09, 0x18, 0x3A, 0xF8, 0x68, 0x22, 0x00, 0x08, 0x25, 0x00, 0x13, 0x71, 0xDA, 0x7D,
            0x1A, 0x00,
        ];
        let mut out = [0u8; 64];
        assert_eq!(usb_feature(&bt, &mut out), Some(PAIRING_LEN));
        assert_eq!(out[0], PAIRING_USB_ID);
        assert_eq!(out[6], 0x02); // 00:22:68:... made local
        assert_eq!(&out[7..16], &bt[7..16]);
    }

    #[test]
    fn unknown_feature_is_declined() {
        let mut out = [0u8; 64];
        assert_eq!(usb_feature(&[0x81; 64], &mut out), None);
    }

    #[test]
    fn battery_levels() {
        let mut r = idle_input();
        r[usb::STATUS] = 0x07;
        assert_eq!(battery(&r), Battery::Discharging(75));
        r[usb::STATUS] = 0x15;
        assert_eq!(battery(&r), Battery::Charging(55));
        r[usb::STATUS] = 0x1B;
        assert_eq!(battery(&r), Battery::Full);
    }

    #[test]
    fn light_report_sets_only_the_light() {
        let r = light_report(9, 8, 7);
        assert_eq!(r[0], USB_OUTPUT_ID);
        assert_eq!(r[out::FLAGS0], flag::LIGHTBAR);
        assert_eq!(&r[6..9], &[9, 8, 7]);
        assert_eq!(r[out::MOTOR_LEFT], 0);
    }
}

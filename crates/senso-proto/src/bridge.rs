//! Conversions between the physical controller and the virtual one.
//!
//! The virtual DualSense always looks like a wired controller: input
//! report `0x01` (64 bytes) and USB-sized feature reports. These functions
//! build those reports from whatever the physical controller sends, over
//! USB or Bluetooth. Output goes the other way through
//! [`crate::output::usb_to_bt`].

use crate::feature::{
    CALIBRATION_ID, CALIBRATION_LEN, FIRMWARE_ID, FIRMWARE_LEN, PAIRING_ID, PAIRING_LEN,
};
use crate::input::{self, BODY_LEN, ParseError};

/// Builds the wired input report the virtual controller sends from a full
/// physical report. Reduced Bluetooth reports give `None`: they lack the
/// sensors and touchpad, and the reader asks for full reports again.
pub fn usb_input(
    physical: &[u8],
    bluetooth: bool,
    out: &mut [u8; input::USB_LEN],
) -> Result<(), ParseError> {
    if bluetooth && physical.first() == Some(&input::BT_SIMPLE_ID) {
        return Err(ParseError::UnknownReport(input::BT_SIMPLE_ID));
    }
    let body = input::body(physical)?;
    out[0] = input::USB_ID;
    out[input::USB_BODY..input::USB_BODY + BODY_LEN].copy_from_slice(body);
    Ok(())
}

/// Input report for a virtual controller that has nothing to report yet:
/// sticks centred, no buttons, no touch.
pub fn idle_input() -> [u8; input::USB_LEN] {
    let mut r = [0u8; input::USB_LEN];
    r[0] = input::USB_ID;
    let b = input::USB_BODY;
    r[b..b + 4].fill(0x80);
    // Hat nibble 8: released.
    r[b + input::body::BUTTONS] = 0x08;
    // Bit 7 of each contact id byte means "not touching".
    r[b + input::body::TOUCH] = 0x80;
    r[b + input::body::TOUCH + 4] = 0x80;
    r
}

/// Lowest update version the virtual controller reports: SDL halves rumble
/// strength on a DualSense whose firmware is older than 2.24.
pub const MIN_UPDATE_VERSION: u16 = 0x0224;

/// Byte offset of the update version in feature report `0x20`.
const UPDATE_VERSION: usize = 44;

/// Turns a feature report read from the physical controller into the one
/// the virtual controller answers with. Returns the report length, or
/// `None` for reports the virtual controller does not mirror.
///
/// - The Bluetooth CRC in the last four bytes is cleared: USB reports
///   carry none.
/// - Pairing (`0x09`): the address gets the locally administered bit, so
///   the virtual controller never shares an address with a real device
///   (Steam fails with error 1167 when two pads report the same one).
/// - Firmware (`0x20`): the update version is raised to at least
///   [`MIN_UPDATE_VERSION`].
pub fn usb_feature(physical: &[u8], bluetooth: bool, out: &mut [u8; 64]) -> Option<usize> {
    let id = *physical.first()?;
    let len = match id {
        CALIBRATION_ID => CALIBRATION_LEN,
        PAIRING_ID => PAIRING_LEN,
        FIRMWARE_ID => FIRMWARE_LEN,
        _ => return None,
    };
    if physical.len() < len {
        return None;
    }
    out.fill(0);
    out[..len].copy_from_slice(&physical[..len]);
    if bluetooth {
        out[len - 4..len].fill(0);
    }
    match id {
        PAIRING_ID => {
            // Address stored least significant byte first: byte 6 is the
            // first octet, whose bit 1 marks a locally administered address.
            out[6] = (out[6] | 0x02) & !0x01;
        }
        FIRMWARE_ID => {
            let v = u16::from_le_bytes([out[UPDATE_VERSION], out[UPDATE_VERSION + 1]]);
            if v < MIN_UPDATE_VERSION {
                out[UPDATE_VERSION..UPDATE_VERSION + 2]
                    .copy_from_slice(&MIN_UPDATE_VERSION.to_le_bytes());
            }
        }
        _ => {}
    }
    Some(len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crc;

    #[test]
    fn bluetooth_input_becomes_usb() {
        let mut bt = [0u8; input::BT_LEN];
        bt[0] = input::BT_ID;
        bt[1] = 0x10;
        for (i, b) in bt[2..2 + BODY_LEN].iter_mut().enumerate() {
            *b = i as u8;
        }
        crc::seal(crc::SEED_INPUT, &mut bt);
        let mut usb = [0u8; input::USB_LEN];
        usb_input(&bt, true, &mut usb).unwrap();
        assert_eq!(usb[0], input::USB_ID);
        assert_eq!(&usb[1..], &bt[2..2 + BODY_LEN]);
    }

    #[test]
    fn bad_crc_is_rejected() {
        let mut bt = [0u8; input::BT_LEN];
        bt[0] = input::BT_ID;
        let mut usb = [0u8; input::USB_LEN];
        assert_eq!(usb_input(&bt, true, &mut usb), Err(ParseError::BadCrc));
    }

    #[test]
    fn reduced_report_is_skipped() {
        let mut r = [0u8; input::BT_LEN];
        r[0] = input::BT_SIMPLE_ID;
        let mut usb = [0u8; input::USB_LEN];
        assert!(usb_input(&r, true, &mut usb).is_err());
    }

    #[test]
    fn usb_input_passes_through() {
        let mut r = [7u8; input::USB_LEN];
        r[0] = input::USB_ID;
        let mut usb = [0u8; input::USB_LEN];
        usb_input(&r, false, &mut usb).unwrap();
        assert_eq!(usb, r);
    }

    #[test]
    fn pairing_address_is_local() {
        let mut r = [0u8; 24];
        r[0] = PAIRING_ID;
        r[1..7].copy_from_slice(&[0x06, 0x05, 0x04, 0x03, 0x02, 0xA1]);
        r[16..20].copy_from_slice(&[1, 2, 3, 4]);
        let mut out = [0u8; 64];
        assert_eq!(usb_feature(&r, true, &mut out), Some(PAIRING_LEN));
        assert_eq!(out[6], 0xA2);
        assert_eq!(&out[16..20], &[0, 0, 0, 0]);
    }

    #[test]
    fn old_firmware_is_raised() {
        let mut r = [0u8; 64];
        r[0] = FIRMWARE_ID;
        r[44..46].copy_from_slice(&0x0110u16.to_le_bytes());
        let mut out = [0u8; 64];
        usb_feature(&r, false, &mut out).unwrap();
        assert_eq!(u16::from_le_bytes([out[44], out[45]]), MIN_UPDATE_VERSION);

        r[44..46].copy_from_slice(&0x0648u16.to_le_bytes());
        usb_feature(&r, false, &mut out).unwrap();
        assert_eq!(u16::from_le_bytes([out[44], out[45]]), 0x0648);
    }

    #[test]
    fn unknown_feature_is_declined() {
        let mut out = [0u8; 64];
        assert_eq!(usb_feature(&[0x22; 64], false, &mut out), None);
    }

    #[test]
    fn idle_input_is_neutral() {
        let r = idle_input();
        let s = crate::input::InputState::parse(&r, false).unwrap();
        assert_eq!(s.buttons, 0);
        assert_eq!(s.hat, crate::input::Hat::Neutral);
    }
}

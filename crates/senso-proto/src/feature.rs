//! Feature reports.
//!
//! On Bluetooth each feature report carries a CRC (seed 0xA3) in its last
//! four bytes; on USB it does not. Reading 0x05 also switches a Bluetooth
//! controller from the reduced to the full input report.

pub const CALIBRATION_ID: u8 = 0x05;
pub const CALIBRATION_LEN: usize = 41;
pub const PAIRING_ID: u8 = 0x09;
pub const PAIRING_LEN: usize = 20;
pub const FIRMWARE_ID: u8 = 0x20;
pub const FIRMWARE_LEN: usize = 64;

/// Bluetooth address from feature report 0x09, in display order.
pub fn mac_address(report: &[u8]) -> Option<[u8; 6]> {
    if report.first() != Some(&PAIRING_ID) || report.len() < 7 {
        return None;
    }
    // Stored least significant byte first.
    let mut mac = [0u8; 6];
    for (i, m) in mac.iter_mut().enumerate() {
        *m = report[6 - i];
    }
    Some(mac)
}

/// Versions from feature report 0x20.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Firmware {
    pub hardware: u32,
    pub firmware: u32,
    /// Update version as major << 8 | minor.
    pub update: u16,
}

impl Firmware {
    pub fn parse(report: &[u8]) -> Option<Self> {
        if report.first() != Some(&FIRMWARE_ID) || report.len() < 46 {
            return None;
        }
        let u32_at =
            |o: usize| u32::from_le_bytes([report[o], report[o + 1], report[o + 2], report[o + 3]]);
        Some(Self {
            hardware: u32_at(24),
            firmware: u32_at(28),
            update: u16::from_le_bytes([report[44], report[45]]),
        })
    }

    /// Update version 2.21 or later uses the newer rumble flag.
    pub fn uses_vibration_v2(&self) -> bool {
        self.update >= 0x0215
    }
}

/// Raw IMU calibration values from feature report 0x05.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Calibration {
    pub gyro_bias: [i16; 3],
    /// (plus, minus) per axis: pitch, yaw, roll.
    pub gyro_range: [(i16, i16); 3],
    pub gyro_speed: (i16, i16),
    /// (plus, minus) per axis: x, y, z.
    pub accel_range: [(i16, i16); 3],
}

impl Calibration {
    pub fn parse(report: &[u8]) -> Option<Self> {
        if report.first() != Some(&CALIBRATION_ID) {
            return None;
        }
        Self::from_report(report)
    }

    /// Reads any report with this layout, whatever its id: a DualSense
    /// `0x05` or a DualShock 4 `0x02` in its wired form (see
    /// `ds4::usb_feature`).
    pub fn from_report(report: &[u8]) -> Option<Self> {
        if report.len() < 35 {
            return None;
        }
        let at = |o: usize| i16::from_le_bytes([report[o], report[o + 1]]);
        Some(Self {
            gyro_bias: [at(1), at(3), at(5)],
            gyro_range: [(at(7), at(9)), (at(11), at(13)), (at(15), at(17))],
            gyro_speed: (at(19), at(21)),
            accel_range: [(at(23), at(25)), (at(27), at(29)), (at(31), at(33))],
        })
    }
}

impl Calibration {
    /// Angular rate in degrees per second of raw gyro values, around
    /// `bias`, as the Linux driver scales them.
    pub fn gyro_dps(&self, raw: [i16; 3], bias: [i16; 3]) -> [f32; 3] {
        let speed = f32::from(self.gyro_speed.0) + f32::from(self.gyro_speed.1);
        core::array::from_fn(|i| {
            let (plus, minus) = self.gyro_range[i];
            let b = i32::from(bias[i]);
            let span = ((i32::from(plus) - b).abs() + (i32::from(minus) - b).abs()) as f32;
            if span == 0.0 {
                return 0.0;
            }
            (i32::from(raw[i]) - b) as f32 * speed / span
        })
    }

    /// Acceleration in g of raw accelerometer values.
    pub fn accel_g(&self, raw: [i16; 3]) -> [f32; 3] {
        core::array::from_fn(|i| {
            let (plus, minus) = self.accel_range[i];
            let range = (i32::from(plus) - i32::from(minus)) as f32;
            if range == 0.0 {
                return 0.0;
            }
            let center = (i32::from(plus) + i32::from(minus)) as f32 / 2.0;
            (f32::from(raw[i]) - center) * 2.0 / range
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_units() {
        // A CUH-ZCT2's calibration, wired layout.
        let c = Calibration {
            gyro_bias: [5, 3, 14],
            gyro_range: [(8765, -8750), (8828, -8813), (9130, -9099)],
            gyro_speed: (540, 540),
            accel_range: [(8089, -8089), (8338, -8339), (8174, -8174)],
        };
        let at_rest = c.gyro_dps([5, 3, 14], c.gyro_bias);
        assert!(at_rest.iter().all(|v| v.abs() < 1e-3));
        let [pitch, ..] = c.gyro_dps([5 + 8760, 3, 14], c.gyro_bias);
        assert!((pitch - 540.0).abs() < 1.0, "{pitch}");
        let [_, y, _] = c.accel_g([0, 8338, 0]);
        assert!((y - 1.0).abs() < 1e-3, "{y}");
    }

    #[test]
    fn mac_is_reversed() {
        let mut r = [0u8; PAIRING_LEN];
        r[0] = PAIRING_ID;
        r[1..7].copy_from_slice(&[0x06, 0x05, 0x04, 0x03, 0x02, 0x01]);
        assert_eq!(mac_address(&r), Some([0x01, 0x02, 0x03, 0x04, 0x05, 0x06]));
    }

    #[test]
    fn firmware_fields() {
        let mut r = [0u8; FIRMWARE_LEN];
        r[0] = FIRMWARE_ID;
        r[28..32].copy_from_slice(&0x0110_002Au32.to_le_bytes());
        r[44..46].copy_from_slice(&0x0215u16.to_le_bytes());
        let f = Firmware::parse(&r).unwrap();
        assert_eq!(f.firmware, 0x0110_002A);
        assert!(f.uses_vibration_v2());
    }
}

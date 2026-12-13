//! CRC32 used by DualSense Bluetooth reports.
//!
//! Standard reflected CRC-32 (polynomial 0xEDB88320, init and final xor
//! 0xFFFFFFFF) computed over a one-byte seed followed by the report bytes.
//! The CRC sits little-endian in the last four bytes of the report.

/// Seed for input reports (device to host).
pub const SEED_INPUT: u8 = 0xA1;
/// Seed for output reports (host to device).
pub const SEED_OUTPUT: u8 = 0xA2;
/// Seed for feature reports.
pub const SEED_FEATURE: u8 = 0xA3;

const TABLE: [u32; 256] = build_table();

const fn build_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

#[inline]
fn update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc = TABLE[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc
}

/// Plain CRC-32 of `data`.
pub fn crc32(data: &[u8]) -> u32 {
    !update(0xFFFF_FFFF, data)
}

/// CRC-32 of `seed` followed by `data`.
pub fn report_crc(seed: u8, data: &[u8]) -> u32 {
    !update(update(0xFFFF_FFFF, &[seed]), data)
}

/// Checks the trailing CRC of a full Bluetooth report.
pub fn verify(seed: u8, report: &[u8]) -> bool {
    let Some(split) = report.len().checked_sub(4) else {
        return false;
    };
    let (data, tail) = report.split_at(split);
    let stored = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
    report_crc(seed, data) == stored
}

/// Writes the trailing CRC of a full Bluetooth report in place.
pub fn seal(seed: u8, report: &mut [u8]) {
    let split = report.len() - 4;
    let crc = report_crc(seed, &report[..split]);
    report[split..].copy_from_slice(&crc.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn seeded_equals_concatenation() {
        let data = [0x31u8, 0x00, 0x10, 0xFF];
        let mut joined = [0u8; 5];
        joined[0] = SEED_OUTPUT;
        joined[1..].copy_from_slice(&data);
        assert_eq!(report_crc(SEED_OUTPUT, &data), crc32(&joined));
    }

    #[test]
    fn output_seed_state_matches_reference() {
        // ds5-bt-haptics starts from the state after 0xA2, written ~0xEADA2D49.
        assert_eq!(update(0xFFFF_FFFF, &[SEED_OUTPUT]), !0xEADA_2D49);
    }

    #[test]
    fn seal_then_verify() {
        let mut report = [0u8; 78];
        report[0] = 0x31;
        report[5] = 0x42;
        seal(SEED_OUTPUT, &mut report);
        assert!(verify(SEED_OUTPUT, &report));
        report[5] ^= 1;
        assert!(!verify(SEED_OUTPUT, &report));
    }
}

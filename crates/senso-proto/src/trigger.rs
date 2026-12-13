//! Adaptive trigger effects.
//!
//! Each effect is an 11-byte block: a mode byte followed by ten parameters.
//! The official modes use ten "zones" along the trigger travel (0 = rest,
//! 9 = fully pressed). Zone masks are little-endian u16, per-zone strengths
//! are 3-bit values packed into a little-endian u32.

/// Size of one trigger effect block.
pub const EFFECT_LEN: usize = 11;

/// Effect mode bytes.
pub mod mode {
    pub const OFF: u8 = 0x05;
    pub const FEEDBACK: u8 = 0x21;
    pub const WEAPON: u8 = 0x25;
    pub const VIBRATION: u8 = 0x26;
}

/// One trigger effect, ready to copy into an output report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TriggerEffect(pub [u8; EFFECT_LEN]);

/// A parameter was outside the range the controller accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidEffect;

impl Default for TriggerEffect {
    fn default() -> Self {
        Self::off()
    }
}

impl TriggerEffect {
    /// No resistance; the trigger moves freely.
    pub const fn off() -> Self {
        let mut b = [0u8; EFFECT_LEN];
        b[0] = mode::OFF;
        Self(b)
    }

    /// Any 11 bytes, for experiments and for relaying game data.
    pub const fn raw(bytes: [u8; EFFECT_LEN]) -> Self {
        Self(bytes)
    }

    /// Constant resistance from `position` (0-9) to the end of travel.
    /// `strength` 1-8.
    pub fn feedback(position: u8, strength: u8) -> Result<Self, InvalidEffect> {
        if position > 9 || !(1..=8).contains(&strength) {
            return Err(InvalidEffect);
        }
        let (zones, packed) = zones_from(position, strength - 1);
        let mut b = [0u8; EFFECT_LEN];
        b[0] = mode::FEEDBACK;
        b[1..3].copy_from_slice(&zones.to_le_bytes());
        b[3..7].copy_from_slice(&packed.to_le_bytes());
        Ok(Self(b))
    }

    /// Resistance between `start` (2-7) and `end` (start+1 to 8) that
    /// snaps once overcome, like a gun trigger. `strength` 1-8.
    pub fn weapon(start: u8, end: u8, strength: u8) -> Result<Self, InvalidEffect> {
        if !(2..=7).contains(&start) || end <= start || end > 8 || !(1..=8).contains(&strength) {
            return Err(InvalidEffect);
        }
        let zones: u16 = (1 << start) | (1 << end);
        let mut b = [0u8; EFFECT_LEN];
        b[0] = mode::WEAPON;
        b[1..3].copy_from_slice(&zones.to_le_bytes());
        b[3] = strength - 1;
        Ok(Self(b))
    }

    /// Vibration from `position` (0-9) to the end of travel.
    /// `amplitude` 1-8, `frequency` in Hz (1-255).
    pub fn vibration(position: u8, amplitude: u8, frequency: u8) -> Result<Self, InvalidEffect> {
        if position > 9 || !(1..=8).contains(&amplitude) || frequency == 0 {
            return Err(InvalidEffect);
        }
        let (zones, packed) = zones_from(position, amplitude - 1);
        let mut b = [0u8; EFFECT_LEN];
        b[0] = mode::VIBRATION;
        b[1..3].copy_from_slice(&zones.to_le_bytes());
        b[3..7].copy_from_slice(&packed.to_le_bytes());
        b[9] = frequency;
        Ok(Self(b))
    }
}

/// Zone mask and packed 3-bit values for zones `from..=9`.
fn zones_from(from: u8, value: u8) -> (u16, u32) {
    let mut zones = 0u16;
    let mut packed = 0u32;
    for i in from..10 {
        zones |= 1 << i;
        packed |= ((value & 7) as u32) << (3 * i as u32);
    }
    (zones, packed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_block() {
        assert_eq!(TriggerEffect::off().0, [0x05, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn feedback_full_travel_max() {
        let e = TriggerEffect::feedback(0, 8).unwrap();
        // All ten zones, strength 7 in every 3-bit slot: 30 bits set.
        assert_eq!(e.0[..7], [0x21, 0xFF, 0x03, 0xFF, 0xFF, 0xFF, 0x3F]);
    }

    #[test]
    fn feedback_from_middle() {
        let e = TriggerEffect::feedback(5, 1).unwrap();
        assert_eq!(e.0[..7], [0x21, 0xE0, 0x03, 0, 0, 0, 0]);
    }

    #[test]
    fn weapon_block() {
        let e = TriggerEffect::weapon(2, 5, 8).unwrap();
        assert_eq!(e.0[..4], [0x25, 0x24, 0x00, 0x07]);
    }

    #[test]
    fn vibration_block() {
        let e = TriggerEffect::vibration(9, 8, 40).unwrap();
        assert_eq!(e.0, [0x26, 0x00, 0x02, 0x00, 0x00, 0x00, 0x38, 0, 0, 40, 0]);
    }

    #[test]
    fn ranges() {
        assert!(TriggerEffect::feedback(10, 1).is_err());
        assert!(TriggerEffect::feedback(0, 0).is_err());
        assert!(TriggerEffect::weapon(1, 5, 1).is_err());
        assert!(TriggerEffect::weapon(5, 5, 1).is_err());
        assert!(TriggerEffect::vibration(0, 1, 0).is_err());
    }
}

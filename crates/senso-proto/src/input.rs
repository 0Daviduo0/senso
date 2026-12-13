//! Input reports (controller to host).
//!
//! USB sends report 0x01 (64 bytes). Bluetooth starts with a reduced report
//! 0x01 and switches to the full report 0x31 (78 bytes, CRC at the end)
//! after the host reads feature report 0x05. Both full reports carry the
//! same 63-byte body; on Bluetooth it starts one byte later.

use crate::crc;

pub const USB_ID: u8 = 0x01;
pub const USB_LEN: usize = 64;
pub const BT_ID: u8 = 0x31;
pub const BT_LEN: usize = 78;
/// Reduced Bluetooth report id (before full mode is enabled).
pub const BT_SIMPLE_ID: u8 = 0x01;
/// Length of the shared body of full input reports.
pub const BODY_LEN: usize = 63;
/// Offset of the body inside a USB report.
pub const USB_BODY: usize = 1;
/// Offset of the body inside a Bluetooth report.
pub const BT_BODY: usize = 2;

/// Byte offsets inside the 63-byte body.
pub mod body {
    pub const LX: usize = 0;
    pub const LY: usize = 1;
    pub const RX: usize = 2;
    pub const RY: usize = 3;
    pub const L2: usize = 4;
    pub const R2: usize = 5;
    pub const SEQ: usize = 6;
    /// Four bytes of buttons.
    pub const BUTTONS: usize = 7;
    /// Three little-endian i16.
    pub const GYRO: usize = 15;
    /// Three little-endian i16.
    pub const ACCEL: usize = 21;
    /// Little-endian u32.
    pub const SENSOR_TIME: usize = 27;
    /// Two touch points of four bytes.
    pub const TOUCH: usize = 32;
    /// Three status bytes.
    pub const STATUS: usize = 52;
}

/// Where a wired input report keeps its sticks and analog triggers, and
/// which byte holds the digital L2 (bit 2) and R2 (bit 3). Offsets count
/// from the report id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Axes {
    /// Left stick X; Y follows.
    pub lx: usize,
    /// Right stick X; Y follows.
    pub rx: usize,
    pub l2: usize,
    pub r2: usize,
    pub l2_r2_buttons: usize,
    /// Three little-endian i16: pitch, yaw, roll.
    pub gyro: usize,
    /// Three little-endian i16: x, y, z.
    pub accel: usize,
}

impl Axes {
    /// `[lx, ly, rx, ry, l2, r2]` of a wired report.
    pub fn read(&self, report: &[u8; USB_LEN]) -> [u8; 6] {
        [
            report[self.lx],
            report[self.lx + 1],
            report[self.rx],
            report[self.rx + 1],
            report[self.l2],
            report[self.r2],
        ]
    }

    pub fn read_gyro(&self, report: &[u8; USB_LEN]) -> [i16; 3] {
        read3(report, self.gyro)
    }

    pub fn read_accel(&self, report: &[u8; USB_LEN]) -> [i16; 3] {
        read3(report, self.accel)
    }

    pub fn write_gyro(&self, report: &mut [u8; USB_LEN], v: [i16; 3]) {
        for (i, v) in v.into_iter().enumerate() {
            let o = self.gyro + 2 * i;
            report[o..o + 2].copy_from_slice(&v.to_le_bytes());
        }
    }
}

fn read3(report: &[u8; USB_LEN], at: usize) -> [i16; 3] {
    let v = |i: usize| i16::from_le_bytes([report[at + 2 * i], report[at + 2 * i + 1]]);
    [v(0), v(1), v(2)]
}

/// Sticks and triggers of the DualSense's wired input report.
pub const AXES: Axes = Axes {
    lx: USB_BODY + body::LX,
    rx: USB_BODY + body::RX,
    l2: USB_BODY + body::L2,
    r2: USB_BODY + body::R2,
    l2_r2_buttons: USB_BODY + body::BUTTONS + 1,
    gyro: USB_BODY + body::GYRO,
    accel: USB_BODY + body::ACCEL,
};

/// Button bits, as `buttons[0] | buttons[1] << 8 | buttons[2] << 16`.
/// The low nibble of byte 0 is the d-pad hat, see [`Hat`].
pub mod button {
    pub const SQUARE: u32 = 1 << 4;
    pub const CROSS: u32 = 1 << 5;
    pub const CIRCLE: u32 = 1 << 6;
    pub const TRIANGLE: u32 = 1 << 7;
    pub const L1: u32 = 1 << 8;
    pub const R1: u32 = 1 << 9;
    pub const L2: u32 = 1 << 10;
    pub const R2: u32 = 1 << 11;
    pub const CREATE: u32 = 1 << 12;
    pub const OPTIONS: u32 = 1 << 13;
    pub const L3: u32 = 1 << 14;
    pub const R3: u32 = 1 << 15;
    pub const PS: u32 = 1 << 16;
    pub const TOUCHPAD: u32 = 1 << 17;
    pub const MUTE: u32 = 1 << 18;
    /// DualSense Edge only.
    pub const FN1: u32 = 1 << 20;
    /// DualSense Edge only.
    pub const FN2: u32 = 1 << 21;
    /// DualSense Edge only.
    pub const LEFT_PADDLE: u32 = 1 << 22;
    /// DualSense Edge only.
    pub const RIGHT_PADDLE: u32 = 1 << 23;

    /// Names for display, in report order.
    pub const NAMES: [(u32, &str); 19] = [
        (SQUARE, "Square"),
        (CROSS, "Cross"),
        (CIRCLE, "Circle"),
        (TRIANGLE, "Triangle"),
        (L1, "L1"),
        (R1, "R1"),
        (L2, "L2"),
        (R2, "R2"),
        (CREATE, "Create"),
        (OPTIONS, "Options"),
        (L3, "L3"),
        (R3, "R3"),
        (PS, "PS"),
        (TOUCHPAD, "Touchpad"),
        (MUTE, "Mute"),
        (FN1, "Fn1"),
        (FN2, "Fn2"),
        (LEFT_PADDLE, "LeftPaddle"),
        (RIGHT_PADDLE, "RightPaddle"),
    ];
}

/// D-pad direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hat {
    Up,
    UpRight,
    Right,
    DownRight,
    Down,
    DownLeft,
    Left,
    UpLeft,
    Neutral,
}

impl Hat {
    pub fn from_nibble(n: u8) -> Self {
        match n & 0x0F {
            0 => Self::Up,
            1 => Self::UpRight,
            2 => Self::Right,
            3 => Self::DownRight,
            4 => Self::Down,
            5 => Self::DownLeft,
            6 => Self::Left,
            7 => Self::UpLeft,
            _ => Self::Neutral,
        }
    }
}

/// Battery state from the first status byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Battery {
    Discharging(u8),
    Charging(u8),
    Full,
    NotCharging,
    Unknown,
}

impl Battery {
    pub fn from_status(status0: u8) -> Self {
        let level = ((status0 & 0x0F) * 10 + 5).min(100);
        match status0 >> 4 {
            0x0 => Self::Discharging(level),
            0x1 => Self::Charging(level),
            0x2 => Self::Full,
            0xA | 0xB => Self::NotCharging,
            _ => Self::Unknown,
        }
    }

    /// Percentage when known.
    pub fn percent(self) -> Option<u8> {
        match self {
            Self::Discharging(p) | Self::Charging(p) => Some(p),
            Self::Full => Some(100),
            _ => None,
        }
    }
}

/// One finger on the touchpad (1920 x 1080 grid).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Touch {
    pub active: bool,
    pub id: u8,
    pub x: u16,
    pub y: u16,
}

impl Touch {
    fn parse(b: &[u8]) -> Self {
        Self {
            active: b[0] & 0x80 == 0,
            id: b[0] & 0x7F,
            x: b[1] as u16 | ((b[2] as u16 & 0x0F) << 8),
            y: (b[2] as u16 >> 4) | ((b[3] as u16) << 4),
        }
    }
}

/// Which input report format was received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Full report (USB 0x01 or Bluetooth 0x31).
    Full,
    /// Reduced Bluetooth report: sticks, buttons and triggers only.
    Simple,
}

/// Decoded controller state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputState {
    pub format: Format,
    pub left: (u8, u8),
    pub right: (u8, u8),
    pub l2: u8,
    pub r2: u8,
    pub hat: Hat,
    pub buttons: u32,
    pub gyro: [i16; 3],
    pub accel: [i16; 3],
    pub sensor_time: u32,
    pub touch: [Touch; 2],
    pub battery: Battery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    TooShort,
    UnknownReport(u8),
    BadCrc,
}

/// Locates the 63-byte body of a full input report, checking the CRC on
/// Bluetooth.
/// Bytes of one Opus frame from the controller's microphone.
pub const MIC_OPUS_BYTES: usize = 71;
/// Bit of the byte after the id that marks a microphone report.
const MIC_FLAG: u8 = 1 << 1;
const MIC_AT: usize = 3;

/// The microphone's Opus frame (mono, 48 kHz), when a Bluetooth `0x31`
/// carries one instead of the controller state. The controller sends these
/// while the microphone bit of the audio control block is on. Layout from
/// DS5Dongle; no code is copied.
pub fn mic_frame(report: &[u8]) -> Option<&[u8; MIC_OPUS_BYTES]> {
    if report.first() != Some(&BT_ID) || report.get(1)? & MIC_FLAG == 0 {
        return None;
    }
    report.get(MIC_AT..MIC_AT + MIC_OPUS_BYTES)?.try_into().ok()
}

pub fn body(report: &[u8]) -> Result<&[u8], ParseError> {
    match report.first() {
        Some(&USB_ID) if report.len() >= USB_LEN => Ok(&report[USB_BODY..USB_BODY + BODY_LEN]),
        Some(&BT_ID) if report.len() >= BT_LEN => {
            if !crc::verify(crc::SEED_INPUT, &report[..BT_LEN]) {
                return Err(ParseError::BadCrc);
            }
            Ok(&report[BT_BODY..BT_BODY + BODY_LEN])
        }
        Some(&id) if id == USB_ID || id == BT_ID => Err(ParseError::TooShort),
        Some(&id) => Err(ParseError::UnknownReport(id)),
        None => Err(ParseError::TooShort),
    }
}

impl InputState {
    /// Parses any input report the controller sends.
    ///
    /// Windows pads every report to the collection's input length, so a
    /// reduced Bluetooth report arrives as id 0x01 with zero padding. It is
    /// told apart from a USB report by `bluetooth`.
    pub fn parse(report: &[u8], bluetooth: bool) -> Result<Self, ParseError> {
        if bluetooth && report.first() == Some(&BT_SIMPLE_ID) {
            return Self::parse_simple(report);
        }
        Ok(Self::from_body(body(report)?))
    }

    /// Decodes the shared 63-byte body.
    pub fn from_body(b: &[u8]) -> Self {
        let i16_at = |o: usize| i16::from_le_bytes([b[o], b[o + 1]]);
        let buttons = u32::from_le_bytes([
            b[body::BUTTONS],
            b[body::BUTTONS + 1],
            b[body::BUTTONS + 2],
            0,
        ]);
        Self {
            format: Format::Full,
            left: (b[body::LX], b[body::LY]),
            right: (b[body::RX], b[body::RY]),
            l2: b[body::L2],
            r2: b[body::R2],
            hat: Hat::from_nibble(b[body::BUTTONS]),
            buttons: buttons & !0x0F,
            gyro: [
                i16_at(body::GYRO),
                i16_at(body::GYRO + 2),
                i16_at(body::GYRO + 4),
            ],
            accel: [
                i16_at(body::ACCEL),
                i16_at(body::ACCEL + 2),
                i16_at(body::ACCEL + 4),
            ],
            sensor_time: u32::from_le_bytes([
                b[body::SENSOR_TIME],
                b[body::SENSOR_TIME + 1],
                b[body::SENSOR_TIME + 2],
                b[body::SENSOR_TIME + 3],
            ]),
            touch: [
                Touch::parse(&b[body::TOUCH..]),
                Touch::parse(&b[body::TOUCH + 4..]),
            ],
            battery: Battery::from_status(b[body::STATUS]),
        }
    }

    fn parse_simple(r: &[u8]) -> Result<Self, ParseError> {
        if r.len() < 10 {
            return Err(ParseError::TooShort);
        }
        let buttons = u32::from_le_bytes([r[5], r[6], r[7] & 0x03, 0]);
        Ok(Self {
            format: Format::Simple,
            left: (r[1], r[2]),
            right: (r[3], r[4]),
            l2: r[8],
            r2: r[9],
            hat: Hat::from_nibble(r[5]),
            buttons: buttons & !0x0F,
            gyro: [0; 3],
            accel: [0; 3],
            sensor_time: 0,
            touch: [Touch::default(); 2],
            battery: Battery::Unknown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_frame_only_when_flagged() {
        let mut r = [0u8; BT_LEN];
        r[0] = BT_ID;
        r[3] = 0xAA;
        r[73] = 0xBB;
        assert!(mic_frame(&r).is_none());
        r[1] = 0x02;
        let f = mic_frame(&r).unwrap();
        assert_eq!((f[0], f[70]), (0xAA, 0xBB));
        assert!(mic_frame(&r[..70]).is_none());
        r[0] = USB_ID;
        assert!(mic_frame(&r).is_none());
    }

    fn usb_report() -> [u8; USB_LEN] {
        let mut r = [0u8; USB_LEN];
        r[0] = USB_ID;
        let b = &mut r[USB_BODY..];
        b[body::LX] = 0x10;
        b[body::LY] = 0xF0;
        b[body::RX] = 0x80;
        b[body::RY] = 0x7F;
        b[body::L2] = 0xFF;
        b[body::BUTTONS] = 0x24; // cross + d-pad down
        b[body::BUTTONS + 1] = 0x01; // L1
        b[body::BUTTONS + 2] = 0x01; // PS
        b[body::GYRO..body::GYRO + 2].copy_from_slice(&(-5i16).to_le_bytes());
        b[body::TOUCH] = 0x80; // finger 0 inactive
        b[body::TOUCH + 4] = 0x03; // finger 1 active, id 3
        b[body::TOUCH + 5] = 0x80; // x low byte
        b[body::TOUCH + 6] = 0x57; // x high nibble 7, y low nibble 5
        b[body::TOUCH + 7] = 0x21; // y high byte
        b[body::STATUS] = 0x17; // charging, 75 %
        r
    }

    #[test]
    fn parses_usb() {
        let s = InputState::parse(&usb_report(), false).unwrap();
        assert_eq!(s.format, Format::Full);
        assert_eq!(s.left, (0x10, 0xF0));
        assert_eq!(s.right, (0x80, 0x7F));
        assert_eq!(s.l2, 0xFF);
        assert_eq!(s.hat, Hat::Down);
        assert_eq!(s.buttons, button::CROSS | button::L1 | button::PS);
        assert_eq!(s.gyro[0], -5);
        assert!(!s.touch[0].active);
        assert_eq!(
            s.touch[1],
            Touch {
                active: true,
                id: 3,
                x: 0x780,
                y: 0x215
            }
        );
        assert_eq!(s.battery, Battery::Charging(75));
    }

    #[test]
    fn parses_bt_and_checks_crc() {
        let usb = usb_report();
        let mut bt = [0u8; BT_LEN];
        bt[0] = BT_ID;
        bt[BT_BODY..BT_BODY + BODY_LEN].copy_from_slice(&usb[USB_BODY..]);
        crc::seal(crc::SEED_INPUT, &mut bt);
        let s = InputState::parse(&bt, true).unwrap();
        assert_eq!(s, InputState::parse(&usb, false).unwrap());
        bt[10] ^= 0xFF;
        assert_eq!(InputState::parse(&bt, true), Err(ParseError::BadCrc));
    }

    #[test]
    fn parses_bt_simple() {
        let mut r = [0u8; BT_LEN];
        r[..10].copy_from_slice(&[0x01, 1, 2, 3, 4, 0x44, 0x02, 0x01, 9, 10]);
        let s = InputState::parse(&r, true).unwrap();
        assert_eq!(s.format, Format::Simple);
        assert_eq!(s.left, (1, 2));
        assert_eq!(s.hat, Hat::Down);
        assert_eq!(s.buttons, button::CIRCLE | button::R1 | button::PS);
        assert_eq!((s.l2, s.r2), (9, 10));
    }

    #[test]
    fn battery_states() {
        assert_eq!(Battery::from_status(0x0A), Battery::Discharging(100));
        assert_eq!(Battery::from_status(0x20), Battery::Full);
        assert_eq!(Battery::from_status(0xF0), Battery::Unknown);
    }

    /// Full Bluetooth report captured from a real controller at rest.
    const CAPTURED_BT: [u8; BT_LEN] = [
        0x31, 0x81, 0xab, 0x80, 0x80, 0x7e, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0xbd, 0x5d,
        0xcb, 0xf9, 0x01, 0x00, 0xfb, 0xff, 0x09, 0x00, 0x88, 0xff, 0x1c, 0x20, 0x0d, 0x04, 0xd1,
        0x46, 0x34, 0x22, 0xfd, 0x81, 0xe4, 0x14, 0x1c, 0x80, 0x00, 0x00, 0x00, 0x68, 0x09, 0x09,
        0x00, 0x00, 0x00, 0x00, 0x00, 0xc7, 0x4b, 0x34, 0x22, 0x08, 0x00, 0x00, 0xcf, 0x0c, 0x28,
        0x74, 0xb6, 0xb9, 0x53, 0x83, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x97,
        0xb3, 0xf8, 0x8a,
    ];

    #[test]
    fn parses_captured_bt_report() {
        let s = InputState::parse(&CAPTURED_BT, true).unwrap();
        assert_eq!(s.format, Format::Full);
        assert_eq!(s.left, (0xab, 0x80));
        assert_eq!(s.right, (0x80, 0x7e));
        assert_eq!((s.l2, s.r2), (0, 0));
        assert_eq!(s.hat, Hat::Neutral);
        assert_eq!(s.buttons, 0);
        assert_eq!(s.battery, Battery::Discharging(85));
        assert!(!s.touch[0].active && !s.touch[1].active);
    }
}

//! Input shaping for the virtual DualSense: stick deadzones, response
//! curves, axis inversion and trigger ranges.
//!
//! The engine applies a [`Shaper`] to every wired input report before the
//! virtual controller sends it. Settings live in
//! `%LOCALAPPDATA%\Senso\core.ini` (see [`config`]); a stick or trigger
//! left at its defaults is passed through byte for byte.
//!
//! Order for a stick:
//! 1. map 0-255 to -1..1 and invert the chosen axes;
//! 2. inner and outer deadzone, by the chosen [`Deadzone`] shape;
//! 3. response curve on the distance from the centre;
//! 4. anti-deadzone, which lifts the smallest movement past the game's
//!    own deadzone.
//!
//! The direction never changes after step 2: curves act on the distance
//! only, so diagonals stay diagonals. Past full deflection (the corners of
//! the gate) the distance is kept as it is.

pub mod config;

use senso_proto::input::{AXES, Axes, USB_LEN};

pub use config::Config;

/// Shape of the inner deadzone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Deadzone {
    /// No inner deadzone.
    #[default]
    Off,
    /// Zero inside a circle, raw distance outside: there is a jump at the
    /// edge, as many games do it.
    Radial,
    /// Each axis on its own: easy to move along one axis only, but small
    /// diagonals snap to the axes.
    Axial,
    /// Zero inside a circle, then rescaled so the edge of the circle is the
    /// start of the range: no jump.
    ScaledRadial,
}

/// Maps a distance or a trigger travel in 0..1 to 0..1.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Curve {
    #[default]
    Linear,
    /// `x^e`: above 1 gives finer control near the centre, below 1 a
    /// faster start.
    Exponential(f32),
    /// Straight lines through these points, with (0, 0) and (1, 1) added.
    /// `x` strictly increasing inside 0..1, `y` inside 0..1.
    Points(Vec<(f32, f32)>),
}

impl Curve {
    pub fn eval(&self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        match self {
            Self::Linear => x,
            Self::Exponential(e) => x.powf(*e),
            Self::Points(points) => {
                let mut prev = (0.0, 0.0);
                for &p in points.iter().chain(std::iter::once(&(1.0, 1.0))) {
                    if x <= p.0 {
                        let t = (x - prev.0) / (p.0 - prev.0);
                        return prev.1 + t * (p.1 - prev.1);
                    }
                    prev = p;
                }
                1.0
            }
        }
    }
}

/// Settings of one stick.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stick {
    pub deadzone: Deadzone,
    /// Inner deadzone radius, 0..0.9 of the full range.
    pub inner: f32,
    /// Outer band that already counts as full deflection, 0..0.5.
    pub outer: f32,
    /// Smallest output distance once the stick leaves the deadzone, 0..0.9.
    pub anti: f32,
    pub curve: Curve,
    pub invert_x: bool,
    pub invert_y: bool,
}

fn to_unit(v: u8) -> f32 {
    (f32::from(v) - 127.5) / 127.5
}

fn to_byte(v: f32) -> u8 {
    (v * 127.5 + 127.5).round().clamp(0.0, 255.0) as u8
}

impl Stick {
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    /// Shapes one stick position, as sent in the report (`y` grows down).
    pub fn apply(&self, x: u8, y: u8) -> (u8, u8) {
        if self.is_identity() {
            return (x, y);
        }
        let (x, y) = self.apply_unit(to_unit(x), to_unit(y));
        (to_byte(x), to_byte(y))
    }

    /// Same as [`Self::apply`] on values in -1..1.
    pub fn apply_unit(&self, mut x: f32, mut y: f32) -> (f32, f32) {
        if self.invert_x {
            x = -x;
        }
        if self.invert_y {
            y = -y;
        }
        let inner = match self.deadzone {
            Deadzone::Off => 0.0,
            _ => self.inner,
        };
        // Width of the live band between the two deadzones.
        let span = (1.0 - self.outer - inner).max(0.01);

        // Direction (unit vector) and distance after the deadzones: 1 at
        // full deflection, a little more in the corners of the gate.
        let (dir, dist) = match self.deadzone {
            Deadzone::Axial => {
                let axis = |a: f32| a.signum() * ((a.abs() - inner) / span).clamp(0.0, 1.0);
                let (ax, ay) = (axis(x), axis(y));
                let m = ax.hypot(ay);
                if m == 0.0 {
                    return (0.0, 0.0);
                }
                ((ax / m, ay / m), m)
            }
            Deadzone::ScaledRadial => {
                let m = x.hypot(y);
                if m <= inner {
                    return (0.0, 0.0);
                }
                ((x / m, y / m), (m - inner) / span)
            }
            Deadzone::Off | Deadzone::Radial => {
                let m = x.hypot(y);
                if m == 0.0 || m < inner {
                    return (0.0, 0.0);
                }
                ((x / m, y / m), m / (1.0 - self.outer))
            }
        };
        if dist <= 0.0 {
            return (0.0, 0.0);
        }
        // Past full deflection the distance is kept, so the corners of the
        // gate still reach the corners of the range.
        let out = if dist < 1.0 {
            self.anti + (1.0 - self.anti) * self.curve.eval(dist)
        } else {
            dist
        };
        (
            (dir.0 * out).clamp(-1.0, 1.0),
            (dir.1 * out).clamp(-1.0, 1.0),
        )
    }
}

/// Settings of one trigger. The adaptive effect stays the game's: this
/// changes only the travel the game reads.
#[derive(Debug, Clone, PartialEq)]
pub struct Trigger {
    /// Travel ignored at the start, 0..0.9.
    pub start: f32,
    /// Travel that already counts as fully pressed, above `start`.
    pub end: f32,
    pub curve: Curve,
}

impl Default for Trigger {
    fn default() -> Self {
        Self {
            start: 0.0,
            end: 1.0,
            curve: Curve::Linear,
        }
    }
}

impl Trigger {
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    pub fn apply_unit(&self, v: f32) -> f32 {
        let span = (self.end - self.start).max(0.01);
        let t = ((v - self.start) / span).clamp(0.0, 1.0);
        if t == 0.0 { 0.0 } else { self.curve.eval(t) }
    }

    /// Output for every raw value.
    pub fn table(&self) -> [u8; 256] {
        let mut t = [0u8; 256];
        for (i, out) in t.iter_mut().enumerate() {
            let v = self.apply_unit(i as f32 / 255.0);
            *out = (v * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        t
    }
}

/// Bits of the L2 and R2 digital buttons in the second button byte.
const L2_BIT: u8 = 0x04;
const R2_BIT: u8 = 0x08;

/// A [`Config`] ready to apply at report rate.
#[derive(Debug, Clone, PartialEq)]
pub struct Shaper {
    left: Stick,
    right: Stick,
    /// Lookup tables for L2 and R2, `None` when left at the defaults.
    l2: Option<[u8; 256]>,
    r2: Option<[u8; 256]>,
}

impl Shaper {
    pub fn new(config: &Config) -> Self {
        let table = |t: &Trigger| (!t.is_identity()).then(|| t.table());
        Self {
            left: config.left.clone(),
            right: config.right.clone(),
            l2: table(&config.l2),
            r2: table(&config.r2),
        }
    }

    /// True when the shaper changes nothing.
    pub fn is_identity(&self) -> bool {
        self.left.is_identity()
            && self.right.is_identity()
            && self.l2.is_none()
            && self.r2.is_none()
    }

    /// Shapes a DualSense wired input report (`0x01`, 64 bytes) in place.
    pub fn apply(&self, report: &mut [u8; USB_LEN]) {
        self.apply_at(report, &AXES);
    }

    /// Shapes a wired input report whose sticks and triggers sit at `axes`.
    pub fn apply_at(&self, report: &mut [u8; USB_LEN], axes: &Axes) {
        for (stick, x) in [(&self.left, axes.lx), (&self.right, axes.rx)] {
            if !stick.is_identity() {
                let (sx, sy) = stick.apply(report[x], report[x + 1]);
                report[x] = sx;
                report[x + 1] = sy;
            }
        }
        // The digital L2/R2 bits follow the shaped travel, so a game that
        // reads the button sees the same press as one that reads the axis.
        let buttons = axes.l2_r2_buttons;
        for (table, axis, bit) in [(&self.l2, axes.l2, L2_BIT), (&self.r2, axes.r2, R2_BIT)] {
            if let Some(t) = table {
                let v = t[usize::from(report[axis])];
                report[axis] = v;
                if v > 0 {
                    report[buttons] |= bit;
                } else {
                    report[buttons] &= !bit;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use senso_proto::input::{USB_BODY, body};

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn default_stick_is_untouched() {
        let s = Stick::default();
        for v in [0u8, 1, 127, 128, 200, 255] {
            assert_eq!(s.apply(v, 255 - v), (v, 255 - v));
        }
    }

    #[test]
    fn byte_round_trip() {
        for v in 0..=255u8 {
            assert_eq!(to_byte(to_unit(v)), v);
        }
    }

    #[test]
    fn scaled_radial_has_no_jump() {
        let s = Stick {
            deadzone: Deadzone::ScaledRadial,
            inner: 0.2,
            ..Stick::default()
        };
        assert_eq!(s.apply_unit(0.19, 0.0), (0.0, 0.0));
        let (x, _) = s.apply_unit(0.21, 0.0);
        assert!(x > 0.0 && x < 0.02, "{x}");
        assert!(close(s.apply_unit(0.6, 0.0).0, 0.5));
        assert!(close(s.apply_unit(1.0, 0.0).0, 1.0));
    }

    #[test]
    fn radial_keeps_raw_distance() {
        let s = Stick {
            deadzone: Deadzone::Radial,
            inner: 0.2,
            ..Stick::default()
        };
        assert_eq!(s.apply_unit(0.0, -0.15), (0.0, 0.0));
        assert!(close(s.apply_unit(0.0, -0.25).1, -0.25));
    }

    #[test]
    fn axial_zeroes_each_axis() {
        let s = Stick {
            deadzone: Deadzone::Axial,
            inner: 0.2,
            ..Stick::default()
        };
        let (x, y) = s.apply_unit(0.9, 0.1);
        assert_eq!(y, 0.0);
        assert!(close(x, 0.875));
    }

    #[test]
    fn outer_deadzone_saturates() {
        let s = Stick {
            outer: 0.1,
            ..Stick::default()
        };
        assert!(close(s.apply_unit(0.0, 0.9).1, 1.0));
        assert!(close(s.apply_unit(0.45, 0.0).0, 0.5));
    }

    #[test]
    fn anti_deadzone_lifts_small_moves() {
        let s = Stick {
            deadzone: Deadzone::ScaledRadial,
            inner: 0.1,
            anti: 0.2,
            ..Stick::default()
        };
        assert_eq!(s.apply_unit(0.05, 0.0), (0.0, 0.0));
        let (x, _) = s.apply_unit(0.11, 0.0);
        assert!((0.2..0.22).contains(&x), "{x}");
        assert!(close(s.apply_unit(1.0, 0.0).0, 1.0));
    }

    #[test]
    fn curve_keeps_direction() {
        let s = Stick {
            curve: Curve::Exponential(2.0),
            ..Stick::default()
        };
        let (x, y) = s.apply_unit(0.3, 0.4);
        assert!(close(x / y, 0.75));
        assert!(close(x.hypot(y), 0.25));
    }

    #[test]
    fn inversion() {
        let s = Stick {
            invert_y: true,
            ..Stick::default()
        };
        assert_eq!(s.apply(10, 10), (10, 245));
    }

    #[test]
    fn point_curve_interpolates() {
        let c = Curve::Points(vec![(0.5, 0.25)]);
        assert!(close(c.eval(0.25), 0.125));
        assert!(close(c.eval(0.5), 0.25));
        assert!(close(c.eval(0.75), 0.625));
        assert!(close(c.eval(1.0), 1.0));
    }

    #[test]
    fn trigger_range() {
        let t = Trigger {
            start: 0.1,
            end: 0.6,
            curve: Curve::Linear,
        };
        let table = t.table();
        assert_eq!(table[0], 0);
        assert_eq!(table[25], 0);
        assert_eq!(table[153], 255);
        assert_eq!(table[255], 255);
        assert!((120..=135).contains(&table[89]), "{}", table[89]);
    }

    #[test]
    fn shaper_updates_digital_bits() {
        let config = Config {
            l2: Trigger {
                start: 0.2,
                ..Trigger::default()
            },
            ..Config::default()
        };
        let shaper = Shaper::new(&config);
        let mut r = [0u8; USB_LEN];
        let buttons = USB_BODY + body::BUTTONS + 1;
        r[USB_BODY + body::L2] = 30;
        r[buttons] = L2_BIT | 0x01;
        shaper.apply(&mut r);
        assert_eq!(r[USB_BODY + body::L2], 0);
        assert_eq!(r[buttons], 0x01);

        r[USB_BODY + body::L2] = 255;
        shaper.apply(&mut r);
        assert_eq!(r[USB_BODY + body::L2], 255);
        assert_eq!(r[buttons], 0x01 | L2_BIT);
    }

    #[test]
    fn dualshock4_layout_is_shaped() {
        let config = Config {
            l2: Trigger {
                start: 0.2,
                ..Trigger::default()
            },
            ..Config::default()
        };
        let shaper = Shaper::new(&config);
        let axes = senso_proto::ds4::AXES;
        let mut r = senso_proto::ds4::idle_input();
        r[axes.l2] = 30;
        r[axes.l2_r2_buttons] = L2_BIT;
        shaper.apply_at(&mut r, &axes);
        assert_eq!(r[axes.l2], 0);
        assert_eq!(r[axes.l2_r2_buttons], 0);
        // The DualSense L2 offset of the same report is untouched.
        assert_eq!(r[AXES.l2], 0x08);
    }

    #[test]
    fn identity_shaper_changes_nothing() {
        let shaper = Shaper::new(&Config::default());
        assert!(shaper.is_identity());
        let mut r = [0u8; USB_LEN];
        for (i, b) in r.iter_mut().enumerate() {
            *b = i as u8 * 3;
        }
        let before = r;
        shaper.apply(&mut r);
        assert_eq!(r, before);
    }
}

//! Bluetooth signal, as the share of input reports that arrive.
//!
//! Windows gives no RSSI for a connected Bluetooth classic device, but
//! every input report carries a counter: 8 bits on the DualSense, 6 bits
//! on the DualShock 4. A jump in it is a report lost on the air, and a bad
//! CRC is one that arrived damaged. Both are what a weak signal does to a
//! game, so the share of good reports is the signal shown, in bars like
//! the Windows Wi-Fi icon.

use senso_proto::Model;

/// Weight of the newest second in the running quality.
const SMOOTHING: f32 = 0.5;

/// Share of good reports at or above which each bar lights, from one up.
const BARS: [f32; 4] = [0.0, 0.80, 0.93, 0.98];

/// Seconds before the first bars: the link settles after connecting.
const WARM_UP: u32 = 3;

pub struct SignalMeter {
    modulus: u16,
    last: Option<u8>,
    /// How often each jump of the counter was seen in this second.
    jumps: Vec<u32>,
    good: u32,
    damaged: u32,
    seconds: u32,
    quality: Option<f32>,
    /// The counter's usual jump in the last second: 1 when it counts every
    /// report, more when the controller skips values on this link.
    pub step: u16,
}

impl SignalMeter {
    pub fn new(model: Model) -> Self {
        let modulus = match model {
            Model::DualSense => 256,
            Model::DualShock4 => 64,
        };
        Self {
            modulus,
            last: None,
            jumps: vec![0; usize::from(modulus)],
            good: 0,
            damaged: 0,
            seconds: 0,
            quality: None,
            step: 1,
        }
    }

    /// The counter of a report that arrived whole.
    pub fn report(&mut self, counter: u8) {
        let counter = u16::from(counter) % self.modulus;
        if let Some(prev) = self.last {
            let jump = (counter + self.modulus - u16::from(prev)) % self.modulus;
            self.jumps[usize::from(jump)] += 1;
        }
        self.last = Some(counter as u8);
        self.good += 1;
    }

    /// A report that arrived damaged.
    pub fn damaged(&mut self) {
        self.damaged += 1;
    }

    /// Reports lost in this second: jumps longer than the usual one.
    fn lost(&mut self) -> u32 {
        // The most frequent jump is what "no loss" looks like.
        if let Some((step, _)) = self
            .jumps
            .iter()
            .enumerate()
            .skip(1)
            .max_by_key(|&(_, n)| *n)
            && self.jumps[step] > 0
        {
            self.step = step as u16;
        }
        let step = u32::from(self.step);
        self.jumps
            .iter()
            .enumerate()
            .skip(1)
            .map(|(jump, &n)| n * ((jump as u32 + step / 2) / step).saturating_sub(1))
            .sum()
    }

    /// Ends a second: folds it into the running quality and returns the
    /// bars, 1 to 4, or `None` while warming up or before any report.
    pub fn tick(&mut self) -> Option<u8> {
        let lost = self.lost() + self.damaged;
        let total = self.good + lost;
        if total > 0 {
            self.seconds += 1;
            let share = self.good as f32 / total as f32;
            // The first seconds after connecting do not count.
            if self.seconds > WARM_UP {
                self.quality = Some(match self.quality {
                    Some(q) => q + (share - q) * SMOOTHING,
                    None => share,
                });
            }
        }
        self.good = 0;
        self.damaged = 0;
        self.jumps.fill(0);
        self.quality.map(bars)
    }
}

fn bars(quality: f32) -> u8 {
    BARS.iter().filter(|&&t| quality >= t).count() as u8
}

/// The report counter of a wired-format input report.
pub fn counter(model: Model, usb: &[u8]) -> u8 {
    match model {
        // Body byte 6, after the report id.
        Model::DualSense => usb[1 + senso_proto::input::body::SEQ],
        // High six bits, above PS and the touchpad click.
        Model::DualShock4 => usb[senso_proto::ds4::usb::BUTTONS2] >> 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One second of reports whose counter moves by `jumps`, cycled.
    fn second(m: &mut SignalMeter, start: &mut u32, jumps: &[u32], reports: u32) -> Option<u8> {
        for i in 0..reports {
            *start += jumps[i as usize % jumps.len()];
            m.report((*start % u32::from(m.modulus)) as u8);
        }
        m.tick()
    }

    fn warmed(model: Model, start: &mut u32, jumps: &[u32]) -> SignalMeter {
        let mut m = SignalMeter::new(model);
        for _ in 0..WARM_UP {
            assert_eq!(second(&mut m, start, jumps, 700), None);
        }
        m
    }

    #[test]
    fn every_report_in_order_is_full_signal() {
        let mut n = 0;
        let mut m = warmed(Model::DualShock4, &mut n, &[1]);
        assert_eq!(second(&mut m, &mut n, &[1], 700), Some(4));
    }

    #[test]
    fn a_counter_that_always_skips_is_not_a_loss() {
        // Some links count every fourth value: that is the normal step.
        let mut n = 0;
        let mut m = warmed(Model::DualSense, &mut n, &[4]);
        assert_eq!(second(&mut m, &mut n, &[4], 250), Some(4));
        assert_eq!(m.step, 4);
    }

    #[test]
    fn irregular_gaps_lower_the_bars() {
        // One jump in three loses two reports: 3 arrive of 5.
        let mut n = 0;
        let mut m = warmed(Model::DualSense, &mut n, &[1]);
        assert_eq!(second(&mut m, &mut n, &[1, 1, 3], 600), Some(1));
    }

    #[test]
    fn the_counter_wraps_without_a_loss() {
        let mut m = SignalMeter::new(Model::DualShock4);
        for c in [62, 63, 0, 1] {
            m.report(c);
        }
        assert_eq!(m.lost(), 0);
    }

    #[test]
    fn damaged_reports_count_as_lost() {
        let mut n = 0;
        let mut m = warmed(Model::DualSense, &mut n, &[1]);
        for _ in 0..10 {
            m.damaged();
        }
        // 90 of 100 arrive whole: two bars.
        assert_eq!(second(&mut m, &mut n, &[1], 90), Some(2));
    }

    #[test]
    fn no_reports_no_bars() {
        assert_eq!(SignalMeter::new(Model::DualSense).tick(), None);
    }
}

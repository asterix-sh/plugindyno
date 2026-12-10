//! The signals put through a plugin. Levels are dBFS of a sine's peak, so 0 dBFS is a full-scale sine.

use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

pub fn db_to_gain(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

pub fn gain_to_db(gain: f64) -> f64 {
    20.0 * gain.max(1e-30).log10()
}

/// A sine at `db` dBFS peak, starting at a rising zero crossing.
pub fn sine(frequency: f64, db: f64, frames: usize, rate: f64) -> Vec<f32> {
    let amplitude = db_to_gain(db);
    (0..frames)
        .map(|i| (amplitude * (TAU * frequency * i as f64 / rate).sin()) as f32)
        .collect()
}

/// A level step: a sine at a low level, a high one, then the low one again. The level jumps rather than ramps, at
/// rising zero crossings, so the step is all a plugin hears and no click comes with it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub frequency: f64,
    pub low_db: f64,
    pub high_db: f64,
    /// Seconds at the low level before the step up, long enough for the plugin to settle.
    pub before: f64,
    /// Seconds at the high level.
    pub hold: f64,
    /// Seconds at the low level after the step down.
    pub after: f64,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            frequency: 1000.0,
            low_db: -30.0,
            high_db: -6.0,
            before: 0.5,
            hold: 1.0,
            after: 2.0,
        }
    }
}

/// A rendered step and where its edges fell, in samples.
#[derive(Debug, Clone, PartialEq)]
pub struct StepSignal {
    pub samples: Vec<f32>,
    pub up: usize,
    pub down: usize,
}

impl Step {
    pub fn render(&self, rate: f64) -> StepSignal {
        let period = rate / self.frequency;
        // Each edge on the rising zero crossing nearest the time asked for.
        let crossing = |seconds: f64| ((seconds * rate / period).round() * period).round() as usize;
        let up = crossing(self.before);
        let down = crossing(self.before + self.hold);
        let frames = crossing(self.before + self.hold + self.after);
        let (low, high) = (db_to_gain(self.low_db), db_to_gain(self.high_db));

        let samples = (0..frames)
            .map(|i| {
                let amplitude = if (up..down).contains(&i) { high } else { low };
                (amplitude * (TAU * self.frequency * i as f64 / rate).sin()) as f32
            })
            .collect();

        StepSignal { samples, up, down }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_lands_its_edges_on_rising_zero_crossings() {
        let step = Step {
            frequency: 997.0,
            ..Step::default()
        };
        let signal = step.render(48000.0);
        for edge in [signal.up, signal.down] {
            let phase = (edge as f64 * 997.0 / 48000.0).fract();
            assert!(phase < 0.03 || phase > 0.97, "edge at phase {phase}");
            assert!(signal.samples[edge + 1] > 0.0);
        }
        assert!((signal.up as f64 / 48000.0 - 0.5).abs() < 0.002);
    }

    #[test]
    fn a_step_has_its_two_levels() {
        let signal = Step::default().render(48000.0);
        let peak = |r: std::ops::Range<usize>| signal.samples[r].iter().fold(0f32, |m, s| m.max(s.abs())) as f64;
        assert!((gain_to_db(peak(0..signal.up)) + 30.0).abs() < 0.01);
        assert!((gain_to_db(peak(signal.up..signal.down)) + 6.0).abs() < 0.01);
        assert!((gain_to_db(peak(signal.down..signal.samples.len())) + 30.0).abs() < 0.01);
    }
}

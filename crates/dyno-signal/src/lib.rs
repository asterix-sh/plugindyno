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
#[serde(default)]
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
            after: 4.0,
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

/// An exponential sine sweep (Farina's): `frames` long from `from` to `to` Hz at `db` dBFS peak. Convolved with
/// [`Sweep::inverse`] it gives back an impulse; put through a plugin first, it gives the plugin's impulse response,
/// with each harmonic's response arriving earlier, apart from it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sweep {
    pub from: f64,
    pub to: f64,
    pub seconds: f64,
    pub db: f64,
}

impl Default for Sweep {
    fn default() -> Self {
        Self {
            from: 10.0,
            to: 22000.0,
            seconds: 2.0,
            db: -12.0,
        }
    }
}

impl Sweep {
    fn rate_of_rise(&self) -> f64 {
        (self.to / self.from).ln()
    }

    pub fn render(&self, rate: f64) -> Vec<f32> {
        let frames = (self.seconds * rate).round() as usize;
        let (k, amplitude) = (self.rate_of_rise(), db_to_gain(self.db));
        let fade = (rate * 0.005) as usize;
        (0..frames)
            .map(|n| {
                let t = n as f64 / rate;
                let phase = TAU * self.from * self.seconds / k * ((t * k / self.seconds).exp() - 1.0);
                // A short fade at the end, so the sweep stops without a click above its top frequency.
                let tail = ((frames - n) as f64 / fade as f64).min(1.0);
                (amplitude * tail * phase.sin()) as f32
            })
            .collect()
    }

    /// The sweep reversed, falling 6 dB an octave so the result is flat, and scaled so the sweep convolved with it
    /// peaks at the sweep's own amplitude.
    pub fn inverse(&self, rate: f64) -> Vec<f32> {
        let forward = Sweep { db: 0.0, ..*self }.render(rate);
        let (k, frames) = (self.rate_of_rise(), forward.len());
        let mut inverse: Vec<f64> = (0..frames)
            .map(|n| {
                let t = n as f64 / rate;
                forward[frames - 1 - n] as f64 * (-t * k / self.seconds).exp()
            })
            .collect();
        // Unscaled, the sweep convolved with this peaks at its length in samples over twice its rate of rise.
        let scale = 2.0 * k / (self.seconds * rate);
        inverse.iter_mut().for_each(|v| *v *= scale);
        inverse.into_iter().map(|v| v as f32).collect()
    }

    /// When the sweep passes `frequency`, in seconds from its start.
    pub fn time_at(&self, frequency: f64) -> f64 {
        self.seconds * (frequency / self.from).ln() / self.rate_of_rise()
    }
}

/// A single sample at `db` dBFS, then silence.
pub fn impulse(db: f64, frames: usize) -> Vec<f32> {
    let mut x = vec![0.0; frames];
    if let Some(first) = x.first_mut() {
        *first = db_to_gain(db) as f32;
    }
    x
}

/// White noise at `db` dBFS RMS from a fixed seed, the same every time.
pub fn white_noise(db: f64, frames: usize, seed: u64) -> Vec<f32> {
    let mut state = seed.max(1);
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    };
    // A uniform value from -1 to 1 has an RMS of one over root three.
    let scale = db_to_gain(db) * 3f64.sqrt();
    (0..frames).map(|_| (next() * scale) as f32).collect()
}

/// Noise with a normal distribution from a fixed seed, scaled so its largest sample is exactly full scale: as loud
/// as audio can be, with the few rare peaks real sound has rather than uniform noise's many.
pub fn full_scale_noise(frames: usize, seed: u64) -> Vec<f32> {
    let uniform = white_noise(0.0, frames * 2, seed);
    // Box and Muller: two uniform values in (0, 1] to one normal.
    let normal: Vec<f64> = uniform
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[a, b]| {
            let u = ((*a as f64 / 3f64.sqrt() + 1.0) / 2.0).clamp(1e-12, 1.0);
            let v = (*b as f64 / 3f64.sqrt() + 1.0) / 2.0;
            (-2.0 * u.ln()).sqrt() * (TAU * v).cos()
        })
        .collect();
    let peak = normal.iter().fold(0f64, |m, x| m.max(x.abs())).max(1e-12);
    normal.into_iter().map(|x| (x / peak) as f32).collect()
}

/// Pink noise (falling 3 dB an octave) at `db` dBFS RMS from a fixed seed, by Paul Kellett's filter on white noise.
pub fn pink_noise(db: f64, frames: usize, seed: u64) -> Vec<f32> {
    let white = white_noise(0.0, frames, seed);
    let mut b = [0.0f64; 7];
    let mut pink: Vec<f64> = white
        .iter()
        .map(|&w| {
            let w = w as f64;
            b[0] = 0.99886 * b[0] + w * 0.0555179;
            b[1] = 0.99332 * b[1] + w * 0.0750759;
            b[2] = 0.96900 * b[2] + w * 0.1538520;
            b[3] = 0.86650 * b[3] + w * 0.3104856;
            b[4] = 0.55000 * b[4] + w * 0.5329522;
            b[5] = -0.7616 * b[5] - w * 0.0168980;
            let out = b.iter().take(6).sum::<f64>() + b[6] + w * 0.5362;
            b[6] = w * 0.115926;
            out
        })
        .collect();
    let rms = (pink.iter().map(|v| v * v).sum::<f64>() / frames.max(1) as f64).sqrt();
    let scale = db_to_gain(db) / rms.max(1e-12);
    pink.iter_mut().for_each(|v| *v *= scale);
    pink.into_iter().map(|v| v as f32).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Sine,
    Square,
    Saw,
    Triangle,
}

/// A periodic wave at `db` dBFS peak, built from its harmonics up to the Nyquist frequency, so it does not alias.
pub fn wave(shape: Shape, frequency: f64, db: f64, frames: usize, rate: f64) -> Vec<f32> {
    if shape == Shape::Sine {
        return sine(frequency, db, frames, rate);
    }
    let highest = ((rate / 2.0 - 1.0) / frequency).floor().max(1.0) as usize;
    let harmonic = |k: usize| -> f64 {
        let (odd, size) = (!k.is_multiple_of(2), k as f64);
        match shape {
            Shape::Square if odd => 1.0 / size,
            Shape::Saw => (if odd { 1.0 } else { -1.0 }) / size,
            Shape::Triangle if odd => (if (k / 2).is_multiple_of(2) { 1.0 } else { -1.0 }) / (size * size),
            _ => 0.0,
        }
    };
    let raw: Vec<f64> = (0..frames)
        .map(|n| {
            let t = TAU * frequency * n as f64 / rate;
            (1..=highest).map(|k| harmonic(k) * (k as f64 * t).sin()).sum()
        })
        .collect();
    let peak = raw.iter().fold(0f64, |m, v| m.max(v.abs())).max(1e-12);
    let scale = db_to_gain(db) / peak;
    raw.into_iter().map(|v| (v * scale) as f32).collect()
}

/// A sine burst: `cycles` cycles at `db` dBFS peak, from a rising zero crossing, then silence to `frames`.
pub fn burst(frequency: f64, db: f64, cycles: f64, frames: usize, rate: f64) -> Vec<f32> {
    let on = ((cycles * rate / frequency).round() as usize).min(frames);
    let mut x = sine(frequency, db, on, rate);
    x.resize(frames, 0.0);
    x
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
    fn a_sweep_through_its_inverse_is_an_impulse() {
        let sweep = Sweep {
            from: 20.0,
            to: 20000.0,
            seconds: 1.0,
            db: -6.0,
        };
        let (x, y) = (sweep.render(48000.0), sweep.inverse(48000.0));
        // A direct convolution around where the peak lands, the end of the sweep.
        let at = |lag: usize| -> f64 {
            (0..x.len())
                .filter(|&i| lag >= i && lag - i < y.len())
                .map(|i| x[i] as f64 * y[lag - i] as f64)
                .sum()
        };
        let centre = x.len() - 1;
        let peak = at(centre);
        assert!((peak - db_to_gain(-6.0)).abs() < 0.05 * db_to_gain(-6.0), "peak {peak}");
        for off in [200usize, 2000] {
            assert!(at(centre + off).abs() < 0.02 * peak && at(centre - off).abs() < 0.02 * peak);
        }
    }

    #[test]
    fn noise_has_its_level_and_is_the_same_each_time() {
        for noise in [white_noise(-20.0, 48000, 7), pink_noise(-20.0, 48000, 7)] {
            let rms = (noise.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / noise.len() as f64).sqrt();
            assert!((gain_to_db(rms) + 20.0).abs() < 0.2, "{}", gain_to_db(rms));
        }
        assert_eq!(white_noise(-20.0, 100, 7), white_noise(-20.0, 100, 7));
    }

    #[test]
    fn waves_peak_at_their_level() {
        for shape in [Shape::Square, Shape::Saw, Shape::Triangle] {
            let x = wave(shape, 100.0, -6.0, 4800, 48000.0);
            let peak = x.iter().fold(0f32, |m, v| m.max(v.abs())) as f64;
            assert!((gain_to_db(peak) + 6.0).abs() < 0.01);
        }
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

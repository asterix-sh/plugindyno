use std::f64::consts::TAU;

use dyno_signal::Sweep;

use crate::{Spectrum, convolve};

/// Bins either side of a tone's own that hold the Blackman-Harris window's main lobe.
pub const LOBE: usize = 4;
/// The four-term Blackman-Harris window's noise bandwidth in bins: a lobe's summed power over this is the squared
/// peak of the sine at its centre, wherever in its bin the sine falls.
const NOISE_BANDWIDTH: f64 = 2.00435;

/// The frequency nearest `frequency` that falls on a whole bin of a spectrum `frames` long at `rate`, so its
/// leakage cannot pass for distortion.
pub fn on_bin(frequency: f64, rate: f64, frames: usize) -> f64 {
    let resolution = rate / frames as f64;
    (frequency / resolution).round().max(1.0) * resolution
}

/// The power of each bin, as the squared peak of a sine.
pub(crate) fn powers(s: &Spectrum) -> Vec<f64> {
    s.db.iter().map(|db| 10f64.powf(db / 10.0)).collect()
}

/// The bins of the lobe around `frequency`, clipped to the spectrum.
pub(crate) fn lobe(s: &Spectrum, frequency: f64) -> std::ops::RangeInclusive<usize> {
    let centre = (frequency / s.resolution).round() as usize;
    centre.saturating_sub(LOBE)..=(centre + LOBE).min(s.db.len() - 1)
}

pub(crate) fn lobe_power(power: &[f64], bins: impl Iterator<Item = usize>) -> f64 {
    bins.map(|k| power[k]).sum::<f64>() / NOISE_BANDWIDTH
}

/// A tone's harmonics, read from the spectrum of what came back.
#[derive(Debug, Clone, PartialEq)]
pub struct Tone {
    pub frequency: f64,
    /// The fundamental's level, dBFS.
    pub fundamental_db: f64,
    /// H2, H3 and on, every one below the Nyquist frequency, in dB against the fundamental.
    pub harmonics_dbc: Vec<f64>,
    /// The harmonics' summed amplitude over the fundamental's.
    pub thd: f64,
    /// Everything but the fundamental and DC, over the fundamental.
    pub thd_n: f64,
}

/// Reads a tone at `frequency` and its harmonics from `s`. The tone should sit on a bin ([`on_bin`]).
pub fn tone_harmonics(s: &Spectrum, frequency: f64) -> Tone {
    let power = powers(s);
    let nyquist = s.frequencies[s.db.len() - 1];
    let fundamental = lobe_power(&power, lobe(s, frequency));

    let harmonics: Vec<f64> = (2..)
        .map(|k| k as f64 * frequency)
        .take_while(|&f| f + LOBE as f64 * s.resolution < nyquist)
        .map(|f| lobe_power(&power, lobe(s, f)))
        .collect();

    let (dc, own) = (0..=LOBE, lobe(s, frequency));
    let rest = lobe_power(&power, (0..power.len()).filter(|k| !dc.contains(k) && !own.contains(k)));

    Tone {
        frequency,
        fundamental_db: 10.0 * fundamental.log10(),
        harmonics_dbc: harmonics.iter().map(|h| 10.0 * (h / fundamental).log10()).collect(),
        thd: (harmonics.iter().sum::<f64>() / fundamental).sqrt(),
        thd_n: (rest / fundamental).sqrt(),
    }
}

/// One harmonic's level against the fundamental across frequency, from a sweep.
#[derive(Debug, Clone, PartialEq)]
pub struct HarmonicResponse {
    pub order: usize,
    /// The fundamental's frequency, rising.
    pub frequencies: Vec<f64>,
    pub dbc: Vec<f64>,
}

/// The responses of harmonics 2 to `highest` by Farina's method: `output` is what came back from `sweep` (with any
/// silence after it, for the tail), convolved here with the sweep's inverse. The k-th harmonic's impulse response
/// arrives before the linear one by the time the sweep takes to rise by a factor of k; each is cut out between its
/// neighbours and read at k times the fundamental's frequency, against the linear one at the fundamental's.
pub fn harmonic_responses(
    output: &[f32],
    sweep: &Sweep,
    rate: f64,
    highest: usize,
    points: usize,
) -> Vec<HarmonicResponse> {
    let impulse = convolve(output, &sweep.inverse(rate));
    let centre = (sweep.seconds * rate).round() - 1.0;
    let early = |k: usize| sweep.time_at(sweep.from * k as f64) * rate;

    // Each response from halfway to the next harmonic's to halfway to the one before (the linear one's tail as far
    // as its head reaches), tapered at both ends.
    let response = |k: usize| -> Vec<f64> {
        let at = centre - early(k);
        let before = (early(k + 1) - early(k)) / 2.0;
        let after = if k == 1 {
            before
        } else {
            (early(k) - early(k - 1)) / 2.0
        };
        let start = (at - before).max(0.0) as usize;
        let end = ((at + after) as usize).min(impulse.len());
        let (head, tail) = ((at as usize - start) / 4, (end - at as usize) / 4);
        (start..end)
            .map(|n| {
                let fade_in = ((n - start) as f64 / head.max(1) as f64).min(1.0);
                let fade_out = ((end - 1 - n) as f64 / tail.max(1) as f64).min(1.0);
                let taper = |x: f64| 0.5 - 0.5 * (std::f64::consts::PI * x).cos();
                impulse[n] * taper(fade_in) * taper(fade_out)
            })
            .collect()
    };
    let magnitude = |h: &[f64], frequency: f64| {
        let (step_re, step_im) = ((TAU * frequency / rate).cos(), -(TAU * frequency / rate).sin());
        let (mut re, mut im, mut turn_re, mut turn_im) = (0.0, 0.0, 1.0, 0.0);
        for v in h {
            re += v * turn_re;
            im += v * turn_im;
            (turn_re, turn_im) = (
                turn_re * step_re - turn_im * step_im,
                turn_re * step_im + turn_im * step_re,
            );
        }
        (re * re + im * im).sqrt()
    };

    let linear = response(1);
    let top = sweep.to.min(rate / 2.0);
    (2..=highest)
        .map(|k| {
            let h = response(k);
            let (from, to) = (sweep.from * 2.0, 0.9 * top / k as f64);
            let frequencies: Vec<f64> = (0..points)
                .map(|i| from * (to / from).powf(i as f64 / (points - 1).max(1) as f64))
                .collect();
            let dbc = frequencies
                .iter()
                .map(|&f| 20.0 * (magnitude(&h, k as f64 * f) / magnitude(&linear, f)).log10())
                .collect();
            HarmonicResponse {
                order: k,
                frequencies,
                dbc,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spectrum;
    use dyno_signal::{db_to_gain, sine};

    const RATE: f64 = 48000.0;

    fn quadratic(x: &[f32], a: f64) -> Vec<f32> {
        x.iter().map(|&v| (v as f64 + a * (v as f64).powi(2)) as f32).collect()
    }

    #[test]
    fn a_second_order_term_reads_its_exact_second_harmonic() {
        let (n, a, db) = (24000, 0.1, -6.0);
        let f = on_bin(997.0, RATE, n);
        let y = quadratic(&sine(f, db, n, RATE), a);
        let t = tone_harmonics(&spectrum(&y, RATE), f);

        // a A^2 / 2 at twice the frequency, against A.
        let exact = 20.0 * (a * db_to_gain(db) / 2.0).log10();
        assert!(
            (t.harmonics_dbc[0] - exact).abs() < 0.01,
            "{} not {exact}",
            t.harmonics_dbc[0]
        );
        assert!(t.harmonics_dbc[1] < -120.0, "no third: {}", t.harmonics_dbc[1]);
        assert!((20.0 * t.thd.log10() - exact).abs() < 0.01);
        assert!((t.fundamental_db - db).abs() < 0.01);
    }

    #[test]
    fn a_clean_sine_has_no_distortion() {
        let n = 24000;
        let t = tone_harmonics(&spectrum(&sine(1000.0, -6.0, n, RATE), RATE), 1000.0);
        assert!(20.0 * t.thd.log10() < -130.0, "{}", 20.0 * t.thd.log10());
        assert!(20.0 * t.thd_n.log10() < -120.0, "{}", 20.0 * t.thd_n.log10());
        assert_eq!(t.harmonics_dbc.len(), 22, "H2 to H23 are below 24 kHz");
    }

    #[test]
    fn a_sweep_finds_the_second_harmonic_at_every_frequency() {
        let (a, db) = (0.1, -6.0);
        let sweep = Sweep {
            from: 20.0,
            to: 21600.0,
            seconds: 4.0,
            db,
        };
        let mut x = sweep.render(RATE);
        x.resize(x.len() + RATE as usize / 2, 0.0);
        let responses = harmonic_responses(&quadratic(&x, a), &sweep, RATE, 5, 60);

        let exact = 20.0 * (a * db_to_gain(db) / 2.0).log10();
        let h2 = &responses[0];
        for (f, v) in h2
            .frequencies
            .iter()
            .zip(&h2.dbc)
            .filter(|(f, _)| (100.0..8000.0).contains(*f))
        {
            assert!((v - exact).abs() < 0.1, "H2 at {f:.0} Hz: {v:.2} not {exact:.2}");
        }
        for (f, v) in responses[1]
            .frequencies
            .iter()
            .zip(&responses[1].dbc)
            .filter(|(f, _)| **f > 100.0)
        {
            assert!(*v < exact - 40.0, "H3 at {f:.0} Hz: {v:.1}");
        }
    }
}

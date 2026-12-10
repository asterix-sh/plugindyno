use realfft::num_complex::Complex64;
use serde::{Deserialize, Serialize};
use std::f64::consts::{PI, TAU};

use crate::fft::forward;
use crate::{Limits, Metric, convolve};

/// Points on each curve against log frequency.
const POINTS: usize = 800;
/// Samples of the impulse kept for its picture after time zero.
const IMPULSE: usize = 2048;

/// A plugin's linear response, from a sweep through it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseAnalysis {
    pub metrics: Vec<Metric>,
    /// Log-spaced across the range asked for.
    pub frequencies: Vec<f64>,
    pub magnitude_db: Vec<f64>,
    /// Wrapped to -180 to 180 degrees.
    pub phase_deg: Vec<f64>,
    pub group_delay_ms: Vec<f64>,
    /// The impulse response, a value a sample from `impulse_start` seconds, which is before time zero so that what a
    /// linear-phase plugin rings ahead shows.
    pub impulse: Vec<f64>,
    pub impulse_start: f64,
}

/// The impulse response a sweep's output holds: `output` convolved with the sweep's `inverse`, from `before`
/// samples ahead of time zero to as far after it as the output reaches. The harmonics' responses arrive earlier
/// than `before` reaches, so they are left out.
pub fn deconvolve(output: &[f32], inverse: &[f32], before: usize) -> Vec<f64> {
    let full = convolve(output, inverse);
    let zero = inverse.len() - 1;
    let after = (output.len() + 1).saturating_sub(inverse.len());
    full[zero - before.min(zero)..zero + after].to_vec()
}

/// Works out the linear response from a sweep: `input` is the sweep as sent, with silence after it for the
/// response to die away in, `output` what came back with the plugin's latency taken off, and `inverse` the sweep's
/// inverse. The plugin's response is divided by the sweep's own through the same steps, so what the sweep and its
/// window do to the band's edges cancels. `before` samples ahead of time zero are kept, which must be fewer than
/// the second harmonic's response arrives ahead of it. Curves run from `from` to `to` Hz.
pub fn analyse_response(
    input: &[f32],
    output: &[f32],
    inverse: &[f32],
    rate: f64,
    before: usize,
    (from, to): (f64, f64),
    limits: &Limits,
) -> ResponseAnalysis {
    let before = before.min(inverse.len() - 1);
    let plugin = deconvolve(output, inverse, before);
    let reference = deconvolve(input, inverse, before);
    let after = plugin.len() - before;
    let n = plugin.len().next_power_of_two();
    let fade = (after / 4).max(1);

    // Time zero at the start of the buffer and what comes ahead of it wrapped round to the end, so the phase has
    // no delay in it; both ends faded so the cuts do not ripple.
    let circular = |ir: &[f64]| {
        let mut x = vec![0.0; n];
        for (i, &v) in ir[before..].iter().enumerate() {
            let p = (i + fade).saturating_sub(after) as f64;
            x[i] = v * 0.5 * (1.0 + (PI * p / fade as f64).cos());
        }
        for (i, &v) in ir[..before].iter().enumerate() {
            x[n - before + i] = v * 0.5 * (1.0 - (PI * i as f64 / before as f64).cos());
        }
        x
    };
    let (p, r) = (forward(&circular(&plugin), n), forward(&circular(&reference), n));
    let h: Vec<Complex64> = p
        .iter()
        .zip(&r)
        .map(|(&p, &r)| if r.norm() > 1e-30 { p / r } else { Complex64::default() })
        .collect();
    let resolution = rate / n as f64;

    let mut unwrapped = Vec::with_capacity(h.len());
    let mut turns = 0.0;
    for k in 0..h.len() {
        let phase = h[k].arg();
        if k > 0 {
            let jump = phase - h[k - 1].arg();
            turns -= (jump / TAU).round();
        }
        unwrapped.push(phase + turns * TAU);
    }
    let delay_ms: Vec<f64> = (0..h.len())
        .map(|k| {
            let (a, b) = (k.saturating_sub(1), (k + 1).min(h.len() - 1));
            -(unwrapped[b] - unwrapped[a]) / (TAU * resolution * (b - a) as f64) * 1000.0
        })
        .collect();
    let db = |c: Complex64| 20.0 * c.norm().max(1e-15).log10();
    let bin_db: Vec<f64> = h.iter().map(|&c| db(c)).collect();

    // Between bins, by straight lines.
    let between = |f: f64| {
        let pos = (f / resolution).min((h.len() - 1) as f64);
        let k = (pos.floor() as usize).min(h.len() - 2);
        (k, pos - k as f64)
    };
    let response_at = |f: f64| {
        let (k, t) = between(f);
        h[k] * (1.0 - t) + h[k + 1] * t
    };
    let delay_at = |f: f64| {
        let (k, t) = between(f);
        delay_ms[k] * (1.0 - t) + delay_ms[k + 1] * t
    };

    let frequencies: Vec<f64> = (0..POINTS)
        .map(|i| from * (to / from).powf(i as f64 / (POINTS - 1) as f64))
        .collect();
    let magnitude_db: Vec<f64> = frequencies.iter().map(|&f| db(response_at(f))).collect();
    let phase_deg = frequencies.iter().map(|&f| response_at(f).arg().to_degrees()).collect();
    let group_delay_ms = frequencies.iter().map(|&f| delay_at(f)).collect();

    let mut metrics = Vec::new();
    let mut push = |m: Metric| {
        let judged = m.clone().judged(limits.get(&m.id));
        metrics.push(judged);
    };
    let reference_db = db(response_at(1000.0));
    push(
        Metric::new(
            "response.gain_1k_db",
            "Gain at 1 kHz",
            reference_db,
            "dB",
            "the level out against the level in at 1 kHz",
        )
        .at(1000.0),
    );

    let bin = |f: f64| ((f / resolution).round() as usize).clamp(1, h.len() - 1);
    let audible = bin(20f64.max(from))..=bin(20000f64.min(to));
    // Flat is the level most of the band sits at: the median over log-spaced frequencies, so each octave counts the
    // same. Measured from 1 kHz instead, a bell at 1 kHz would read as a cut everywhere else.
    let mut levels: Vec<f64> = frequencies
        .iter()
        .zip(&magnitude_db)
        .filter(|(f, m)| (20.0..=20000.0).contains(*f) && m.is_finite())
        .map(|(_, &m)| m)
        .collect();
    levels.sort_by(f64::total_cmp);
    let flat_db = levels.get(levels.len() / 2).copied().unwrap_or(reference_db);
    if let Some((k, deviation)) = audible
        .clone()
        .map(|k| (k, bin_db[k] - flat_db))
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
    {
        push(
            Metric::new(
                "response.deviation_db",
                "Largest deviation from flat",
                deviation,
                "dB",
                "the furthest the response strays from the level most of 20 Hz to 20 kHz sits at (its median)",
            )
            .at(k as f64 * resolution),
        );
    }

    // Each way from 1 kHz to where the response first falls 3 dB below its level there, between bins on a log scale.
    let threshold = reference_db - 3.0;
    let crossing = |k: usize, j: usize| {
        let t = (threshold - bin_db[k]) / (bin_db[j] - bin_db[k]);
        let (fk, fj) = ((k as f64 * resolution).ln(), (j as f64 * resolution).ln());
        (fk + t * (fj - fk)).exp()
    };
    let (start, lowest, highest) = (bin(1000.0), bin(from), bin(to));
    if let Some(j) = (lowest..start).rev().find(|&j| bin_db[j] < threshold) {
        push(
            Metric::new(
                "low.minus_3db_hz",
                "Lower -3 dB point",
                crossing(j + 1, j),
                "Hz",
                "the highest frequency below 1 kHz where the response is 3 dB down on its level at 1 kHz",
            )
            .at(crossing(j + 1, j)),
        );
    }
    if let Some(j) = (start + 1..=highest).find(|&j| bin_db[j] < threshold) {
        push(
            Metric::new(
                "high.minus_3db_hz",
                "Upper -3 dB point",
                crossing(j - 1, j),
                "Hz",
                "the lowest frequency above 1 kHz where the response is 3 dB down on its level at 1 kHz",
            )
            .at(crossing(j - 1, j)),
        );
    }

    if let Some(k) = audible.max_by(|&a, &b| delay_ms[a].total_cmp(&delay_ms[b])) {
        push(
            Metric::new(
                "group_delay.max_ms",
                "Largest group delay",
                delay_ms[k],
                "ms",
                "the longest any frequency from 20 Hz to 20 kHz is held back, beyond the latency the plugin reports",
            )
            .at(k as f64 * resolution),
        );
    }

    ResponseAnalysis {
        metrics,
        frequencies,
        magnitude_db,
        phase_deg,
        group_delay_ms,
        impulse: plugin[..before + after.min(IMPULSE)].to_vec(),
        impulse_start: -(before as f64) / rate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Biquad;
    use dyno_signal::{Sweep, db_to_gain};
    use std::f64::consts::FRAC_1_SQRT_2;

    const RATE: f64 = 48000.0;
    const RANGE: (f64, f64) = (10.0, 22000.0);

    /// The default sweep with half a second of silence after it, put through `plugin`.
    fn through(plugin: impl Fn(&[f64]) -> Vec<f64>) -> ResponseAnalysis {
        let sweep = Sweep {
            from: 10.0,
            to: 22000.0,
            seconds: 2.0,
            db: -20.0,
        };
        let mut input = sweep.render(RATE);
        input.resize(input.len() + RATE as usize / 2, 0.0);
        let scale = 1.0 / db_to_gain(sweep.db) as f32;
        let inverse: Vec<f32> = sweep.inverse(RATE).iter().map(|v| v * scale).collect();
        let wide: Vec<f64> = input.iter().map(|&v| v as f64).collect();
        let output: Vec<f32> = plugin(&wide).iter().map(|&v| v as f32).collect();
        let before = (sweep.time_at(2.0 * sweep.from) / 2.0 * RATE) as usize;
        analyse_response(&input, &output, &inverse, RATE, before, RANGE, &Limits::new())
    }

    fn metric(a: &ResponseAnalysis, id: &str) -> Option<f64> {
        a.metrics.iter().find(|m| m.id == id).map(|m| m.value)
    }

    #[test]
    fn a_gain_reads_flat_with_no_phase() {
        let a = through(|x| x.iter().map(|v| v * 0.5).collect());
        for (f, (m, p)) in a.frequencies.iter().zip(a.magnitude_db.iter().zip(&a.phase_deg)) {
            assert!((m + 6.0206).abs() < 1e-3, "{m} dB at {f} Hz");
            assert!(p.abs() < 0.01, "{p} degrees at {f} Hz");
        }
        assert!((metric(&a, "response.gain_1k_db").unwrap() + 6.0206).abs() < 1e-3);
        assert!(metric(&a, "response.deviation_db").unwrap().abs() < 1e-3);
        assert!(metric(&a, "low.minus_3db_hz").is_none() && metric(&a, "high.minus_3db_hz").is_none());
        let peak = a.impulse.iter().fold(0f64, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.02, "the impulse peaks near the gain, not {peak}");
    }

    #[test]
    fn a_bell_reads_as_a_boost_not_a_cut_everywhere_else() {
        let bell = Biquad::peaking(1000.0, 2.0, 6.0, RATE);
        let a = through(|x| bell.process(x));
        let deviation = metric(&a, "response.deviation_db").unwrap();
        // A touch under 6: the bell's skirts lift the median a little.
        assert!((deviation - 6.0).abs() < 0.1, "{deviation} dB, not +6");
    }

    #[test]
    fn a_delay_reads_as_group_delay() {
        let a = through(|x| {
            std::iter::repeat_n(0.0, 48)
                .chain(x.iter().copied())
                .take(x.len())
                .collect()
        });
        for (f, d) in a.frequencies.iter().zip(&a.group_delay_ms) {
            // The window's edges ripple the lowest octave a little.
            let close = if *f < 40.0 { 0.05 } else { 0.01 };
            if (20.0..20000.0).contains(f) {
                assert!((d - 1.0).abs() < close, "{d} ms at {f} Hz");
            }
        }
        assert!((metric(&a, "group_delay.max_ms").unwrap() - 1.0).abs() < 0.05);
    }

    #[test]
    fn two_filters_read_as_their_known_response() {
        let shelf = Biquad::low_shelf(200.0, FRAC_1_SQRT_2, 6.0, RATE);
        let low_pass = Biquad::low_pass(8000.0, FRAC_1_SQRT_2, RATE);
        let a = through(|x| low_pass.process(&shelf.process(x)));
        let known = |f: f64| shelf.response(f, RATE) * low_pass.response(f, RATE);

        for (i, &f) in a.frequencies.iter().enumerate() {
            if (20.0..16000.0).contains(&f) {
                let expected = known(f);
                let db = 20.0 * expected.norm().log10();
                assert!(
                    (a.magnitude_db[i] - db).abs() < 0.05,
                    "{} not {db} dB at {f} Hz",
                    a.magnitude_db[i]
                );
                let degrees = expected.arg().to_degrees();
                assert!(
                    (a.phase_deg[i] - degrees).abs() < 0.5,
                    "{} not {degrees} at {f} Hz",
                    a.phase_deg[i]
                );
            }
        }

        // The upper -3 dB point, found on the known response by bisection.
        let at_1k = known(1000.0).norm();
        let (mut lo, mut hi) = (1000.0f64, 20000.0f64);
        for _ in 0..60 {
            let mid = (lo * hi).sqrt();
            if 20.0 * (known(mid).norm() / at_1k).log10() > -3.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let upper = metric(&a, "high.minus_3db_hz").unwrap();
        assert!((upper - lo).abs() < 0.002 * lo, "{upper} not {lo} Hz");
        assert!(metric(&a, "low.minus_3db_hz").is_none(), "a shelf up has no lower cut");
    }
}

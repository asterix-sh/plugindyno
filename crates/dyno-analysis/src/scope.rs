use std::f64::consts::TAU;

use crate::{Limit, Limits, Metric};

/// The limits a scope is held to when a spec sets none.
pub fn default_scope_limits() -> Limits {
    let why = "a default for any plugin: DC out of a plugin is a fault";
    [("output.dc_dbfs", Limit::max(-60.0, why))]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect()
}

fn db(gain: f64) -> f64 {
    20.0 * gain.max(1e-30).log10()
}

/// The output's levels and DC, and its gain at `frequency` when the signal has one. `input` and `output` are the
/// same stretch, a whole number of periods long, and the input carries no DC of its own, so any DC is the
/// plugin's.
pub fn analyse_scope(input: &[f32], output: &[f32], frequency: Option<f64>, rate: f64, limits: &Limits) -> Vec<Metric> {
    let defaults = default_scope_limits();
    let limit = |id: &str| limits.get(id).or_else(|| defaults.get(id));
    let n = output.len().max(1) as f64;
    let peak = output.iter().fold(0f64, |m, &v| m.max((v as f64).abs()));
    let rms = (output.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / n).sqrt();
    let dc = output.iter().map(|&v| v as f64).sum::<f64>() / n;

    let mut metrics = vec![
        Metric::new(
            "output.peak_dbfs",
            "Output peak",
            db(peak),
            "dBFS",
            "the highest sample, against full scale",
        ),
        Metric::new(
            "output.rms_dbfs",
            "Output RMS",
            db(rms),
            "dBFS",
            "the RMS level, against full scale",
        ),
        Metric::new(
            "output.crest_db",
            "Crest factor",
            db(peak / rms),
            "dB",
            "the peak over the RMS level",
        ),
        Metric::new(
            "output.dc_dbfs",
            "DC offset",
            db(dc.abs()),
            "dBFS",
            "the output's mean, against full scale",
        ),
    ];
    if let Some(f) = frequency {
        metrics.push(Metric::new(
            "fundamental.gain_db",
            "Gain at the fundamental",
            db(component(output, f, rate) / component(input, f, rate)),
            "dB",
            "output over input at the signal's own frequency",
        ));
    }
    metrics
        .into_iter()
        .map(|m| {
            let l = limit(&m.id);
            m.judged(l)
        })
        .collect()
}

/// The amplitude of `frequency` in `samples`.
fn component(samples: &[f32], frequency: f64, rate: f64) -> f64 {
    let w = TAU * frequency / rate;
    let (re, im) = samples.iter().enumerate().fold((0.0, 0.0), |(re, im), (n, &v)| {
        (
            re + v as f64 * (w * n as f64).cos(),
            im + v as f64 * (w * n as f64).sin(),
        )
    });
    2.0 * (re * re + im * im).sqrt() / samples.len().max(1) as f64
}

/// Output against input, sorted by input: a memoryless plugin's curve.
pub fn transfer(input: &[f32], output: &[f32]) -> (Vec<f64>, Vec<f64>) {
    let mut pairs: Vec<(f64, f64)> = input.iter().zip(output).map(|(&x, &y)| (x as f64, y as f64)).collect();
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    pairs.into_iter().unzip()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_signal::sine;

    const RATE: f64 = 48000.0;

    fn value(metrics: &[Metric], id: &str) -> f64 {
        metrics.iter().find(|m| m.id == id).unwrap().value
    }

    #[test]
    fn a_sine_reads_its_levels_and_gain() {
        let x = sine(1000.0, -6.0, 4800, RATE);
        let y: Vec<f32> = x.iter().map(|v| v * 0.5).collect();
        let m = analyse_scope(&x, &y, Some(1000.0), RATE, &Limits::new());
        assert!((value(&m, "output.peak_dbfs") + 12.0206).abs() < 0.01);
        assert!((value(&m, "output.rms_dbfs") + 15.0309).abs() < 0.01);
        assert!((value(&m, "output.crest_db") - 3.0103).abs() < 0.01);
        assert!((value(&m, "fundamental.gain_db") + 6.0206).abs() < 1e-6);
        assert!(value(&m, "output.dc_dbfs") < -120.0);
        assert!(m.iter().all(|m| m.verdict != crate::Verdict::Fail));
    }

    #[test]
    fn dc_out_fails() {
        let x = sine(1000.0, -6.0, 4800, RATE);
        let y: Vec<f32> = x.iter().map(|v| v + 0.01).collect();
        let m = analyse_scope(&x, &y, Some(1000.0), RATE, &Limits::new());
        let dc = m.iter().find(|m| m.id == "output.dc_dbfs").unwrap();
        assert!((dc.value + 40.0).abs() < 0.01);
        assert_eq!(dc.verdict, crate::Verdict::Fail);
    }

    #[test]
    fn the_transfer_curve_rises_along_the_input() {
        let x = sine(1000.0, 0.0, 48, RATE);
        let y: Vec<f32> = x.iter().map(|v| v.tanh()).collect();
        let (xs, ys) = transfer(&x, &y);
        assert!(xs.windows(2).all(|w| w[0] <= w[1]));
        for (a, b) in xs.iter().zip(&ys) {
            assert!((a.tanh() - b).abs() < 1e-6);
        }
    }
}

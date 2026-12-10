use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

use crate::fft::forward;
use crate::{Limits, Metric, octave_band};

/// The octave bands a decay is read in.
pub const BANDS: [f64; 7] = [125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
/// Points kept on each decay curve.
const POINTS: usize = 2000;
/// The waterfall's columns and most rows.
const COLUMNS: usize = 120;
const ROWS: usize = 150;
/// The waterfall's floor, below its loudest.
const FLOOR_DB: f64 = -120.0;

/// How a tail dies away, from an impulse response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecayAnalysis {
    pub metrics: Vec<Metric>,
    /// Seconds between the points of the decay curves.
    pub step: f64,
    /// The energy decay curve in dB against the whole energy, every `step` seconds from the start until the
    /// response sinks into its noise.
    pub overall: Vec<f64>,
    /// Each octave band's centre and its decay curve, read the same way.
    pub bands: Vec<(f64, Vec<f64>)>,
    /// Each band's centre and its T30, where it could be read.
    pub times: Vec<(f64, f64)>,
    /// The waterfall: level in dB against its loudest, `waterfall[row * frequencies.len() + column]`, rows at
    /// `waterfall_times` seconds.
    pub waterfall_frequencies: Vec<f64>,
    pub waterfall_times: Vec<f64>,
    pub waterfall: Vec<f64>,
}

/// Works out how `impulse`, a response starting at time zero, decays: Schroeder's backward-integrated energy,
/// overall and in octave bands, with the decay times read from it the way ISO 3382 reads a room's.
pub fn analyse_decay(impulse: &[f64], rate: f64, limits: &Limits) -> DecayAnalysis {
    let stride = (impulse.len() / POINTS).max(1);
    let thin = |curve: &[f64]| curve.iter().step_by(stride).copied().collect::<Vec<f64>>();

    let mut metrics = Vec::new();
    let mut push = |m: Metric| {
        let judged = m.clone().judged(limits.get(&m.id));
        metrics.push(judged);
    };
    // Each reading of one curve: where it starts and ends on the curve, and its name.
    let readings = [
        (
            "edt",
            "Early decay time",
            0.0,
            -10.0,
            "the decay from 0 to -10 dB, taken on to 60 dB",
        ),
        (
            "t20",
            "T20",
            -5.0,
            -25.0,
            "the decay from -5 to -25 dB, taken on to 60 dB",
        ),
        (
            "t30",
            "T30",
            -5.0,
            -35.0,
            "the decay from -5 to -35 dB, taken on to 60 dB",
        ),
    ];

    let overall = decay_curve(impulse);
    for (id, name, from, to, about) in readings {
        if let Some(t) = decay_time(&overall, rate, from, to) {
            push(Metric::new(&format!("decay.{id}_s"), name, t, "s", about));
        }
    }

    let mut bands = Vec::new();
    let mut times = Vec::new();
    for centre in BANDS.into_iter().filter(|&c| c * 2f64.sqrt() < 0.45 * rate) {
        // Filtered backwards, so the band filter's own ringing falls before the start and is not read as the
        // plugin's decay (Jacobsen and Rindel's way): it matters for short decays in the low bands.
        let reversed: Vec<f64> = impulse.iter().rev().copied().collect();
        let mut filtered = octave_band(centre, rate).iter().fold(reversed, |x, f| f.process(&x));
        filtered.reverse();
        let curve = decay_curve(&filtered);
        for (id, name, from, to, about) in readings {
            if let Some(t) = decay_time(&curve, rate, from, to) {
                if id == "t30" {
                    times.push((centre, t));
                }
                push(
                    Metric::new(
                        &format!("band_{centre}.{id}_s"),
                        &format!("{name}, {}", band_name(centre)),
                        t,
                        "s",
                        &format!("{about}, in the octave around {}", band_name(centre)),
                    )
                    .at(centre),
                );
            }
        }
        bands.push((centre, thin(&curve)));
    }

    let (waterfall_frequencies, waterfall_times, waterfall) = waterfall(impulse, overall.len(), rate);
    DecayAnalysis {
        metrics,
        step: stride as f64 / rate,
        overall: thin(&overall),
        bands,
        times,
        waterfall_frequencies,
        waterfall_times,
        waterfall,
    }
}

/// An octave band's name: "125 Hz", "2 kHz".
pub fn band_name(centre: f64) -> String {
    if centre < 1000.0 {
        format!("{centre} Hz")
    } else {
        format!("{} kHz", centre / 1000.0)
    }
}

/// The energy still to come at each sample, in dB against the whole. The noise the response sinks into would
/// flatten the curve's end, so its level is read from the last tenth, taken off every sample, and the curve cut
/// where the response is last 10 dB above it.
fn decay_curve(impulse: &[f64]) -> Vec<f64> {
    let energy: Vec<f64> = impulse.iter().map(|v| v * v).collect();
    let tail = &energy[energy.len() - energy.len() / 10..];
    let noise = tail.iter().sum::<f64>() / tail.len().max(1) as f64;
    let block = 480.min(energy.len()).max(1);
    let end = energy
        .chunks(block)
        .enumerate()
        .rev()
        .find(|(_, c)| c.iter().sum::<f64>() / c.len() as f64 > noise * 10.0)
        .map_or(0, |(i, c)| i * block + c.len());

    let mut curve = vec![0.0; end];
    let mut total = 0.0;
    for i in (0..end).rev() {
        total += energy[i] - noise;
        curve[i] = total;
    }
    let whole = curve.first().copied().unwrap_or(0.0);
    curve
        .iter()
        .map(|&e| 10.0 * (e.max(whole * 1e-15) / whole).log10())
        .collect()
}

/// The time to fall 60 dB at the slope a straight line fitted to `curve` from `from` to `to` dB has, or `None` if
/// the curve never gets that far down.
fn decay_time(curve: &[f64], rate: f64, from: f64, to: f64) -> Option<f64> {
    let a = curve.iter().position(|&v| v <= from)?;
    let b = curve.iter().position(|&v| v <= to)?;
    if b <= a {
        return None;
    }
    let n = (b - a + 1) as f64;
    let (mut st, mut sy, mut stt, mut sty) = (0.0, 0.0, 0.0, 0.0);
    for (i, &y) in curve[a..=b].iter().enumerate() {
        let t = (a + i) as f64 / rate;
        st += t;
        sy += y;
        stt += t * t;
        sty += t * y;
    }
    let slope = (n * sty - st * sy) / (n * stt - st * st);
    (slope < 0.0).then(|| -60.0 / slope)
}

/// Short spectra of the response, 40 ms long and stepped along it until `end`, each averaged over a sixth of an
/// octave around log-spaced frequencies.
fn waterfall(impulse: &[f64], end: usize, rate: f64) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let length = ((0.040 * rate) as usize).next_power_of_two();
    let hop = ((0.020 * rate) as usize).max(end / ROWS).max(1);
    let window: Vec<f64> = (0..length)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / length as f64).cos())
        .collect();
    let resolution = rate / length as f64;
    let top = 0.45 * rate;
    let frequencies: Vec<f64> = (0..COLUMNS)
        .map(|i| 20.0 * (top / 20.0).powf(i as f64 / (COLUMNS - 1) as f64))
        .collect();
    let edges: Vec<(usize, usize)> = frequencies
        .iter()
        .map(|&f| {
            let lo = (f * 2f64.powf(-1.0 / 12.0) / resolution).round() as usize;
            let hi = (f * 2f64.powf(1.0 / 12.0) / resolution).round() as usize;
            (lo, hi.max(lo + 1).min(length / 2 + 1))
        })
        .collect();

    let mut times = Vec::new();
    let mut power = Vec::new();
    for start in (0..end.max(1)).step_by(hop) {
        let segment: Vec<f64> = (0..length)
            .map(|i| impulse.get(start + i).copied().unwrap_or(0.0) * window[i])
            .collect();
        let spectrum = forward(&segment, length);
        times.push(start as f64 / rate);
        power.extend(
            edges
                .iter()
                .map(|&(lo, hi)| spectrum[lo..hi].iter().map(|c| c.norm_sqr()).sum::<f64>() / (hi - lo) as f64),
        );
    }
    let loudest = power.iter().copied().fold(0.0, f64::max).max(1e-300);
    let db = power
        .iter()
        .map(|&p| (10.0 * (p / loudest).log10()).max(FLOOR_DB))
        .collect();
    (frequencies, times, db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_signal::white_noise;

    const RATE: f64 = 48000.0;

    /// White noise dying away 60 dB a second, with a steady noise 90 dB under its start to sink into.
    fn tail(rt: f64) -> Vec<f64> {
        let decaying = white_noise(0.0, 3 * RATE as usize, 1);
        let floor = white_noise(-90.0, 3 * RATE as usize, 2);
        decaying
            .iter()
            .zip(&floor)
            .enumerate()
            .map(|(n, (&d, &f))| d as f64 * 10f64.powf(-3.0 * n as f64 / (rt * RATE)) + f as f64)
            .collect()
    }

    fn metric(a: &DecayAnalysis, id: &str) -> f64 {
        a.metrics
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("no {id}"))
            .value
    }

    #[test]
    fn an_exponential_tail_reads_its_decay_time_overall_and_by_band() {
        let a = analyse_decay(&tail(1.0), RATE, &Limits::new());
        for id in ["decay.edt_s", "decay.t20_s", "decay.t30_s"] {
            let t = metric(&a, id);
            assert!((t - 1.0).abs() < 0.03, "{id} {t}");
        }
        assert_eq!(a.times.len(), BANDS.len());
        for (centre, t) in &a.times {
            assert!((t - 1.0).abs() < 0.05, "T30 {t} s at {centre} Hz");
        }
        let cut = a.overall.len() as f64 * a.step;
        assert!(
            (1.2..1.6).contains(&cut),
            "cut off where it meets the noise, not at {cut} s"
        );
        assert_eq!(
            a.waterfall.len(),
            a.waterfall_times.len() * a.waterfall_frequencies.len()
        );
    }

    #[test]
    fn a_single_impulse_has_no_tail() {
        let mut impulse = vec![0.0; 48000];
        impulse[0] = 1.0;
        let a = analyse_decay(&impulse, RATE, &Limits::new());
        assert!(metric(&a, "decay.edt_s") < 0.001);
        assert!(a.metrics.iter().all(|m| m.value < 0.01), "{:#?}", a.metrics);
    }
}

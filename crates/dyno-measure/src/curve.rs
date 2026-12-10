use std::f64::consts::TAU;

use dyno_analysis::{Limits, Metric, Verdict, amplitude, fit_curve};
use dyno_host::{Audio, Error, Plugin};
use dyno_plot::{Axis, Figure, Mark, Role, Trace};
use dyno_signal::{db_to_gain, gain_to_db};
use serde::{Deserialize, Serialize};

use crate::{Measured, Request};

/// A level counts as settled once its output moves less than this from one reading to the next.
const SETTLED_DB: f64 = 0.02;
/// Each reading is this many periods of the tone, after the plugin's latency.
const READING_PERIODS: f64 = 20.0;

/// A static curve: a sine stepped up from `from_db` to `to_db` in steps of `step_db`, each level held until the
/// output settles, or for `longest` seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Curve {
    pub frequency: f64,
    pub from_db: f64,
    pub to_db: f64,
    pub step_db: f64,
    pub longest: f64,
}

impl Default for Curve {
    fn default() -> Self {
        Self {
            frequency: 1000.0,
            from_db: -60.0,
            to_db: 0.0,
            step_db: 1.0,
            longest: 2.0,
        }
    }
}

impl Curve {
    pub fn levels(&self) -> Vec<f64> {
        let count = ((self.to_db - self.from_db) / self.step_db.max(0.01)).floor() as usize;
        (0..=count).map(|i| self.from_db + i as f64 * self.step_db).collect()
    }
}

pub fn measure(
    plugin: &mut Plugin,
    name: &str,
    request: &Request,
    curve: &Curve,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    plugin.reset()?;
    let channels = plugin.info().inputs.first().map_or(2, |b| b.channels.max(1));
    let period = rate / curve.frequency;
    // The level changes only on whole periods, at a rising zero crossing, so no click comes with it.
    let latency_periods = (plugin.info().latency.max(0) as f64 / period).ceil();
    let reading = READING_PERIODS + latency_periods;
    let mut periods = 0.0;

    let inputs = curve.levels();
    let mut outputs = Vec::with_capacity(inputs.len());
    for &level in &inputs {
        let amplitude_in = db_to_gain(level);
        let (mut held, mut last) = (0.0, f64::NAN);
        let out = loop {
            let start = (periods * period).round() as usize;
            periods += reading;
            let end = (periods * period).round() as usize;
            let tone: Vec<f32> = (start..end)
                .map(|n| (amplitude_in * (TAU * curve.frequency * n as f64 / rate).sin()) as f32)
                .collect();
            let output = plugin.render(&Audio::repeated(&tone, channels), None)?;

            // Read the last periods, clear of the latency and of the level before.
            let tail = (READING_PERIODS / 2.0 * period).round() as usize;
            let a = amplitude(&output.channel(0)[tone.len() - tail..], curve.frequency, rate);
            let finite: Vec<f64> = a.into_iter().filter(|v| v.is_finite()).collect();
            let out = gain_to_db(finite.iter().sum::<f64>() / finite.len().max(1) as f64);

            held += tone.len() as f64 / rate;
            if (out - last).abs() < SETTLED_DB || held >= curve.longest {
                break out;
            }
            last = out;
        };
        outputs.push(out);
    }

    let fit = fit_curve(&inputs, &outputs);
    let judged = |m: Metric| {
        let limit = limits.get(&m.id);
        m.judged(limit)
    };
    let mut metrics = Vec::new();
    if let (Some(threshold), Some(knee)) = (fit.threshold_db, fit.knee_db) {
        metrics.push(judged(
            Metric::new(
                "curve.threshold_dbfs",
                "Threshold",
                threshold,
                "dBFS",
                "the input level at the middle of the knee, from the fitted model",
            )
            .at(threshold),
        ));
        metrics.push(judged(Metric::new(
            "curve.knee_db",
            "Knee width",
            knee,
            "dB",
            "how wide a range of input the curve bends over",
        )));
    }
    metrics.push(judged(Metric::new(
        "curve.ratio",
        "Ratio",
        fit.ratio,
        ":1",
        "dB in for each dB out above the knee; 1 is a straight line",
    )));
    metrics.push(judged(
        Metric::new(
            "curve.departure_db",
            "Largest departure from the model",
            fit.departure_db,
            "dB",
            "the largest gap between the curve and a threshold, knee and ratio fitted to it",
        )
        .at(fit.departure_at),
    ));
    let top = *outputs.last().expect("one level at least");
    metrics.push(judged(
        Metric::new(
            "curve.top_dbfs",
            &format!("Output at {:.0} dBFS", curve.to_db),
            top,
            "dBFS",
            "the output level at the top of the curve",
        )
        .at(*inputs.last().expect("one level at least")),
    ));

    let gains: Vec<f64> = inputs.iter().zip(&outputs).map(|(i, o)| o - i).collect();
    let marks = |ys: &[f64]| -> Vec<Mark> {
        metrics
            .iter()
            .filter(|m| m.verdict == Verdict::Fail)
            .filter_map(|m| {
                let at = m.at?;
                let i = inputs
                    .iter()
                    .enumerate()
                    .min_by(|a, b| (a.1 - at).abs().total_cmp(&(b.1 - at).abs()))?
                    .0;
                Some(Mark {
                    x: at,
                    y: ys[i],
                    label: format!("{} {:.1} {}", m.name, m.value, m.unit),
                    fault: true,
                })
            })
            .collect()
    };

    let x = Axis::linear("Input", "dBFS", curve.from_db, curve.to_db);
    let lowest = outputs.iter().copied().fold(curve.from_db, f64::min);
    let highest = outputs.iter().copied().fold(curve.to_db, f64::max);
    let levels = Figure {
        id: "curve".into(),
        title: "Static curve".into(),
        x: x.clone(),
        y: Axis::linear("Output", "dBFS", (lowest - 3.0).floor(), (highest + 3.0).ceil()),
        traces: vec![
            Trace::new("1:1", Role::Input, inputs.clone(), inputs.clone()),
            Trace::new(name, Role::Plugin, inputs.clone(), outputs.clone()),
        ],
        limits: vec![],
        marks: marks(&outputs),
        heat: None,
        bars: false,
    };
    let least = gains.iter().copied().fold(0.0, f64::min);
    let most = gains.iter().copied().fold(0.0, f64::max);
    let gain = Figure {
        id: "reduction".into(),
        title: "Gain reduction".into(),
        x,
        y: Axis::linear("Gain", "dB", (least - 3.0).floor(), (most + 3.0).ceil()),
        traces: vec![Trace::new(name, Role::Plugin, inputs.clone(), gains.clone())],
        limits: vec![],
        marks: marks(&gains),
        heat: None,
        bars: false,
    };

    Ok(Measured::new(name, request, rate, metrics, vec![levels, gain]))
}

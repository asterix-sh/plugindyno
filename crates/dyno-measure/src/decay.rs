use dyno_analysis::{Limits, Verdict, analyse_decay, band_name, deconvolve};
use dyno_host::{Error, Processor};
use dyno_plot::{Axis, Figure, Heat, Role, Trace};
use dyno_signal::Sweep;
use serde::{Deserialize, Serialize};

use crate::response::{Swept, mark, sweep_through};
use crate::{Measured, Request};

/// A long log sweep and the silence after it, for a reverb or anything else with a tail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Decay {
    pub from: f64,
    pub to: f64,
    /// How long the sweep lasts, in seconds.
    pub seconds: f64,
    /// Seconds recorded after it: longer than the tail, so the tail can be told from the noise after it.
    pub after: f64,
    /// The sweep's level, dBFS peak.
    pub db: f64,
}

impl Default for Decay {
    fn default() -> Self {
        Self {
            from: 10.0,
            to: 22000.0,
            seconds: 3.0,
            after: 3.0,
            db: -20.0,
        }
    }
}

pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    settings: &Decay,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    let sweep = Sweep {
        from: settings.from,
        to: settings.to.min(0.49 * rate),
        seconds: settings.seconds,
        db: settings.db,
    };
    let Swept { output, inverse, .. } = sweep_through(plugin, &sweep, settings.after, rate)?;
    let a = analyse_decay(&deconvolve(&output, &inverse, 0), rate, limits);

    let time = |v: &[f64]| (0..v.len()).map(|i| i as f64 * a.step).collect::<Vec<f64>>();
    let heard = a.overall.len() as f64 * a.step;
    let mut traces = vec![Trace::new(name, Role::Plugin, time(&a.overall), a.overall.clone())];
    traces.extend(
        a.bands
            .iter()
            .map(|(centre, curve)| Trace::new(&band_name(*centre), Role::Part, time(curve), curve.clone())),
    );
    let energy_decay = Figure {
        id: "energy_decay".into(),
        title: "Energy decay".into(),
        x: Axis::linear("Time", "s", 0.0, settings.after).viewing(0.0, (heard * 1.2).clamp(0.05, settings.after)),
        y: Axis::linear("Level", "dB", -100.0, 0.0).viewing(-70.0, 0.0),
        traces,
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };

    let (centres, t30): (Vec<f64>, Vec<f64>) = a.times.iter().copied().unzip();
    let longest = t30.iter().copied().fold(0.0, f64::max);
    let mut decay_time = Figure {
        id: "decay_time".into(),
        title: "Decay time".into(),
        x: Axis::log("Frequency", "Hz", 88.0, 11314.0),
        y: Axis::linear("T30", "s", 0.0, (longest * 1.25 * 10.0).ceil().max(1.0) / 10.0),
        traces: vec![Trace::new(name, Role::Plugin, centres, t30)],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: true,
    };
    for m in a.metrics.iter().filter(|m| m.verdict == Verdict::Fail) {
        mark(&mut decay_time, m);
    }

    let top = a.waterfall_frequencies.last().copied().unwrap_or(20000.0);
    let last = a.waterfall_times.last().copied().unwrap_or(0.0);
    let waterfall = Figure {
        id: "waterfall".into(),
        title: "Waterfall".into(),
        x: Axis::log("Frequency", "Hz", 20.0, top),
        y: Axis::linear("Time", "s", 0.0, last.max(0.02)),
        traces: vec![],
        limits: vec![],
        marks: vec![],
        heat: Some(Heat {
            xs: a.waterfall_frequencies.clone(),
            ys: a.waterfall_times.clone(),
            values: a.waterfall.clone(),
            unit: "dB".into(),
            min: -80.0,
            max: 0.0,
        }),
        bars: false,
    };

    Ok(Measured::new(
        name,
        request,
        rate,
        a.metrics,
        vec![energy_decay, decay_time, waterfall],
    ))
}

use dyno_analysis::{Limits, Metric, Verdict, analyse_response};
use dyno_host::{Error, Processor};
use dyno_plot::{Axis, Figure, Mark, Role, Trace};
use dyno_signal::{Sweep, db_to_gain};
use serde::{Deserialize, Serialize};

use crate::{Measured, Request, render_aligned};

/// A log sweep at each of `levels`, worked out into the plugin's linear response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Response {
    pub from: f64,
    pub to: f64,
    /// How long the sweep lasts, in seconds.
    pub seconds: f64,
    /// Seconds of silence after it, for the response to die away in.
    pub after: f64,
    /// Each sweep's level, dBFS peak. With several, the magnitude shows how the response moves with level.
    pub levels: Vec<f64>,
}

impl Default for Response {
    fn default() -> Self {
        Self {
            from: 10.0,
            to: 22000.0,
            seconds: 2.0,
            after: 0.5,
            levels: vec![-20.0],
        }
    }
}

/// A sweep through the plugin: what went in, what came out, and the sweep's inverse, scaled so a plugin that changes
/// nothing gives back a unit impulse.
pub(crate) struct Swept {
    pub input: Vec<f32>,
    pub output: Vec<f32>,
    pub inverse: Vec<f32>,
}

/// Puts `sweep` and `after` seconds of silence through the plugin.
pub(crate) fn sweep_through(plugin: &mut dyn Processor, sweep: &Sweep, after: f64, rate: f64) -> Result<Swept, Error> {
    let mut input = sweep.render(rate);
    input.resize(input.len() + (after * rate).round() as usize, 0.0);
    let output = render_aligned(plugin, &input)?;
    let scale = 1.0 / db_to_gain(sweep.db) as f32;
    let inverse = sweep.inverse(rate).iter().map(|v| v * scale).collect();
    Ok(Swept { input, output, inverse })
}

pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    settings: &Response,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    let (from, to) = (settings.from, settings.to.min(0.49 * rate));
    let levels = if settings.levels.is_empty() {
        Response::default().levels
    } else {
        settings.levels.clone()
    };

    let mut analyses = Vec::new();
    for &db in &levels {
        let sweep = Sweep {
            from,
            to,
            seconds: settings.seconds,
            db,
        };
        let Swept { input, output, inverse } = sweep_through(plugin, &sweep, settings.after, rate)?;
        // Half way back to the second harmonic's response.
        let before = (sweep.time_at(2.0 * from) / 2.0 * rate) as usize;
        analyses.push(analyse_response(
            &input,
            &output,
            &inverse,
            rate,
            before,
            (from, to),
            limits,
        ));
    }
    let first = &analyses[0];
    let xs = first.frequencies.clone();
    let audible = |f: f64| (20.0..=20000.0).contains(&f);

    let mut metrics = first.metrics.clone();
    // Unexplained at the level where it is worst: a plugin may act as a filter only when quiet.
    if let Some(worst) = analyses
        .iter()
        .filter_map(|a| a.metrics.iter().find(|m| m.id == "response.unexplained_db"))
        .max_by(|a, b| a.value.total_cmp(&b.value))
        && let Some(m) = metrics.iter_mut().find(|m| m.id == worst.id)
    {
        *m = worst.clone();
    }
    if analyses.len() > 1 {
        let (at, spread) = xs
            .iter()
            .enumerate()
            .filter(|(_, f)| audible(**f))
            .map(|(i, &f)| {
                let ys = analyses.iter().map(|a| a.magnitude_db[i]);
                (f, ys.clone().fold(f64::MIN, f64::max) - ys.fold(f64::MAX, f64::min))
            })
            .fold((0.0, 0.0), |best, x| if x.1 > best.1 { x } else { best });
        let m = Metric::new(
            "response.level_change_db",
            "Change with level",
            spread,
            "dB",
            "the most the response at any frequency from 20 Hz to 20 kHz moves between the levels measured",
        )
        .at(at);
        metrics.push(m.clone().judged(limits.get(&m.id)));
    }

    let frequency = || Axis::log("Frequency", "Hz", from, to).viewing(20f64.max(from), 20000f64.min(to));
    let traces: Vec<Trace> = if analyses.len() == 1 {
        vec![Trace::new(name, Role::Plugin, xs.clone(), first.magnitude_db.clone())]
    } else {
        levels
            .iter()
            .zip(&analyses)
            .map(|(db, a)| Trace::new(&format!("{db} dBFS"), Role::Part, xs.clone(), a.magnitude_db.clone()))
            .collect()
    };
    let all = analyses.iter().flat_map(|a| a.magnitude_db.iter().copied());
    let highest = ((all.clone().fold(f64::MIN, f64::max) + 3.0) / 6.0).ceil() * 6.0;
    let lowest = (((all.fold(f64::MAX, f64::min) - 3.0) / 6.0).floor() * 6.0).max(highest - 96.0);
    let mut magnitude = figure(
        "magnitude",
        "Magnitude",
        frequency(),
        Axis::linear("Gain", "dB", lowest, highest),
        traces,
    );

    let phase = figure(
        "phase",
        "Phase",
        frequency(),
        Axis::linear("Phase", "°", -180.0, 180.0),
        vec![Trace::new(name, Role::Plugin, xs.clone(), first.phase_deg.clone())],
    );

    let delays = xs
        .iter()
        .zip(&first.group_delay_ms)
        .filter(|(f, _)| audible(**f))
        .map(|(_, d)| *d);
    let longest = delays.clone().fold(0.0, f64::max);
    let shortest = delays.fold(0.0, f64::min);
    let mut group_delay = figure(
        "group_delay",
        "Group delay",
        frequency(),
        Axis::linear("Delay", "ms", (shortest * 1.2).floor(), (longest * 1.2).ceil().max(1.0)),
        vec![Trace::new(name, Role::Plugin, xs, first.group_delay_ms.clone())],
    );

    let start = first.impulse_start * 1000.0;
    let times: Vec<f64> = (0..first.impulse.len())
        .map(|i| start + i as f64 * 1000.0 / rate)
        .collect();
    let end = times.last().copied().unwrap_or(0.0);
    let peak = first.impulse.iter().fold(0f64, |m, v| m.max(v.abs())).max(1e-6) * 1.1;
    let impulse = figure(
        "impulse",
        "Impulse",
        Axis::linear("Time", "ms", start, end).viewing(-1.0, 10.0),
        Axis::linear("Amplitude", "", -peak, peak),
        vec![Trace::new(name, Role::Plugin, times, first.impulse.clone())],
    );

    for m in metrics.iter().filter(|m| m.verdict == Verdict::Fail) {
        let on = if m.id.starts_with("group_delay.") {
            &mut group_delay
        } else {
            &mut magnitude
        };
        mark(on, m);
    }

    Ok(Measured::new(
        name,
        request,
        rate,
        metrics,
        vec![magnitude, phase, group_delay, impulse],
    ))
}

fn figure(id: &str, title: &str, x: Axis, y: Axis, traces: Vec<Trace>) -> Figure {
    Figure {
        id: id.into(),
        title: title.into(),
        x,
        y,
        traces,
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    }
}

/// Marks a failing number on the first curve, where it happened.
pub(crate) fn mark(figure: &mut Figure, m: &Metric) {
    let (Some(at), Some(trace)) = (m.at, figure.traces.first()) else {
        return;
    };
    let Some(i) = (0..trace.xs.len()).min_by(|&a, &b| (trace.xs[a] - at).abs().total_cmp(&(trace.xs[b] - at).abs()))
    else {
        return;
    };
    let limit = m
        .limit
        .as_ref()
        .and_then(|l| l.max.or(l.min))
        .map(|l| format!(", limit {l:.1}"))
        .unwrap_or_default();
    figure.marks.push(Mark {
        x: at,
        y: trace.ys[i],
        label: format!("{} {:.1} {}{limit}", m.name, m.value, m.unit),
        fault: true,
    });
}

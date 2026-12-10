use dyno_analysis::{Limits, Metric, REACTED_DB, Verdict, analyse_step, default_step_limits};
use dyno_host::{Error, Processor};
use dyno_plot::{Axis, Figure, LimitLine, Mark, Role, Trace};
use dyno_signal::Step;
use serde::{Deserialize, Serialize};

use crate::step::expands_note;
use crate::{Measured, Request, render_aligned};

/// Level steps of several sizes, each `sizes` dB up from `low_db`, timed as a [`Step`] is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timing {
    pub frequency: f64,
    pub low_db: f64,
    pub sizes: Vec<f64>,
    pub before: f64,
    pub hold: f64,
    pub after: f64,
}

impl Default for Timing {
    fn default() -> Self {
        let step = Step::default();
        Self {
            frequency: step.frequency,
            low_db: step.low_db,
            sizes: vec![6.0, 12.0, 18.0, 24.0, 30.0],
            before: step.before,
            hold: step.hold,
            after: step.after,
        }
    }
}

/// One step size's numbers, where the plugin reacted to it.
struct Found {
    size: f64,
    /// How far the gain moved when the level rose: down for a compressor, up for an expander.
    change_db: f64,
    attack_ms: Option<f64>,
    release_ms: Option<f64>,
    overshoot_db: Option<f64>,
    dip_db: Option<f64>,
}

pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    timing: &Timing,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    let mut sizes = timing.sizes.clone();
    sizes.sort_by(f64::total_cmp);
    sizes.dedup();

    let mut found = Vec::new();
    let mut envelopes = Vec::new();
    let mut end = 0.0;
    let mut view = (f64::INFINITY, 0.0);
    for &size in &sizes {
        let step = Step {
            frequency: timing.frequency,
            low_db: timing.low_db,
            high_db: timing.low_db + size,
            before: timing.before,
            hold: timing.hold,
            after: timing.after,
        };
        let signal = step.render(rate);
        let output = render_aligned(plugin, &signal.samples)?;
        let a = analyse_step(
            &signal.samples,
            &output,
            step.frequency,
            rate,
            signal.up,
            signal.down,
            limits,
        );
        let value = |id: &str| a.metrics.iter().find(|m| m.id == id).map(|m| m.value);
        found.push(Found {
            size,
            change_db: a.hold_db - a.before_db,
            attack_ms: value("attack.time_ms"),
            release_ms: value("release.time_ms"),
            overshoot_db: value("attack.overshoot_db"),
            dip_db: value("release.undershoot_db"),
        });

        let times: Vec<f64> = (0..a.envelope.len())
            .map(|i| a.envelope_start + i as f64 * a.envelope_step)
            .collect();
        end = signal.samples.len() as f64 / rate;
        view = (view.0.min((a.up - 0.1).max(0.0)), (a.down + 0.45).min(end));
        envelopes.push(Trace::new(&format!("{size:.0} dB"), Role::Part, times, a.envelope));
    }

    // A compressor's defaults, as a level step holds them: none for a plugin whose gain rose with the level where it
    // moved most (an expander, gate or noise suppressor), whose quiet part turned down after a step is its job. A
    // plugin that did not react is held to them, as before.
    let expands = found
        .iter()
        .filter(|f| f.change_db.is_finite())
        .max_by(|a, b| a.change_db.abs().total_cmp(&b.change_db.abs()))
        .is_some_and(|f| f.change_db >= REACTED_DB);
    let defaults = if expands { Limits::new() } else { default_step_limits() };
    let limit = |id: &str| limits.get(id).or_else(|| defaults.get(id));
    let mut metrics = Vec::new();

    for (part, title, times) in [
        (
            "attack",
            "Attack",
            found.iter().filter_map(|f| f.attack_ms).collect::<Vec<_>>(),
        ),
        (
            "release",
            "Release",
            found.iter().filter_map(|f| f.release_ms).collect(),
        ),
    ] {
        if times.is_empty() {
            continue;
        }
        let (least, most) = times
            .iter()
            .fold((f64::INFINITY, 0f64), |(l, m), &t| (l.min(t), m.max(t)));
        let id = format!("{part}.spread_ms");
        metrics.push(
            Metric::new(
                &id,
                &format!("{title} spread"),
                most - least,
                "ms",
                "how far the time to 63 percent moves across step sizes: program dependence",
            )
            .judged(limit(&id)),
        );
    }

    for (id, name, about, pick) in [
        (
            "attack.overshoot_db",
            "Worst attack overshoot",
            "how far the gain went past where it settled, at the step size where that was worst",
            (|f: &Found| f.overshoot_db) as fn(&Found) -> Option<f64>,
        ),
        (
            "release.undershoot_db",
            "Worst release dip",
            "how far the release first went the wrong way, at the step size where that was worst",
            |f: &Found| f.dip_db,
        ),
    ] {
        let worst = found
            .iter()
            .filter_map(|f| Some((pick(f)?, f.size)))
            .fold(None, |best: Option<(f64, f64)>, x| match best {
                Some(b) if b.0 >= x.0 => Some(b),
                _ => Some(x),
            });
        if let Some((value, size)) = worst {
            metrics.push(Metric::new(id, name, value, "dB", about).at(size).judged(limit(id)));
        }
    }

    let (first, last) = match (sizes.first(), sizes.last()) {
        (Some(&a), Some(&b)) if b > a => (a, b),
        (Some(&a), _) => (a - 3.0, a + 3.0),
        _ => (0.0, 1.0),
    };
    let by_size = |id: &str, title: &str, unit: &str, pick: fn(&Found) -> Option<f64>, metric: Option<&str>| {
        let (xs, ys): (Vec<f64>, Vec<f64>) = found.iter().filter_map(|f| Some((f.size, pick(f)?))).unzip();
        let top = ys.iter().copied().fold(if unit == "dB" { 2.0 } else { 1.0 }, f64::max);
        let mut figure = Figure {
            id: id.into(),
            title: title.into(),
            x: Axis::linear("Step", "dB", first, last),
            y: Axis::linear(title, unit, 0.0, (top * 1.2).ceil()),
            traces: vec![Trace::new(name, Role::Plugin, xs.clone(), ys.clone())],
            limits: vec![],
            marks: vec![],
            heat: None,
            bars: false,
        };
        if let Some(m) = metric.and_then(|id| metrics.iter().find(|m| m.id == id)) {
            if let Some(max) = m.limit.as_ref().and_then(|l| l.max) {
                figure.limits.push(LimitLine {
                    y: max,
                    from: first,
                    to: last,
                });
            }
            for (x, y) in xs.iter().zip(&ys) {
                if m.verdict == Verdict::Fail && m.limit.as_ref().and_then(|l| l.max).is_some_and(|max| *y > max) {
                    figure.marks.push(Mark {
                        x: *x,
                        y: *y,
                        label: format!("{} {y:.1} {} at a {x:.0} dB step", m.name, m.unit),
                        fault: true,
                    });
                }
            }
        }
        figure
    };

    let lowest = envelopes
        .iter()
        .flat_map(|t| t.ys.iter().copied())
        .filter(|v| v.is_finite())
        .fold(0.0, f64::min);
    let envelopes = Figure {
        id: "envelopes".into(),
        title: "Gain by step size".into(),
        x: Axis::linear("Time", "s", 0.0, end).viewing(view.0.min(view.1), view.1),
        y: Axis::linear("Gain", "dB", (lowest - 3.0).floor(), 3.0),
        traces: envelopes,
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };

    let figures = vec![
        by_size("attack", "Attack time", "ms", |f| f.attack_ms, None),
        by_size("release", "Release time", "ms", |f| f.release_ms, None),
        by_size(
            "overshoot",
            "Attack overshoot",
            "dB",
            |f| f.overshoot_db,
            Some("attack.overshoot_db"),
        ),
        by_size("dip", "Release dip", "dB", |f| f.dip_db, Some("release.undershoot_db")),
        envelopes,
    ];
    let mut measured = Measured::new(name, request, rate, metrics, figures);
    if expands {
        measured.findings.insert(0, expands_note(None, "envelopes"));
    }
    Ok(measured)
}

use dyno_analysis::{Limits, REACTED_DB, Verdict, analyse_step};
use dyno_host::{Error, Processor};
use dyno_plot::{Axis, Figure, LimitLine, Mark, Role, Trace};
use dyno_signal::Step;

use crate::{Finding, Measured, Request, render_aligned};

pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    step: &Step,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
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

    let times: Vec<f64> = (0..a.envelope.len())
        .map(|i| a.envelope_start + i as f64 * a.envelope_step)
        .collect();
    let end = signal.samples.len() as f64 / rate;
    // Shown until the release has settled, with a little after: a slow release (an opto's, a held phrase's) runs
    // well past the first half second.
    let settled_after = a
        .metrics
        .iter()
        .find(|m| m.id == "release.settle_ms")
        .map(|m| m.value / 1000.0)
        .unwrap_or(0.0);
    let view = (
        (a.up - 0.1).max(0.0),
        (a.down + (settled_after * 1.15).max(0.45)).min(end),
    );
    // The scale holds the whole curve: a plugin with make-up gain sits above 0 dB before and after the step.
    let lowest = a.envelope.iter().copied().filter(|v| v.is_finite()).fold(0.0, f64::min);
    let highest = a.envelope.iter().copied().filter(|v| v.is_finite()).fold(0.0, f64::max);

    let mut gain = Figure {
        id: "gain".into(),
        title: "Gain".into(),
        x: Axis::linear("Time", "s", 0.0, end).viewing(view.0, view.1),
        y: Axis::linear("Gain", "dB", (lowest - 3.0).floor(), (highest + 3.0).ceil()),
        traces: vec![Trace::new(name, Role::Plugin, times.clone(), a.envelope.clone())],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };

    // The overshoot and dip limits sit that far past where the gain settled, in the direction it went.
    let sign = (a.hold_db - a.before_db).signum();
    let limit_of = |id: &str| {
        a.metrics
            .iter()
            .find(|m| m.id == id)
            .and_then(|m| m.limit.as_ref()?.max)
    };
    if let Some(max) = limit_of("attack.overshoot_db") {
        gain.limits.push(LimitLine {
            y: a.hold_db + sign * max,
            from: a.up,
            to: a.down,
        });
    }
    if let Some(max) = limit_of("release.undershoot_db") {
        gain.limits.push(LimitLine {
            y: a.hold_db + sign * max,
            from: a.down,
            to: end,
        });
    }
    // The release's overshoot is past where the gain comes back to, the other way.
    if let Some(max) = limit_of("release.overshoot_db") {
        gain.limits.push(LimitLine {
            y: a.before_db - sign * max,
            from: a.down,
            to: end,
        });
    }

    let gain_at = |t: f64| {
        a.envelope
            .get(((t - a.envelope_start) / a.envelope_step).round() as usize)
            .copied()
    };
    for m in a.metrics.iter().filter(|m| m.verdict == Verdict::Fail) {
        if let (Some(at), Some(y)) = (m.at, m.at.and_then(gain_at)) {
            let limit = m
                .limit
                .as_ref()
                .and_then(|l| l.max)
                .map(|l| format!(", limit {l:.1}"))
                .unwrap_or_default();
            gain.marks.push(Mark {
                x: at,
                y,
                label: format!("{} {:.1} {}{limit}", m.name, m.value, m.unit),
                fault: true,
            });
        }
    }

    // The levels in and out, from the input's two levels and the gain the plugin gave them.
    let input: Vec<f64> = times
        .iter()
        .map(|&t| {
            if t >= a.up && t < a.down {
                step.high_db
            } else {
                step.low_db
            }
        })
        .collect();
    let output: Vec<f64> = input.iter().zip(&a.envelope).map(|(i, g)| i + g).collect();
    let levels = Figure {
        id: "levels".into(),
        title: "Levels".into(),
        x: Axis::linear("Time", "s", 0.0, end).viewing(view.0, view.1),
        y: Axis::linear("Level", "dBFS", (step.low_db + lowest - 6.0).floor(), 3.0),
        traces: vec![
            Trace::new("input", Role::Input, times.clone(), input),
            Trace::new(name, Role::Plugin, times, output),
        ],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };

    let expands = a.hold_db - a.before_db >= REACTED_DB;
    let mut measured = Measured::new(name, request, rate, a.metrics, vec![gain, levels]);
    if expands {
        measured
            .findings
            .insert(0, expands_note(Some("attack.change_db"), "gain"));
    }
    Ok(measured)
}

/// Said first when the gain rose with the level, so a missing verdict is not read as a pass.
pub(crate) fn expands_note(metric: Option<&str>, figure: &str) -> Finding {
    Finding {
        verdict: Verdict::Info,
        text: "Its gain rose with the level: an expander, gate or noise suppressor, so a compressor's default limits \
               are not applied. Set its own in a spec."
            .into(),
        metric: metric.map(Into::into),
        figure: Some(figure.into()),
        at: None,
    }
}

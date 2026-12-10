//! Puts test signals through a loaded plugin and works out what it did. The plugin is prepared, warmed up and
//! reset before each measurement, and its output is aligned by the latency it reports.

use dyno_analysis::{Limits, StepAnalysis, analyse_step};
use dyno_host::{Audio, Error, Plugin};
use dyno_signal::Step;

/// A level step through `plugin`, which must already be prepared at `rate`.
pub fn step(plugin: &mut Plugin, step: &Step, rate: f64, limits: &Limits) -> Result<StepAnalysis, Error> {
    let signal = step.render(rate);
    plugin.reset()?;

    // The plugin's latency is added as silence at the end, so the aligned output is as long as the input.
    let latency = plugin.info().latency.max(0) as usize;
    let mut padded = signal.samples.clone();
    padded.resize(signal.samples.len() + latency, 0.0);

    let output = plugin.render(&Audio::repeated(&padded, 2), None)?;
    let aligned = &output.channel(0)[latency..latency + signal.samples.len()];

    Ok(analyse_step(
        &signal.samples,
        aligned,
        step.frequency,
        rate,
        signal.up,
        signal.down,
        limits,
    ))
}

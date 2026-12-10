use dyno_analysis::{Limits, Metric, Verdict};
use dyno_host::{Audio, Error, Plugin};
use dyno_plot::{Axis, Figure, Mark, Role, Trace};
use dyno_signal::pink_noise;
use serde::{Deserialize, Serialize};

use crate::latency::prepare_as;
use crate::{Measured, Request};

/// Pink noise through the plugin prepared at each block size, timing every block. The helper renders as fast as
/// it can either way; `realtime` only tells the plugin it is playing live, which some answer with less work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Speed {
    pub blocks: Vec<usize>,
    /// The rate to prepare at: the plugin's own when not given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate: Option<f64>,
    pub seconds: f64,
    pub realtime: bool,
}

impl Default for Speed {
    fn default() -> Self {
        Self {
            blocks: vec![64, 256, 1024],
            rate: None,
            seconds: 5.0,
            realtime: false,
        }
    }
}

pub fn measure(
    plugin: &mut Plugin,
    name: &str,
    request: &Request,
    speed: &Speed,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    let (block, realtime) = (plugin.block(), plugin.realtime());
    let at = speed.rate.unwrap_or(rate);
    let timed = time(plugin, speed, at);
    let restored = prepare_as(plugin, rate, block, realtime);
    let timed = timed?;
    restored?;

    let judged = |m: Metric| {
        let limit = limits.get(&m.id);
        m.judged(limit)
    };
    let mut metrics = Vec::new();
    let mut traces = Vec::new();
    let mut factors = Vec::new();
    let mut slowest = 0f64;
    let mut marks = Vec::new();
    for (block, timings) in &timed {
        let lasts = *block as f64 / at * 1e6;
        let mean = timings.iter().sum::<f64>() / timings.len().max(1) as f64;
        let (worst_index, worst) = timings
            .iter()
            .copied()
            .enumerate()
            .fold((0, 0.0), |best, x| if x.1 > best.1 { x } else { best });
        let start = |i: usize| (i * block) as f64 / at;
        let part = format!("block{block}");
        let size = format!("{block} samples");

        let worst = judged(
            Metric::new(
                &format!("{part}.worst_us"),
                &format!("Slowest block, {size}"),
                worst,
                "µs",
                "the longest the plugin took over one block",
            )
            .at(start(worst_index)),
        );
        if worst.verdict == Verdict::Fail {
            marks.push(Mark {
                x: start(worst_index),
                y: worst.value,
                label: format!("{} {:.0} {}", worst.name, worst.value, worst.unit),
                fault: true,
            });
        }
        let factor = lasts / mean.max(1e-3);
        metrics.push(judged(Metric::new(
            &format!("{part}.mean_us"),
            &format!("Mean per block, {size}"),
            mean,
            "µs",
            "how long the plugin took over a block, on average",
        )));
        metrics.push(worst);
        metrics.push(judged(Metric::new(
            &format!("{part}.realtime_x"),
            &format!("Real-time factor, {size}"),
            factor,
            "×",
            "how many times faster than real time: a block's duration over the mean time it took",
        )));
        metrics.push(judged(Metric::new(
            &format!("{part}.cpu_percent"),
            &format!("CPU share, {size}"),
            100.0 * mean / lasts,
            "%",
            "the mean time taken as a share of a block's duration, on one core",
        )));

        slowest = timings.iter().copied().fold(slowest, f64::max);
        factors.push(factor);
        traces.push(Trace::new(
            &size,
            Role::Part,
            (0..timings.len()).map(start).collect(),
            timings.clone(),
        ));
    }

    let blocks: Vec<f64> = timed.iter().map(|(b, _)| *b as f64).collect();
    let (least, most) = (blocks[0], blocks[blocks.len() - 1]);
    let per_block = Figure {
        id: "blocks".into(),
        title: "Time per block".into(),
        x: Axis::linear("Time", "s", 0.0, speed.seconds),
        y: Axis::linear("Time per block", "µs", 0.0, (slowest * 1.1).max(1.0).ceil()),
        traces,
        limits: vec![],
        marks,
        heat: None,
        bars: false,
    };
    let top = factors.iter().copied().fold(1.0, f64::max);
    let realtime = Figure {
        id: "realtime".into(),
        title: "Real-time factor".into(),
        x: Axis::log("Block size", "samples", least / 2.0, most * 2.0),
        y: Axis::linear("Real-time factor", "×", 0.0, (top * 1.2).ceil()),
        traces: vec![Trace::new(name, Role::Plugin, blocks, factors)],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: true,
    };

    Ok(Measured::new(name, request, at, metrics, vec![per_block, realtime]))
}

/// Each block size, smallest first, and the time each of its blocks took in microseconds.
fn time(plugin: &mut Plugin, speed: &Speed, rate: f64) -> Result<Vec<(usize, Vec<f64>)>, Error> {
    let mut blocks = speed.blocks.clone();
    blocks.sort_unstable();
    blocks.dedup();
    if blocks.is_empty() {
        return Err(Error::Refused("a speed test needs one block size at least".into()));
    }
    let channels = plugin.info().inputs.first().map_or(2, |b| b.channels.max(1));
    let noise = pink_noise(-18.0, (speed.seconds * rate).round() as usize, 1);
    let input = Audio::repeated(&noise, channels);

    let mut timed = Vec::new();
    for block in blocks {
        prepare_as(plugin, rate, block, speed.realtime)?;
        let (_, timings) = plugin.render_timed(&input, None)?;
        timed.push((block, timings));
    }
    Ok(timed)
}

use dyno_analysis::{Limit, Limits, Metric, SILENT_DB, Verdict, delay, onset, residue};
use dyno_host::{Audio, Error, Processor};
use dyno_plot::{Axis, Figure, LimitLine, Mark, Role, Trace};
use dyno_signal::white_noise;
use serde::{Deserialize, Serialize};

use crate::{Measured, Request};

/// White noise put through the plugin prepared at each rate and block size: the delay found by cross-correlation
/// against the latency it reports, and how far the output at each block size strays from the smallest's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Latency {
    pub blocks: Vec<usize>,
    pub rates: Vec<f64>,
    /// Seconds of noise.
    pub seconds: f64,
    /// Its level in dBFS RMS.
    pub level_db: f64,
}

impl Default for Latency {
    fn default() -> Self {
        Self {
            blocks: vec![32, 512, 1000],
            rates: vec![44100.0, 48000.0, 96000.0],
            seconds: 1.0,
            level_db: -20.0,
        }
    }
}

/// The limits held when a spec sets none: a host lines tracks up by the reported latency, so it must be the delay,
/// and a host may hand a plugin any block size, so the size must not change the sound.
pub fn default_latency_limits() -> Limits {
    [
        (
            "latency.difference_samples",
            Limit {
                // A plugin reports whole samples, so within half a sample of where its output starts and peaks it
                // reported the right number.
                min: Some(-0.5),
                max: Some(0.5),
                why: Some(
                    "a default: the latency a plugin reports must lie between where its output starts and where it \
                     peaks, to the nearest sample"
                        .into(),
                ),
            },
        ),
        (
            "blocks.difference_dbfs",
            Limit::max(
                -120.0,
                "a default: the block size a host uses must not change the output",
            ),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect()
}

/// Prepares the plugin again with its own channels, and waits out any silence after it.
pub(crate) fn prepare_as(plugin: &mut dyn Processor, rate: f64, block: usize, realtime: bool) -> Result<(), Error> {
    let channels = plugin.channels();
    plugin.prepare(rate, block, channels, realtime)?;
    plugin.warm_up()?;
    Ok(())
}

/// How far a reported latency falls outside the span from where the output starts to where it peaks, signed as
/// measured less reported. A host that shifts a track back by any latency in that span lines it up: a pure delay
/// starts where it peaks, a filter with no delay starts on time and peaks by its group delay, and a linear-phase
/// one starts before the centre it reports.
fn missed_by(starts: f64, peaks: f64, reported: f64) -> f64 {
    let (first, last) = (starts.min(peaks), starts.max(peaks));
    if reported < first {
        first - reported
    } else if reported > last {
        last - reported
    } else {
        0.0
    }
}

/// One rate and block size's render.
struct Run {
    rate: f64,
    block: usize,
    /// Where the output peaks against the input.
    measured: Option<f64>,
    /// Where it starts to follow the input.
    starts: Option<f64>,
    reported: i64,
    output: Vec<f32>,
}

pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    latency: &Latency,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    let (block, realtime) = (plugin.block(), plugin.realtime());
    let runs = render(plugin, latency);
    let restored = prepare_as(plugin, rate, block, realtime);
    let runs = runs?;
    restored?;

    let defaults = default_latency_limits();
    let limit = |id: &str| limits.get(id).or_else(|| defaults.get(id));
    let mut metrics = Vec::new();

    let worst = runs
        .iter()
        .filter_map(|r| Some((r, missed_by(r.starts?, r.measured?, r.reported as f64))))
        .fold(None, |best: Option<(&Run, f64)>, x| match best {
            Some(b) if b.1.abs() >= x.1.abs() => Some(b),
            _ => Some(x),
        });
    let Some((at, difference)) = worst else {
        return Err(Error::Refused(
            "nothing in the output follows the input, so there is no delay to find: is the plugin silent?".into(),
        ));
    };
    let setting = format!("at {} Hz in blocks of {}", at.rate, at.block);
    // Samples mean nothing without their rate (150 at 44.1 kHz is 163 at 48), so the names carry it and the delay
    // is also given in milliseconds, the same at every rate.
    let khz = format!("{} kHz", at.rate / 1000.0);
    metrics.push(Metric::new(
        "latency.measured_ms",
        "Measured latency",
        at.measured.unwrap_or_default() / at.rate * 1000.0,
        "ms",
        &format!("where the output peaks against the input, found by cross-correlation, {setting}"),
    ));
    metrics.push(
        Metric::new(
            "latency.starts_samples",
            &format!("Output starts at {khz}"),
            at.starts.unwrap_or_default(),
            "samples",
            &format!("the first sample of the output that follows the input, {setting}"),
        )
        .at(at.block as f64),
    );
    metrics.push(
        Metric::new(
            "latency.measured_samples",
            &format!("Measured latency at {khz}"),
            at.measured.unwrap_or_default(),
            "samples",
            &format!("where the output peaks against the input, found by cross-correlation, {setting}"),
        )
        .at(at.block as f64),
    );
    metrics.push(
        Metric::new(
            "latency.reported_samples",
            &format!("Reported latency at {khz}"),
            at.reported as f64,
            "samples",
            &format!("the latency the plugin reports, {setting}"),
        )
        .at(at.block as f64),
    );
    metrics.push(
        Metric::new(
            "latency.difference_samples",
            "Reported latency misses by",
            difference,
            "samples",
            "how far the latency reported falls outside the span from where the output starts to where it peaks, \
             signed as measured less reported, at the setting where it misses most",
        )
        .at(at.block as f64)
        .judged(limit("latency.difference_samples")),
    );

    // Each rate's outputs against the one rendered in the smallest blocks.
    let mut differences = Vec::new();
    for rate in rates(latency) {
        let at_rate: Vec<&Run> = runs.iter().filter(|r| r.rate == rate).collect();
        if let Some((first, rest)) = at_rate.split_first() {
            for run in rest {
                let r = residue(&run.output, &first.output, rate);
                let times = (0..r.levels.len()).map(|i| i as f64 * r.level_step).collect();
                let trace = Trace::new(
                    &format!("{} against {} at {rate} Hz", run.block, first.block),
                    Role::Part,
                    times,
                    r.levels,
                );
                differences.push((r.peak_db, r.peak_at, trace));
            }
        }
    }
    let worst_blocks = differences
        .iter()
        .map(|(db, at, _)| (*db, *at))
        .fold(None, |best: Option<(f64, f64)>, x| match best {
            Some(b) if b.0 >= x.0 => Some(b),
            _ => Some(x),
        });
    if let Some((db, at)) = worst_blocks {
        metrics.push(
            Metric::new(
                "blocks.difference_dbfs",
                "Block size changes the output by",
                db,
                "dBFS",
                "the largest sample of difference between the output in the smallest blocks and in any other",
            )
            .at(at)
            .judged(limit("blocks.difference_dbfs")),
        );
    }

    let mut figures = vec![latency_figure(name, &runs, &metrics)];
    if !differences.is_empty() {
        let longest = latency.seconds + 1.0;
        let mut figure = Figure {
            id: "blocks".into(),
            title: "Difference between block sizes".into(),
            x: Axis::linear("Time", "s", 0.0, longest),
            y: Axis::linear("Difference", "dBFS", SILENT_DB, 0.0),
            traces: differences.into_iter().map(|(_, _, t)| t).collect(),
            limits: vec![],
            marks: vec![],
            heat: None,
            bars: false,
        };
        if let Some(m) = metrics.iter().find(|m| m.id == "blocks.difference_dbfs") {
            if let Some(max) = m.limit.as_ref().and_then(|l| l.max) {
                figure.limits.push(LimitLine {
                    y: max,
                    from: 0.0,
                    to: longest,
                });
            }
            if m.verdict == Verdict::Fail {
                figure.marks.push(Mark {
                    x: m.at.unwrap_or_default(),
                    y: m.value,
                    label: format!("{} {:.1} {}", m.name, m.value, m.unit),
                    fault: true,
                });
            }
        }
        figures.push(figure);
    }

    Ok(Measured::new(name, request, rate, metrics, figures))
}

fn rates(latency: &Latency) -> Vec<f64> {
    let mut rates = latency.rates.clone();
    rates.sort_by(f64::total_cmp);
    rates.dedup();
    rates
}

fn render(plugin: &mut dyn Processor, latency: &Latency) -> Result<Vec<Run>, Error> {
    let mut blocks = latency.blocks.clone();
    blocks.sort_unstable();
    blocks.dedup();
    let realtime = plugin.realtime();
    let channels = plugin.input_channels();

    let mut runs = Vec::new();
    for rate in rates(latency) {
        // A second of silence after the noise holds any delay up to a second.
        let longest = rate.round() as usize;
        let noise = white_noise(latency.level_db, (latency.seconds * rate).round() as usize, 1);
        let mut padded = noise.clone();
        padded.resize(noise.len() + longest, 0.0);

        for &block in &blocks {
            prepare_as(plugin, rate, block, realtime)?;
            let output = plugin.render(&Audio::repeated(&padded, channels), None)?;
            let output = output.channel(0).to_vec();
            runs.push(Run {
                rate,
                block,
                measured: delay(&noise, &output, longest),
                starts: onset(&noise, &output, longest),
                reported: plugin.latency(),
                output,
            });
        }
    }
    Ok(runs)
}

fn latency_figure(name: &str, runs: &[Run], metrics: &[Metric]) -> Figure {
    let blocks: Vec<f64> = runs.iter().map(|r| r.block as f64).collect();
    let (least, most) = blocks
        .iter()
        .fold((f64::INFINITY, 0f64), |(l, m), &b| (l.min(b), m.max(b)));
    let top = runs
        .iter()
        .map(|r| r.measured.unwrap_or_default().max(r.reported as f64))
        .fold(0.0, f64::max);

    let mut traces = Vec::new();
    let mut rates: Vec<f64> = runs.iter().map(|r| r.rate).collect();
    rates.dedup();
    for rate in rates {
        let at_rate: Vec<&Run> = runs.iter().filter(|r| r.rate == rate).collect();
        let xs: Vec<f64> = at_rate.iter().map(|r| r.block as f64).collect();
        let (found, xs_found): (Vec<f64>, Vec<f64>) = at_rate
            .iter()
            .filter_map(|r| Some((r.measured?, r.block as f64)))
            .unzip();
        traces.push(Trace::new(
            &format!("{name} at {rate} Hz"),
            Role::Plugin,
            xs_found,
            found,
        ));
        traces.push(Trace::new(
            &format!("reported at {rate} Hz"),
            Role::Input,
            xs,
            at_rate.iter().map(|r| r.reported as f64).collect(),
        ));
    }

    let marks = metrics
        .iter()
        .filter(|m| m.id == "latency.difference_samples" && m.verdict == Verdict::Fail)
        .filter_map(|m| {
            let measured = metrics.iter().find(|m| m.id == "latency.measured_samples")?;
            Some(Mark {
                x: m.at?,
                y: measured.value,
                label: format!("{} {:+.2} {}", m.name, m.value, m.unit),
                fault: true,
            })
        })
        .collect();

    Figure {
        id: "latency".into(),
        title: "Measured and reported latency".into(),
        x: Axis::log("Block size", "samples", least / 1.5, most * 1.5),
        y: Axis::linear("Latency", "samples", 0.0, (top * 1.2 + 8.0).ceil()),
        traces,
        limits: vec![],
        marks,
        heat: None,
        bars: false,
    }
}

#[cfg(test)]
mod tests {
    use super::missed_by;

    #[test]
    fn a_latency_between_start_and_peak_is_not_missed() {
        // A filter with no delay, reported as none.
        assert_eq!(missed_by(0.0, 1.6, 0.0), 0.0);
        // A pure delay left unreported, and one over-reported.
        assert_eq!(missed_by(48.0, 48.0, 0.0), 48.0);
        assert_eq!(missed_by(0.0, 1.6, 100.0), -98.4);
        // A linear-phase filter centred on what it reports.
        assert_eq!(missed_by(40.0, 64.0, 64.0), 0.0);
    }
}

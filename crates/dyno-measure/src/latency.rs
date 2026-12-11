use dyno_analysis::{Limit, Limits, Metric, SILENT_DB, Verdict, delay, onset, residue, share_near};
use dyno_host::{Audio, Error, Processor};
use dyno_plot::{Axis, Figure, LimitLine, Mark, Role, Trace};
use dyno_signal::white_noise;
use serde::{Deserialize, Serialize};

use crate::{Finding, Measured, Request};

/// White noise put through the plugin prepared at each rate and block size: the delay found by cross-correlation
/// against the latency it reports, and how far the output at each block size strays from the smallest's. The noise is
/// heard in `windows` parts, so a delay that moves (a tape's or a radio's wander) is seen moving, and the latency it
/// reports is judged against the whole of its swing rather than wherever one second of noise happened to land.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Latency {
    pub blocks: Vec<usize>,
    pub rates: Vec<f64>,
    /// Seconds of noise: long enough to hear a slow wander through more than one swing.
    pub seconds: f64,
    /// How many equal parts the noise is heard in.
    pub windows: usize,
    /// Its level in dBFS RMS.
    pub level_db: f64,
}

impl Default for Latency {
    fn default() -> Self {
        Self {
            blocks: vec![32, 512, 1000],
            rates: vec![44100.0, 48000.0, 96000.0],
            seconds: 4.0,
            windows: 8,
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
    /// Where the output peaks against the input, on average over the windows.
    measured: Option<f64>,
    /// The span the delay keeps to: the earliest the output starts to follow the input and the latest it peaks,
    /// whole or in any window. A still delay's span is from where it starts to where it peaks.
    span: Option<(f64, f64)>,
    /// How far the peak moves from window to window.
    moves: f64,
    /// How much of what follows the input comes in the first `COPY_MS` after it starts, when that is too little for a
    /// delayed copy: echoes and a tail, whose late start is the plugin's own sound.
    tail: Option<f64>,
    reported: i64,
    output: Vec<f32>,
    /// In the smallest blocks only: the largest sample of difference between two renders of the same noise, the
    /// plugin's own randomness (noise, crackle, a random wander not started again on a reset).
    repeat_dbfs: Option<f64>,
}

/// A difference between block sizes within this of the plugin's difference from itself is its randomness. Wide
/// enough that a difference no larger than its own does not read as near the limit either.
const RANDOMNESS_DB: f64 = 12.0;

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
        .filter_map(|r| {
            let (starts, peaks) = r.span?;
            // A tail's late start is no delay: any latency from none to where it peaks lines it up as well as another.
            let starts = if r.tail.is_some() { 0.0 } else { starts };
            Some((r, missed_by(starts, peaks, r.reported as f64)))
        })
        .fold(None, |best: Option<(&Run, f64)>, x| match best {
            Some(b) if b.1.abs() >= x.1.abs() => Some(b),
            _ => Some(x),
        });
    let Some((at, difference)) = worst else {
        return Err(Error::Refused(
            "nothing in the output stands clear of what does not follow the input, so there is no delay to find: \
             the plugin is silent, or what it adds of its own changes too much over time (dropouts, a moving tail) \
             to measure"
                .into(),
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
        &format!("where the output peaks against the input, found by cross-correlation, on average, {setting}"),
    ));
    metrics.push(
        Metric::new(
            "latency.starts_samples",
            &format!("Output starts at {khz}"),
            at.span.map_or(0.0, |s| s.0),
            "samples",
            &format!("the first sample of the output that follows the input, the earliest of any window, {setting}"),
        )
        .at(at.block as f64),
    );
    metrics.push(
        Metric::new(
            "latency.measured_samples",
            &format!("Measured latency at {khz}"),
            at.measured.unwrap_or_default(),
            "samples",
            &format!("where the output peaks against the input, found by cross-correlation, on average, {setting}"),
        )
        .at(at.block as f64),
    );
    let (moving, moves) = runs
        .iter()
        .map(|r| (r, r.moves))
        .fold((at, 0.0), |best, x| if x.1 > best.1 { x } else { best });
    metrics.push(Metric::new(
        "latency.moves_samples",
        "Delay moves by",
        moves,
        "samples",
        &format!(
            "how far where the output peaks moves over {} parts of {} s of noise, at {} Hz in blocks of {}: 0 for a \
             still delay",
            latency.windows.max(1),
            latency.seconds,
            moving.rate,
            moving.block
        ),
    ));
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
            "how far the latency reported falls outside the span from where the output starts to where it peaks (for \
             a delay that moves, the whole of its swing), signed as measured less reported, at the setting where it \
             misses most",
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
    let repeat = runs
        .iter()
        .filter_map(|r| r.repeat_dbfs)
        .fold(None, |most: Option<f64>, x| Some(most.map_or(x, |m| m.max(x))));
    if let Some(repeat) = repeat {
        metrics.push(Metric::new(
            "blocks.repeat_dbfs",
            "The same blocks twice differ by",
            repeat,
            "dBFS",
            "the largest sample of difference between two renders of the same noise in the smallest blocks: the \
             plugin's own randomness",
        ));
    }
    // A plugin that differs from itself is judged on block size only past that, or its randomness would be blamed on
    // the block size.
    let random = repeat.filter(|&r| {
        limit("blocks.difference_dbfs")
            .and_then(|l| l.max)
            .is_some_and(|max| r + RANDOMNESS_DB > max)
    });
    let blocks_limit = match (limit("blocks.difference_dbfs"), random) {
        (Some(l), Some(r)) => Some(Limit {
            max: Some(r + RANDOMNESS_DB),
            why: Some(format!(
                "raised from {} dBFS to {RANDOMNESS_DB} dB above what two renders in the same blocks differ by, as \
                 the plugin differs from itself",
                l.max.unwrap_or_default()
            )),
            ..l.clone()
        }),
        (l, _) => l.cloned(),
    };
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
            .judged(blocks_limit.as_ref()),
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

    let mut measured = Measured::new(name, request, rate, metrics, figures);
    if let Some(r) = random {
        measured.findings.insert(
            0,
            Finding {
                verdict: Verdict::Info,
                text: format!(
                    "Two renders of the same noise in the same blocks differ by up to {r:.1} dBFS: the plugin is not \
                     the same twice (noise, crackle or a wander not started again on a reset), so block size is \
                     judged only on a difference more than {RANDOMNESS_DB} dB past that."
                ),
                metric: Some("blocks.repeat_dbfs".into()),
                figure: None,
                at: None,
            },
        );
    }
    if let Some((run, share)) = runs.iter().find_map(|r| Some((r, r.tail?))) {
        measured.findings.insert(
            0,
            Finding {
                verdict: Verdict::Info,
                text: format!(
                    "Only {:.0} % of what follows the input comes within {COPY_MS} ms of its peak, and it starts {:.0} \
                     samples in at {} kHz: echoes and a tail, not a delayed copy. That start is the plugin's own \
                     sound, not a delay a host should take off, so any latency reported from none to where the \
                     output peaks is right.",
                    share * 100.0,
                    run.span.unwrap_or_default().0,
                    run.rate / 1000.0
                ),
                metric: Some("latency.starts_samples".into()),
                figure: None,
                at: None,
            },
        );
    } else if moves >= MOVES {
        let span = moving.span.unwrap_or_default();
        measured.findings.insert(
            0,
            Finding {
                verdict: Verdict::Info,
                text: format!(
                    "Where the output peaks moves by {moves:.1} samples over {} s of noise at {} kHz (a delay that \
                     wanders, or echoes that change), so the latency reported is judged against all of {:.0} to \
                     {:.0}; a host can only line up one point in it.",
                    latency.seconds,
                    moving.rate / 1000.0,
                    span.0,
                    span.1
                ),
                metric: Some("latency.moves_samples".into()),
                figure: None,
                at: None,
            },
        );
    }
    Ok(measured)
}

/// A delay whose peak moves more than this from window to window moves, and says so.
const MOVES: f64 = 1.0;
/// A delayed copy of the input, even one that wanders, comes almost all within this long of where it starts.
const COPY_MS: f64 = 5.0;
/// Less than this share of the response within `COPY_MS` of its start is echoes and a tail, not a delayed copy.
const COPY_SHARE: f64 = 0.5;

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
        let negative: Vec<f32> = padded.iter().map(|v| -v).collect();
        let part = noise.len() / latency.windows.max(1);

        for (i, &block) in blocks.iter().enumerate() {
            prepare_as(plugin, rate, block, realtime)?;
            let output = plugin
                .render(&Audio::repeated(&padded, channels), None)?
                .channel(0)
                .to_vec();
            // The same again in the smallest blocks: block sizes can only be told apart past what differs anyway.
            let repeat_dbfs = if i == 0 {
                prepare_as(plugin, rate, block, realtime)?;
                let again = plugin.render(&Audio::repeated(&padded, channels), None)?;
                Some(residue(again.channel(0), &output, rate).peak_db)
            } else {
                None
            };
            // The same noise turned over, from the same start: what the plugin adds of its own (seeded hiss,
            // clicks, a room's air) and its even-order distortion come out the same both times and cancel in half
            // the difference, which keeps only what follows the input.
            prepare_as(plugin, rate, block, realtime)?;
            let turned = plugin.render(&Audio::repeated(&negative, channels), None)?;
            let follows: Vec<f32> = output
                .iter()
                .zip(turned.channel(0))
                .map(|(a, b)| (a - b) / 2.0)
                .collect();
            // Where it starts and peaks, in each part against what follows from where that part starts, a second
            // longer to hold its delay, so a peak that moves is seen moving; and on the whole noise. Each can only
            // find the start late: in a part, what the parts before it still put out (a filter's or a room's tail)
            // reads as noise and buries a quiet first sample; on the whole, a delay that changes over time smears
            // it. So the earliest of them all.
            let parts: Vec<(Option<f64>, Option<f64>)> = (0..latency.windows.max(1))
                .map(|w| w * part)
                .map(|from| {
                    let (heard, back) = (
                        &noise[from..from + part],
                        &follows[from..(from + part + longest).min(follows.len())],
                    );
                    (onset(heard, back, longest), delay(heard, back, longest))
                })
                .collect();
            let peaks: Vec<f64> = parts.iter().filter_map(|p| p.1).collect();
            let starts = parts
                .iter()
                .filter_map(|p| p.0)
                .chain(onset(&noise, &follows, longest))
                .fold(None, |least: Option<f64>, s| Some(least.map_or(s, |l| l.min(s))));
            let whole = delay(&noise, &follows, longest);
            let latest = peaks.iter().chain(&whole).copied().fold(f64::NEG_INFINITY, f64::max);
            // Judged round the peak, not after the start: a linear-phase filter starts with a faint pre-ring and
            // has nearly all of itself at its peak, where a reverb has little.
            let within = (COPY_MS / 1000.0 * rate) as usize;
            let tail = starts
                .filter(|&s| s > 0.0)
                .and(whole)
                .map(|peak| {
                    share_near(
                        &noise,
                        &follows,
                        longest,
                        (peak as usize).saturating_sub(within),
                        2 * within,
                    )
                })
                .filter(|&share| share < COPY_SHARE);
            let moves = peaks.iter().copied().fold(f64::NEG_INFINITY, f64::max)
                - peaks.iter().copied().fold(f64::INFINITY, f64::min);
            runs.push(Run {
                rate,
                block,
                measured: (!peaks.is_empty()).then(|| peaks.iter().sum::<f64>() / peaks.len() as f64),
                span: starts.map(|s| (s.min(latest), s.max(latest))),
                moves: if moves.is_finite() { moves } else { 0.0 },
                tail,
                reported: plugin.latency(),
                output,
                repeat_dbfs,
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

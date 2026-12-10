use serde::{Deserialize, Serialize};

use crate::{Limit, Limits, Metric, amplitude};

/// A step's gain envelope must come back within this of where it settles to count as settled.
const SETTLED_DB: f64 = 0.5;
/// A change of direction smaller than this is ripple, not a reversal.
const REVERSAL_DB: f64 = 0.25;
/// A transition smaller than this is no transition: the plugin did not react to the step.
pub const REACTED_DB: f64 = 0.5;

/// What a level step through a plugin showed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepAnalysis {
    pub metrics: Vec<Metric>,
    /// The gain envelope, output over input at the tone's frequency, in dB, every `envelope_step` seconds from
    /// `envelope_start`. NaN where it cannot be read (half a period from either end).
    pub envelope: Vec<f64>,
    pub envelope_start: f64,
    pub envelope_step: f64,
    /// Seconds from the start.
    pub up: f64,
    pub down: f64,
    /// The gain where it settled before the step, during the high level, and after.
    pub before_db: f64,
    pub hold_db: f64,
    pub after_db: f64,
}

/// The limits a level step is held to when a spec sets none: the faults the post that started this tool showed.
pub fn default_step_limits() -> Limits {
    let why = "a default for any level step: set your own in a spec";
    [
        ("attack.overshoot_db", Limit::max(1.0, why)),
        ("release.undershoot_db", Limit::max(1.0, why)),
        ("release.overshoot_db", Limit::max(1.0, why)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect()
}

/// Works out a level step: `input` is the step as sent, `output` what came back with the plugin's latency already
/// taken off, `up` and `down` the samples where the level rose and fell. `limits` judge the numbers (the defaults
/// where it holds none).
pub fn analyse_step(
    input: &[f32],
    output: &[f32],
    frequency: f64,
    rate: f64,
    up: usize,
    down: usize,
    limits: &Limits,
) -> StepAnalysis {
    let period = rate / frequency;
    let p = period.ceil() as usize;
    let a_in = amplitude(input, frequency, rate);
    let a_out = amplitude(output, frequency, rate);
    let gain: Vec<f64> = a_in.iter().zip(&a_out).map(|(i, o)| 20.0 * (o / i).log10()).collect();
    let end = gain.len();
    let seconds = |n: usize| n as f64 / rate;

    // Each level's settled gain: the median of the last fifth of it, clear of the edge's smear. A part too short for
    // that reads as NaN rather than out of bounds.
    let settled = |from: usize, to: usize| {
        let last = to.saturating_sub(p).max(from);
        median(&gain[to.saturating_sub(to.saturating_sub(from) / 5).clamp(from, last)..last])
    };
    let before_db = settled(p, up);
    let hold_db = settled(up, down);
    let after_db = settled(down, end.saturating_sub(p));

    // The defaults are a compressor's: its gain falls when the level rises. An expander, gate or noise suppressor
    // does the opposite, and turning the quiet part down after the step is its job, so it is held to no defaults.
    let defaults = if hold_db < before_db {
        default_step_limits()
    } else {
        Limits::new()
    };
    let limit = |id: &str| limits.get(id).or_else(|| defaults.get(id));
    let mut metrics = Vec::new();
    let mut push = |m: Metric| {
        let judged = m.clone().judged(limit(&m.id));
        metrics.push(judged);
    };

    let attack = up..down.saturating_sub(p).max(up);
    let release = down..end.saturating_sub(p).max(down);
    let change_attack = hold_db - before_db;
    let change_release = after_db - hold_db;

    push(Metric::new(
        "attack.change_db",
        "Gain change on the attack",
        change_attack,
        "dB",
        "how far the gain moved when the level rose",
    ));
    push(Metric::new(
        "release.change_db",
        "Gain change on the release",
        change_release,
        "dB",
        "how far the gain moved back when the level fell",
    ));
    push(Metric::new(
        "release.recovery_db",
        "Comes back to",
        after_db - before_db,
        "dB",
        "where the gain came back to, against where it started",
    ));

    // The release is judged against where the gain started, not where the recording left it: the level falls back
    // to the same low level, so that is where it should come back to, and a slow release still climbing when the
    // recording ends must not count as settled.
    for (name, range, from, to, change) in [
        ("attack", attack, before_db, hold_db, change_attack),
        ("release", release, hold_db, before_db, before_db - hold_db),
    ] {
        if change.abs() < REACTED_DB {
            continue;
        }
        let sign = change.signum();
        let progress = |n: usize| (gain[n] - from) / change;
        let crossing = |fraction: f64| range.clone().find(|&n| progress(n) >= fraction);
        let ms = |n: Option<usize>| n.map(|n| (n - range.start) as f64 / rate * 1000.0);

        if let Some(t) = ms(crossing(1.0 - (-1f64).exp())) {
            push(Metric::new(
                &format!("{name}.time_ms"),
                &format!("{} time, 63 %", title(name)),
                t,
                "ms",
                "time to 63 percent of the change",
            ));
        }
        if let (Some(a), Some(b)) = (ms(crossing(0.1)), ms(crossing(0.9))) {
            push(Metric::new(
                &format!("{name}.rise_ms"),
                &format!("{}, 10 to 90 %", title(name)),
                b - a,
                "ms",
                "time from 10 to 90 percent of the change",
            ));
        }

        // Beyond where it settles, in the direction it was going.
        let (beyond, beyond_at) = extreme(&gain, range.clone(), |g| sign * (g - to));
        push(
            Metric::new(
                &format!("{name}.overshoot_db"),
                &format!("{} overshoot", title(name)),
                beyond.max(0.0),
                "dB",
                "how far it went past where it settled",
            )
            .at(seconds(beyond_at)),
        );

        if name == "release" {
            // The other way first: on a compressor, a dip below where the gain was held.
            let (wrong, wrong_at) = extreme(&gain, range.clone(), |g| -sign * (g - from));
            push(
                Metric::new(
                    "release.undershoot_db",
                    "Release dip",
                    wrong.max(0.0),
                    "dB",
                    "how far it first went the wrong way",
                )
                .at(seconds(wrong_at)),
            );
        }

        let last_unsettled = range.clone().rev().find(|&n| (gain[n] - to).abs() > SETTLED_DB);
        let settle = last_unsettled.map_or(0.0, |n| (n + 1 - range.start) as f64 / rate * 1000.0);
        let never = last_unsettled.is_some_and(|n| n + 1 >= range.end);
        push(Metric::new(
            &format!("{name}.settle_ms"),
            &format!("{} settles in", title(name)),
            settle,
            "ms",
            if never {
                "not settled within 0.5 dB when the measurement ended: at least this long"
            } else {
                "time until it stays within 0.5 dB"
            },
        ));

        push(Metric::new(
            &format!("{name}.reversals"),
            &format!("{} reversals", title(name)),
            reversals(&gain[range.clone()], p) as f64,
            "",
            "times it changed direction by more than 0.25 dB",
        ));
    }

    // Keep about four points a period for the picture and the data.
    let step = (period / 4.0).floor().max(1.0) as usize;
    let envelope = gain.iter().step_by(step).copied().collect();

    StepAnalysis {
        metrics,
        envelope,
        envelope_start: 0.0,
        envelope_step: step as f64 / rate,
        up: seconds(up),
        down: seconds(down),
        before_db,
        hold_db,
        after_db,
    }
}

fn title(part: &str) -> &'static str {
    if part == "attack" { "Attack" } else { "Release" }
}

fn median(values: &[f64]) -> f64 {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// The largest of `score` over `range`, and where.
fn extreme(gain: &[f64], range: std::ops::Range<usize>, score: impl Fn(f64) -> f64) -> (f64, usize) {
    range
        .filter(|&n| gain[n].is_finite())
        .map(|n| (score(gain[n]), n))
        .fold((f64::NEG_INFINITY, 0), |best, x| if x.0 > best.0 { x } else { best })
}

/// Changes of direction bigger than the ripple, read once a period.
fn reversals(gain: &[f64], period: usize) -> usize {
    let mut count = 0;
    let mut direction = 0.0;
    let mut anchor = f64::NAN;
    for &g in gain.iter().step_by(period.max(1)).filter(|g| g.is_finite()) {
        if anchor.is_nan() {
            anchor = g;
            continue;
        }
        let moved = g - anchor;
        if moved.abs() >= REVERSAL_DB {
            if direction != 0.0 && moved.signum() != direction {
                count += 1;
            }
            direction = moved.signum();
            anchor = g;
        } else if moved.signum() == direction {
            anchor = g;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_signal::{Step, db_to_gain};

    const RATE: f64 = 48000.0;

    /// The step through an ideal compressor whose gain moves by `reduction` dB with first-order attack and release,
    /// plus `dip` dB pushed the wrong way at the start of the release, fading over 10 ms.
    fn through(step: &Step, reduction: f64, attack: f64, release: f64, dip: f64) -> (Vec<f32>, Vec<f32>, usize, usize) {
        let signal = step.render(RATE);
        let (up, down) = (signal.up, signal.down);
        let mut g = 0.0;
        let output = signal
            .samples
            .iter()
            .enumerate()
            .map(|(n, &x)| {
                let (target, tau) = if (up..down).contains(&n) {
                    (-reduction, attack)
                } else {
                    (0.0, release)
                };
                g += (target - g) * (1.0 - (-1.0 / (tau * RATE)).exp());
                let since = (n as f64 - down as f64) / RATE;
                let wrong = if n >= down {
                    -dip * (since / 0.010) * (1.0 - since / 0.010).exp()
                } else {
                    0.0
                };
                (x as f64 * db_to_gain(g + wrong)) as f32
            })
            .collect();
        (signal.samples, output, up, down)
    }

    fn metric(a: &StepAnalysis, id: &str) -> f64 {
        a.metrics
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("no {id}"))
            .value
    }

    #[test]
    fn a_clean_compressor_reads_its_times_and_passes() {
        let step = Step::default();
        let (input, output, up, down) = through(&step, 12.0, 0.005, 0.080, 0.0);
        let a = analyse_step(&input, &output, step.frequency, RATE, up, down, &Limits::new());

        assert!((a.hold_db + 12.0).abs() < 0.05, "{}", a.hold_db);
        assert!((metric(&a, "attack.change_db") + 12.0).abs() < 0.05);
        assert!(
            (metric(&a, "attack.time_ms") - 5.0).abs() < 0.6,
            "{}",
            metric(&a, "attack.time_ms")
        );
        assert!(
            (metric(&a, "release.time_ms") - 80.0).abs() < 1.0,
            "{}",
            metric(&a, "release.time_ms")
        );
        assert!(metric(&a, "attack.overshoot_db") < 0.1);
        assert!(metric(&a, "release.undershoot_db") < 0.1);
        assert_eq!(metric(&a, "attack.reversals"), 0.0);
        assert!(
            a.metrics.iter().all(|m| m.verdict != crate::Verdict::Fail),
            "{:#?}",
            a.metrics
        );
    }

    #[test]
    fn a_release_still_climbing_when_it_ends_is_not_settled() {
        // A release slower than the measurement (an opto's, a held phrase's): it must not count as settled where
        // the recording happened to leave it.
        let step = Step::default();
        let (input, output, up, down) = through(&step, 12.0, 0.005, 3.0, 0.0);
        let a = analyse_step(&input, &output, step.frequency, RATE, up, down, &Limits::new());

        let settle = a.metrics.iter().find(|m| m.id == "release.settle_ms").unwrap();
        assert!(settle.value > 0.9 * step.after * 1000.0, "{}", settle.value);
        assert!(settle.about.starts_with("not settled"), "{}", settle.about);
        assert!(
            metric(&a, "release.recovery_db") < -0.5,
            "{}",
            metric(&a, "release.recovery_db")
        );
    }

    #[test]
    fn an_expander_is_held_to_no_compressor_defaults() {
        // Gain up when the level rises, down further after it falls: a suppressor doing its job.
        let step = Step::default();
        let (input, output, up, down) = through(&step, -6.0, 0.002, 0.002, 20.0);
        let a = analyse_step(&input, &output, step.frequency, RATE, up, down, &Limits::new());
        assert!(
            a.metrics.iter().all(|m| m.verdict != crate::Verdict::Fail),
            "{:#?}",
            a.metrics
        );
    }

    #[test]
    fn a_release_that_digs_deeper_fails_by_name() {
        let step = Step::default();
        let (input, output, up, down) = through(&step, 12.0, 0.005, 0.080, 6.0);
        let a = analyse_step(&input, &output, step.frequency, RATE, up, down, &Limits::new());

        let dip = a.metrics.iter().find(|m| m.id == "release.undershoot_db").unwrap();
        assert!(dip.value > 4.0, "{}", dip.value);
        assert_eq!(dip.verdict, crate::Verdict::Fail);
        let at = dip.at.unwrap() - a.down;
        assert!(
            (0.005..0.020).contains(&at),
            "the dip is near 10 ms after the step down, not {at}"
        );
    }

    #[test]
    fn a_step_too_short_for_its_tone_does_not_panic() {
        // 50 Hz is 960 samples a period: 0.1 s before the step is five periods, less than the median needs.
        let step = Step {
            frequency: 50.0,
            before: 0.1,
            ..Step::default()
        };
        let signal = step.render(RATE);
        let a = analyse_step(
            &signal.samples,
            &signal.samples,
            step.frequency,
            RATE,
            signal.up,
            signal.down,
            &Limits::new(),
        );
        assert!(a.before_db.is_nan(), "{}", a.before_db);
    }

    #[test]
    fn a_plugin_that_does_not_react_has_no_times() {
        let step = Step::default();
        let signal = step.render(RATE);
        let a = analyse_step(
            &signal.samples,
            &signal.samples,
            step.frequency,
            RATE,
            signal.up,
            signal.down,
            &Limits::new(),
        );
        assert!(metric(&a, "attack.change_db").abs() < 0.01);
        assert!(a.metrics.iter().all(|m| !m.id.ends_with("time_ms")));
    }
}

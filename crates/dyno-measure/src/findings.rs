//! A measurement said in sentences, worst first: what is past its limit and by how much, what is close to it, and
//! where the plugin differs most from its reference. The numbers stay in `metrics`; findings are how a person or an
//! agent learns what matters without reading them all.

use dyno_analysis::{Limit, Metric, Verdict};
use serde::{Deserialize, Serialize};

use crate::{Measured, short_name};

/// One thing a measurement found, as a sentence, pointing to the number and the figure behind it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// Fail and near for numbers against their limits; info for differences from the reference and the all-clear.
    pub verdict: Verdict,
    pub text: String,
    /// The metric's id, when the finding is about one number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<String>,
    /// The figure that marks the number, when one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub figure: Option<String>,
    /// Where in the figure it was found, as the metric gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
}

/// A difference from the reference smaller than this, as a share of the larger value, is not worth a sentence.
const DIFFERENT: f64 = 0.25;
/// At most this many sentences about differences, so they never bury the failures.
const MOST_DIFFERENCES: usize = 3;

pub fn findings(m: &Measured) -> Vec<Finding> {
    let reference = m.reference.as_deref().map(short_name);
    let finding = |metric: &Metric, verdict: Verdict, text: String| Finding {
        verdict,
        text,
        metric: Some(metric.id.clone()),
        figure: figure_of(m, metric),
        at: metric.at,
    };

    let mut failed: Vec<(f64, &Metric)> = m
        .metrics
        .iter()
        .filter(|x| x.verdict == Verdict::Fail)
        .map(|x| (excess(x), x))
        .collect();
    failed.sort_by(|a, b| b.0.total_cmp(&a.0));

    let mut out: Vec<Finding> = failed
        .into_iter()
        .map(|(_, x)| finding(x, Verdict::Fail, failure(m, x, reference.as_deref())))
        .collect();

    out.extend(
        m.metrics
            .iter()
            .filter(|x| x.verdict == Verdict::Near)
            .map(|x| finding(x, Verdict::Near, near(m, x, reference.as_deref()))),
    );

    if let Some(name) = &reference {
        let mut differences: Vec<(f64, &Metric, f64)> = m
            .metrics
            .iter()
            .filter(|x| matches!(x.verdict, Verdict::Pass | Verdict::Info))
            .filter_map(|x| x.reference.map(|r| (difference(x.value, r), x, r)))
            .filter(|(d, _, _)| *d >= DIFFERENT)
            .collect();
        differences.sort_by(|a, b| b.0.total_cmp(&a.0));
        out.extend(
            differences
                .into_iter()
                .take(MOST_DIFFERENCES)
                .map(|(_, x, r)| finding(x, Verdict::Info, differs(x, r, name))),
        );
    }

    let judged = m.metrics.iter().filter(|x| x.verdict != Verdict::Info).count();
    let troubled = m
        .metrics
        .iter()
        .any(|x| matches!(x.verdict, Verdict::Fail | Verdict::Near));
    if !troubled {
        let text = match judged {
            0 => {
                let first: Vec<String> = m
                    .metrics
                    .iter()
                    .take(3)
                    .map(|x| format!("{}: {}", x.name, amount(x.value, &x.unit)))
                    .collect();
                let more = match m.metrics.len().saturating_sub(3) {
                    0 => String::new(),
                    1 => " (and 1 more number)".to_owned(),
                    n => format!(" (and {n} more numbers)"),
                };
                format!("No limits set. {}{more}.", first.join("; "))
            }
            1 => "Its one number with a limit is well inside it.".to_owned(),
            n => format!("All {n} numbers with limits are well inside them."),
        };
        out.push(Finding {
            verdict: if judged == 0 { Verdict::Info } else { Verdict::Pass },
            text,
            metric: None,
            figure: None,
            at: None,
        });
    }
    out
}

fn failure(m: &Measured, x: &Metric, reference: Option<&str>) -> String {
    let limit = x.limit.as_ref().expect("a failed number has a limit");
    let past = match (limit.min, limit.max) {
        (_, Some(max)) if x.value > max => format!(
            "over its limit of {} by {}",
            amount(max, &x.unit),
            amount(x.value - max, &x.unit)
        ),
        (Some(min), _) if x.value < min => format!(
            "under its limit of {} by {}",
            amount(min, &x.unit),
            amount(min - x.value, &x.unit)
        ),
        _ => "not a number".to_owned(),
    };
    format!(
        "{}: {}, {past}{}{}.{}",
        x.name,
        amount(x.value, &x.unit),
        at(m, x),
        why(limit),
        beside(x, reference)
    )
}

fn near(m: &Measured, x: &Metric, reference: Option<&str>) -> String {
    let limit = x.limit.as_ref().expect("a near number has a limit");
    format!(
        "{}: {}, inside its limit of {} but close to it{}.{}",
        x.name,
        amount(x.value, &x.unit),
        limit_text(limit, &x.unit),
        at(m, x),
        beside(x, reference)
    )
}

fn differs(x: &Metric, r: f64, reference: &str) -> String {
    let times = if x.value.signum() == r.signum() && x.value.abs().min(r.abs()) > 1e-9 {
        let ratio = x.value.abs().max(r.abs()) / x.value.abs().min(r.abs());
        let word = if x.value.abs() > r.abs() { "more" } else { "less" };
        if ratio >= 1.95 {
            format!(", {} times {}", trim(ratio, 1), word)
        } else {
            format!(", {:.0} % {}", (ratio - 1.0) * 100.0, word)
        }
    } else {
        String::new()
    };
    format!(
        "{}: {} against {} for {reference}{times}.",
        x.name,
        amount(x.value, &x.unit),
        amount(r, &x.unit)
    )
}

fn beside(x: &Metric, reference: Option<&str>) -> String {
    match (reference, x.reference) {
        (Some(name), Some(r)) => {
            let theirs = match dyno_analysis::judge(r, x.limit.as_ref()) {
                Verdict::Fail => "past it too",
                Verdict::Near => "close to it too",
                Verdict::Pass | Verdict::Info => "well inside it",
            };
            // Beside a limit, a reference far inside it reads as the limit's own precision: 0, not 0.000081.
            let edge = x.limit.as_ref().and_then(|l| l.max.or(l.min)).map_or(0.0, f64::abs);
            let r = if r.abs() < edge * 1e-3 { 0.0 } else { r };
            format!(" {name} gives {}, {theirs}.", amount(r, &x.unit))
        }
        _ => String::new(),
    }
}

/// Where the number was found, on the x axis of the figure that marks it: a time, a frequency, a block size.
fn at(m: &Measured, x: &Metric) -> String {
    let (Some(place), Some(id)) = (x.at, figure_of(m, x)) else {
        return String::new();
    };
    let Some(figure) = m.figures.iter().find(|f| f.id == id) else {
        return String::new();
    };
    format!(
        ", at {} {}",
        figure.x.label.to_lowercase(),
        amount(place, &figure.x.unit)
    )
}

fn why(limit: &Limit) -> String {
    match limit.why.as_deref().map(str::trim) {
        Some(why) if !why.is_empty() => format!(" ({})", why.trim_end_matches('.')),
        _ => String::new(),
    }
}

/// How far past its limit a failed number is, as a share of the limit, so failures rank by how bad they are.
fn excess(x: &Metric) -> f64 {
    let Some(limit) = &x.limit else { return 0.0 };
    if !x.value.is_finite() {
        return f64::INFINITY;
    }
    let (edge, past) = match (limit.min, limit.max) {
        (_, Some(max)) if x.value > max => (max, x.value - max),
        (Some(min), _) if x.value < min => (min, min - x.value),
        _ => return 0.0,
    };
    let span = match (limit.min, limit.max) {
        (Some(lo), Some(hi)) => hi - lo,
        _ => edge.abs(),
    };
    past / if span < 1e-9 { 1.0 } else { span }
}

/// How different two values are, as a share of the larger, 0 to 2.
fn difference(a: f64, b: f64) -> f64 {
    let scale = a.abs().max(b.abs());
    if !scale.is_finite() || scale < 1e-9 {
        0.0
    } else {
        (a - b).abs() / scale
    }
}

fn figure_of(m: &Measured, x: &Metric) -> Option<String> {
    m.figures
        .iter()
        .find(|f| f.marks.iter().any(|mark| mark.label.starts_with(&x.name)))
        .map(|f| f.id.clone())
}

fn limit_text(limit: &Limit, unit: &str) -> String {
    match (limit.min, limit.max) {
        (Some(lo), Some(hi)) => format!("{} to {}", trim(lo, 2), amount(hi, unit)),
        (Some(lo), None) => format!("at least {}", amount(lo, unit)),
        (None, Some(hi)) => format!("at most {}", amount(hi, unit)),
        (None, None) => String::new(),
    }
}

fn amount(v: f64, unit: &str) -> String {
    let n = trim(
        v,
        if v.abs() >= 100.0 {
            0
        } else if v.abs() >= 10.0 || v == 0.0 {
            1
        } else if v.abs() >= 0.1 {
            2
        } else {
            // Two significant figures, so a tiny distortion never reads as none.
            ((-v.abs().log10()).ceil() as usize + 1).clamp(3, 9)
        },
    );
    match unit {
        "" => n,
        "%" => format!("{n} %"),
        _ => format!("{n} {unit}"),
    }
}

/// `v` with at most `places` decimals, no trailing zeros, and never "-0".
fn trim(v: f64, places: usize) -> String {
    if !v.is_finite() {
        return if v.is_nan() {
            "NaN".into()
        } else if v > 0.0 {
            "infinity".into()
        } else {
            "minus infinity".into()
        };
    }
    let s = format!("{:.*}", places, v + 0.0);
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s
    };
    if s == "-0" { "0".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Request, compare};

    fn metric(id: &str, name: &str, value: f64, unit: &str, limit: Option<Limit>) -> Metric {
        Metric::new(id, name, value, unit, "").judged(limit.as_ref())
    }

    fn measured(metrics: Vec<Metric>) -> Measured {
        Measured::new(
            "vst3:/x/Under.vst3",
            &Request::Step(Default::default()),
            48000.0,
            metrics,
            vec![],
        )
    }

    #[test]
    fn failures_come_first_worst_first_with_the_limit_and_by_how_much() {
        let m = measured(vec![
            metric(
                "a",
                "Release dip",
                1.5,
                "dB",
                Some(Limit::max(1.0, "a dip is heard as pumping")),
            ),
            metric("b", "Attack overshoot", 4.5, "dB", Some(Limit::max(1.0, ""))).at(0.512),
            metric("c", "Attack time", 4.7, "ms", None),
        ]);
        let f = &m.findings;
        assert_eq!(f[0].text, "Attack overshoot: 4.5 dB, over its limit of 1 dB by 3.5 dB.");
        assert_eq!(f[0].at, Some(0.512));
        assert_eq!(
            f[1].text,
            "Release dip: 1.5 dB, over its limit of 1 dB by 0.5 dB (a dip is heard as pumping)."
        );
        assert_eq!(f.len(), 2, "no all-clear when something failed: {f:?}");
    }

    #[test]
    fn the_reference_is_named_beside_a_failure_and_its_biggest_differences_follow() {
        let a = measured(vec![
            metric("over", "Attack overshoot", 4.5, "dB", Some(Limit::max(1.0, ""))),
            metric("settle", "Attack settles in", 29.2, "ms", None),
            metric("release", "Release time", 95.9, "ms", None),
        ]);
        let b = Measured::new(
            "vst3:/x/Reference.vst3",
            &Request::Step(Default::default()),
            48000.0,
            vec![
                metric("over", "Attack overshoot", 0.000081, "dB", Some(Limit::max(1.0, ""))),
                metric("settle", "Attack settles in", 3.7, "ms", None),
                metric("release", "Release time", 90.3, "ms", None),
            ],
            vec![],
        );
        let f = compare(a, &b).findings;
        assert_eq!(
            f[0].text,
            "Attack overshoot: 4.5 dB, over its limit of 1 dB by 3.5 dB. Reference gives 0 dB, well inside it."
        );
        assert_eq!(
            f[1].text,
            "Attack settles in: 29.2 ms against 3.7 ms for Reference, 7.9 times more."
        );
        assert_eq!(f.len(), 2, "a 6 % difference is not a finding: {f:?}");
    }

    #[test]
    fn near_and_all_clear() {
        let m = measured(vec![metric(
            "x",
            "Latency error",
            0.95,
            "samples",
            Some(Limit::max(1.0, "")),
        )]);
        assert_eq!(m.findings[0].verdict, Verdict::Near);
        assert_eq!(
            m.findings[0].text,
            "Latency error: 0.95 samples, inside its limit of at most 1 samples but close to it."
        );

        let m = measured(vec![
            metric("x", "Latency error", 0.0, "samples", Some(Limit::max(1.0, ""))),
            metric(
                "y",
                "Gain",
                3.0,
                "dB",
                Some(Limit {
                    min: Some(-1.0),
                    max: Some(1.0),
                    why: None,
                }),
            ),
        ]);
        assert_eq!(m.findings[0].text, "Gain: 3 dB, over its limit of 1 dB by 2 dB.");

        let m = measured(vec![metric(
            "x",
            "Latency error",
            0.0,
            "samples",
            Some(Limit::max(1.0, "")),
        )]);
        assert_eq!(m.findings[0].text, "Its one number with a limit is well inside it.");
        assert_eq!(m.findings[0].verdict, Verdict::Pass);

        let m = measured(vec![
            metric("x", "THD", 0.3, "%", None),
            metric("y", "THD+N", 0.31, "%", None),
            metric("z", "H2", -50.0, "dB", None),
            metric("w", "H3", -70.0, "dB", None),
        ]);
        assert_eq!(
            m.findings[0].text,
            "No limits set. THD: 0.3 %; THD+N: 0.31 %; H2: -50 dB (and 1 more number)."
        );
    }

    #[test]
    fn numbers_read_cleanly() {
        assert_eq!(amount(-0.0001, "dB"), "-0.0001 dB");
        assert_eq!(amount(0.0000022, "%"), "0.0000022 %");
        assert_eq!(amount(0.0076, "dB"), "0.0076 dB");
        assert_eq!(amount(151.4, "ms"), "151 ms");
        assert_eq!(amount(f64::NAN, "dB"), "NaN dB");
    }
}

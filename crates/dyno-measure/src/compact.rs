//! A measurement small enough for an agent to read whole: its findings, every number, and each curve cut to the
//! points that matter. A full response holds every point of every trace (hundreds of kilobytes); this is a few.
//! [`curve`] gives back any part of one trace at a chosen resolution, for a closer look.

use dyno_analysis::{Limit, Verdict};
use dyno_plot::{AxisKind, Figure, Role, Trace};
use serde::{Deserialize, Serialize};

use crate::Measured;

/// Points along a linear axis, spread evenly across what the figure shows.
const LINEAR_POINTS: usize = 32;
/// A trace with no more points than this is kept whole: a spectrum's harmonics, a few levels.
const KEEP_WHOLE: usize = 40;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Compact {
    pub kind: String,
    pub title: String,
    pub plugin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    pub verdict: Verdict,
    pub findings: Vec<String>,
    pub metrics: Vec<CompactMetric>,
    pub figures: Vec<CompactFigure>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactMetric {
    pub id: String,
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub verdict: Verdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// The reference's value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<f64>,
    /// Where it was found, on its figure's x axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactFigure {
    pub id: String,
    pub title: String,
    /// The axes as "label (unit)".
    pub x: String,
    pub y: String,
    pub traces: Vec<CompactTrace>,
    /// What the figure marks, as "label at x".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heat: Option<CompactHeat>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactTrace {
    pub name: String,
    pub role: Role,
    /// [x, y] at the places that matter: third octaves on a frequency axis, evenly across a linear one, and what
    /// the figure marks.
    pub points: Vec<[f64; 2]>,
    /// The highest and lowest points across what the figure shows.
    pub peak: [f64; 2],
    pub dip: [f64; 2],
}

/// A grid of values, too big to list: its size and its loudest cell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactHeat {
    pub columns: usize,
    pub rows: usize,
    pub unit: String,
    /// [x, y, value].
    pub loudest: [f64; 3],
}

/// One trace's points between two x values, from the full measurement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slice {
    pub figure: String,
    pub trace: String,
    pub x: String,
    pub y: String,
    /// How many points the trace holds between `from` and `to`; `points` is at most the number asked for.
    pub held: usize,
    pub points: Vec<[f64; 2]>,
    pub peak: [f64; 2],
    pub dip: [f64; 2],
}

pub fn compact(m: &Measured) -> Compact {
    Compact {
        kind: m.kind.clone(),
        title: m.title.clone(),
        plugin: m.plugin.clone(),
        reference: m.reference.clone(),
        verdict: m.verdict,
        findings: m
            .findings
            .iter()
            .map(|f| match &f.metric {
                Some(id) => format!("{} [{id}]", f.text),
                None => f.text.clone(),
            })
            .collect(),
        metrics: m
            .metrics
            .iter()
            .map(|x| {
                let (min, max) = x.limit.as_ref().map_or((None, None), |l: &Limit| (l.min, l.max));
                CompactMetric {
                    id: x.id.clone(),
                    name: x.name.clone(),
                    value: round(x.value),
                    unit: x.unit.clone(),
                    verdict: x.verdict,
                    min,
                    max,
                    reference: x.reference.map(round),
                    at: x.at.map(round),
                }
            })
            .collect(),
        figures: m.figures.iter().map(compact_figure).collect(),
    }
}

/// The trace `trace` of `figure` between `from` and `to`, as at most `points` of its own points, one from each equal
/// part of the range (log parts on a log axis), with its peak and dip there. Values are the measured ones, never
/// interpolated.
pub fn curve(figure: &Figure, trace: &str, from: f64, to: f64, points: usize) -> Result<Slice, String> {
    let t = figure.traces.iter().find(|t| t.name == trace).ok_or_else(|| {
        let names: Vec<&str> = figure.traces.iter().map(|t| t.name.as_str()).collect();
        format!("no trace \"{trace}\" in {}: it has {}", figure.id, names.join(", "))
    })?;
    let (from, to) = (from.min(to), from.max(to));
    let inside: Vec<(f64, f64)> =
        t.xs.iter()
            .zip(&t.ys)
            .filter(|(x, y)| (from..=to).contains(*x) && y.is_finite())
            .map(|(&x, &y)| (x, y))
            .collect();
    if inside.is_empty() {
        return Err(format!(
            "{} holds no points between {from} and {to} {}",
            trace, figure.x.unit
        ));
    }
    let log = figure.x.kind == AxisKind::Log && from > 0.0;
    let position = |x: f64| {
        if log {
            (x / from).ln() / (to / from).ln()
        } else {
            (x - from) / (to - from)
        }
    };
    let wanted = points.max(1);
    let picked: Vec<[f64; 2]> = if inside.len() <= wanted {
        inside.iter().map(|&(x, y)| [round(x), round(y)]).collect()
    } else {
        // The point nearest the middle of each part.
        (0..wanted)
            .filter_map(|i| {
                let middle = (i as f64 + 0.5) / wanted as f64;
                inside
                    .iter()
                    .filter(|(x, _)| {
                        let p = position(*x);
                        p >= i as f64 / wanted as f64 && p <= (i + 1) as f64 / wanted as f64
                    })
                    .min_by(|a, b| {
                        (position(a.0) - middle)
                            .abs()
                            .total_cmp(&(position(b.0) - middle).abs())
                    })
                    .map(|&(x, y)| [round(x), round(y)])
            })
            .collect()
    };
    let (peak, dip) = extremes(&inside);
    Ok(Slice {
        figure: figure.id.clone(),
        trace: t.name.clone(),
        x: axis(&figure.x.label, &figure.x.unit),
        y: axis(&figure.y.label, &figure.y.unit),
        held: inside.len(),
        points: picked,
        peak,
        dip,
    })
}

fn compact_figure(f: &Figure) -> CompactFigure {
    let (from, to) = f.x.view.unwrap_or((f.x.min, f.x.max));
    let marked: Vec<f64> = f
        .marks
        .iter()
        .map(|m| m.x)
        .filter(|x| (from..=to).contains(x))
        .collect();
    CompactFigure {
        id: f.id.clone(),
        title: f.title.clone(),
        x: axis(&f.x.label, &f.x.unit),
        y: axis(&f.y.label, &f.y.unit),
        traces: f
            .traces
            .iter()
            .filter_map(|t| compact_trace(t, f.x.kind, from, to, &marked))
            .collect(),
        marks: f
            .marks
            .iter()
            .map(|m| {
                format!("{} at {} {}", m.label, round(m.x), f.x.unit)
                    .trim_end()
                    .to_owned()
            })
            .collect(),
        heat: f.heat.as_ref().and_then(|h| {
            let (i, &value) = h
                .values
                .iter()
                .enumerate()
                .filter(|(_, v)| v.is_finite())
                .max_by(|a, b| a.1.total_cmp(b.1))?;
            let (row, column) = (i / h.xs.len().max(1), i % h.xs.len().max(1));
            Some(CompactHeat {
                columns: h.xs.len(),
                rows: h.ys.len(),
                unit: h.unit.clone(),
                loudest: [round(h.xs[column]), round(h.ys[row]), round(value)],
            })
        }),
    }
}

fn compact_trace(t: &Trace, kind: AxisKind, from: f64, to: f64, marked: &[f64]) -> Option<CompactTrace> {
    let inside: Vec<(f64, f64)> =
        t.xs.iter()
            .zip(&t.ys)
            .filter(|(x, y)| (from..=to).contains(*x) && y.is_finite())
            .map(|(&x, &y)| (x, y))
            .collect();
    if inside.is_empty() {
        return None;
    }
    let (peak, dip) = extremes(&inside);
    let points = if inside.len() <= KEEP_WHOLE {
        inside.iter().map(|&(x, y)| [round(x), round(y)]).collect()
    } else {
        let mut at: Vec<f64> = match kind {
            AxisKind::Log => third_octaves(from.max(1e-9), to),
            AxisKind::Linear => (0..LINEAR_POINTS)
                .map(|i| from + (to - from) * i as f64 / (LINEAR_POINTS - 1) as f64)
                .collect(),
        };
        at.extend_from_slice(marked);
        at.sort_by(f64::total_cmp);
        at.dedup();
        // Read off the whole trace, so the ends of what is shown fall between two of its points.
        let whole: Vec<(f64, f64)> = t.xs.iter().zip(&t.ys).map(|(&x, &y)| (x, y)).collect();
        at.into_iter()
            .filter_map(|x| Some([round(x), round(interpolate(&whole, x, kind)?)]))
            .filter(|p| p[1].is_finite())
            .collect()
    };
    Some(CompactTrace {
        name: t.name.clone(),
        role: t.role,
        points,
        peak,
        dip,
    })
}

/// The nominal third-octave centres (ISO 266: 20, 25, 31.5, 40 ... 16k, 20k Hz) from `from` to `to`.
fn third_octaves(from: f64, to: f64) -> Vec<f64> {
    const STEPS: [f64; 10] = [1.0, 1.25, 1.6, 2.0, 2.5, 3.15, 4.0, 5.0, 6.3, 8.0];
    (-2..6)
        .flat_map(|decade| STEPS.map(|s| s * 10f64.powi(decade)))
        .filter(|f| (from..=to).contains(f))
        .collect()
}

/// The trace's value at `x`, straight between its two nearest points (along log x on a log axis).
fn interpolate(points: &[(f64, f64)], x: f64, kind: AxisKind) -> Option<f64> {
    let after = points.iter().position(|p| p.0 >= x)?;
    if after == 0 {
        return (points[0].0 == x).then_some(points[0].1);
    }
    let ((x0, y0), (x1, y1)) = (points[after - 1], points[after]);
    let t = match kind {
        AxisKind::Log if x0 > 0.0 => (x / x0).ln() / (x1 / x0).ln(),
        _ => (x - x0) / (x1 - x0),
    };
    Some(y0 + t * (y1 - y0))
}

fn extremes(points: &[(f64, f64)]) -> ([f64; 2], [f64; 2]) {
    let peak = points
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .expect("at least one point");
    let dip = points
        .iter()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("at least one point");
    ([round(peak.0), round(peak.1)], [round(dip.0), round(dip.1)])
}

fn axis(label: &str, unit: &str) -> String {
    if unit.is_empty() {
        label.to_owned()
    } else {
        format!("{label} ({unit})")
    }
}

/// Four significant figures: more than any measurement here is good for, and short to read.
fn round(v: f64) -> f64 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let scale = 10f64.powi(3 - v.abs().log10().floor() as i32);
    (v * scale).round() / scale
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_plot::Axis;

    fn figure(kind: AxisKind) -> Figure {
        let xs: Vec<f64> = (0..800).map(|i| 10.0 * 2200f64.powf(i as f64 / 799.0)).collect();
        let ys: Vec<f64> = xs.iter().map(|f| -(f / 1000.0).log2().abs()).collect();
        let axis = match kind {
            AxisKind::Log => Axis::log("Frequency", "Hz", 10.0, 22000.0).viewing(20.0, 20000.0),
            AxisKind::Linear => Axis::linear("Frequency", "Hz", 10.0, 22000.0),
        };
        Figure {
            id: "magnitude".into(),
            title: "Magnitude".into(),
            x: axis,
            y: Axis::linear("Gain", "dB", -12.0, 0.0),
            traces: vec![Trace::new("A", Role::Plugin, xs, ys)],
            limits: vec![],
            marks: vec![],
            heat: None,
            bars: false,
        }
    }

    #[test]
    fn a_log_axis_is_read_at_third_octaves_with_its_peak() {
        let f = compact_figure(&figure(AxisKind::Log));
        let t = &f.traces[0];
        // 20 Hz to 20 kHz: 31 third octaves, 1 kHz among them reading 0 dB.
        assert_eq!(t.points.len(), 31, "{:?}", t.points);
        let k = t
            .points
            .iter()
            .find(|p| p[0] == 1000.0)
            .expect("1 kHz is a third octave");
        assert!(k[1].abs() < 0.02, "{k:?}");
        assert!(
            (t.peak[0] - 1000.0).abs() < 15.0 && t.peak[1].abs() < 0.02,
            "{:?}",
            t.peak
        );
        assert!(t.dip[0] < 21.0 || t.dip[0] > 19000.0, "{:?}", t.dip);
    }

    #[test]
    fn a_curve_slice_keeps_measured_points_and_says_how_many_it_holds() {
        let full = figure(AxisKind::Log);
        let s = curve(&full, "A", 500.0, 2000.0, 8).unwrap();
        assert_eq!(s.points.len(), 8);
        assert!(s.held > 8);
        assert!(s.points.iter().all(|p| (500.0..=2000.0).contains(&p[0])));
        let originals = &full.traces[0];
        for p in &s.points {
            assert!(
                originals
                    .xs
                    .iter()
                    .zip(&originals.ys)
                    .any(|(x, y)| round(*x) == p[0] && round(*y) == p[1])
            );
        }
        assert!(curve(&full, "B", 500.0, 2000.0, 8).unwrap_err().contains("it has A"));
        assert!(curve(&full, "A", 30000.0, 40000.0, 8).is_err());
    }

    #[test]
    fn rounding_keeps_four_figures() {
        assert_eq!(round(1234.5678), 1235.0);
        assert_eq!(round(-0.012345), -0.01235);
        assert_eq!(round(0.0), 0.0);
    }
}

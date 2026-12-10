//! A figure as an SVG file, for reports, the command line and MCP. Drawn from the same model as the window, in
//! OxiMux's light palette so it reads in a document.

use std::fmt::Write as _;

use crate::{AxisKind, Figure, Role, Scale, thin};

const WIDTH: f64 = 1000.0;
const HEIGHT: f64 = 560.0;
const LEFT: f64 = 64.0;
const RIGHT: f64 = 20.0;
const TOP: f64 = 52.0;
const BOTTOM: f64 = 38.0;

const PAPER: &str = "#ffffff";
const INK: &str = "#1a1d21";
const QUIET: &str = "#5c6570";
const GRID: &str = "#e3e5e8";
const GRID_MINOR: &str = "#f0f1f3";
const PLUGIN: &str = "#1f6fb2";
const REFERENCE: &str = "#8a929c";
const DIFFERENCE: &str = "#2e7d32";
const FAULT: &str = "#b37400";
const PARTS: [&str; 6] = ["#1f6fb2", "#2e7d32", "#8e44ad", "#16867c", "#c2185b", "#8a929c"];

fn colour(role: Role, part: usize) -> (&'static str, f64) {
    match role {
        Role::Plugin => (PLUGIN, 1.0),
        Role::Reference => (REFERENCE, 1.0),
        Role::Input => (INK, 0.35),
        Role::Difference => (DIFFERENCE, 1.0),
        Role::Part => (PARTS[part % PARTS.len()], 1.0),
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `figure` as an SVG document, its x axis over what it shows first (its view, or all of it).
pub fn to_svg(figure: &Figure) -> String {
    let x = figure.x.view_scale();
    let y = figure.y.scale();
    let (w, h) = (WIDTH - LEFT - RIGHT, HEIGHT - TOP - BOTTOM);
    let to_x = |v: f64| LEFT + x.to_unit(v) * w;
    let to_y = |v: f64| TOP + (1.0 - y.to_unit(v).clamp(-0.05, 1.05)) * h;

    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}" font-family="Helvetica, Arial, sans-serif">"#
    );
    let _ = write!(s, r#"<rect width="100%" height="100%" fill="{PAPER}"/>"#);
    let _ = write!(
        s,
        r#"<text x="{LEFT}" y="22" font-size="15" font-weight="600" fill="{INK}">{}</text>"#,
        escape(&figure.title)
    );
    let y_title = if figure.y.unit.is_empty() {
        figure.y.label.clone()
    } else {
        format!("{} ({})", figure.y.label, figure.y.unit)
    };
    let _ = write!(
        s,
        r#"<text x="{LEFT}" y="42" font-size="11" fill="{QUIET}">{}</text>"#,
        escape(&y_title)
    );

    // The legend, right to left from the corner.
    let mut legend_x = WIDTH - RIGHT;
    let mut part = 0;
    let entries: Vec<(String, &str, f64)> = figure
        .traces
        .iter()
        .map(|t| {
            let (c, a) = colour(t.role, part);
            if t.role == Role::Part {
                part += 1;
            }
            (t.name.clone(), c, a)
        })
        .collect();
    for (name, c, a) in entries.iter().rev().take(8) {
        let name = &if name.chars().count() > 32 {
            format!("{}…", name.chars().take(31).collect::<String>())
        } else {
            name.clone()
        };
        let text_width = name.chars().count() as f64 * 6.2;
        legend_x -= text_width;
        let _ = write!(
            s,
            r#"<text x="{legend_x:.1}" y="22" font-size="11" fill="{QUIET}">{}</text>"#,
            escape(name)
        );
        legend_x -= 20.0;
        let _ = write!(
            s,
            r#"<rect x="{legend_x:.1}" y="16" width="14" height="2" fill="{c}" fill-opacity="{a}"/>"#
        );
        legend_x -= 14.0;
    }

    if let Some(heat) = &figure.heat {
        let edge = |values: &[f64], scale: &Scale, i: usize| -> (f64, f64) {
            let here = scale.to_unit(values[i]);
            let prev = if i > 0 {
                scale.to_unit(values[i - 1])
            } else {
                here - (scale.to_unit(values[(i + 1).min(values.len() - 1)]) - here)
            };
            let next = if i + 1 < values.len() {
                scale.to_unit(values[i + 1])
            } else {
                here + (here - prev)
            };
            ((here + prev) / 2.0, (here + next) / 2.0)
        };
        for row in 0..heat.ys.len() {
            let (y0, y1) = edge(&heat.ys, &y, row);
            for column in 0..heat.xs.len() {
                let value = heat.values[row * heat.xs.len() + column];
                if !value.is_finite() {
                    continue;
                }
                let (x0, x1) = edge(&heat.xs, &x, column);
                let t = ((value - heat.min) / (heat.max - heat.min)).clamp(0.0, 1.0);
                let _ = write!(
                    s,
                    r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" fill="{}"/>"#,
                    LEFT + x0 * w,
                    TOP + (1.0 - y1) * h,
                    ((x1 - x0) * w).max(0.5),
                    ((y1 - y0) * h).max(0.5),
                    ramp(t)
                );
            }
        }
    }

    let x_ticks = match figure.x.kind {
        AxisKind::Log => x.ticks(0),
        AxisKind::Linear => x.ticks(8),
    };
    for tick in &x_ticks {
        let px = to_x(tick.value);
        let stroke = if tick.major { GRID } else { GRID_MINOR };
        let _ = write!(
            s,
            r#"<line x1="{px:.1}" y1="{TOP}" x2="{px:.1}" y2="{:.1}" stroke="{stroke}"/>"#,
            TOP + h
        );
        if tick.major {
            let label = match figure.x.kind {
                AxisKind::Linear if !figure.x.unit.is_empty() => format!("{} {}", tick.label, figure.x.unit),
                _ => tick.label.clone(),
            };
            let _ = write!(
                s,
                r#"<text x="{px:.1}" y="{:.1}" font-size="11" fill="{QUIET}" text-anchor="middle">{}</text>"#,
                TOP + h + 18.0,
                escape(&label)
            );
        }
    }
    let y_ticks = match figure.y.kind {
        AxisKind::Log => y.ticks(0),
        AxisKind::Linear => y.ticks(6),
    };
    for tick in y_ticks.iter().filter(|t| t.major) {
        let py = to_y(tick.value);
        let _ = write!(
            s,
            r#"<line x1="{LEFT}" y1="{py:.1}" x2="{:.1}" y2="{py:.1}" stroke="{GRID}"/>"#,
            LEFT + w
        );
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" font-size="11" fill="{QUIET}" text-anchor="end">{}</text>"#,
            LEFT - 8.0,
            py + 4.0,
            escape(&tick.label)
        );
    }

    let _ = write!(
        s,
        r#"<clipPath id="area"><rect x="{LEFT}" y="{TOP}" width="{w}" height="{h}"/></clipPath><g clip-path="url(#area)">"#
    );
    for limit in &figure.limits {
        let _ = write!(
            s,
            r#"<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="{FAULT}" stroke-dasharray="3 4" stroke-opacity="0.8"/>"#,
            to_x(limit.from),
            to_y(limit.y),
            to_x(limit.to),
            to_y(limit.y)
        );
    }

    let mut part = 0;
    let mut order: Vec<usize> = (0..figure.traces.len()).collect();
    order.sort_by_key(|&i| figure.traces[i].role == Role::Plugin);
    let parts: Vec<usize> = figure
        .traces
        .iter()
        .map(|t| {
            let p = part;
            if t.role == Role::Part {
                part += 1;
            }
            p
        })
        .collect();
    for i in order {
        let trace = &figure.traces[i];
        let (c, a) = colour(trace.role, parts[i]);
        if figure.bars {
            let bar = (w / trace.xs.len().max(1) as f64 * 0.5).clamp(2.0, 14.0);
            let base = to_y(y.min());
            for (&bx, &by) in trace.xs.iter().zip(&trace.ys).filter(|(_, v)| v.is_finite()) {
                let top = to_y(by);
                let _ = write!(
                    s,
                    r#"<rect x="{:.1}" y="{top:.1}" width="{bar:.1}" height="{:.1}" fill="{c}" fill-opacity="{a}"/>"#,
                    to_x(bx) - bar / 2.0,
                    (base - top).max(1.0)
                );
            }
            continue;
        }
        let width = if trace.role == Role::Plugin { 2.0 } else { 1.4 };
        let mut d = String::new();
        for (n, col) in thin(&trace.xs, &trace.ys, &x, w.ceil() as usize).iter().enumerate() {
            let px = LEFT + col.x;
            let _ = write!(d, "{}{px:.1} {:.1}", if n == 0 { "M" } else { "L" }, to_y(col.first));
            if col.min != col.max {
                let _ = write!(d, "L{px:.1} {:.1}L{px:.1} {:.1}", to_y(col.min), to_y(col.max));
            }
            let _ = write!(d, "L{px:.1} {:.1}", to_y(col.last));
        }
        let _ = write!(
            s,
            r#"<path d="{d}" fill="none" stroke="{c}" stroke-opacity="{a}" stroke-width="{width}" stroke-linejoin="round"/>"#
        );
    }
    s.push_str("</g>");

    for m in &figure.marks {
        let (px, py) = (to_x(m.x), to_y(m.y));
        if !(LEFT..=LEFT + w).contains(&px) {
            continue;
        }
        let c = if m.fault { FAULT } else { INK };
        let flip = px > LEFT + w * 0.7;
        let (tx, anchor) = if flip { (px - 10.0, "end") } else { (px + 10.0, "start") };
        let _ = write!(
            s,
            r#"<circle cx="{px:.1}" cy="{py:.1}" r="6" fill="{c}" fill-opacity="0.2"/><circle cx="{px:.1}" cy="{py:.1}" r="3.5" fill="{c}"/>"#
        );
        let _ = write!(
            s,
            r#"<text x="{tx:.1}" y="{:.1}" font-size="12" font-weight="600" fill="{c}" text-anchor="{anchor}">{}</text>"#,
            py + 16.0,
            escape(&m.label)
        );
    }

    s.push_str("</svg>");
    s
}

/// White through blue to amber, for heat maps on paper.
fn ramp(t: f64) -> String {
    let stops = [
        (0.0, (255.0, 255.0, 255.0)),
        (0.5, (31.0, 111.0, 178.0)),
        (1.0, (179.0, 116.0, 0.0)),
    ];
    let (a, b) = if t < 0.5 {
        (stops[0], stops[1])
    } else {
        (stops[1], stops[2])
    };
    let f = (t - a.0) / (b.0 - a.0);
    let mix = |p: f64, q: f64| (p + (q - p) * f).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        mix(a.1.0, b.1.0),
        mix(a.1.1, b.1.1),
        mix(a.1.2, b.1.2)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Axis, Figure, Mark, Trace};

    #[test]
    fn a_figure_becomes_a_document_with_its_curve_and_its_fault() {
        let xs: Vec<f64> = (0..5000).map(|i| i as f64 / 1000.0).collect();
        let ys: Vec<f64> = xs.iter().map(|t| -(t * 3.0).sin().abs() * 10.0).collect();
        let figure = Figure {
            id: "gain".into(),
            title: "Gain <test>".into(),
            x: Axis::linear("Time", "s", 0.0, 5.0),
            y: Axis::linear("Gain", "dB", -12.0, 2.0),
            traces: vec![Trace::new("A", Role::Plugin, xs, ys)],
            limits: vec![],
            marks: vec![Mark {
                x: 1.0,
                y: -1.4,
                label: "Release dip 5.7 dB".into(),
                fault: true,
            }],
            heat: None,
            bars: false,
        };
        let svg = to_svg(&figure);
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        assert!(svg.contains("Gain &lt;test&gt;"));
        assert!(svg.contains("Release dip 5.7 dB") && svg.contains(FAULT));
        assert!(
            svg.len() < 200_000,
            "5000 points are thinned, not written out: {} bytes",
            svg.len()
        );
    }
}

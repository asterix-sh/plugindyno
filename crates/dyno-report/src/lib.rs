//! A run's report, as a folder: `report.json` (schema `dyno.report/1`), `compact.json` (`dyno.compact/1`, the
//! findings, numbers and curves cut to the points that matter), `summary.md` with the failures first, and every
//! figure as SVG and PNG. What an agent reads, and what a person opens.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use dyno_analysis::Verdict;
use dyno_measure::{Compact, Measured, compact, short_name};
use serde::{Deserialize, Serialize};

pub const SCHEMA: &str = "dyno.report/1";
pub const COMPACT_SCHEMA: &str = "dyno.compact/1";

/// A report small enough for an agent to read whole (`compact.json`): each measurement's findings, numbers and
/// curves cut to the points that matter. Every point is in `report.json`; `dyno curve` reads any part of it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactReport {
    pub schema: String,
    pub plugin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    pub verdict: Verdict,
    pub summary: String,
    pub measurements: Vec<CompactEntry>,
    /// Where the rest is.
    pub more: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactEntry {
    pub name: String,
    #[serde(flatten)]
    pub measured: Compact,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub schema: String,
    pub tool: Tool,
    pub plugin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// The worst verdict of all its measurements.
    pub verdict: Verdict,
    /// One line: how many failed and the worst of them.
    pub summary: String,
    pub measurements: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// The name a spec gave it, or its title ("Level step") when measured alone.
    pub name: String,
    #[serde(flatten)]
    pub measured: Measured,
    /// Each figure's files, relative to the report's folder.
    #[serde(default)]
    pub pictures: Vec<String>,
}

impl Report {
    pub fn new(plugin: &str, reference: Option<&str>, measurements: Vec<(String, Measured)>) -> Self {
        let verdict = measurements
            .iter()
            .map(|(_, m)| m.verdict)
            .max_by_key(|v| rank(*v))
            .unwrap_or(Verdict::Info);
        let failures: Vec<String> = measurements
            .iter()
            .flat_map(|(name, m)| {
                m.metrics
                    .iter()
                    .filter(|x| x.verdict == Verdict::Fail)
                    .map(move |x| (name, x))
            })
            .map(|(name, x)| {
                format!(
                    "{} {:.2} {} in \"{name}\"{}",
                    x.id,
                    x.value,
                    x.unit,
                    limit_text(x.limit.as_ref())
                )
            })
            .collect();
        let total: usize = measurements
            .iter()
            .map(|(_, m)| m.metrics.iter().filter(|x| x.limit.is_some()).count())
            .sum();
        // A measurement can fail on what it found rather than on a number: a plugin that changes nothing.
        let found = measurements
            .iter()
            .filter(|(_, m)| m.verdict == Verdict::Fail && m.failures() == 0)
            .find_map(|(name, m)| {
                let finding = m.findings.iter().find(|f| f.verdict == Verdict::Fail)?;
                let first = finding.text.split_inclusive(". ").next().unwrap_or(&finding.text);
                Some(format!("\"{name}\" failed: {}", first.trim_end()))
            });
        let summary = match (failures.first(), found) {
            (None, None) => format!("{total} judged, none failed"),
            (None, Some(found)) => format!("{total} judged, none failed, but {found}"),
            (Some(first), _) => format!("{} of {total} failed: {first}", failures.len()),
        };

        Self {
            schema: SCHEMA.into(),
            tool: Tool {
                name: "Plugin Dyno".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            plugin: plugin.into(),
            reference: reference.map(Into::into),
            verdict,
            summary,
            measurements: measurements
                .into_iter()
                .map(|(name, measured)| Entry {
                    name,
                    measured,
                    pictures: vec![],
                })
                .collect(),
        }
    }

    pub fn compact(&self) -> CompactReport {
        CompactReport {
            schema: COMPACT_SCHEMA.into(),
            plugin: self.plugin.clone(),
            reference: self.reference.clone(),
            verdict: self.verdict,
            summary: self.summary.clone(),
            measurements: self
                .measurements
                .iter()
                .map(|e| CompactEntry {
                    name: e.name.clone(),
                    measured: compact(&e.measured),
                })
                .collect(),
            more: "every point of every trace is in report.json beside this; `dyno curve <this folder> <measurement> \
                   <figure> <trace>` (or MCP's curve) gives any part of one at the resolution asked for"
                .into(),
        }
    }

    /// Writes the report into `dir`, made if it is not there, and returns the files written.
    pub fn write(&mut self, dir: &Path) -> std::io::Result<Vec<PathBuf>> {
        std::fs::create_dir_all(dir)?;
        let mut written = Vec::new();

        for entry in &mut self.measurements {
            entry.pictures.clear();
            for figure in &entry.measured.figures {
                let stem = format!("{}.{}", slug(&entry.name), figure.id);
                let svg = dyno_plot::to_svg(figure);
                let svg_path = dir.join(format!("{stem}.svg"));
                std::fs::write(&svg_path, &svg)?;
                written.push(svg_path);
                entry.pictures.push(format!("{stem}.svg"));

                if let Some(png) = png(&svg) {
                    let png_path = dir.join(format!("{stem}.png"));
                    std::fs::write(&png_path, png)?;
                    written.push(png_path);
                    entry.pictures.push(format!("{stem}.png"));
                }
            }
        }

        let json = dir.join("report.json");
        std::fs::write(&json, serde_json::to_string_pretty(self).expect("a report serialises"))?;
        written.push(json);

        let compact = dir.join("compact.json");
        std::fs::write(
            &compact,
            serde_json::to_string(&self.compact()).expect("a compact report serialises"),
        )?;
        written.push(compact);

        let summary = dir.join("summary.md");
        std::fs::write(&summary, self.markdown())?;
        written.push(summary);
        Ok(written)
    }

    /// The report for a person: the verdict, the failures with their pictures, then every number.
    pub fn markdown(&self) -> String {
        let mut s = String::new();
        // The plugins by their own names, as measuring them found; the ids they were loaded by below.
        let first = self.measurements.first().map(|e| &e.measured);
        let name = first.map_or_else(|| short_name(&self.plugin), |m| m.plugin.clone());
        let _ = writeln!(s, "# {name}\n\n`{}`", self.plugin);
        if let Some(reference) = &self.reference {
            let theirs = first
                .and_then(|m| m.reference.clone())
                .unwrap_or_else(|| short_name(reference));
            let _ = writeln!(s, "\nBeside {theirs} (`{reference}`).");
        }
        let _ = writeln!(s, "\n**{}**: {}\n", verdict_word(self.verdict), self.summary);

        for entry in &self.measurements {
            let m = &entry.measured;
            let _ = writeln!(s, "## {} ({})\n", entry.name, verdict_word(m.verdict));
            for finding in &m.findings {
                let _ = writeln!(s, "- {}", finding.text);
            }
            if !m.findings.is_empty() {
                s.push('\n');
            }
            for picture in entry.pictures.iter().filter(|p| p.ends_with(".png")) {
                let _ = writeln!(s, "![{}]({picture})\n", entry.name);
            }
            let mut metrics: Vec<_> = m.metrics.iter().collect();
            metrics.sort_by_key(|x| rank(x.verdict));
            metrics.reverse();
            let _ = writeln!(
                s,
                "| | Value | {} Limit | |",
                if m.reference.is_some() { "Reference |" } else { "" }
            );
            let _ = writeln!(
                s,
                "| --- | --- | {}--- | --- |",
                if m.reference.is_some() { "--- | " } else { "" }
            );
            for x in metrics {
                let reference = match (m.reference.is_some(), x.reference) {
                    (false, _) => String::new(),
                    (true, Some(r)) => format!("{r:.2} {} | ", x.unit),
                    (true, None) => " | ".into(),
                };
                let _ = writeln!(
                    s,
                    "| {} | {:.2} {} | {reference}{} | {} |",
                    x.name,
                    x.value,
                    x.unit,
                    limit_text(x.limit.as_ref()).trim_start_matches(", limit "),
                    verdict_word(x.verdict)
                );
            }
            s.push('\n');
        }
        s
    }
}

fn rank(v: Verdict) -> u8 {
    match v {
        Verdict::Info => 0,
        Verdict::Pass => 1,
        Verdict::Near => 2,
        Verdict::Fail => 3,
    }
}

fn verdict_word(v: Verdict) -> &'static str {
    match v {
        Verdict::Fail => "fail",
        Verdict::Near => "near",
        Verdict::Pass => "pass",
        Verdict::Info => "measured",
    }
}

fn limit_text(limit: Option<&dyno_analysis::Limit>) -> String {
    match limit.map(|l| (l.min, l.max)) {
        Some((Some(lo), Some(hi))) => format!(", limit {lo} to {hi}"),
        Some((None, Some(hi))) => format!(", limit {hi}"),
        Some((Some(lo), None)) => format!(", limit at least {lo}"),
        _ => String::new(),
    }
}

fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
}

/// An SVG drawn as a PNG at twice its size, with the system's fonts.
pub fn png(svg: &str) -> Option<Vec<u8>> {
    use resvg::usvg::{FontdbResolver, Options, Resolvers, Tree};

    static FONTS: OnceLock<FontdbResolver> = OnceLock::new();
    let fonts = FONTS.get_or_init(FontdbResolver::system);
    let resolvers = Resolvers {
        font: fonts,
        ..Default::default()
    };
    let tree = Tree::from_str(svg, &Options::default(), &resolvers).ok()?;
    let size = tree.size().to_int_size().scale_by(2.0)?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(2.0, 2.0),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_file_names() {
        assert_eq!(slug("Fast attack, slow release"), "fast-attack-slow-release");
    }

    #[test]
    fn a_report_with_silence_and_an_unworkable_number_reads_back() {
        use dyno_analysis::Metric;
        use dyno_plot::{Axis, Figure, LimitLine, Mark, Role, Trace};
        let figure = Figure {
            id: "gain".into(),
            title: "Gain".into(),
            x: Axis::linear("Time", "s", 0.0, 1.0),
            y: Axis::linear("Gain", "dB", -20.0, 0.0),
            traces: vec![Trace::new(
                "A",
                Role::Plugin,
                vec![0.0, 0.5],
                vec![f64::NEG_INFINITY, -6.0],
            )],
            limits: vec![LimitLine {
                y: f64::NAN,
                from: 0.0,
                to: 1.0,
            }],
            marks: vec![Mark {
                x: 0.5,
                y: f64::NAN,
                label: "X".into(),
                fault: true,
            }],
            heat: None,
            bars: false,
        };
        let metrics = vec![Metric::new("x", "X", f64::NAN, "dB", "")];
        let measured = Measured::new(
            "A",
            &dyno_measure::Request::Step(Default::default()),
            48000.0,
            metrics,
            vec![figure],
        );
        let report = Report::new("A", None, vec![("step".into(), measured)]);
        let read: Report = serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        let m = &read.measurements[0].measured;
        assert!(m.figures[0].traces[0].ys[0].is_nan() && m.figures[0].traces[0].ys[1] == -6.0);
        assert!(m.metrics[0].value.is_nan());
        assert!(m.figures[0].marks[0].y.is_nan() && m.figures[0].limits[0].y.is_nan());
    }

    #[test]
    fn an_svg_becomes_a_png() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;
        let png = png(svg).expect("draws");
        assert_eq!(&png[1..4], b"PNG");
    }
}

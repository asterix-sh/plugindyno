//! `dyno measure` and `dyno run`: measurements on plugins, written up as a report folder.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use dyno_analysis::{Limits, Verdict};
use dyno_host::{Error, Plugin, Processor, Series};
use dyno_measure::{Against, Measured, Request, compare, measure, null_pair, short_name};
use dyno_report::Report;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{FAILED, Found, Problem, UNMEASURED};

/// How a plugin is loaded and prepared for measuring.
pub struct Setup<'a> {
    pub rate: f64,
    pub block: usize,
    pub realtime: bool,
    /// Told each stage of a measurement as it starts.
    pub stage: &'a dyn Fn(&str),
}

/// Loads `plugin`, or several written `a + b + c` in a row, each in its own helper. A parameter is set, from its
/// own text, on the plugin in the row that has it. Then it is prepared and any silence after preparing waited out;
/// still silent, it is unmeasurable: most often a licensed plugin that is not signed in.
pub fn open(
    helper: &Path,
    plugin: &str,
    sets: &BTreeMap<String, String>,
    setup: &Setup,
) -> Result<Series<Box<dyn Processor + Send>>, Problem> {
    let mut plugins: Vec<Option<Plugin>> = Vec::new();
    let mut chain: Vec<Box<dyn Processor + Send>> = Vec::new();
    for one in plugin.split(" + ").map(str::trim) {
        match one.strip_prefix("hw:") {
            Some(interface) => {
                chain.push(Box::new(hardware(interface)?));
                plugins.push(None);
            }
            None => plugins.push(Some(Plugin::load(helper, one, setup.rate, setup.block)?)),
        }
    }
    'sets: for (name, text) in sets {
        for one in plugins.iter_mut().flatten() {
            match one.set_text(name, text) {
                Ok(_) => continue 'sets,
                // Not this plugin's: the next in the row may have it.
                Err(Error::Refused(why)) if why.starts_with("no parameter called ") => {}
                // Its own, and a value it does not take: said in the plugin's own words.
                Err(Error::Refused(why)) => return Err(Problem::usage(format!("{name}={text}: {why}"))),
                Err(e) => return Err(e.into()),
            }
        }
        return Err(Problem::usage(format!("no plugin in {plugin} has a parameter {name}")));
    }
    // Back into the order they were written, plugins and interfaces alike.
    let mut interfaces = chain.into_iter();
    let mut chain = Series(Vec::new());
    for slot in plugins {
        chain.0.push(match slot {
            Some(p) => Box::new(p) as Box<dyn Processor + Send>,
            None => interfaces.next().expect("one interface for each gap"),
        });
    }
    Processor::prepare(&mut chain, setup.rate, setup.block, 2, setup.realtime)?;
    if chain.warm_up()?.is_none() {
        return Err(Problem {
            code: UNMEASURED,
            kind: "silent",
            message: format!("{plugin} stays silent: is it signed in, bypassed, or an instrument?"),
        });
    }
    Ok(chain)
}

/// An audio interface as `Name`, or `Name:out=3,4:in=3,4` to choose its channels, counted from 1.
fn hardware(spec: &str) -> Result<dyno_hardware::Hardware<dyno_hardware::Interface>, Problem> {
    let mut parts = spec.split(':');
    let name = parts.next().unwrap_or_default();
    let (mut outputs, mut inputs) = ([0, 1], [0, 1]);
    for part in parts {
        let (which, list) = part
            .split_once('=')
            .ok_or_else(|| Problem::usage(format!("{part}: write out=1,2 or in=1,2")))?;
        let pair: Vec<usize> = list.split(',').filter_map(|c| c.trim().parse::<usize>().ok()).collect();
        let [a, b] = pair[..] else {
            return Err(Problem::usage(format!("{part}: two channels, as 1,2")));
        };
        let chosen = [a.saturating_sub(1), b.saturating_sub(1)];
        match which {
            "out" => outputs = chosen,
            "in" => inputs = chosen,
            _ => return Err(Problem::usage(format!("{part}: write out=1,2 or in=1,2"))),
        }
    }
    let unmeasured = |message: String| Problem {
        code: UNMEASURED,
        kind: "hardware",
        message,
    };
    let interface = dyno_hardware::Interface::open(name, outputs, inputs).map_err(unmeasured)?;
    dyno_hardware::Hardware::new(interface).map_err(unmeasured)
}

/// What to call plugins in a row: each by its own name.
pub fn chain_name(plugin: &str) -> String {
    plugin
        .split(" + ")
        .map(|p| short_name(p.trim()))
        .collect::<Vec<_>>()
        .join(" + ")
}

/// A request from a kind's name and settings, given as JSON or as a spec's table.
pub fn request(kind: &str, settings: Value) -> Result<Request, Problem> {
    let mut object = match settings {
        Value::Object(map) => map,
        Value::Null => Default::default(),
        other => return Err(Problem::usage(format!("settings must be an object, not {other}"))),
    };
    object.insert("kind".into(), json!(kind));
    let request: Request =
        serde_json::from_value(Value::Object(object)).map_err(|e| Problem::usage(format!("{kind}: {e}")))?;
    request.check().map_err(|e| Problem::usage(format!("{kind}: {e}")))?;
    Ok(request)
}

/// Measures one plugin, and the reference beside it when there is one, telling `setup.stage` each stage as it starts.
/// A plugin that changes nothing fails unless `passthrough` says that is what it should do.
#[allow(clippy::too_many_arguments)]
pub fn one(
    helper: &Path,
    plugin: &str,
    reference: Option<&str>,
    sets: &BTreeMap<String, String>,
    request: &Request,
    limits: &Limits,
    passthrough: bool,
    setup: &Setup,
) -> Result<Measured, Problem> {
    let stage = setup.stage;
    stage(&format!("loading {}", chain_name(plugin)));
    let mut loaded = open(helper, plugin, sets, setup)?;
    if let Request::Null(null) = request
        && null.against == Against::Reference
    {
        let reference = reference.ok_or_else(|| Problem::usage("a null against the reference needs --ref"))?;
        stage(&format!("loading {}", chain_name(reference)));
        let mut theirs = open(helper, reference, &BTreeMap::new(), setup)?;
        stage("taking one from the other");
        let (ours, their_name) = (loaded.name(), theirs.name());
        return Ok(null_pair(
            &mut loaded,
            &ours,
            &mut theirs,
            &their_name,
            null,
            setup.rate,
            limits,
        )?);
    }
    stage(&format!("measuring {}", chain_name(plugin)));
    let name = loaded.name();
    let measured = measure(&mut loaded, &name, request, setup.rate, limits)?;
    let mut measured = match reference {
        Some(reference) => {
            stage(&format!("loading and measuring {}", chain_name(reference)));
            let mut theirs = open(helper, reference, &BTreeMap::new(), setup)?;
            let name = theirs.name();
            compare(measured, &measure(&mut theirs, &name, request, setup.rate, limits)?)
        }
        None => measured,
    };
    if !passthrough {
        measured.fail_if_unchanged();
    }
    Ok(measured)
}

/// Writes the report and says what it found.
pub fn finish(mut report: Report, out: Option<PathBuf>) -> Result<Found, Problem> {
    let dir = out.unwrap_or_else(|| {
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        PathBuf::from("reports").join(format!("{}-{seconds}", slug(&report.plugin)))
    });
    report.write(&dir).map_err(|e| Problem {
        code: UNMEASURED,
        kind: "write",
        message: format!("{}: {e}", dir.display()),
    })?;

    let mut text = vec![format!("{}: {}", verdict_word(report.verdict), report.summary)];
    for entry in &report.measurements {
        text.push(format!("  {} ({})", entry.name, verdict_word(entry.measured.verdict)));
        text.extend(entry.measured.findings.iter().map(|f| format!("    {}", f.text)));
        text.push(String::new());
        let mut metrics: Vec<_> = entry.measured.metrics.iter().collect();
        metrics.sort_by_key(|m| m.verdict != Verdict::Fail);
        for m in metrics {
            let mark = match m.verdict {
                Verdict::Fail => "FAIL",
                Verdict::Near => "near",
                Verdict::Pass => "pass",
                Verdict::Info => "    ",
            };
            let reference = m.reference.map(|r| format!("  (reference {r:.2})")).unwrap_or_default();
            text.push(format!(
                "    {mark} {:<30} {:>10.2} {}{reference}",
                m.name, m.value, m.unit
            ));
        }
    }
    text.push(format!("  report: {}", dir.join("summary.md").display()));

    let code = if report.verdict == Verdict::Fail { FAILED } else { 0 };
    let mut json = serde_json::to_value(&report).expect("a report serialises");
    json["ok"] = json!(true);
    json["dir"] = json!(dir.display().to_string());
    // In its own order, findings before figures, and on one line: it is for reading whole.
    #[derive(serde::Serialize)]
    struct Written<'a> {
        ok: bool,
        dir: String,
        #[serde(flatten)]
        report: &'a dyno_report::CompactReport,
    }
    let compact = serde_json::to_string(&Written {
        ok: true,
        dir: dir.display().to_string(),
        report: &report.compact(),
    })
    .expect("a compact report serialises");
    Ok(Found {
        json,
        compact: Some(compact),
        text,
        code,
    })
}

/// One trace of a report's figure between two x values (the figure's view when not given), as at most `points` of
/// its measured points.
pub fn curve(
    dir: &Path,
    measurement: &str,
    figure: &str,
    trace: &str,
    (from, to): (Option<f64>, Option<f64>),
    points: usize,
) -> Result<dyno_measure::Slice, Problem> {
    let path = dir.join("report.json");
    let text = std::fs::read_to_string(&path).map_err(|e| Problem::usage(format!("{}: {e}", path.display())))?;
    let report: Report = serde_json::from_str(&text).map_err(|e| Problem::usage(format!("{}: {e}", path.display())))?;
    let names = |list: Vec<&str>| list.join(", ");
    let entry = report
        .measurements
        .iter()
        .find(|e| e.name == measurement || e.measured.kind == measurement)
        .ok_or_else(|| {
            Problem::usage(format!(
                "no measurement \"{measurement}\" in {}: it has {}",
                dir.display(),
                names(report.measurements.iter().map(|e| e.name.as_str()).collect())
            ))
        })?;
    let found = entry.measured.figures.iter().find(|f| f.id == figure).ok_or_else(|| {
        Problem::usage(format!(
            "no figure \"{figure}\" in {measurement}: it has {}",
            names(entry.measured.figures.iter().map(|f| f.id.as_str()).collect())
        ))
    })?;
    let (view_from, view_to) = found.x.view.unwrap_or((found.x.min, found.x.max));
    dyno_measure::curve(found, trace, from.unwrap_or(view_from), to.unwrap_or(view_to), points).map_err(Problem::usage)
}

/// A spec: what to measure on one plugin, with which settings and limits. It lives in the plugin's own repository.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub plugin: String,
    pub reference: Option<String>,
    #[serde(default = "default_rate")]
    pub rate: f64,
    #[serde(default = "default_block")]
    pub block: usize,
    /// Parameters set for every measurement, by name, from the plugin's own text.
    #[serde(default)]
    pub set: BTreeMap<String, String>,
    pub measure: Vec<SpecMeasure>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecMeasure {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub settings: Option<toml::Value>,
    /// Parameters for this measurement, on top of the spec's own.
    #[serde(default)]
    pub set: BTreeMap<String, String>,
    #[serde(default)]
    pub limits: Limits,
    /// The plugin should change nothing at these settings (a utility at unity, a bypass under test), so an output
    /// that is its input bit for bit does not fail.
    #[serde(default)]
    pub passthrough: bool,
}

fn default_rate() -> f64 {
    48000.0
}

fn default_block() -> usize {
    512
}

pub fn run(helper: &Path, spec_path: &Path, only: &[String], out: Option<PathBuf>) -> Result<Found, Problem> {
    let text =
        std::fs::read_to_string(spec_path).map_err(|e| Problem::usage(format!("{}: {e}", spec_path.display())))?;
    let mut spec: Spec = toml::from_str(&text).map_err(|e| Problem::usage(format!("{}: {e}", spec_path.display())))?;
    spec.plugin = beside(spec_path, &spec.plugin);
    spec.reference = spec.reference.map(|r| beside(spec_path, &r));
    let setup = Setup {
        rate: spec.rate,
        block: spec.block,
        realtime: false,
        stage: &|_| {},
    };

    let mut results = Vec::new();
    for m in spec
        .measure
        .iter()
        .filter(|m| only.is_empty() || only.contains(&m.name))
    {
        let settings = match &m.settings {
            Some(t) => serde_json::to_value(t).map_err(|e| Problem::usage(format!("{}: {e}", m.name)))?,
            None => Value::Null,
        };
        let request = request(&m.kind, settings)?;
        let mut sets = spec.set.clone();
        sets.extend(m.set.clone());
        let measured = one(
            helper,
            &spec.plugin,
            spec.reference.as_deref(),
            &sets,
            &request,
            &m.limits,
            m.passthrough,
            &setup,
        )?;
        results.push((m.name.clone(), measured));
    }
    if results.is_empty() {
        return Err(Problem::usage(
            "nothing to measure: no measurement in the spec has that name",
        ));
    }

    finish(Report::new(&spec.plugin, spec.reference.as_deref(), results), out)
}

/// A spec kept in a plugin's own repository names its build by a path from where the spec is: each plugin in a row
/// given as a relative path to a bundle is read from the spec's folder. Names and absolute paths are left alone.
fn beside(spec_path: &Path, plugins: &str) -> String {
    let folder = spec_path.parent().unwrap_or(Path::new(""));
    plugins
        .split(" + ")
        .map(|one| {
            let one = one.trim();
            let path = Path::new(one);
            let bundle = one.ends_with(".vst3") || one.ends_with(".component");
            if bundle && path.is_relative() && !one.contains(':') {
                let joined = folder.join(path);
                std::path::absolute(&joined).unwrap_or(joined).display().to_string()
            } else {
                one.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

pub fn verdict_word(v: Verdict) -> &'static str {
    match v {
        Verdict::Fail => "FAIL",
        Verdict::Near => "near",
        Verdict::Pass => "pass",
        Verdict::Info => "measured",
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

#[cfg(test)]
mod tests {
    use super::beside;
    use std::path::Path;

    #[test]
    fn a_bundle_named_from_a_spec_is_found_beside_the_spec() {
        let spec = Path::new("/plugins/gain/dyno.toml");
        assert_eq!(beside(spec, "build/Gain.vst3"), "/plugins/gain/build/Gain.vst3");
        assert_eq!(beside(spec, "/abs/Gain.vst3"), "/abs/Gain.vst3");
        assert_eq!(beside(spec, "vst3:DynoComp"), "vst3:DynoComp");
        assert_eq!(
            beside(spec, "au:Reference + build/Gain.vst3"),
            "au:Reference + /plugins/gain/build/Gain.vst3"
        );
        let here = beside(Path::new("dyno.toml"), "build/Gain.vst3");
        assert!(
            Path::new(&here).is_absolute() && here.ends_with("build/Gain.vst3"),
            "{here}"
        );
    }
}

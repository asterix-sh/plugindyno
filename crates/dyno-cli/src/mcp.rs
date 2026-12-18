//! `dyno mcp`: Plugin Dyno over the Model Context Protocol, on stdio. Each tool runs the same measurements as the
//! command line and the window, and gives back what it found in sentences, the compact JSON (every number, each
//! curve cut to the points that matter) and the figures as pictures, so an agent sees what a person would without
//! reading every point; `curve` reads any part of the rest.

use std::collections::BTreeMap;
use std::path::PathBuf;

use base64::Engine as _;
use dyno_analysis::Limits;
use dyno_measure::Measured;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, ProgressNotificationParam, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;
use serde_json::Value;

use crate::Problem;
use crate::measure::{self, Setup, verdict_word};

#[derive(Clone)]
pub struct Dyno {
    helper: PathBuf,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ListParams {
    /// Only this format: "vst3" or "au".
    format: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct PluginParams {
    /// vst3:<name or path>, a path to a .vst3, au:<name> or au:<type,subtype,manufacturer>.
    plugin: String,
}

#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Pictures {
    None,
    #[default]
    First,
    All,
}

/// How much of a measurement comes back as JSON.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Detail {
    /// Findings, every number, and each curve cut to the points that matter: a few KB.
    #[default]
    Compact,
    /// Every point of every trace: hundreds of KB for a response.
    Full,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct MeasureParams {
    /// What to measure: step, curve, timing, response, harmonics, aliasing, scope, decay, latency, null, speed or
    /// behaviour.
    kind: String,
    plugin: String,
    /// A reference plugin measured the same way and laid over.
    reference: Option<String>,
    /// The measurement's settings, all optional: for a step, {"frequency": 1000, "low_db": -30, "high_db": -6}.
    settings: Option<Value>,
    /// Parameters by name, set from the plugin's own text for a value: {"Ratio": "8:1"}.
    #[serde(default)]
    set: BTreeMap<String, String>,
    /// Limits by metric id: {"release.undershoot_db": {"max": 1.0, "why": "..."}}.
    limits: Option<Value>,
    /// Which figures come back as pictures: none, first (the default) or all.
    #[serde(default)]
    pictures: Pictures,
    /// compact (the default) or full.
    #[serde(default)]
    detail: Detail,
    /// Where to write the report (default: reports/<plugin>-<time>).
    out: Option<String>,
    /// The plugin should change nothing (a bypass or a utility at unity): a bit-exact output passes.
    #[serde(default)]
    passthrough: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct SpecParams {
    /// A spec file: the plugin, its reference, and each measurement with its settings and limits.
    path: String,
    /// Only the measurements with these names.
    #[serde(default)]
    only: Vec<String>,
    /// Where to write the report (default: reports/<plugin>-<time>).
    out: Option<String>,
    /// compact (the default) or full.
    #[serde(default)]
    detail: Detail,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ReportParams {
    /// A report folder written by measure or run_spec.
    dir: String,
    /// compact (the default) or full.
    #[serde(default)]
    detail: Detail,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CurveParams {
    /// A report folder written by measure or run_spec.
    dir: String,
    /// The measurement, by its name in the report: a spec's name for it, or its title for measure ("Level step").
    /// Its kind ("step") finds it too.
    measurement: String,
    /// The figure's id, as the compact JSON lists them: magnitude, gain, spectrum.
    figure: String,
    /// The trace's name, as the compact JSON lists them.
    trace: String,
    /// Where to start and end on the figure's x axis (default: what the figure shows).
    from: Option<f64>,
    to: Option<f64>,
    /// At most this many points (default 64).
    points: Option<usize>,
}

fn failed(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message)])
}

fn png(svg: &str) -> Option<ContentBlock> {
    let bytes = dyno_report::png(svg)?;
    Some(ContentBlock::image(
        base64::engine::general_purpose::STANDARD.encode(bytes),
        "image/png",
    ))
}

/// A measurement as an agent reads it: what it found in sentences, worst first, then the measurement as JSON
/// (compact unless asked for in full), then its pictures.
fn answer(measured: &Measured, dir: &std::path::Path, pictures: Pictures, detail: Detail) -> CallToolResult {
    let mut line = format!("{} ({}):", measured.title, verdict_word(measured.verdict));
    for finding in &measured.findings {
        line.push_str("\n- ");
        line.push_str(&finding.text);
        if let Some(id) = &finding.metric {
            line.push_str(&format!(" [{id}]"));
        }
    }
    line.push_str(&format!("\nReport: {}", dir.display()));
    let json = match detail {
        Detail::Compact => serde_json::to_string(&dyno_measure::compact(measured)),
        Detail::Full => serde_json::to_string(measured),
    };
    let mut content = vec![
        ContentBlock::text(line),
        ContentBlock::text(json.expect("a measurement serialises")),
    ];
    let shown = match pictures {
        Pictures::None => 0,
        Pictures::First => 1,
        Pictures::All => measured.figures.len(),
    };
    content.extend(
        measured
            .figures
            .iter()
            .take(shown)
            .filter_map(|f| png(&dyno_plot::to_svg(f))),
    );
    CallToolResult::success(content)
}

/// Runs blocking work (loading plugins, rendering) off the server's threads.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, ErrorData> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))
}

#[tool_router]
impl Dyno {
    #[tool(
        description = "List the audio plugins installed on this machine (VST3 and Audio Unit), without loading any."
    )]
    async fn list_plugins(&self, Parameters(p): Parameters<ListParams>) -> Result<CallToolResult, ErrorData> {
        if let Err(problem) = crate::check_format(p.format.as_deref()) {
            return Ok(failed(problem.message));
        }
        let helper = self.helper.clone();
        let listed = blocking(move || dyno_host::list(&helper, p.format.as_deref())).await?;
        Ok(match listed {
            Ok(list) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string(&list).expect("serialises"),
            )]),
            Err(e) => failed(e.to_string()),
        })
    }

    #[tool(
        description = "Load a plugin and describe it: buses, reported latency and every parameter with its current text."
    )]
    async fn describe_plugin(&self, Parameters(p): Parameters<PluginParams>) -> Result<CallToolResult, ErrorData> {
        let helper = self.helper.clone();
        let described = blocking(move || -> Result<Value, String> {
            let mut plugin = dyno_host::Plugin::load(&helper, &p.plugin, 48000.0, 512).map_err(|e| e.to_string())?;
            let (info, parameters) = plugin.describe().map_err(|e| e.to_string())?;
            Ok(serde_json::json!({ "plugin": info, "parameters": parameters }))
        })
        .await?;
        Ok(match described {
            Ok(v) => CallToolResult::success(vec![ContentBlock::text(v.to_string())]),
            Err(e) => failed(e),
        })
    }

    #[tool(
        description = "Measure what a plugin does to sound. Kinds: step (a level step's attack, release, overshoot and dip), curve (static curve: threshold, ratio, knee), timing (attack and release across step sizes), response (magnitude, phase, group delay), harmonics (THD, each harmonic), aliasing, scope (waves and transfer curve), decay (reverb tails), latency (measured against reported), null (residue against dry or itself), speed (time per block) and behaviour (how it behaves as a host drives it: settings from the first sample, a stop, a press saved on, parameters thrown about, full-scale corners, 44.1 against 192 kHz, the host's bypass, block sizes with automation). Every number comes with its verdict against its limit (fail, near, pass, or info with no limit). Writes a report folder and returns what it found as sentences, worst first, each ending in its metric id in brackets, then the measurement as compact JSON (every number with its limit and verdict, each curve cut to the points that matter, with its peak and dip; detail: full for every point), then its figures as pictures. Use curve to look closer at any part."
    )]
    async fn measure(
        &self,
        Parameters(p): Parameters<MeasureParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let helper = self.helper.clone();
        // Each stage the measurement starts goes to the client as progress, when it asked for progress.
        let (sender, mut stages) = tokio::sync::mpsc::unbounded_channel::<String>();
        let (token, peer) = (context.meta.get_progress_token(), context.peer.clone());
        let forward = tokio::spawn(async move {
            let mut done = 0.0;
            while let Some(message) = stages.recv().await {
                done += 1.0;
                if let Some(token) = &token {
                    let _ = peer
                        .notify_progress(ProgressNotificationParam::new(token.clone(), done).with_message(message))
                        .await;
                }
            }
        });
        let (detail, pictures) = (p.detail, p.pictures);
        let result = blocking(move || -> Result<(Measured, PathBuf), Problem> {
            let stage = move |s: &str| {
                let _ = sender.send(s.to_owned());
            };
            let request = measure::request(&p.kind, p.settings.unwrap_or(Value::Null))?;
            let limits: Limits = match p.limits {
                Some(v) => serde_json::from_value(v).map_err(|e| Problem::usage(format!("limits: {e}")))?,
                None => Limits::new(),
            };
            let setup = Setup {
                rate: 48000.0,
                block: 512,
                realtime: false,
                stage: &stage,
            };
            let measured = measure::one(
                &helper,
                &p.plugin,
                p.reference.as_deref(),
                &p.set,
                &request,
                &limits,
                p.passthrough,
                &setup,
            )?;
            // Written, as dyno measure writes it and names it, so curve can read any part of it after.
            let report = dyno_report::Report::new(
                &p.plugin,
                p.reference.as_deref(),
                vec![(request.title().to_owned(), measured.clone())],
            );
            let found = measure::finish(report, p.out.map(PathBuf::from))?;
            let dir = PathBuf::from(found.json["dir"].as_str().unwrap_or_default());
            Ok((measured, dir))
        })
        .await?;
        let _ = forward.await;
        Ok(match result {
            Ok((measured, dir)) => answer(&measured, &dir, pictures, detail),
            Err(problem) => failed(format!("{}: {}", problem.kind, problem.message)),
        })
    }

    #[tool(
        description = "Run every measurement a spec file names, with its settings and limits, and write a report folder (report.json, compact.json, summary.md, every figure as SVG and PNG). Returns the report as compact JSON (detail: full for every point) and the pictures of anything that failed."
    )]
    async fn run_spec(&self, Parameters(p): Parameters<SpecParams>) -> Result<CallToolResult, ErrorData> {
        let helper = self.helper.clone();
        let result = blocking(move || {
            measure::run(
                &helper,
                std::path::Path::new(&p.path),
                &p.only,
                p.out.map(PathBuf::from),
            )
        })
        .await?;
        Ok(match result {
            Ok(found) => {
                let dir = found.json["dir"].as_str().unwrap_or_default().to_owned();
                report_content(&PathBuf::from(dir), p.detail)
            }
            Err(problem) => failed(format!("{}: {}", problem.kind, problem.message)),
        })
    }

    #[tool(
        description = "Read a report folder written by measure or run_spec: as compact JSON (detail: full for every point), and the pictures of anything that failed."
    )]
    async fn read_report(&self, Parameters(p): Parameters<ReportParams>) -> Result<CallToolResult, ErrorData> {
        Ok(report_content(&PathBuf::from(p.dir), p.detail))
    }

    #[tool(
        description = "One curve from a report, between two x values, at the resolution asked for: the measured points (never interpolated), how many the curve holds there, and its peak and dip. For a closer look than the compact JSON's points, without loading every point."
    )]
    async fn curve(&self, Parameters(p): Parameters<CurveParams>) -> Result<CallToolResult, ErrorData> {
        let slice = measure::curve(
            std::path::Path::new(&p.dir),
            &p.measurement,
            &p.figure,
            &p.trace,
            (p.from, p.to),
            p.points.unwrap_or(64),
        );
        Ok(match slice {
            Ok(slice) => CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string(&slice).expect("a slice serialises"),
            )]),
            Err(problem) => failed(problem.message),
        })
    }
}

#[tool_handler]
impl ServerHandler for Dyno {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("plugin-dyno", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Plugin Dyno measures what an audio plugin does to sound. Find plugins with list_plugins, then call \
                 measure with a kind and a plugin (and a reference to compare with). The answer starts with what it \
                 found, worst first; then comes compact JSON, every number with its verdict against its limit and each \
                 curve cut to the points that matter; call curve on the report folder it names to look closer. Pass limits to hold a plugin to \
                 its own spec. A plugin that is silent, crashes or hangs comes back as an error, never as a pass.",
            )
    }
}

/// A report as JSON (compact unless asked for in full), then the PNG of each figure in a measurement that failed.
fn report_content(dir: &std::path::Path, detail: Detail) -> CallToolResult {
    let report = match std::fs::read_to_string(dir.join("report.json"))
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str::<dyno_report::Report>(&text).map_err(|e| e.to_string()))
    {
        Ok(report) => report,
        Err(e) => return failed(format!("{}: {e}", dir.display())),
    };
    let json = match detail {
        Detail::Compact => serde_json::to_string(&report.compact()),
        Detail::Full => serde_json::to_string(&report),
    };
    let mut content = vec![ContentBlock::text(format!(
        "Report in {}\n\n{}",
        dir.display(),
        json.expect("a report serialises")
    ))];
    for entry in report
        .measurements
        .iter()
        .filter(|e| e.measured.verdict == dyno_analysis::Verdict::Fail)
    {
        for picture in entry.pictures.iter().filter(|p| p.ends_with(".png")) {
            if let Ok(bytes) = std::fs::read(dir.join(picture)) {
                let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                content.push(ContentBlock::image(data, "image/png"));
            }
        }
    }
    CallToolResult::success(content)
}

pub fn serve(helper: PathBuf) -> Result<(), Problem> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| Problem {
            code: crate::UNMEASURED,
            kind: "runtime",
            message: e.to_string(),
        })?;
    runtime.block_on(async {
        let server = Dyno { helper }
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|e| Problem {
                code: crate::UNMEASURED,
                kind: "mcp",
                message: e.to_string(),
            })?;
        server.waiting().await.map_err(|e| Problem {
            code: crate::UNMEASURED,
            kind: "mcp",
            message: e.to_string(),
        })?;
        Ok(())
    })
}

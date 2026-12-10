//! `dyno mcp`: Plugin Dyno over the Model Context Protocol, on stdio. Each tool runs the same measurements as the
//! command line and the window, and gives back JSON, a line saying what failed, and the figures as pictures, so an
//! agent sees what a person would.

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
use crate::measure::{self, Setup};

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

#[derive(Deserialize, schemars::JsonSchema)]
pub struct MeasureParams {
    /// What to measure: step, curve, timing, response, harmonics, aliasing, scope, decay, latency, null or speed.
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
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct ReportParams {
    /// A report folder written by measure or run_spec.
    dir: String,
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

/// A measurement as an agent reads it: one line of verdict, the whole as JSON, then its pictures.
fn answer(measured: &Measured, pictures: Pictures) -> CallToolResult {
    let failures: Vec<String> = measured
        .metrics
        .iter()
        .filter(|m| m.verdict == dyno_analysis::Verdict::Fail)
        .map(|m| format!("{} {:.2} {} ({})", m.id, m.value, m.unit, m.name))
        .collect();
    let line = match failures.len() {
        0 => format!("{}: {:?}, nothing failed", measured.title, measured.verdict).to_lowercase(),
        n => format!("{}: {n} failed: {}", measured.title, failures.join("; ")),
    };
    let mut content = vec![
        ContentBlock::text(line),
        ContentBlock::text(serde_json::to_string(measured).expect("a measurement serialises")),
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
        description = "Measure what a plugin does to sound. Kinds: step (a level step's attack, release, overshoot and dip), curve (static curve: threshold, ratio, knee), timing (attack and release across step sizes), response (magnitude, phase, group delay), harmonics (THD, each harmonic), aliasing, scope (waves and transfer curve), decay (reverb tails), latency (measured against reported), null (residue against dry or itself) and speed (time per block). Every number comes with its verdict against its limit (fail, near, pass, or info with no limit). Returns a line naming what failed, the whole measurement as JSON, and its figures as pictures."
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
        let result = blocking(move || -> Result<Measured, Problem> {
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
                &setup,
            )?;
            Ok(measured)
        })
        .await?;
        let _ = forward.await;
        Ok(match result {
            Ok(measured) => answer(&measured, p.pictures),
            Err(problem) => failed(format!("{}: {}", problem.kind, problem.message)),
        })
    }

    #[tool(
        description = "Run every measurement a spec file names, with its settings and limits, and write a report folder (report.json, summary.md, every figure as SVG and PNG). Returns the summary and the pictures of anything that failed."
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
                report_content(&PathBuf::from(dir))
            }
            Err(problem) => failed(format!("{}: {}", problem.kind, problem.message)),
        })
    }

    #[tool(
        description = "Read a report folder written by measure or run_spec: its summary and the pictures of anything that failed."
    )]
    async fn read_report(&self, Parameters(p): Parameters<ReportParams>) -> Result<CallToolResult, ErrorData> {
        Ok(report_content(&PathBuf::from(p.dir)))
    }
}

#[tool_handler]
impl ServerHandler for Dyno {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("plugin-dyno", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Plugin Dyno measures what an audio plugin does to sound. Find plugins with list_plugins, then call \
                 measure with a kind and a plugin (and a reference to compare with). Read the first line of the answer \
                 for what failed; every number carries its verdict against its limit. Pass limits to hold a plugin to \
                 its own spec. A plugin that is silent, crashes or hangs comes back as an error, never as a pass.",
            )
    }
}

/// A report's summary, then the PNG of each figure in a measurement that failed.
fn report_content(dir: &std::path::Path) -> CallToolResult {
    let summary = match std::fs::read_to_string(dir.join("summary.md")) {
        Ok(s) => s,
        Err(e) => return failed(format!("{}: {e}", dir.display())),
    };
    let mut content = vec![ContentBlock::text(format!("Report in {}\n\n{summary}", dir.display()))];
    if let Ok(report) = std::fs::read_to_string(dir.join("report.json"))
        && let Ok(report) = serde_json::from_str::<dyno_report::Report>(&report)
    {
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

//! `dyno`, Plugin Dyno's command line. With `--json`, every command prints one JSON document on stdout and
//! nothing else there. Exit codes: 0 done, 1 a limit failed or the plugin changed nothing, 2 something could not be
//! measured, 3 a usage error.

mod mcp;
mod measure;
mod render;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use dyno_host::{Audio, Error, Plugin, find_helper};
use serde_json::{Value, json};

const FAILED: u8 = 1;
const UNMEASURED: u8 = 2;
const USAGE: u8 = 3;

#[derive(Parser)]
#[command(name = "dyno", version, about = "Measures what an audio plugin really does to sound")]
struct Cli {
    /// Print one JSON document on stdout instead of text.
    #[arg(long, global = true)]
    json: bool,

    /// With --json, a measurement's compact form: findings, every number, and each curve cut to the points that
    /// matter, a few KB in place of every point. `dyno curve` reads any part of the rest.
    #[arg(long, global = true)]
    compact: bool,

    /// The dyno-host helper to load plugins with (default: DYNO_HOST, beside dyno, or this repository's build).
    #[arg(long, global = true, value_name = "PATH")]
    host: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List installed plugins, without loading them.
    Plugins {
        /// Only this format: vst3 or au.
        #[arg(long)]
        format: Option<String>,
    },

    /// List the audio interfaces that can play and record, to measure hardware through as hw:<name>.
    Interfaces,

    /// Load a plugin and describe it: buses, latency, parameters.
    Describe {
        /// vst3:<name or path>, a path to a .vst3, au:<name> or au:<type,subtype,manufacturer>.
        plugin: String,
    },

    /// Load a plugin, set it, put a tone through it and say whether it made sound.
    Probe {
        plugin: String,

        /// A parameter by name, set from the plugin's own text for a value: --set "Ratio=8:1". Repeatable.
        #[arg(long = "set", value_name = "NAME=TEXT")]
        sets: Vec<String>,

        #[arg(long, default_value_t = 48000.0)]
        rate: f64,

        #[arg(long, default_value_t = 512)]
        block: usize,

        /// Tell the plugin it is playing live rather than bouncing.
        #[arg(long)]
        realtime: bool,
    },

    /// Measure a plugin: dyno measure step vst3:DynoComp --ref au:Reference. Writes a report folder.
    Measure {
        /// What to measure: step, curve, timing, response, harmonics, aliasing, scope, decay, latency, null, speed or
        /// behaviour.
        kind: String,

        plugin: String,

        /// A reference plugin measured the same way and laid over it.
        #[arg(long = "ref", value_name = "PLUGIN")]
        reference: Option<String>,

        /// The measurement's settings as JSON: --with '{"frequency": 500, "high_db": -3}'.
        #[arg(long, value_name = "JSON")]
        with: Option<String>,

        /// A parameter by name, set from the plugin's own text for a value: --set "Ratio=8:1". Repeatable.
        #[arg(long = "set", value_name = "NAME=TEXT")]
        sets: Vec<String>,

        /// Where to write the report (default: reports/<plugin>-<time>).
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,

        #[arg(long, default_value_t = 48000.0)]
        rate: f64,

        #[arg(long, default_value_t = 512)]
        block: usize,

        /// Tell the plugin it is playing live rather than bouncing.
        #[arg(long)]
        realtime: bool,

        /// The plugin should change nothing (a bypass or a utility at unity): a bit-exact output passes.
        #[arg(long)]
        passthrough: bool,
    },

    /// One curve from a report, between two x values, at the resolution asked for: dyno curve reports/comp-1 step
    /// gain DynoComp --from 0.4 --to 0.7 --points 50. Gives the measured points, never interpolated, and the peak and
    /// dip.
    Curve {
        /// A report folder from dyno measure, dyno run or MCP.
        dir: PathBuf,
        /// The measurement, by its name in the report: a spec's name for it, or its title for dyno measure ("Level
        /// step"). Its kind ("step") finds it too.
        measurement: String,
        /// The figure's id, as compact.json lists them: magnitude, gain, spectrum.
        figure: String,
        /// The trace's name.
        trace: String,
        /// Where to start and end on the figure's x axis (default: what the figure shows).
        #[arg(long)]
        from: Option<f64>,
        #[arg(long)]
        to: Option<f64>,
        #[arg(long, default_value_t = 64)]
        points: usize,
    },

    /// Put a WAV file through a plugin, as a DAW bounces it offline: dyno render vst3:Comp --in dry.wav --out wet.wav
    /// --preset "Vocal" --set "Ratio=4:1". Writes a 32-bit float WAV at the input's rate, with the plugin's latency
    /// taken off and its tail kept until it falls silent.
    Render {
        plugin: String,

        #[arg(long = "in", value_name = "WAV")]
        input: PathBuf,

        #[arg(long, value_name = "WAV")]
        out: PathBuf,

        /// One of the plugin's own programs (its factory presets), by name. `dyno describe` lists them.
        #[arg(long, value_name = "NAME")]
        preset: Option<String>,

        /// A parameter by id or name, set from the plugin's own text for a value, after the preset: --set "Ratio=8:1".
        /// Repeatable.
        #[arg(long = "set", value_name = "NAME=TEXT")]
        sets: Vec<String>,

        #[arg(long, default_value_t = 512)]
        block: usize,

        /// The tempo the host reports, for plugins that follow it (default 120).
        #[arg(long)]
        bpm: Option<f64>,

        /// Seconds rendered after the input ends (default: the plugin's own tail, at most 30 s). The tail is cut where
        /// it falls silent.
        #[arg(long)]
        tail: Option<f64>,

        /// Replace the output if it is already there. It is never the input.
        #[arg(long)]
        overwrite: bool,
    },

    /// Serve Plugin Dyno's tools over the Model Context Protocol on stdio, for agents.
    Mcp,

    /// Run everything a spec names, with its settings and limits. Writes a report folder.
    Run {
        spec: PathBuf,

        /// Only the measurements with this name. Repeatable.
        #[arg(long, value_name = "NAME")]
        only: Vec<String>,

        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            return ExitCode::from(if e.use_stderr() { USAGE } else { 0 });
        }
    };

    // Found only for what loads a plugin: curve reads a report and interfaces asks the sound card.
    let found = cli.host.clone().or_else(find_helper);
    let helper = || {
        found
            .clone()
            .ok_or_else(|| Problem::usage("dyno-host is not built and DYNO_HOST is not set"))
    };

    if let Command::Mcp = cli.command {
        let helper = match helper() {
            Ok(helper) => helper,
            Err(problem) => return report(&cli, Err(problem)),
        };
        return match mcp::serve(helper) {
            Ok(()) => ExitCode::SUCCESS,
            Err(problem) => {
                eprintln!("dyno: {}", problem.message);
                ExitCode::from(problem.code)
            }
        };
    }

    let result = match &cli.command {
        Command::Plugins { format } => helper().and_then(|helper| plugins(&helper, format.as_deref())),
        Command::Describe { plugin } => helper().and_then(|helper| describe(&helper, plugin)),
        Command::Interfaces => {
            let found = dyno_hardware::interfaces();
            let text = found
                .iter()
                .map(|i| format!("hw:{}  ({} out, {} in, {} Hz)", i.name, i.outputs, i.inputs, i.rate))
                .collect();
            let json = json!({ "ok": true, "interfaces": found.iter().map(|i| json!({
                "name": i.name, "outputs": i.outputs, "inputs": i.inputs, "rate": i.rate })).collect::<Vec<_>>() });
            Ok(Found {
                json,
                compact: None,
                text,
                code: 0,
            })
        }
        Command::Probe {
            plugin,
            sets,
            rate,
            block,
            realtime,
        } => helper().and_then(|helper| probe(&helper, plugin, sets, *rate, *block, *realtime)),
        Command::Measure {
            kind,
            plugin,
            reference,
            with,
            sets,
            out,
            rate,
            block,
            realtime,
            passthrough,
        } => helper().and_then(|helper| {
            measure_command(
                &helper,
                kind,
                plugin,
                reference.as_deref(),
                with.as_deref(),
                sets,
                out.clone(),
                *rate,
                *block,
                *realtime,
                *passthrough,
            )
        }),
        Command::Render {
            plugin,
            input,
            out,
            preset,
            sets,
            block,
            bpm,
            tail,
            overwrite,
        } => helper().and_then(|helper| {
            render::render(
                &helper,
                plugin,
                input,
                out,
                &render::Settings {
                    preset: preset.as_deref(),
                    sets,
                    block: *block,
                    bpm: *bpm,
                    tail: *tail,
                    overwrite: *overwrite,
                },
            )
        }),
        Command::Run { spec, only, out } => helper().and_then(|helper| measure::run(&helper, spec, only, out.clone())),
        Command::Curve {
            dir,
            measurement,
            figure,
            trace,
            from,
            to,
            points,
        } => measure::curve(dir, measurement, figure, trace, (*from, *to), *points).map(|slice| {
            let text = std::iter::once(format!(
                "{} against {} ({} of {} points)",
                slice.y,
                slice.x,
                slice.points.len(),
                slice.held
            ))
            .chain(slice.points.iter().map(|[x, y]| format!("{x}\t{y}")))
            .chain([format!(
                "peak {} at {}, dip {} at {}",
                slice.peak[1], slice.peak[0], slice.dip[1], slice.dip[0]
            )])
            .collect();
            let mut json = serde_json::to_value(&slice).expect("a slice serialises");
            json["ok"] = json!(true);
            Found {
                json,
                compact: None,
                text,
                code: 0,
            }
        }),
        Command::Mcp => unreachable!("served above"),
    };

    report(&cli, result)
}

struct Problem {
    code: u8,
    kind: &'static str,
    message: String,
}

impl Problem {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            code: USAGE,
            kind: "usage",
            message: message.into(),
        }
    }
}

impl From<Error> for Problem {
    fn from(e: Error) -> Self {
        let kind = match &e {
            Error::Spawn { .. } => "spawn",
            Error::Crashed { .. } => "crashed",
            Error::TimedOut { .. } => "timed_out",
            Error::Refused(_) => "refused",
            Error::Protocol(_) => "protocol",
        };
        Self {
            code: UNMEASURED,
            kind,
            message: e.to_string(),
        }
    }
}

/// What a command found: JSON for --json, and the same as lines of text.
struct Found {
    json: Value,
    /// The same, small enough for an agent to read whole, for --json --compact: a measurement's findings, numbers
    /// and curves cut to the points that matter.
    compact: Option<String>,
    text: Vec<String>,
    code: u8,
}

fn report(cli: &Cli, result: Result<Found, Problem>) -> ExitCode {
    match result {
        Ok(found) => {
            if cli.json {
                match (cli.compact, &found.compact) {
                    (true, Some(compact)) => println!("{compact}"),
                    _ => println!("{}", serde_json::to_string_pretty(&found.json).unwrap()),
                }
            } else {
                for line in found.text {
                    println!("{line}");
                }
            }
            ExitCode::from(found.code)
        }
        Err(problem) => {
            if cli.json {
                println!(
                    "{}",
                    json!({ "ok": false, "error": { "kind": problem.kind, "message": problem.message } })
                );
            } else {
                eprintln!("dyno: {}", problem.message);
            }
            ExitCode::from(problem.code)
        }
    }
}

/// A format to list, as the helper names them: anything else would list nothing.
fn check_format(format: Option<&str>) -> Result<(), Problem> {
    match format {
        Some(f) if f != "vst3" && f != "au" => Err(Problem::usage(format!("format is vst3 or au, not {f}"))),
        _ => Ok(()),
    }
}

fn plugins(helper: &std::path::Path, format: Option<&str>) -> Result<Found, Problem> {
    check_format(format)?;
    let mut listed = dyno_host::list(helper, format)?;
    listed.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.format.cmp(&b.format))
    });

    let text = listed.iter().map(|p| format!("{}:{}", p.format, p.name)).collect();
    Ok(Found {
        compact: None,
        json: json!({ "ok": true, "plugins": listed }),
        text,
        code: 0,
    })
}

fn describe(helper: &std::path::Path, plugin: &str) -> Result<Found, Problem> {
    let mut loaded = Plugin::load(helper, plugin, 48000.0, 512)?;
    let (info, parameters) = loaded.describe()?;
    let (programs, _) = loaded.programs()?;

    let mut text = vec![
        format!(
            "{} by {}, {} {}",
            info.name, info.manufacturer, info.format, info.version
        ),
        format!("  {}", info.id),
        format!("  reports {} samples of latency before it is prepared", info.latency),
    ];
    for bus in info
        .inputs
        .iter()
        .map(|b| ("in", b))
        .chain(info.outputs.iter().map(|b| ("out", b)))
    {
        text.push(format!(
            "  {} bus \"{}\": {}{}",
            bus.0,
            bus.1.name,
            bus.1.layout,
            if bus.1.enabled { "" } else { " (off)" }
        ));
    }
    text.push(format!("  {} parameters:", parameters.len()));
    for p in &parameters {
        text.push(format!("    {:<28} {}", p.name, p.text));
    }

    if !programs.is_empty() {
        text.push(format!("  {} programs: {}", programs.len(), programs.join(", ")));
    }

    Ok(Found {
        compact: None,
        json: json!({ "ok": true, "plugin": info, "parameters": parameters, "programs": programs }),
        text,
        code: 0,
    })
}

fn probe(
    helper: &std::path::Path,
    plugin: &str,
    sets: &[String],
    rate: f64,
    block: usize,
    realtime: bool,
) -> Result<Found, Problem> {
    let mut loaded = Plugin::load(helper, plugin, rate, block)?;
    let mut applied = Vec::new();

    for set in sets {
        let Some((name, text)) = set.split_once('=') else {
            return Err(Problem::usage(format!("--set takes NAME=TEXT, not {set}")));
        };
        applied.push(loaded.set_text(name.trim(), text.trim())?);
    }

    let info = loaded.prepare(rate, block, 2, realtime)?.clone();
    let warm_up = loaded.warm_up()?;

    let seconds = 1.0;
    let tone = dyno_signal::sine(1000.0, -12.0, (rate * seconds) as usize, rate);
    let output = loaded.render(&Audio::repeated(&tone, 2), None)?;
    let latency = loaded.info().latency;

    let peak_db = |x: f32| if x > 0.0 { 20.0 * x.log10() } else { f32::NEG_INFINITY };
    let out_peak = peak_db(output.peak());
    let silent = output.peak() == 0.0;
    let finite = output.samples.iter().all(|s| s.is_finite());

    let verdict = if !finite {
        "unmeasured: the output holds NaN or infinity"
    } else if silent {
        "unmeasured: the output is silent (is it signed in, or bypassed?)"
    } else {
        "makes sound"
    };

    let mut text = vec![
        format!("{} by {}, {}", info.name, info.manufacturer, info.format),
        format!("  latency reported after preparing: {latency} samples"),
        match warm_up {
            Some(took) if took > Duration::from_millis(1) => {
                format!(
                    "  gave silence for {:.0} ms after preparing, then sound",
                    took.as_secs_f64() * 1000.0
                )
            }
            Some(_) => "  made sound at once".into(),
            None => "  stayed silent through warm-up".into(),
        },
        format!("  1 kHz at -12.0 dBFS in, {out_peak:.1} dBFS peak out"),
    ];
    for s in &applied {
        text.push(format!("  set {} to {}", s.name, s.text));
    }
    text.push(format!("  {verdict}"));

    let json = json!({
        "ok": true,
        "plugin": info,
        "set": applied,
        "latency_reported": latency,
        "warm_up_ms": warm_up.map(|d| d.as_secs_f64() * 1000.0),
        "input_peak_db": -12.0,
        "output_peak_db": if out_peak.is_finite() { json!(out_peak) } else { Value::Null },
        "verdict": if silent || !finite { "unmeasured" } else { "sound" },
        "why": verdict,
    });

    Ok(Found {
        json,
        compact: None,
        text,
        code: if silent || !finite { UNMEASURED } else { 0 },
    })
}

fn parse_sets(sets: &[String]) -> Result<BTreeMap<String, String>, Problem> {
    sets.iter()
        .map(|set| match set.split_once('=') {
            Some((name, text)) => Ok((name.trim().to_owned(), text.trim().to_owned())),
            None => Err(Problem::usage(format!("--set takes NAME=TEXT, not {set}"))),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn measure_command(
    helper: &std::path::Path,
    kind: &str,
    plugin: &str,
    reference: Option<&str>,
    with: Option<&str>,
    sets: &[String],
    out: Option<PathBuf>,
    rate: f64,
    block: usize,
    realtime: bool,
    passthrough: bool,
) -> Result<Found, Problem> {
    let settings = match with {
        Some(text) => serde_json::from_str(text).map_err(|e| Problem::usage(format!("--with: {e}")))?,
        None => Value::Null,
    };
    let request = measure::request(kind, settings)?;
    let setup = measure::Setup {
        rate,
        block,
        realtime,
        stage: &|_| {},
    };
    let measured = measure::one(
        helper,
        plugin,
        reference,
        &parse_sets(sets)?,
        &request,
        &Default::default(),
        passthrough,
        &setup,
    )?;
    measure::finish(
        dyno_report::Report::new(plugin, reference, vec![(request.title().to_owned(), measured)]),
        out,
    )
}

//! Puts test signals through a loaded plugin and works out what it did. Every measurement takes a [`Request`] and
//! gives back a [`Measured`]: its numbers, each judged against a limit, and its figures. The window, the command line
//! and MCP all go through here, so a measurement is the same wherever it is run.

mod aliasing;
mod harmonics;
mod scope;
mod step;

use dyno_analysis::{Limits, Metric, Verdict};
use dyno_host::{Audio, Error, Plugin};
use dyno_plot::{Figure, Role};
use serde::{Deserialize, Serialize};

/// What to measure, and with what signal. Each kind's settings have defaults, so `{"kind": "step"}` is enough.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Request {
    /// A level step through a dynamics plugin: the gain envelope's attack and release.
    Step(#[serde(default)] dyno_signal::Step),
    /// A tone's harmonics, THD across frequency and level, and the harmonics' own responses.
    Harmonics(harmonics::Harmonics),
    /// Harmonics folded back past the Nyquist frequency, over level and frequency.
    Aliasing(aliasing::Aliasing),
    /// The signal in and out as waves, and the transfer curve.
    Scope(scope::Scope),
}

impl Request {
    pub fn kind(&self) -> &'static str {
        match self {
            Request::Step(_) => "step",
            Request::Harmonics(_) => "harmonics",
            Request::Aliasing(_) => "aliasing",
            Request::Scope(_) => "scope",
        }
    }

    pub fn title(&self) -> &'static str {
        match self {
            Request::Step(_) => "Level step",
            Request::Harmonics(_) => "Harmonics",
            Request::Aliasing(_) => "Aliasing",
            Request::Scope(_) => "Scope",
        }
    }
}

/// What a measurement found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    pub kind: String,
    pub title: String,
    /// The plugin measured, as named to load it.
    pub plugin: String,
    /// The plugin measured beside it, when this is a comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    pub request: Request,
    pub rate: f64,
    /// The worst verdict among the numbers: fail, near, pass, or info when nothing has a limit.
    pub verdict: Verdict,
    pub metrics: Vec<Metric>,
    pub figures: Vec<Figure>,
}

impl Measured {
    pub fn new(plugin: &str, request: &Request, rate: f64, metrics: Vec<Metric>, figures: Vec<Figure>) -> Self {
        Self {
            kind: request.kind().into(),
            title: request.title().into(),
            plugin: plugin.into(),
            reference: None,
            request: request.clone(),
            rate,
            verdict: worst(&metrics),
            metrics,
            figures,
        }
    }

    pub fn metric(&self, id: &str) -> Option<&Metric> {
        self.metrics.iter().find(|m| m.id == id)
    }

    pub fn failures(&self) -> usize {
        self.metrics.iter().filter(|m| m.verdict == Verdict::Fail).count()
    }
}

fn worst(metrics: &[Metric]) -> Verdict {
    let has = |v| metrics.iter().any(|m| m.verdict == v);
    if has(Verdict::Fail) {
        Verdict::Fail
    } else if has(Verdict::Near) {
        Verdict::Near
    } else if has(Verdict::Pass) {
        Verdict::Pass
    } else {
        Verdict::Info
    }
}

/// Measures `plugin`, which must already be prepared at `rate`, and warmed up if it needs it.
pub fn measure(
    plugin: &mut Plugin,
    name: &str,
    request: &Request,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    match request {
        Request::Step(settings) => step::measure(plugin, name, request, settings, rate, limits),
        Request::Harmonics(settings) => harmonics::measure(plugin, name, request, settings, rate, limits),
        Request::Aliasing(settings) => aliasing::measure(plugin, name, request, settings, rate, limits),
        Request::Scope(settings) => scope::measure(plugin, name, request, settings, rate, limits),
    }
}

/// A's measurement with B's laid over it: B's curves join A's figures as the reference, and each of A's numbers
/// carries B's value beside it. A's verdicts stand; B is there to compare with.
pub fn compare(mut a: Measured, b: &Measured) -> Measured {
    a.reference = Some(b.plugin.clone());
    for figure in &mut a.figures {
        if let Some(theirs) = b.figures.iter().find(|f| f.id == figure.id) {
            for trace in theirs.traces.iter().filter(|t| t.role == Role::Plugin) {
                let mut trace = trace.clone();
                trace.role = Role::Reference;
                figure.traces.push(trace);
            }
        }
    }
    for metric in &mut a.metrics {
        metric.reference = b.metric(&metric.id).map(|m| m.value);
    }
    a
}

/// Puts `signal` through the plugin on every channel and gives back the first channel, as long as the signal, with
/// the latency the plugin reports taken off. The plugin is reset first.
pub fn render_aligned(plugin: &mut Plugin, signal: &[f32]) -> Result<Vec<f32>, Error> {
    plugin.reset()?;
    let latency = plugin.info().latency.max(0) as usize;
    let mut padded = signal.to_vec();
    padded.resize(signal.len() + latency, 0.0);
    let channels = plugin.info().inputs.first().map_or(2, |b| b.channels.max(1));
    let output = plugin.render(&Audio::repeated(&padded, channels), None)?;
    Ok(output.channel(0)[latency..latency + signal.len()].to_vec())
}

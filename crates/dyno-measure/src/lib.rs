//! Puts test signals through a loaded plugin and works out what it did. Every measurement takes a [`Request`] and
//! gives back a [`Measured`]: its numbers, each judged against a limit, and its figures. The window, the command line
//! and MCP all go through here, so a measurement is the same wherever it is run.

mod aliasing;
mod behaviour;
mod compact;
mod curve;
mod decay;
mod findings;
mod harmonics;
mod latency;
mod null;
mod response;
mod scope;
mod speed;
mod step;
mod timing;

pub use aliasing::Aliasing;
pub use behaviour::{Behaviour, Check, Skip, default_behaviour_limits};
pub use compact::{Compact, CompactFigure, CompactHeat, CompactMetric, CompactTrace, Slice, compact, curve};
pub use curve::Curve;
pub use decay::Decay;
pub use findings::{Finding, findings};
pub use harmonics::Harmonics;
pub use latency::Latency;
pub use null::{Against, Noise, Null, changes_nothing, null_pair};
pub use response::Response;
pub use scope::{Feed, Scope, Signal, View};
pub use speed::Speed;
pub use timing::Timing;

use dyno_analysis::{Limits, Metric, Verdict};
use dyno_host::{Audio, Error, Processor};
use dyno_plot::{Figure, Role};
use serde::{Deserialize, Serialize};

/// What to measure, and with what signal. Each kind's settings have defaults, so `{"kind": "step"}` is enough.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Request {
    /// A level step through a dynamics plugin: the gain envelope's attack and release.
    Step(dyno_signal::Step),
    /// Output level against input level, held at each level until it settles: threshold, knee and ratio.
    Curve(Curve),
    /// Level steps of several sizes: how attack and release change with how hard the plugin is hit.
    Timing(Timing),
    /// The delay measured against the latency reported, across block sizes and rates, and whether block size
    /// changes the output.
    Latency(Latency),
    /// The output taken from the dry input or from a second run: what is left.
    Null(Null),
    /// How long the plugin takes over each block, against how long the block lasts.
    Speed(Speed),
    /// A tone's harmonics, THD across frequency and level, and the harmonics' own responses.
    Harmonics(Harmonics),
    /// Harmonics folded back past the Nyquist frequency, over level and frequency.
    Aliasing(Aliasing),
    /// The signal in and out as waves, and the transfer curve.
    Scope(Scope),
    /// A log sweep: the plugin's frequency, phase and impulse response, at one level or several.
    Response(Response),
    /// A long log sweep and what follows it: how a tail dies away, overall and by octave.
    Decay(Decay),
    /// How the plugin behaves as a host drives it: settings from the first sample, a stop, a press saved on,
    /// parameters thrown about, full-scale corners, two sample rates, the host's bypass and block sizes.
    Behaviour(Behaviour),
}

impl Request {
    pub fn kind(&self) -> &'static str {
        match self {
            Request::Step(_) => "step",
            Request::Curve(_) => "curve",
            Request::Timing(_) => "timing",
            Request::Latency(_) => "latency",
            Request::Null(_) => "null",
            Request::Speed(_) => "speed",
            Request::Harmonics(_) => "harmonics",
            Request::Aliasing(_) => "aliasing",
            Request::Scope(_) => "scope",
            Request::Response(_) => "response",
            Request::Decay(_) => "decay",
            Request::Behaviour(_) => "behaviour",
        }
    }

    /// Settings that cannot be measured, said before anything is rendered: a level step's tone needs a few periods
    /// in each part to read its level from.
    pub fn check(&self) -> Result<(), String> {
        match self {
            Request::Step(s) => tone_parts(
                s.frequency,
                [("before", s.before), ("hold", s.hold), ("after", s.after)],
            ),
            Request::Timing(t) => tone_parts(
                t.frequency,
                [("before", t.before), ("hold", t.hold), ("after", t.after)],
            ),
            Request::Behaviour(b) => b.check(),
            _ => Ok(()),
        }
    }

    pub fn title(&self) -> &'static str {
        match self {
            Request::Step(_) => "Level step",
            Request::Curve(_) => "Static curve",
            Request::Timing(_) => "Attack and release",
            Request::Latency(_) => "Latency",
            Request::Null(n) => match n.against {
                Against::Dry => "Null against dry",
                Against::Itself => "Null against itself",
                Against::Reference => "Null against the reference",
            },
            Request::Speed(_) => "Speed",
            Request::Harmonics(_) => "Harmonics",
            Request::Aliasing(_) => "Aliasing",
            Request::Scope(_) => "Scope",
            Request::Response(_) => "Frequency response",
            Request::Decay(_) => "Decay",
            Request::Behaviour(_) => "Behaviour",
        }
    }
}

/// The fewest periods of a level step's tone in each of its parts.
const TONE_PERIODS: f64 = 10.0;

fn tone_parts(frequency: f64, parts: [(&str, f64); 3]) -> Result<(), String> {
    if !(frequency.is_finite() && frequency > 0.0) {
        return Err(format!("frequency must be above 0 Hz, not {frequency}"));
    }
    let least = TONE_PERIODS / frequency;
    for (name, seconds) in parts {
        if seconds.is_nan() || seconds < least {
            return Err(format!(
                "{name} must last at least {TONE_PERIODS} periods of the tone ({least} s at {frequency} Hz), not \
                 {seconds} s"
            ));
        }
    }
    Ok(())
}

/// What a measurement found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    pub kind: String,
    pub title: String,
    /// The plugin measured, by its own name (plugins in a row joined by " + ").
    pub plugin: String,
    /// The plugin measured beside it, when this is a comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    pub request: Request,
    pub rate: f64,
    /// The worst verdict among the numbers: fail, near, pass, or info when nothing has a limit.
    pub verdict: Verdict,
    /// What matters, in sentences, worst first; worked out from the metrics, so read those for the numbers.
    #[serde(default)]
    pub findings: Vec<Finding>,
    pub metrics: Vec<Metric>,
    pub figures: Vec<Figure>,
}

impl Measured {
    pub fn new(plugin: &str, request: &Request, rate: f64, metrics: Vec<Metric>, figures: Vec<Figure>) -> Self {
        let mut measured = Self {
            kind: request.kind().into(),
            title: request.title().into(),
            plugin: plugin.into(),
            reference: None,
            request: request.clone(),
            rate,
            verdict: worst(&metrics),
            findings: vec![],
            metrics,
            figures,
        };
        measured.findings = findings(&measured);
        measured
    }

    pub fn metric(&self, id: &str) -> Option<&Metric> {
        self.metrics.iter().find(|m| m.id == id)
    }

    pub fn failures(&self) -> usize {
        self.metrics.iter().filter(|m| m.verdict == Verdict::Fail).count()
    }

    /// Fails a measurement of a plugin found to change nothing, for a run that judges (`dyno measure`, `dyno run`,
    /// MCP) where passthrough was not expected: a locked or bypassed plugin's numbers describe nothing, so they must
    /// not pass it. The window only says so, as a gain at 0 dB rightly changes nothing.
    pub fn fail_if_unchanged(&mut self) {
        let Some(finding) = self.findings.iter_mut().find(|f| **f == null::unchanged()) else {
            return;
        };
        finding.verdict = Verdict::Fail;
        finding
            .text
            .push_str(" A spec whose plugin should change nothing says passthrough = true.");
        self.verdict = Verdict::Fail;
        // The all-clear, the one finding about no number and no figure, is not true of numbers that describe nothing.
        self.findings
            .retain(|f| f.verdict == Verdict::Fail || f.metric.is_some() || f.figure.is_some());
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

/// What to call a plugin in figures and summaries: `vst3:/a/b/DynoComp.vst3` and `vst3:DynoComp` are both DynoComp.
pub fn short_name(plugin: &str) -> String {
    let rest = plugin
        .split_once(':')
        .filter(|(kind, _)| !kind.contains('/'))
        .map_or(plugin, |(_, rest)| rest);
    let file = rest.rsplit('/').next().unwrap_or(rest);
    file.strip_suffix(".vst3")
        .or_else(|| file.strip_suffix(".component"))
        .unwrap_or(file)
        .to_owned()
}

/// Measures `plugin`, which must already be prepared at `rate`, and warmed up if it needs it. A plugin that leaves
/// its input bit for bit (locked, bypassed, a control at zero) gives numbers that describe nothing, a flat response
/// and no harmonics, so that is checked once the measurement is done and said first. The null against dry says it
/// itself.
pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    request.check().map_err(Error::Refused)?;
    let mut measured = measure_only(plugin, name, request, rate, limits)?;
    // A plugin that changes nothing at its defaults (a gain at 0 dB) still behaves, or not, when it is driven.
    if !matches!(request, Request::Null(null) if null.against == Against::Dry)
        && !matches!(request, Request::Behaviour(_))
        && let Some(finding) = changes_nothing(plugin, rate)?
    {
        measured.findings.insert(0, finding);
    }
    Ok(measured)
}

fn measure_only(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    match request {
        Request::Step(settings) => step::measure(plugin, name, request, settings, rate, limits),
        Request::Curve(settings) => curve::measure(plugin, name, request, settings, rate, limits),
        Request::Timing(settings) => timing::measure(plugin, name, request, settings, rate, limits),
        Request::Latency(settings) => latency::measure(plugin, name, request, settings, rate, limits),
        Request::Null(settings) => null::measure(plugin, name, request, settings, rate, limits),
        Request::Speed(settings) => speed::measure(plugin, name, request, settings, rate, limits),
        Request::Harmonics(settings) => harmonics::measure(plugin, name, request, settings, rate, limits),
        Request::Aliasing(settings) => aliasing::measure(plugin, name, request, settings, rate, limits),
        Request::Scope(settings) => scope::measure(plugin, name, request, settings, rate, limits),
        Request::Response(settings) => response::measure(plugin, name, request, settings, rate, limits),
        Request::Decay(settings) => decay::measure(plugin, name, request, settings, rate, limits),
        Request::Behaviour(settings) => behaviour::measure(plugin, name, request, settings, rate, limits),
    }
}

/// A's measurement with B's laid over it: B's curves join A's figures as the reference, and each of A's numbers
/// carries B's value beside it. A's verdicts stand; B is there to compare with. What A's measurement said first
/// of its own (that the plugin changes nothing, that it expands) stays first.
pub fn compare(mut a: Measured, b: &Measured) -> Measured {
    let from_numbers = findings(&a);
    let notes: Vec<Finding> = a.findings.drain(..).filter(|f| !from_numbers.contains(f)).collect();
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
    a.findings = notes;
    a.findings.extend(findings(&a));
    a
}

/// Puts `left` and `right` through the plugin and gives back its left and right, aligned as [`render_aligned`]
/// does. A plugin with one input channel hears the two mixed.
pub fn render_aligned_stereo(
    plugin: &mut dyn Processor,
    left: &[f32],
    right: &[f32],
) -> Result<(Vec<f32>, Vec<f32>), Error> {
    plugin.reset()?;
    let latency = plugin.latency().max(0) as usize;
    let pad = |x: &[f32]| {
        let mut x = x.to_vec();
        x.resize(x.len() + latency, 0.0);
        x
    };
    let input = match plugin.input_channels() {
        1 => Audio::from_channels(&[pad(&left
            .iter()
            .zip(right)
            .map(|(l, r)| (l + r) / 2.0)
            .collect::<Vec<_>>())]),
        _ => Audio::from_channels(&[pad(left), pad(right)]),
    };
    let output = plugin.render(&input, None)?;
    let take = |c: usize| output.channel(c.min(output.channels - 1))[latency..latency + left.len()].to_vec();
    Ok((take(0), take(1)))
}

/// Puts `signal` through the plugin on every channel and gives back the first channel, as long as the signal, with
/// the latency the plugin reports taken off. The plugin is reset first.
pub fn render_aligned(plugin: &mut dyn Processor, signal: &[f32]) -> Result<Vec<f32>, Error> {
    plugin.reset()?;
    let latency = plugin.latency().max(0) as usize;
    let mut padded = signal.to_vec();
    padded.resize(signal.len() + latency, 0.0);
    let channels = plugin.input_channels();
    let output = plugin.render(&Audio::repeated(&padded, channels), None)?;
    Ok(output.channel(0)[latency..latency + signal.len()].to_vec())
}

#[cfg(test)]
mod tests {
    use super::short_name;

    #[test]
    fn plugins_are_called_by_their_names() {
        assert_eq!(short_name("vst3:/a/b/DynoComp.vst3"), "DynoComp");
        assert_eq!(short_name("/a/b/DynoComp.vst3"), "DynoComp");
        assert_eq!(
            short_name("au:UADx LA-2A Tube Compressor"),
            "UADx LA-2A Tube Compressor"
        );
        assert_eq!(short_name("vst3:DynoComp"), "DynoComp");
    }
}

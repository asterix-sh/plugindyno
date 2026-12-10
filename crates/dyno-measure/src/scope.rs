use dyno_analysis::{Limits, Verdict, analyse_scope, transfer};
use dyno_host::{Error, Processor};
use dyno_plot::{Axis, Figure, Mark, Role, Trace};
use dyno_signal::{Shape, burst, wave, white_noise};
use serde::{Deserialize, Serialize};

use crate::{Measured, Request, render_aligned};

/// Seconds the signal plays before the cycles shown, for the plugin to settle.
const SETTLE: f64 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Signal {
    Sine,
    Square,
    Saw,
    Triangle,
    /// One sample at the level each period.
    Impulse,
    /// Two cycles on, then silence to the end of the shown stretch.
    Burst,
    /// White noise at the level, RMS.
    Noise,
}

/// The signal in and out as waves, and the plugin's transfer curve.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scope {
    pub signal: Signal,
    pub frequency: f64,
    pub db: f64,
    /// Periods shown, after the settling.
    pub cycles: f64,
}

impl Default for Scope {
    fn default() -> Self {
        Self {
            signal: Signal::Sine,
            frequency: 100.0,
            db: -6.0,
            cycles: 4.0,
        }
    }
}

fn signal(s: &Scope, frames: usize, rate: f64) -> Vec<f32> {
    let level = dyno_signal::db_to_gain(s.db) as f32;
    let period = (rate / s.frequency).round().max(1.0) as usize;
    let mut x = match s.signal {
        Signal::Sine => wave(Shape::Sine, s.frequency, s.db, frames, rate),
        Signal::Square => wave(Shape::Square, s.frequency, s.db, frames, rate),
        Signal::Saw => wave(Shape::Saw, s.frequency, s.db, frames, rate),
        Signal::Triangle => wave(Shape::Triangle, s.frequency, s.db, frames, rate),
        Signal::Impulse => (0..frames).map(|n| if n % period == 0 { level } else { 0.0 }).collect(),
        Signal::Burst => {
            let shown = frames - (SETTLE * rate) as usize;
            let mut x = vec![0.0; frames - shown];
            x.extend(burst(s.frequency, s.db, 2.0, shown, rate));
            x
        }
        Signal::Noise => white_noise(s.db, frames, 1),
    };
    // Any DC in what comes out is then the plugin's.
    let mean = x.iter().map(|&v| v as f64).sum::<f64>() / frames.max(1) as f64;
    x.iter_mut().for_each(|v| *v -= mean as f32);
    x
}

pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    s: &Scope,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    let shown = ((s.cycles * rate / s.frequency).round() as usize).max(2);
    let settle = (SETTLE * rate) as usize;
    let input = signal(s, settle + shown, rate);
    let output = render_aligned(plugin, &input)?;
    let (input, output) = (&input[settle..], &output[settle..]);

    let periodic = !matches!(s.signal, Signal::Noise | Signal::Burst);
    let metrics = analyse_scope(input, output, periodic.then_some(s.frequency), rate, limits);

    let times: Vec<f64> = (0..shown).map(|n| n as f64 / rate * 1000.0).collect();
    let peak = input.iter().chain(output).fold(0f32, |m, v| m.max(v.abs())) as f64;
    let top = (peak * 1.1).max(1e-3);
    let mut waves = Figure {
        id: "waves".into(),
        title: "Waves".into(),
        x: Axis::linear("Time", "ms", 0.0, times.last().copied().unwrap_or(1.0)),
        y: Axis::linear("Level", "", -top, top),
        traces: vec![
            Trace::new(
                "input",
                Role::Input,
                times.clone(),
                input.iter().map(|&v| v as f64).collect(),
            ),
            Trace::new(name, Role::Plugin, times, output.iter().map(|&v| v as f64).collect()),
        ],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };
    for m in metrics.iter().filter(|m| m.verdict == Verdict::Fail) {
        let mean = output.iter().map(|&v| v as f64).sum::<f64>() / shown as f64;
        waves.marks.push(Mark {
            x: 0.0,
            y: mean,
            label: format!("{} {:.1} {}", m.name, m.value, m.unit),
            fault: true,
        });
    }

    let (xs, ys) = transfer(input, output);
    let reach = xs.iter().chain(&ys).fold(0f64, |m, v| m.max(v.abs())).max(1e-3) * 1.1;
    let curve = Figure {
        id: "transfer".into(),
        title: "Transfer curve".into(),
        x: Axis::linear("Input", "", -reach, reach),
        y: Axis::linear("Output", "", -reach, reach),
        traces: vec![
            Trace::new("unity", Role::Input, vec![-reach, reach], vec![-reach, reach]),
            Trace::new(name, Role::Plugin, xs, ys),
        ],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };

    Ok(Measured::new(name, request, rate, metrics, vec![waves, curve]))
}

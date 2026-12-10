use dyno_analysis::{Limit, Limits, Metric, Residue, SILENT_DB, Verdict, level_db, residue, rms};

use crate::Finding;
use dyno_host::{Error, Processor};
use dyno_plot::{Axis, Figure, LimitLine, Mark, Role, Trace};
use dyno_signal::{pink_noise, sine, white_noise};
use serde::{Deserialize, Serialize};

use crate::{Measured, Request, render_aligned};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Noise {
    Pink,
    White,
}

/// What the plugin's output is taken from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Against {
    /// The input as it went in, with the reported latency taken off the output: anything the plugin changes,
    /// its level included, is left.
    Dry,
    /// The plugin's own output from a second run after a reset: any difference means it is not deterministic.
    Itself,
    /// Another plugin's output: see [`null_pair`].
    Reference,
}

/// A null test: noise through the plugin, with what it is taken from.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Null {
    pub signal: Noise,
    /// dBFS RMS.
    pub level_db: f64,
    pub seconds: f64,
    pub against: Against,
}

impl Default for Null {
    fn default() -> Self {
        Self {
            signal: Noise::Pink,
            level_db: -18.0,
            seconds: 3.0,
            against: Against::Dry,
        }
    }
}

impl Null {
    pub fn render(&self, rate: f64) -> Vec<f32> {
        let frames = (self.seconds * rate).round() as usize;
        match self.signal {
            Noise::Pink => pink_noise(self.level_db, frames, 1),
            Noise::White => white_noise(self.level_db, frames, 1),
        }
    }
}

pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    null: &Null,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    let input = null.render(rate);
    let output = render_aligned(plugin, &input)?;
    let other = match null.against {
        Against::Dry => input.clone(),
        Against::Itself => render_aligned(plugin, &input)?,
        Against::Reference => {
            return Err(Error::Refused(
                "a null against a reference needs the two plugins: use null_pair".into(),
            ));
        }
    };

    let mut defaults = Limits::new();
    if null.against == Against::Itself {
        defaults.insert(
            "null.peak_dbfs".into(),
            Limit::max(
                -120.0,
                "a default: the same input twice from a reset must give the same output",
            ),
        );
    }
    let r = residue(&output, &other, rate);
    let (metrics, figures) = worked_out(name, &input, &r, rate, limits, &defaults, Role::Plugin);
    let mut measured = Measured::new(name, request, rate, metrics, figures);

    // Bit for bit the input: whatever else is measured at these settings measures nothing, and that must be said
    // first, not left for a reader to notice from a -200 dB.
    if null.against == Against::Dry && r.rms_db <= SILENT_DB {
        measured.findings.insert(0, unchanged());
    }
    Ok(measured)
}

/// Plugin A's output less plugin B's, for the same noise, each with its reported latency taken off: how far apart
/// two plugins, or two settings of one, sound. Both must be prepared at `rate`.
pub fn null_pair(
    a: &mut dyn Processor,
    a_name: &str,
    b: &mut dyn Processor,
    b_name: &str,
    null: &Null,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    let null = Null {
        against: Against::Reference,
        ..*null
    };
    let input = null.render(rate);
    let r = residue(&render_aligned(a, &input)?, &render_aligned(b, &input)?, rate);
    let (metrics, figures) = worked_out(a_name, &input, &r, rate, limits, &Limits::new(), Role::Difference);
    let mut measured = Measured::new(a_name, &Request::Null(null), rate, metrics, figures);
    measured.reference = Some(b_name.into());
    Ok(measured)
}

fn worked_out(
    name: &str,
    input: &[f32],
    r: &Residue,
    rate: f64,
    limits: &Limits,
    defaults: &Limits,
    role: Role,
) -> (Vec<Metric>, Vec<Figure>) {
    let limit = |id: &str| limits.get(id).or_else(|| defaults.get(id));
    let metrics = vec![
        Metric::new(
            "null.rms_dbfs",
            "Residue RMS",
            r.rms_db,
            "dBFS",
            "the RMS of what is left, -200 for nothing",
        )
        .judged(limit("null.rms_dbfs")),
        Metric::new(
            "null.peak_dbfs",
            "Residue peak",
            r.peak_db,
            "dBFS",
            "the largest sample of what is left, -200 for nothing",
        )
        .at(r.peak_at)
        .judged(limit("null.peak_dbfs")),
    ];

    let floor = |ys: &[f64]| {
        let lowest = ys.iter().copied().fold(0.0, f64::min);
        ((lowest - 10.0) / 10.0).floor().max(SILENT_DB / 10.0) * 10.0
    };
    let ceiling = |ys: &[f64]| ys.iter().copied().fold(SILENT_DB, f64::max).max(-10.0) + 10.0;

    let (frequencies, db): (Vec<f64>, Vec<f64>) = r
        .spectrum
        .frequencies
        .iter()
        .zip(&r.spectrum.db)
        .skip(1)
        .map(|(f, d)| (*f, *d))
        .unzip();
    let spectrum = Figure {
        id: "spectrum".into(),
        title: "Residue spectrum".into(),
        x: Axis::log("Frequency", "Hz", r.spectrum.resolution, rate / 2.0),
        y: Axis::linear("Level", "dB", floor(&db), ceiling(&db).ceil()),
        traces: vec![Trace::new(name, role, frequencies, db)],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };

    let step = r.level_step;
    let times: Vec<f64> = (0..r.levels.len()).map(|i| i as f64 * step).collect();
    let window = (step * rate).round() as usize;
    let input_levels: Vec<f64> = input.chunks(window.max(1)).map(|c| level_db(rms(c))).collect();
    let end = input.len() as f64 / rate;
    let mut level = Figure {
        id: "level".into(),
        title: "Residue over time".into(),
        x: Axis::linear("Time", "s", 0.0, end),
        y: Axis::linear("Level", "dBFS", floor(&r.levels), ceiling(&input_levels).ceil()),
        traces: vec![
            Trace::new("input", Role::Input, times.clone(), input_levels),
            Trace::new(name, role, times, r.levels.clone()),
        ],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };
    let peak = &metrics[1];
    if let Some(max) = peak.limit.as_ref().and_then(|l| l.max) {
        level.limits.push(LimitLine {
            y: max,
            from: 0.0,
            to: end,
        });
    }
    if peak.verdict == Verdict::Fail {
        level.marks.push(Mark {
            x: r.peak_at,
            y: r.peak_db,
            label: format!("{} {:.1} {}", peak.name, peak.value, peak.unit),
            fault: true,
        });
    }

    (metrics, vec![spectrum, level])
}

pub(crate) fn unchanged() -> Finding {
    Finding {
        verdict: Verdict::Info,
        text: "Its output is its input, bit for bit (once the latency it reports is taken off): at these settings it \
               changes nothing. A licensed plugin that is not signed in, a bypass, or a control at zero does this, and \
               any other measurement at these settings measures nothing."
            .into(),
        metric: Some("null.rms_dbfs".into()),
        figure: None,
        at: None,
    }
}

/// Whether the plugin, as loaded, leaves pink noise, a 1 kHz tone and quiet noise bit for bit: said first by any
/// other measurement, whose numbers would then describe nothing. All three, because some plugins rightly pass one
/// untouched: a pitch corrector has no pitch to correct in noise, and a gate or expander opens fully to anything
/// loud, acting only on what is quiet.
pub fn changes_nothing(plugin: &mut dyn Processor, rate: f64) -> Result<Option<Finding>, Error> {
    let frames = (2.0 * rate) as usize;
    let probes = [
        pink_noise(-18.0, frames, 1),
        sine(1000.0, -18.0, frames, rate),
        pink_noise(-50.0, frames, 2),
    ];
    for input in probes {
        let output = render_aligned(plugin, &input)?;
        if residue(&output, &input, rate).rms_db > SILENT_DB {
            return Ok(None);
        }
    }
    Ok(Some(unchanged()))
}

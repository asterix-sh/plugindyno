use serde::{Deserialize, Deserializer, Serialize};

use crate::Scale;

/// One picture a measurement makes: curves over two axes, what is out of its limits marked on them, and limits drawn
/// where they apply. The window, the command line's files and MCP all draw from this.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Figure {
    /// Stable within its measurement: `gain`, `magnitude`, `spectrum`.
    pub id: String,
    pub title: String,
    pub x: Axis,
    pub y: Axis,
    #[serde(default)]
    pub traces: Vec<Trace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<LimitLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<Mark>,
    /// A value over both axes, drawn as colour (harmonics over level and frequency, a waterfall).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heat: Option<Heat>,
    /// Bars rather than lines (a spectrum's harmonics).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bars: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AxisKind {
    Linear,
    Log,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Axis {
    /// "Frequency", "Time", "Gain".
    pub label: String,
    /// "Hz", "s", "dB", "ms", "°", or empty.
    pub unit: String,
    pub kind: AxisKind,
    pub min: f64,
    pub max: f64,
    /// The part shown first, when it is not all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<(f64, f64)>,
}

impl Axis {
    pub fn linear(label: &str, unit: &str, min: f64, max: f64) -> Self {
        Self {
            label: label.into(),
            unit: unit.into(),
            kind: AxisKind::Linear,
            min,
            max,
            view: None,
        }
    }

    pub fn log(label: &str, unit: &str, min: f64, max: f64) -> Self {
        Self {
            label: label.into(),
            unit: unit.into(),
            kind: AxisKind::Log,
            min,
            max,
            view: None,
        }
    }

    pub fn viewing(mut self, from: f64, to: f64) -> Self {
        self.view = Some((from, to));
        self
    }

    pub fn scale(&self) -> Scale {
        match self.kind {
            AxisKind::Linear => Scale::Linear {
                min: self.min,
                max: self.max,
            },
            AxisKind::Log => Scale::Log {
                min: self.min,
                max: self.max,
            },
        }
    }

    pub fn view_scale(&self) -> Scale {
        let (min, max) = self.view.unwrap_or((self.min, self.max));
        match self.kind {
            AxisKind::Linear => Scale::Linear { min, max },
            AxisKind::Log => Scale::Log { min, max },
        }
    }
}

/// What a curve is, which says how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The plugin measured.
    Plugin,
    /// The same measurement of the reference plugin, added by whoever compares.
    Reference,
    /// The signal that went in.
    Input,
    /// Plugin minus reference, or output minus input.
    Difference,
    /// A part of the plugin's output: one harmonic, one band.
    Part,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trace {
    pub name: String,
    pub role: Role,
    #[serde(deserialize_with = "values")]
    pub xs: Vec<f64>,
    #[serde(deserialize_with = "values")]
    pub ys: Vec<f64>,
}

/// Values read back with `null` as NaN. JSON has no NaN or infinity, so they are written as null: a gain of -inf
/// dB before any signal arrives, a level of silence.
fn values<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<f64>, D::Error> {
    Ok(Vec::<Option<f64>>::deserialize(d)?
        .into_iter()
        .map(|v| v.unwrap_or(f64::NAN))
        .collect())
}

/// One value read back as [`values`] reads a list: a mark at a gain that could not be read was written as null.
fn value<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
}

impl Trace {
    pub fn new(name: &str, role: Role, xs: Vec<f64>, ys: Vec<f64>) -> Self {
        Self {
            name: name.into(),
            role,
            xs,
            ys,
        }
    }
}

/// A limit drawn across part of the x axis at a height.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitLine {
    #[serde(deserialize_with = "value")]
    pub y: f64,
    #[serde(deserialize_with = "value")]
    pub from: f64,
    #[serde(deserialize_with = "value")]
    pub to: f64,
}

/// Something found at a point: a fault in amber, or a note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    #[serde(deserialize_with = "value")]
    pub x: f64,
    #[serde(deserialize_with = "value")]
    pub y: f64,
    pub label: String,
    pub fault: bool,
}

/// Values on a grid: `values[row * xs.len() + column]`, rows along `ys`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Heat {
    pub xs: Vec<f64>,
    pub ys: Vec<f64>,
    #[serde(deserialize_with = "values")]
    pub values: Vec<f64>,
    pub unit: String,
    /// The value drawn darkest and brightest.
    pub min: f64,
    pub max: f64,
}

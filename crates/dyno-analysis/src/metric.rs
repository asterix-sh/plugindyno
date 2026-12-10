use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

/// What a number found means against its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Inside its limit.
    Pass,
    /// Inside its limit, but within a tenth of the limit's span of its edge.
    Near,
    /// Outside its limit.
    Fail,
    /// No limit set: reported, not judged.
    Info,
}

/// The bounds a number must keep, and why those.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Limit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

impl Limit {
    pub fn max(max: f64, why: &str) -> Self {
        Self {
            min: None,
            max: Some(max),
            why: Some(why.into()),
        }
    }
}

/// Limits by metric id, such as `release.undershoot_db`.
pub type Limits = BTreeMap<String, Limit>;

/// One number a measurement found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metric {
    /// What it is, as `part.quantity_unit`: `attack.time_ms`, `release.undershoot_db`.
    pub id: String,
    /// What a person calls it: "Attack overshoot", "Release dip".
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub value: f64,
    pub unit: String,
    /// Where in the measurement it was found: seconds from the start, for a level step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<Limit>,
    pub verdict: Verdict,
    /// What the number is, for a reader who does not know the id.
    pub about: String,
    /// The same number measured on the reference plugin, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<f64>,
}

/// A value read back with `null` as NaN: JSON has no NaN, so a number that could not be worked out is written as null.
fn nullable<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(d)?.unwrap_or(f64::NAN))
}

impl Metric {
    pub fn new(id: &str, name: &str, value: f64, unit: &str, about: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            value,
            unit: unit.into(),
            at: None,
            limit: None,
            verdict: Verdict::Info,
            about: about.into(),
            reference: None,
        }
    }

    pub fn at(mut self, seconds: f64) -> Self {
        self.at = Some(seconds);
        self
    }

    /// Sets the limit and the verdict it gives.
    pub fn judged(mut self, limit: Option<&Limit>) -> Self {
        self.verdict = judge(self.value, limit);
        self.limit = limit.cloned();
        self
    }
}

pub fn judge(value: f64, limit: Option<&Limit>) -> Verdict {
    let Some(limit) = limit else { return Verdict::Info };
    if limit.min.is_none() && limit.max.is_none() {
        return Verdict::Info;
    }
    if !value.is_finite() {
        return Verdict::Fail;
    }
    if limit.min.is_some_and(|m| value < m) || limit.max.is_some_and(|m| value > m) {
        return Verdict::Fail;
    }

    let margin = match (limit.min, limit.max) {
        (Some(lo), Some(hi)) => (hi - lo) * 0.1,
        (Some(m), None) | (None, Some(m)) => m.abs() * 0.1,
        (None, None) => unreachable!(),
    };
    let near_edge = limit.min.is_some_and(|m| value < m + margin) || limit.max.is_some_and(|m| value > m - margin);
    if near_edge && margin > 0.0 {
        Verdict::Near
    } else {
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts() {
        let max = Limit::max(1.0, "");
        assert_eq!(judge(0.5, Some(&max)), Verdict::Pass);
        assert_eq!(judge(0.95, Some(&max)), Verdict::Near);
        assert_eq!(judge(1.0, Some(&max)), Verdict::Near);
        assert_eq!(judge(1.01, Some(&max)), Verdict::Fail);
        assert_eq!(judge(f64::NAN, Some(&max)), Verdict::Fail);
        assert_eq!(judge(5.0, None), Verdict::Info);

        let range = Limit {
            min: Some(10.0),
            max: Some(20.0),
            why: None,
        };
        assert_eq!(judge(10.5, Some(&range)), Verdict::Near);
        assert_eq!(judge(15.0, Some(&range)), Verdict::Pass);
        assert_eq!(judge(9.0, Some(&range)), Verdict::Fail);
    }
}

/// Maps values on an axis to a position from 0 (the start) to 1 (the end).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scale {
    Linear {
        min: f64,
        max: f64,
    },
    /// Logarithmic, for frequency: `min` must be above zero.
    Log {
        min: f64,
        max: f64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub value: f64,
    pub label: String,
    /// A labelled line, rather than a quiet one between.
    pub major: bool,
}

impl Scale {
    pub fn min(&self) -> f64 {
        match *self {
            Scale::Linear { min, .. } | Scale::Log { min, .. } => min,
        }
    }

    pub fn max(&self) -> f64 {
        match *self {
            Scale::Linear { max, .. } | Scale::Log { max, .. } => max,
        }
    }

    pub fn to_unit(&self, value: f64) -> f64 {
        match *self {
            Scale::Linear { min, max } => (value - min) / (max - min),
            Scale::Log { min, max } => (value / min).ln() / (max / min).ln(),
        }
    }

    pub fn from_unit(&self, unit: f64) -> f64 {
        match *self {
            Scale::Linear { min, max } => min + unit * (max - min),
            Scale::Log { min, max } => min * (max / min).powf(unit),
        }
    }

    /// The same kind of scale over a part of this one: `from` and `to` are units of this one. Zooming in is a part
    /// inside 0 to 1, out one beyond it.
    pub fn part(&self, from: f64, to: f64) -> Scale {
        let (min, max) = (self.from_unit(from), self.from_unit(to));
        match self {
            Scale::Linear { .. } => Scale::Linear { min, max },
            Scale::Log { .. } => Scale::Log { min, max },
        }
    }

    /// Lines to draw: for a log scale 1, 2 and 5 in each decade labelled and the rest quiet; for a linear one a
    /// step of 1, 2 or 5 times a power of ten giving about `about` labelled lines.
    pub fn ticks(&self, about: usize) -> Vec<Tick> {
        match *self {
            Scale::Log { min, max } => {
                let mut ticks = Vec::new();
                let mut decade = 10f64.powf(min.log10().floor());
                while decade <= max {
                    for m in 1..10 {
                        let value = decade * m as f64;
                        if value >= min * (1.0 - 1e-9) && value <= max * (1.0 + 1e-9) {
                            let major = matches!(m, 1 | 2 | 5);
                            let label = if major { hertz(value) } else { String::new() };
                            ticks.push(Tick { value, label, major });
                        }
                    }
                    decade *= 10.0;
                }
                ticks
            }
            Scale::Linear { min, max } => {
                let raw = (max - min).abs() / about.max(1) as f64;
                let power = 10f64.powf(raw.log10().floor());
                let step = [1.0, 2.0, 5.0, 10.0]
                    .iter()
                    .map(|m| m * power)
                    .find(|s| *s >= raw)
                    .unwrap_or(10.0 * power);
                let (lo, hi) = (min.min(max), min.max(max));
                let mut value = (lo / step).ceil() * step;
                let mut ticks = Vec::new();
                while value <= hi + step * 1e-9 {
                    let v = if value.abs() < step * 1e-9 { 0.0 } else { value };
                    ticks.push(Tick {
                        value: v,
                        label: number(v, step),
                        major: true,
                    });
                    value += step;
                }
                ticks
            }
        }
    }
}

/// 20, 200, 2k, 20k.
pub fn hertz(value: f64) -> String {
    if value >= 1000.0 {
        trim(value / 1000.0) + "k"
    } else {
        trim(value)
    }
}

fn number(value: f64, step: f64) -> String {
    let decimals = if step >= 1.0 {
        0
    } else {
        (-step.log10()).ceil() as usize
    };
    format!("{value:.decimals$}")
}

fn trim(value: f64) -> String {
    let s = format!("{value:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_scale_puts_a_decade_in_equal_parts() {
        let s = Scale::Log {
            min: 10.0,
            max: 10_000.0,
        };
        assert!((s.to_unit(100.0) - 1.0 / 3.0).abs() < 1e-12);
        assert!((s.from_unit(2.0 / 3.0) - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn log_ticks_label_one_two_five() {
        let ticks = Scale::Log {
            min: 20.0,
            max: 20_000.0,
        }
        .ticks(0);
        let labels: Vec<_> = ticks.iter().filter(|t| t.major).map(|t| t.label.as_str()).collect();
        assert_eq!(
            labels,
            ["20", "50", "100", "200", "500", "1k", "2k", "5k", "10k", "20k"]
        );
        assert!(ticks.iter().any(|t| t.value == 30.0 && !t.major));
    }

    #[test]
    fn linear_ticks_step_nicely() {
        let labels: Vec<_> = Scale::Linear { min: -24.0, max: 12.0 }
            .ticks(6)
            .into_iter()
            .map(|t| t.label)
            .collect();
        assert_eq!(labels, ["-20", "-10", "0", "10"]);
        let labels: Vec<_> = Scale::Linear { min: 0.0, max: 1.0 }
            .ticks(4)
            .into_iter()
            .map(|t| t.label)
            .collect();
        assert_eq!(labels, ["0.0", "0.5", "1.0"]);
    }

    #[test]
    fn a_part_zooms() {
        let s = Scale::Log {
            min: 10.0,
            max: 10_000.0,
        }
        .part(1.0 / 3.0, 2.0 / 3.0);
        assert!((s.min() - 100.0).abs() < 1e-9 && (s.max() - 1000.0).abs() < 1e-9);
    }
}

use serde::{Deserialize, Serialize};

/// A slope this close to one is a straight line: no threshold or knee to find.
const STRAIGHT: f64 = 0.02;
/// The steepest ratio reported; a limiter's slope of zero would be infinite.
const STEEPEST: f64 = 1000.0;

/// A static curve fitted to the usual compressor model: the output follows the input below the knee, bends over a
/// knee `knee_db` wide centred on `threshold_db`, and rises one dB for every `ratio` dB above it, all moved by
/// `gain_db` of make-up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CurveFit {
    /// `None` when the curve is a straight line.
    pub threshold_db: Option<f64>,
    pub knee_db: Option<f64>,
    pub ratio: f64,
    pub gain_db: f64,
    /// The largest gap between the curve and the model, in dB, and the input level where it is.
    pub departure_db: f64,
    pub departure_at: f64,
}

/// How far above the line through the origin the model bends the output, for each dB of slope lost: zero below the
/// knee, a parabola across it, the distance past the threshold above it.
fn bend(x: f64, threshold: f64, knee: f64) -> f64 {
    let lower = threshold - knee / 2.0;
    if x <= lower {
        0.0
    } else if x >= threshold + knee / 2.0 {
        x - threshold
    } else {
        (x - lower).powi(2) / (2.0 * knee)
    }
}

/// The make-up gain and the slope minus one that fit best for a threshold and knee, and the squared error left.
/// Both enter the model linearly, so they are solved for exactly.
fn solve(inputs: &[f64], outputs: &[f64], threshold: f64, knee: f64) -> (f64, f64, f64) {
    let n = inputs.len() as f64;
    let h: Vec<f64> = inputs.iter().map(|&x| bend(x, threshold, knee)).collect();
    let r: Vec<f64> = inputs.iter().zip(outputs).map(|(x, y)| y - x).collect();
    let (mh, mr) = (h.iter().sum::<f64>() / n, r.iter().sum::<f64>() / n);
    let shh: f64 = h.iter().map(|v| (v - mh).powi(2)).sum();
    let shr: f64 = h.iter().zip(&r).map(|(a, b)| (a - mh) * (b - mr)).sum();
    let b = if shh > 1e-12 { shr / shh } else { 0.0 };
    let a = mr - b * mh;
    let error = h.iter().zip(&r).map(|(h, r)| (r - a - b * h).powi(2)).sum();
    (a, b, error)
}

/// Fits the model to a curve read at `inputs` (rising, dBFS) giving `outputs` (dBFS): a coarse search over the
/// threshold and knee, then a fine one around the best.
pub fn fit_curve(inputs: &[f64], outputs: &[f64]) -> CurveFit {
    let (low, high) = (inputs[0], inputs[inputs.len() - 1]);
    let widest = (high - low).min(30.0);

    let search = |thresholds: Vec<f64>, knees: Vec<f64>| {
        let mut best = (f64::INFINITY, low, 0.0);
        for &t in &thresholds {
            for &k in &knees {
                let (_, _, error) = solve(inputs, outputs, t, k);
                if error < best.0 - 1e-12 {
                    best = (error, t, k);
                }
            }
        }
        (best.1, best.2)
    };
    let span = |from: f64, to: f64, step: f64| -> Vec<f64> {
        let count = ((to - from) / step).round() as usize;
        (0..=count).map(|i| from + i as f64 * step).collect()
    };

    let (t, k) = search(span(low, high, 0.1), span(0.0, widest, 0.5));
    let (threshold, knee) = search(
        span((t - 0.1).max(low), (t + 0.1).min(high), 0.005),
        span((k - 0.5).max(0.0), (k + 0.5).min(widest), 0.025),
    );
    let (gain, b, _) = solve(inputs, outputs, threshold, knee);
    let slope = 1.0 + b;

    let (departure_db, departure_at) = inputs
        .iter()
        .zip(outputs)
        .map(|(&x, &y)| ((y - (x + gain + b * bend(x, threshold, knee))).abs(), x))
        .fold((0.0, low), |best, d| if d.0 > best.0 { d } else { best });

    let straight = b.abs() < STRAIGHT;
    CurveFit {
        threshold_db: (!straight).then_some(threshold),
        knee_db: (!straight).then_some(knee),
        ratio: (1.0 / slope.max(1.0 / STEEPEST)).min(STEEPEST),
        gain_db: gain,
        departure_db,
        departure_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(threshold: f64, knee: f64, ratio: f64, gain: f64) -> (Vec<f64>, Vec<f64>) {
        let inputs: Vec<f64> = (-60..=0).map(f64::from).collect();
        let outputs = inputs
            .iter()
            .map(|&x| gain + x + (1.0 / ratio - 1.0) * bend(x, threshold, knee))
            .collect();
        (inputs, outputs)
    }

    #[test]
    fn a_hard_knee_is_found() {
        let (x, y) = curve(-24.0, 0.0, 4.0, 0.0);
        let fit = fit_curve(&x, &y);
        assert!((fit.threshold_db.unwrap() + 24.0).abs() < 0.01, "{fit:?}");
        assert!(fit.knee_db.unwrap() < 0.05, "{fit:?}");
        assert!((fit.ratio - 4.0).abs() < 0.01, "{fit:?}");
        assert!(fit.departure_db < 0.01, "{fit:?}");
    }

    #[test]
    fn a_soft_knee_with_make_up_is_found() {
        let (x, y) = curve(-20.3, 6.0, 3.0, 2.0);
        let fit = fit_curve(&x, &y);
        assert!((fit.threshold_db.unwrap() + 20.3).abs() < 0.02, "{fit:?}");
        assert!((fit.knee_db.unwrap() - 6.0).abs() < 0.05, "{fit:?}");
        assert!((fit.ratio - 3.0).abs() < 0.01, "{fit:?}");
        assert!((fit.gain_db - 2.0).abs() < 0.01, "{fit:?}");
    }

    #[test]
    fn a_straight_line_has_no_threshold() {
        let (x, y) = curve(-30.0, 0.0, 1.0, -6.0);
        let fit = fit_curve(&x, &y);
        assert_eq!(fit.threshold_db, None);
        assert!((fit.ratio - 1.0).abs() < 1e-9);
        assert!((fit.gain_db + 6.0).abs() < 1e-9);
    }

    #[test]
    fn a_kink_the_model_cannot_follow_is_where_it_is() {
        let (x, mut y) = curve(-24.0, 0.0, 4.0, 0.0);
        y[50] += 3.0;
        let fit = fit_curve(&x, &y);
        assert_eq!(fit.departure_at, -10.0);
        assert!(fit.departure_db > 2.5, "{fit:?}");
    }

    #[test]
    fn a_limiter_has_a_finite_ratio() {
        let (x, y) = curve(-10.0, 0.0, f64::INFINITY, 0.0);
        let fit = fit_curve(&x, &y);
        assert!(fit.ratio >= 100.0 && fit.ratio <= STEEPEST, "{fit:?}");
    }
}

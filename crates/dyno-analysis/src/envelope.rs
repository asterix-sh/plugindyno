use std::f64::consts::TAU;

/// The amplitude of `frequency` in `samples` at every sample: the signal is demodulated by a sine and a cosine at
/// that frequency and each averaged over exactly one period, which removes everything else a plugin adds at
/// multiples of the frequency. Its time resolution is about one period. Samples within half a period of either
/// end, where the average does not fit, are NaN.
pub fn amplitude(samples: &[f32], frequency: f64, rate: f64) -> Vec<f64> {
    let period = rate / frequency;
    let w = TAU * frequency / rate;

    // The integral of each product, the samples joined by straight lines, from the first sample to each one.
    let integral = |part: &dyn Fn(usize) -> f64| {
        let values: Vec<f64> = (0..samples.len()).map(part).collect();
        let mut sums = Vec::with_capacity(values.len());
        let mut total = 0.0;
        for k in 0..values.len() {
            if k > 0 {
                total += (values[k - 1] + values[k]) / 2.0;
            }
            sums.push(total);
        }
        (values, sums)
    };
    let in_phase = integral(&|i| samples[i] as f64 * (w * i as f64).cos());
    let quadrature = integral(&|i| samples[i] as f64 * (w * i as f64).sin());

    // The integral up to a fractional position.
    let at = |(values, sums): &(Vec<f64>, Vec<f64>), t: f64| {
        let k = t.floor() as usize;
        let f = t - k as f64;
        if f == 0.0 {
            sums[k]
        } else {
            sums[k] + f * values[k] + f * f / 2.0 * (values[k + 1] - values[k])
        }
    };

    let half = period / 2.0;
    let last = samples.len().saturating_sub(1) as f64;
    (0..samples.len())
        .map(|n| {
            let (a, b) = (n as f64 - half, n as f64 + half);
            if a < 0.0 || b > last {
                return f64::NAN;
            }
            let i = (at(&in_phase, b) - at(&in_phase, a)) / period;
            let q = (at(&quadrature, b) - at(&quadrature, a)) / period;
            2.0 * (i * i + q * q).sqrt()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steady_sine_reads_its_amplitude_whatever_its_period() {
        for frequency in [1000.0, 997.0, 3141.5] {
            let x = dyno_signal::sine(frequency, -6.0, 9600, 48000.0);
            let a = amplitude(&x, frequency, 48000.0);
            let expected = dyno_signal::db_to_gain(-6.0);
            for v in &a[200..9400] {
                // Averaging over a period that is not a whole number of samples costs up to 0.01 dB.
                assert!(
                    (v - expected).abs() < 1.2e-3 * expected,
                    "{frequency} Hz: {v} not {expected}"
                );
            }
            assert!(a[0].is_nan() && a[9599].is_nan());
        }
    }

    #[test]
    fn harmonics_do_not_count() {
        let rate = 48000.0;
        let x: Vec<f32> = (0..9600)
            .map(|i| {
                let t = TAU * 1000.0 * i as f64 / rate;
                (0.5 * t.sin() + 0.2 * (3.0 * t).sin() + 0.1 * (2.0 * t).cos()) as f32
            })
            .collect();
        for v in &amplitude(&x, 1000.0, rate)[100..9500] {
            assert!((v - 0.5).abs() < 1e-5, "{v}");
        }
    }
}

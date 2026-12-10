use realfft::RealFftPlanner;
use realfft::num_complex::Complex64;
use std::f64::consts::TAU;

/// A spectrum: each bin's frequency and level in dB of a full-scale sine's peak, so a sine at -6 dBFS reads -6 dB
/// in its bin whatever the length.
pub struct Spectrum {
    pub frequencies: Vec<f64>,
    pub db: Vec<f64>,
    /// The width of a bin in Hz.
    pub resolution: f64,
}

impl Spectrum {
    /// The spectrum cut to about `points` log-spaced bands from `from` to `to` Hz, each band its loudest bin, so a
    /// tone or harmonic keeps its peak and frequency however few points are drawn. Bands with no bin are left out.
    pub fn log_bands(&self, from: f64, to: f64, points: usize) -> (Vec<f64>, Vec<f64>) {
        let ratio = (to / from).powf(1.0 / points.max(1) as f64);
        let (mut xs, mut ys) = (Vec::new(), Vec::new());
        let mut k = (from / self.resolution).ceil() as usize;
        let mut edge = from;
        while edge < to && k < self.db.len() {
            edge = (edge * ratio).min(to);
            let mut loudest: Option<usize> = None;
            while k < self.db.len() && self.frequencies[k] <= edge {
                if loudest.is_none_or(|l| self.db[k] > self.db[l]) {
                    loudest = Some(k);
                }
                k += 1;
            }
            if let Some(l) = loudest {
                xs.push(self.frequencies[l]);
                ys.push(self.db[l]);
            }
        }
        (xs, ys)
    }
}

/// A four-term Blackman-Harris window: sidelobes below -92 dB, so a harmonic at -120 dB is not hidden by its
/// fundamental's leakage.
pub fn blackman_harris(n: usize) -> Vec<f64> {
    let (a0, a1, a2, a3) = (0.35875, 0.48829, 0.14128, 0.01168);
    (0..n)
        .map(|i| {
            let x = TAU * i as f64 / (n.max(2) - 1) as f64;
            a0 - a1 * x.cos() + a2 * (2.0 * x).cos() - a3 * (3.0 * x).cos()
        })
        .collect()
}

/// The windowed spectrum of `samples` at `rate`.
pub fn spectrum(samples: &[f32], rate: f64) -> Spectrum {
    let n = samples.len();
    let window = blackman_harris(n);
    let gain: f64 = window.iter().sum();
    let mut input: Vec<f64> = samples.iter().zip(&window).map(|(&s, w)| s as f64 * w).collect();

    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(n);
    let mut output = fft.make_output_vec();
    fft.process(&mut input, &mut output).expect("lengths match the plan");

    let resolution = rate / n as f64;
    let frequencies = (0..output.len()).map(|k| k as f64 * resolution).collect();
    let db = output
        .iter()
        .map(|c| 20.0 * (2.0 * c.norm() / gain).max(1e-15).log10())
        .collect();
    Spectrum {
        frequencies,
        db,
        resolution,
    }
}

/// `a` convolved with `b`, through the FFT.
pub fn convolve(a: &[f32], b: &[f32]) -> Vec<f64> {
    let len = a.len() + b.len() - 1;
    let n = len.next_power_of_two();
    let mut planner = RealFftPlanner::<f64>::new();
    let (forward, inverse) = (planner.plan_fft_forward(n), planner.plan_fft_inverse(n));

    let transform = |x: &[f32]| {
        let mut padded: Vec<f64> = x.iter().map(|&v| v as f64).collect();
        padded.resize(n, 0.0);
        let mut out = forward.make_output_vec();
        forward.process(&mut padded, &mut out).expect("lengths match the plan");
        out
    };
    let (fa, fb) = (transform(a), transform(b));
    let mut product: Vec<_> = fa.iter().zip(&fb).map(|(x, y)| x * y).collect();
    let mut out = inverse.make_output_vec();
    inverse.process(&mut product, &mut out).expect("lengths match the plan");
    out.truncate(len);
    out.iter_mut().for_each(|v| *v /= n as f64);
    out
}

/// The FFT of `x` zero-padded to `n`, from DC to the Nyquist frequency.
pub(crate) fn forward(x: &[f64], n: usize) -> Vec<Complex64> {
    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(n);
    let mut padded = x.to_vec();
    padded.resize(n, 0.0);
    let mut out = fft.make_output_vec();
    fft.process(&mut padded, &mut out).expect("lengths match the plan");
    out
}

/// The `n` samples whose FFT is `spectrum` (DC to the Nyquist frequency), scaled so `inverse(forward(x))` is `x`.
pub(crate) fn inverse(spectrum: &[Complex64], n: usize) -> Vec<f64> {
    let fft = RealFftPlanner::<f64>::new().plan_fft_inverse(n);
    let mut bins = spectrum.to_vec();
    // A real signal's DC and Nyquist bins are real.
    for i in [0, bins.len() - 1] {
        bins[i].im = 0.0;
    }
    let mut out = fft.make_output_vec();
    fft.process(&mut bins, &mut out).expect("lengths match the plan");
    out.iter_mut().for_each(|v| *v /= n as f64);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sine_reads_its_level_in_its_bin() {
        let x = dyno_signal::sine(1000.0, -6.0, 48000, 48000.0);
        let s = spectrum(&x, 48000.0);
        let k = (1000.0 / s.resolution).round() as usize;
        assert!((s.db[k] + 6.0).abs() < 0.01, "{}", s.db[k]);
        assert!(s.db[k + 40] < -140.0, "leakage {}", s.db[k + 40]);
    }

    #[test]
    fn convolution_matches_the_direct_sum() {
        let a = [1.0f32, 2.0, 3.0];
        let b = [0.0f32, 1.0, 0.5];
        let c = convolve(&a, &b);
        let expected = [0.0, 1.0, 2.5, 4.0, 1.5];
        for (x, y) in c.iter().zip(expected) {
            assert!((x - y).abs() < 1e-9, "{c:?}");
        }
    }
}

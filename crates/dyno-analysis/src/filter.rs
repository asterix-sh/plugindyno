use realfft::num_complex::Complex64;
use std::f64::consts::TAU;

/// A second-order filter from Robert Bristow-Johnson's cookbook, run in double precision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
}

impl Biquad {
    fn normalised(b: [f64; 3], a: [f64; 3]) -> Self {
        Self {
            b: b.map(|v| v / a[0]),
            a: [a[1] / a[0], a[2] / a[0]],
        }
    }

    fn angle(frequency: f64, q: f64, rate: f64) -> (f64, f64) {
        let w = TAU * frequency / rate;
        (w.cos(), w.sin() / (2.0 * q))
    }

    pub fn low_pass(frequency: f64, q: f64, rate: f64) -> Self {
        let (cos, alpha) = Self::angle(frequency, q, rate);
        let b = (1.0 - cos) / 2.0;
        Self::normalised([b, 2.0 * b, b], [1.0 + alpha, -2.0 * cos, 1.0 - alpha])
    }

    pub fn high_pass(frequency: f64, q: f64, rate: f64) -> Self {
        let (cos, alpha) = Self::angle(frequency, q, rate);
        let b = (1.0 + cos) / 2.0;
        Self::normalised([b, -2.0 * b, b], [1.0 + alpha, -2.0 * cos, 1.0 - alpha])
    }

    pub fn low_shelf(frequency: f64, q: f64, gain_db: f64, rate: f64) -> Self {
        let (cos, alpha) = Self::angle(frequency, q, rate);
        let a = 10f64.powf(gain_db / 40.0);
        let s = 2.0 * a.sqrt() * alpha;
        Self::normalised(
            [
                a * ((a + 1.0) - (a - 1.0) * cos + s),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - s),
            ],
            [
                (a + 1.0) + (a - 1.0) * cos + s,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - s,
            ],
        )
    }

    pub fn peaking(frequency: f64, q: f64, gain_db: f64, rate: f64) -> Self {
        let (cos, alpha) = Self::angle(frequency, q, rate);
        let a = 10f64.powf(gain_db / 40.0);
        Self::normalised(
            [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
        )
    }

    /// The filter's response at `frequency`.
    pub fn response(&self, frequency: f64, rate: f64) -> Complex64 {
        let z = Complex64::from_polar(1.0, -TAU * frequency / rate);
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        (b0 + z * (b1 + z * b2)) / (1.0 + z * (a1 + z * a2))
    }

    /// `samples` filtered from rest.
    pub fn process(&self, samples: &[f64]) -> Vec<f64> {
        let (mut s1, mut s2) = (0.0, 0.0);
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        samples
            .iter()
            .map(|&x| {
                let y = b0 * x + s1;
                s1 = b1 * x - a1 * y + s2;
                s2 = b2 * x - a2 * y;
                y
            })
            .collect()
    }
}

/// An octave band around `centre`: fourth-order Butterworth high- and low-pass filters an octave apart, so the band
/// is -3 dB at its edges and half a decibel down at its centre.
pub fn octave_band(centre: f64, rate: f64) -> [Biquad; 4] {
    let (low, high) = (centre / 2f64.sqrt(), centre * 2f64.sqrt());
    // The two sections' Q of a fourth-order Butterworth filter.
    let (q1, q2) = (0.541_196_100_146_197, 1.306_562_964_876_376_7);
    [
        Biquad::high_pass(low, q1, rate),
        Biquad::high_pass(low, q2, rate),
        Biquad::low_pass(high, q1, rate),
        Biquad::low_pass(high, q2, rate),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48000.0;

    fn db(c: Complex64) -> f64 {
        20.0 * c.norm().log10()
    }

    #[test]
    fn the_cookbook_filters_have_their_textbook_gains() {
        let lp = Biquad::low_pass(1000.0, std::f64::consts::FRAC_1_SQRT_2, RATE);
        assert!(db(lp.response(10.0, RATE)).abs() < 1e-4);
        assert!((db(lp.response(1000.0, RATE)) + 3.0103).abs() < 1e-3);
        let shelf = Biquad::low_shelf(200.0, std::f64::consts::FRAC_1_SQRT_2, 6.0, RATE);
        assert!((db(shelf.response(5.0, RATE)) - 6.0).abs() < 0.01);
        assert!((db(shelf.response(200.0, RATE)) - 3.0).abs() < 0.01);
        assert!(db(shelf.response(15000.0, RATE)).abs() < 0.01);
    }

    #[test]
    fn processing_matches_the_response() {
        let hp = Biquad::high_pass(500.0, 0.9, RATE);
        let x: Vec<f64> = (0..48000).map(|n| (TAU * 300.0 * n as f64 / RATE).sin()).collect();
        let y = hp.process(&x);
        let peak = y[24000..].iter().fold(0f64, |m, v| m.max(v.abs()));
        assert!((20.0 * peak.log10() - db(hp.response(300.0, RATE))).abs() < 0.01);
    }

    #[test]
    fn an_octave_band_passes_its_middle_and_halves_at_its_edges() {
        let band = octave_band(1000.0, RATE);
        let at = |f: f64| db(band.iter().map(|b| b.response(f, RATE)).product());
        assert!((at(1000.0) + 0.52).abs() < 0.01, "{}", at(1000.0));
        assert!((at(1000.0 * 2f64.sqrt()) + 3.0).abs() < 0.2);
        assert!(at(250.0) < -20.0 && at(4000.0) < -20.0);
    }
}

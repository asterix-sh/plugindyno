use realfft::RealFftPlanner;

use crate::convolve;
use crate::fft::forward;

/// How many samples `output` lags `input`, to a fraction of a sample: the peak of their cross-correlation over lags
/// from 0 to `longest`, placed between samples by a parabola through it and its neighbours. A plugin that turns the
/// polarity over still has its delay found. `None` when nothing in the output follows the input.
pub fn delay(input: &[f32], output: &[f32], longest: usize) -> Option<f64> {
    let reversed: Vec<f32> = input.iter().rev().copied().collect();
    let correlation = convolve(&reversed, output);
    let at = |lag: usize| correlation.get(input.len() - 1 + lag).map_or(0.0, |c| c.abs());

    let longest = longest.min(output.len().saturating_sub(1));
    let (lag, peak) = (0..=longest)
        .map(|lag| (lag, at(lag)))
        .fold((0, 0.0), |best, x| if x.1 > best.1 { x } else { best });
    if peak <= 0.0 {
        return None;
    }

    let (before, after) = (if lag > 0 { at(lag - 1) } else { 0.0 }, at(lag + 1));
    let curvature = before - 2.0 * peak + after;
    let offset = if curvature < 0.0 {
        0.5 * (before - after) / curvature
    } else {
        0.0
    };
    Some(lag as f64 + offset)
}

/// Where the output first follows the input, in whole samples: the first lag of the plugin's impulse response,
/// found by dividing the output's spectrum by the input's, that stands clear of both a thousandth of its peak and
/// twice the loudest of its negative lags, where only hiss and noise can be, then followed back down its rise. A pure delay starts where it peaks; a
/// filter starts on time and peaks later, by its own group delay, and a steep one rises over its first samples, which
/// a cross-correlation's sidelobes would hide; a linear-phase one starts well before its centre. `None` when nothing
/// in the output follows the input.
pub fn onset(input: &[f32], output: &[f32], longest: usize) -> Option<f64> {
    let response = response(input, output);
    let n = response.len();
    let longest = longest.min(n / 2 - 1);
    let ahead = &response[..=longest];
    let peak = ahead.iter().fold(0f64, |m, v| m.max(v.abs()));
    if peak <= 0.0 {
        return None;
    }
    let noise = response[n - longest..].iter().fold(0f64, |m, v| m.max(v.abs()));
    let floor = (peak * 1e-3).max(noise * 2.0);
    let mut lag = ahead.iter().position(|v| v.abs() >= floor)?;
    // A steep filter rises from far below a thousandth of its peak, the further the higher the rate: follow its rise
    // back while it stays clear of the noise and of rounding, and keeps falling as it goes.
    let quiet = (peak * 1e-6).max(noise * 2.0);
    while lag > 0 && ahead[lag - 1].abs() >= quiet && ahead[lag - 1].abs() <= ahead[lag].abs() {
        lag -= 1;
    }
    Some(lag as f64)
}

/// How much of the plugin's impulse response, over lags from 0 to `longest`, comes within `within` samples after
/// `start`: nearly all of it for a delay, and a small part for echoes and a tail, whose late start is their own
/// sound rather than a delay a host should take off. What does not follow the input the same way throughout (a delay
/// that wanders, hiss) spreads over every lag, the negative ones too, where nothing that follows the input can be,
/// so as much as they hold is not counted.
pub fn share_near(input: &[f32], output: &[f32], longest: usize, start: usize, within: usize) -> f64 {
    let response = response(input, output);
    let n = response.len();
    let longest = longest.min(n / 2 - 1);
    let ahead = &response[..=longest];
    let energy = |x: &[f64]| x.iter().map(|v| v * v).sum::<f64>();
    let follows = energy(ahead) - energy(&response[n - longest..]);
    if follows <= 0.0 {
        return 0.0;
    }
    (energy(&ahead[start.min(longest)..(start + within).min(longest + 1)]) / follows).min(1.0)
}

/// The plugin's impulse response, found by dividing the output's spectrum by the input's: lags from 0 up, the
/// negative ones wrapped round to the end.
fn response(input: &[f32], output: &[f32]) -> Vec<f64> {
    let n = (input.len() + output.len()).next_power_of_two();
    let widen = |x: &[f32]| x.iter().map(|&v| v as f64).collect::<Vec<_>>();
    let (x, y) = (forward(&widen(input), n), forward(&widen(output), n));
    // A small floor under the input's power keeps the few bins where white noise is nearly silent from blowing up;
    // any more smears error over every lag, which buries a steep filter's first samples.
    let mean = x.iter().map(|c| c.norm_sqr()).sum::<f64>() / x.len() as f64;
    let mut h: Vec<_> = x
        .iter()
        .zip(&y)
        .map(|(x, y)| y * x.conj() / (x.norm_sqr() + 1e-6 * mean))
        .collect();
    let inverse = RealFftPlanner::<f64>::new().plan_fft_inverse(n);
    let mut response = inverse.make_output_vec();
    inverse.process(&mut h, &mut response).expect("lengths match the plan");
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_signal::white_noise;

    fn delayed(x: &[f32], by: usize) -> Vec<f32> {
        let mut y = vec![0.0; by];
        y.extend_from_slice(&x[..x.len() - by]);
        y
    }

    #[test]
    fn a_whole_sample_delay_is_found_exactly() {
        let x = white_noise(-20.0, 48000, 3);
        for by in [0, 1, 64, 1000] {
            let found = delay(&x, &delayed(&x, by), 4800).unwrap();
            assert!((found - by as f64).abs() < 0.02, "{by}: {found}");
        }
    }

    #[test]
    fn half_a_sample_lands_between_two() {
        let x = white_noise(-20.0, 48000, 3);
        let (a, b) = (delayed(&x, 10), delayed(&x, 11));
        let y: Vec<f32> = a.iter().zip(&b).map(|(a, b)| (a + b) / 2.0).collect();
        let found = delay(&x, &y, 4800).unwrap();
        assert!((found - 10.5).abs() < 0.05, "{found}");
    }

    #[test]
    fn a_filter_starts_on_time_and_peaks_later() {
        let x = white_noise(-20.0, 48000, 3);
        // A one-pole low pass at about 200 Hz: no delay, but its impulse response spreads out.
        let mut y = Vec::with_capacity(x.len());
        let mut state = 0.0f32;
        for v in &x {
            state += 0.025 * (v - state);
            y.push(state);
        }
        assert_eq!(onset(&x, &y, 4800), Some(0.0));
        // Four of them in a row rise as the cube of time over their first samples, yet still start on time.
        let mut steep = y.clone();
        for _ in 0..3 {
            let mut state = 0.0f32;
            for v in steep.iter_mut() {
                state += 0.25 * (*v - state);
                *v = state;
            }
        }
        assert_eq!(onset(&x, &steep, 4800), Some(0.0));
        let hissy: Vec<f32> = delayed(&x, 48)
            .iter()
            .zip(white_noise(-30.0, x.len(), 9))
            .map(|(a, b)| a + b)
            .collect();
        assert_eq!(onset(&x, &hissy, 4800), Some(48.0));
    }

    #[test]
    fn a_steep_band_pass_starts_on_time_at_every_rate() {
        // Eighth order: fourth-order Butterworth high and low passes, 200 Hz to 4 kHz. Its first
        // sample is tiny, and the tinier the higher the rate, yet it is the output and starts at time zero.
        for rate in [44100.0, 48000.0, 96000.0, 192000.0] {
            let x = white_noise(-20.0, rate as usize, 3);
            let longest = rate as usize / 10;
            let stages = [
                crate::Biquad::high_pass(200.0, 0.5412, rate),
                crate::Biquad::high_pass(200.0, 1.3066, rate),
                crate::Biquad::low_pass(4000.0, 0.5412, rate),
                crate::Biquad::low_pass(4000.0, 1.3066, rate),
            ];
            // Silence after the noise, as the measurement sends, so the filter's tail is heard out.
            let mut y: Vec<f64> = x
                .iter()
                .map(|&v| v as f64)
                .chain(std::iter::repeat_n(0.0, longest))
                .collect();
            for stage in &stages {
                y = stage.process(&y);
            }
            let y: Vec<f32> = y.iter().map(|&v| v as f32).collect();
            assert_eq!(onset(&x, &y, longest), Some(0.0), "at {rate} Hz");
        }
    }

    #[test]
    fn a_delay_arrives_at_once_and_a_tail_does_not() {
        let x = white_noise(-20.0, 48000, 3);
        assert!(share_near(&x, &delayed(&x, 64), 4800, 64, 240) > 0.99);
        // Echoes every 10 ms, each 2 dB quieter, from 25 ms on: most of them come well after the first.
        let mut y = vec![0.0f32; x.len()];
        for k in 0..40 {
            let gain = 10f32.powf(-2.0 * k as f32 / 20.0);
            for (out, v) in y.iter_mut().zip(delayed(&x, 1200 + 480 * k)) {
                *out += gain * v;
            }
        }
        let share = share_near(&x, &y, 24000, 1200, 240);
        assert!(share < 0.5, "{share}");
    }

    #[test]
    fn polarity_does_not_hide_the_delay_and_silence_has_none() {
        let x = white_noise(-20.0, 48000, 3);
        let y: Vec<f32> = delayed(&x, 64).iter().map(|v| -v).collect();
        assert!((delay(&x, &y, 4800).unwrap() - 64.0).abs() < 0.02);
        assert_eq!(delay(&x, &vec![0.0; x.len()], 4800), None);
    }
}

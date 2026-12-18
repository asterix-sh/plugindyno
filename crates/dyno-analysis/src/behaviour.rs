//! The numbers behind the behaviour checks: how far two renders' levels stray from each other window by window, the
//! largest jump from one sample to the next, and how much of a signal sits pinned at its own peak.

use crate::{SILENT_DB, level_db, rms};

/// Levels quieter than this in both renders are silence in both, and are not compared.
pub const QUIET_DB: f64 = -100.0;

/// The RMS level of `samples` in windows of `window` samples from `start`, in dBFS. A last part shorter than half a
/// window is left out.
pub fn window_levels(samples: &[f32], start: usize, window: usize) -> Vec<f64> {
    let window = window.max(1);
    samples
        .get(start..)
        .unwrap_or_default()
        .chunks(window)
        .filter(|c| c.len() * 2 >= window)
        .map(|c| level_db(rms(c)))
        .collect()
}

/// The largest difference in dB between two renders' levels, window by window from `start` (in both), and the
/// index of the window where it is. Windows silent in both are skipped; one silent where the other is not counts
/// from `QUIET_DB`, so a sound that is missing reads as far off rather than infinitely so.
pub fn largest_level_difference(a: &[f32], b: &[f32], start: usize, window: usize) -> (f64, usize) {
    let (la, lb) = (window_levels(a, start, window), window_levels(b, start, window));
    la.iter()
        .zip(&lb)
        .enumerate()
        .filter(|(_, (x, y))| **x > QUIET_DB || **y > QUIET_DB)
        .map(|(i, (x, y))| ((x.max(QUIET_DB) - y.max(QUIET_DB)).abs(), i))
        .fold((0.0, 0), |best, d| if d.0 > best.0 { d } else { best })
}

/// The largest jump from one sample to the next: a click is a jump far larger than the signal's own.
pub fn largest_step(samples: &[f32]) -> f64 {
    samples
        .windows(2)
        .map(|w| (w[1] as f64 - w[0] as f64).abs())
        .fold(0.0, f64::max)
}

/// The share of samples, in percent, within `within_db` of the signal's own largest. Noise through a plugin that
/// leaves it whole has a handful of samples near its peak; one flattened against a ceiling has many there.
pub fn pinned_percent(samples: &[f32], within_db: f64) -> f64 {
    let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs())) as f64;
    if peak <= 0.0 || samples.is_empty() {
        return 0.0;
    }
    let floor = peak * 10f64.powf(-within_db / 20.0);
    let near = samples.iter().filter(|s| s.abs() as f64 >= floor).count();
    100.0 * near as f64 / samples.len() as f64
}

/// The level of `a` minus `b` against the level of `b`, in dB, over the shorter of the two: how much of `b` is
/// not in `a`. Nothing in either reads `SILENT_DB`.
pub fn difference_db(a: &[f32], b: &[f32]) -> f64 {
    let n = a.len().min(b.len());
    let difference: Vec<f32> = a[..n].iter().zip(&b[..n]).map(|(x, y)| x - y).collect();
    let (d, r) = (level_db(rms(&difference)), level_db(rms(&b[..n])));
    if d <= SILENT_DB { SILENT_DB } else { d - r.max(QUIET_DB) }
}

/// The largest sample of `a` minus `b`, in dBFS, over the shorter of the two.
pub fn largest_difference_dbfs(a: &[f32], b: &[f32]) -> f64 {
    let largest = a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
    level_db(largest as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frames: usize, amplitude: f32) -> Vec<f32> {
        (0..frames).map(|i| amplitude * (i as f32 * 0.05).sin()).collect()
    }

    #[test]
    fn levels_are_read_in_windows_and_a_short_last_part_is_left_out() {
        let mut x = vec![0.5f32; 250];
        x.extend(vec![0.0; 50]);
        let levels = window_levels(&x, 0, 100);
        assert_eq!(levels.len(), 3);
        assert!((levels[0] - level_db(0.5)).abs() < 1e-9);
        assert!((levels[2] - level_db((0.25f64 * 0.5).sqrt())).abs() < 1e-6);
        assert_eq!(window_levels(&x, 260, 100).len(), 0);
    }

    #[test]
    fn a_render_that_glides_in_differs_in_its_first_windows() {
        let steady = sine(4800, 0.5);
        let glided: Vec<f32> = steady
            .iter()
            .enumerate()
            .map(|(i, s)| s * (i as f32 / 960.0).min(1.0))
            .collect();
        let (difference, at) = largest_level_difference(&glided, &steady, 0, 480);
        assert!(difference > 6.0, "{difference}");
        assert_eq!(at, 0);
        assert_eq!(largest_level_difference(&steady, &steady, 0, 480).0, 0.0);
    }

    #[test]
    fn silence_in_both_is_not_compared_and_silence_in_one_reads_from_the_floor() {
        let silent = vec![0.0f32; 1000];
        assert_eq!(largest_level_difference(&silent, &silent, 0, 100).0, 0.0);
        let loud = vec![0.1f32; 1000];
        let (difference, _) = largest_level_difference(&loud, &silent, 0, 100);
        assert!((difference - (level_db(0.1) - QUIET_DB)).abs() < 1e-5);
    }

    #[test]
    fn a_click_is_the_largest_step() {
        let mut x = sine(1000, 0.5);
        assert!(largest_step(&x) < 0.03);
        x[500] += 0.4;
        assert!(largest_step(&x) > 0.39);
    }

    #[test]
    fn clipped_noise_sits_pinned_at_its_peak_and_whole_noise_does_not() {
        let noise = dyno_signal::full_scale_noise(48000, 3);
        assert!(pinned_percent(&noise, 0.1) < 0.05, "{}", pinned_percent(&noise, 0.1));
        let clipped: Vec<f32> = noise.iter().map(|s| s.clamp(-0.3, 0.3)).collect();
        assert!(pinned_percent(&clipped, 0.1) > 5.0, "{}", pinned_percent(&clipped, 0.1));
        assert_eq!(pinned_percent(&[0.0; 10], 0.1), 0.0);
    }

    #[test]
    fn differences_are_read_against_the_reference() {
        let b = sine(1000, 0.5);
        assert_eq!(difference_db(&b, &b), SILENT_DB);
        let a: Vec<f32> = b.iter().map(|s| s * 0.9).collect();
        assert!((difference_db(&a, &b) - 20.0 * 0.1f64.log10()).abs() < 1e-3);
        assert!((largest_difference_dbfs(&a, &b) - level_db(0.05)).abs() < 1e-3);
    }
}

use crate::convolve;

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
    fn polarity_does_not_hide_the_delay_and_silence_has_none() {
        let x = white_noise(-20.0, 48000, 3);
        let y: Vec<f32> = delayed(&x, 64).iter().map(|v| -v).collect();
        assert!((delay(&x, &y, 4800).unwrap() - 64.0).abs() < 0.02);
        assert_eq!(delay(&x, &vec![0.0; x.len()], 4800), None);
    }
}

use crate::{Spectrum, spectrum};

/// What a residue of nothing reads, in dBFS: below anything 32-bit floats can carry.
pub const SILENT_DB: f64 = -200.0;
/// The residue's level over time is read in windows this long, in seconds.
const WINDOW: f64 = 0.010;
/// The residue's spectrum is averaged over windows of this many samples, overlapping by half.
const SPECTRUM_SIZE: usize = 8192;

/// What is left when one signal is taken from another.
pub struct Residue {
    /// dBFS of the residue's RMS, so white noise at -20 dBFS RMS reads -20.
    pub rms_db: f64,
    /// dBFS of its largest sample, and where that is, in seconds.
    pub peak_db: f64,
    pub peak_at: f64,
    /// Its spectrum, averaged so noise reads smoothly. Each bin in dB of a full-scale sine's peak.
    pub spectrum: Spectrum,
    /// Its RMS in dBFS every 10 ms, each reading the 10 ms that start `level_step` times its index in.
    pub levels: Vec<f64>,
    pub level_step: f64,
}

/// A level in dBFS, `SILENT_DB` for nothing.
pub fn level_db(value: f64) -> f64 {
    (20.0 * value.log10()).max(SILENT_DB)
}

/// The RMS of `samples`, as a fraction of full scale.
pub fn rms(samples: &[f32]) -> f64 {
    (samples.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / samples.len().max(1) as f64).sqrt()
}

/// `a` minus `b`, sample by sample, over the shorter of the two, worked out into levels and a spectrum.
pub fn residue(a: &[f32], b: &[f32], rate: f64) -> Residue {
    let difference: Vec<f32> = a.iter().zip(b).map(|(a, b)| a - b).collect();
    let (peak_index, peak) =
        difference.iter().enumerate().fold(
            (0, 0.0f32),
            |best, (i, &d)| if d.abs() > best.1 { (i, d.abs()) } else { best },
        );

    let window = ((WINDOW * rate).round() as usize).max(1);
    let levels = difference.chunks(window).map(|c| level_db(rms(c))).collect();

    Residue {
        rms_db: level_db(rms(&difference)),
        peak_db: level_db(peak as f64),
        peak_at: peak_index as f64 / rate,
        spectrum: average_spectrum(&difference, rate),
        levels,
        level_step: window as f64 / rate,
    }
}

fn average_spectrum(samples: &[f32], rate: f64) -> Spectrum {
    let size = SPECTRUM_SIZE.min(samples.len()).max(2);
    let parts: Vec<Spectrum> = (0..=samples.len().saturating_sub(size))
        .step_by(size / 2)
        .map(|start| {
            let mut part = samples[start..(start + size).min(samples.len())].to_vec();
            part.resize(size, 0.0);
            spectrum(&part, rate)
        })
        .collect();
    let count = parts.len() as f64;
    let db = (0..parts[0].db.len())
        .map(|k| {
            let power = parts.iter().map(|s| 10f64.powf(s.db[k] / 10.0)).sum::<f64>() / count;
            (10.0 * power.log10()).max(SILENT_DB)
        })
        .collect();
    Spectrum {
        db,
        ..parts.into_iter().next().expect("one window at least")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_signal::{sine, white_noise};

    #[test]
    fn half_the_signal_left_reads_six_db_down() {
        let a = white_noise(-20.0, 48000, 5);
        let b: Vec<f32> = a.iter().map(|v| v * 0.5).collect();
        let r = residue(&a, &b, 48000.0);
        assert!(
            (r.rms_db - (-20.0 + 20.0 * 0.5f64.log10())).abs() < 0.05,
            "{}",
            r.rms_db
        );
        assert_eq!(r.levels.len(), 100);
        assert!(r.levels.iter().all(|l| (l + 26.0).abs() < 1.5), "{:?}", r.levels);
    }

    #[test]
    fn the_same_signal_twice_leaves_silence() {
        let a = white_noise(-20.0, 48000, 5);
        let r = residue(&a, &a, 48000.0);
        assert_eq!((r.rms_db, r.peak_db), (SILENT_DB, SILENT_DB));
        assert!(r.spectrum.db.iter().all(|&d| d == SILENT_DB));
    }

    #[test]
    fn a_click_is_found_where_it_is_and_a_tone_in_its_bin() {
        let a = sine(1000.0, -40.0, 48000, 48000.0);
        let mut b = vec![0.0; 48000];
        b[24000] = -0.5;
        let r = residue(&a, &b, 48000.0);
        assert!((r.peak_db - 20.0 * 0.5f64.log10()).abs() < 0.01);
        assert!((r.peak_at - 0.5).abs() < 1e-9);
        let k = (1000.0 / r.spectrum.resolution).round() as usize;
        let loudest = (0..r.spectrum.db.len()).max_by(|&i, &j| r.spectrum.db[i].total_cmp(&r.spectrum.db[j]));
        assert_eq!(loudest, Some(k));
    }
}

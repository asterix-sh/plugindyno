use crate::harmonics::{lobe, lobe_power, powers};
use crate::{Spectrum, spectrum};

/// Harmonics are followed up to this many times the rate before folding back; past it they are too faint to matter
/// in anything that aliases, and what is left counts as the rest.
const REACH: f64 = 8.0;

/// The frequency nearest `frequency` on a bin of a spectrum `frames` long at `rate` whose number shares no factor
/// with `frames`, so no harmonic folds back onto another harmonic's bin and every alias can be told apart.
pub fn alias_free(frequency: f64, rate: f64, frames: usize) -> f64 {
    let resolution = rate / frames as f64;
    let wanted = (frequency / resolution).round().max(1.0) as usize;
    let coprime = |m: usize| gcd(m, frames) == 1;
    let m = (0..wanted)
        .flat_map(|d| [wanted + d, wanted - d])
        .find(|&m| m > 0 && coprime(m))
        .unwrap_or(1);
    m as f64 * resolution
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Where a frequency lands once sampled at `rate`.
pub fn folded(frequency: f64, rate: f64) -> f64 {
    let f = frequency.rem_euclid(rate);
    if f > rate / 2.0 { rate - f } else { f }
}

/// One harmonic above the Nyquist frequency, folded back below it.
#[derive(Debug, Clone, PartialEq)]
pub struct Alias {
    /// Which harmonic it is.
    pub order: usize,
    /// Where it lands, in Hz.
    pub frequency: f64,
    pub db: f64,
}

/// A tone's output sorted into its harmonics, the aliases of the ones above Nyquist, and the rest.
#[derive(Debug, Clone, PartialEq)]
pub struct Aliasing {
    pub frequency: f64,
    /// The fundamental's level, dBFS.
    pub fundamental_db: f64,
    /// H2 and up below Nyquist together, dBFS.
    pub harmonics_db: f64,
    /// Loudest first.
    pub aliases: Vec<Alias>,
    /// Everything else but DC, dBFS.
    pub rest_db: f64,
}

impl Aliasing {
    pub fn worst(&self) -> Option<&Alias> {
        self.aliases.first()
    }
}

/// Sorts the spectrum of a tone at `frequency` (from [`alias_free`]) through a plugin at `rate`. Each bin belongs to
/// one thing: DC and the harmonics below Nyquist first, then each alias in order, so an alias that lands on a
/// harmonic counts as the harmonic and nothing is counted twice.
pub fn sort_aliasing(s: &Spectrum, frequency: f64, rate: f64) -> Aliasing {
    let power = powers(s);
    let nyquist = rate / 2.0;
    let mut owner: Vec<Option<usize>> = vec![None; power.len()];
    let mut claim = |order: usize, at: f64| -> Vec<usize> {
        let bins: Vec<usize> = lobe(s, at).filter(|&k| owner[k].is_none()).collect();
        bins.iter().for_each(|&k| owner[k] = Some(order));
        bins
    };

    claim(0, 0.0);
    let below = (1..).take_while(|&k| (k as f64 * frequency) < nyquist);
    let harmonics: Vec<Vec<usize>> = below.map(|k| claim(k, k as f64 * frequency)).collect();
    let first_above = harmonics.len() + 1;
    let last = (REACH * rate / frequency) as usize;
    let mut aliases: Vec<Alias> = (first_above..=last)
        .filter_map(|k| {
            let at = folded(k as f64 * frequency, rate);
            let bins = claim(k, at);
            (!bins.is_empty()).then(|| Alias {
                order: k,
                frequency: at,
                db: 10.0 * lobe_power(&power, bins.into_iter()).log10(),
            })
        })
        .collect();
    aliases.sort_by(|a, b| b.db.total_cmp(&a.db));

    let db = |p: f64| 10.0 * p.max(1e-30).log10();
    let fundamental = lobe_power(&power, harmonics[0].iter().copied());
    let overtones = lobe_power(&power, harmonics[1..].iter().flatten().copied());
    let rest = lobe_power(&power, (0..power.len()).filter(|&k| owner[k].is_none()));
    Aliasing {
        frequency,
        fundamental_db: db(fundamental),
        harmonics_db: db(overtones),
        aliases,
        rest_db: db(rest),
    }
}

/// Spectra over time: `values[row * times.len() + column]`, rows along `frequencies`, in dB of a sine's peak.
#[derive(Debug, Clone, PartialEq)]
pub struct Spectrogram {
    pub times: Vec<f64>,
    pub frequencies: Vec<f64>,
    pub db: Vec<f64>,
}

/// `columns` spectra of `frame`-long stretches spread evenly over `samples`, each cut to `rows` log-spaced bands
/// from `from` Hz to Nyquist (a band's loudest bin, or the nearest bin where a band is narrower than one).
pub fn spectrogram(samples: &[f32], rate: f64, frame: usize, columns: usize, from: f64, rows: usize) -> Spectrogram {
    let nyquist = rate / 2.0;
    let edge = |i: usize| from * (nyquist / from).powf(i as f64 / rows as f64);
    let frequencies: Vec<f64> = (0..rows).map(|i| (edge(i) * edge(i + 1)).sqrt()).collect();
    let hop = samples.len().saturating_sub(frame) / columns.saturating_sub(1).max(1);
    let spectra: Vec<Spectrum> = (0..columns)
        .map(|c| spectrum(&samples[c * hop..c * hop + frame], rate))
        .collect();
    let times = (0..columns).map(|c| (c * hop + frame / 2) as f64 / rate).collect();

    let mut db = Vec::with_capacity(rows * columns);
    for (row, centre) in frequencies.iter().enumerate() {
        let resolution = spectra[0].resolution;
        let low = (edge(row) / resolution).ceil() as usize;
        let high = ((edge(row + 1) / resolution).floor() as usize).min(frame / 2);
        let bins = if low <= high {
            low..=high
        } else {
            let nearest = (centre / resolution).round() as usize;
            nearest..=nearest
        };
        for s in &spectra {
            db.push(bins.clone().map(|k| s.db[k]).fold(f64::NEG_INFINITY, f64::max));
        }
    }
    Spectrogram { times, frequencies, db }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_signal::sine;

    const RATE: f64 = 48000.0;
    const N: usize = 32768;

    #[test]
    fn harmonics_above_nyquist_land_where_the_fold_says() {
        let f = alias_free(9000.0, RATE, N);
        // A cubic: a third harmonic at 27 kHz, folded to 21 kHz, at a quarter of the cube's coefficient times A^3.
        let y: Vec<f32> = sine(f, 0.0, N, RATE)
            .iter()
            .map(|&v| (v as f64 - 0.1 * (v as f64).powi(3)) as f32)
            .collect();
        let a = sort_aliasing(&spectrum(&y, RATE), f, RATE);
        let worst = a.worst().unwrap();
        assert_eq!(worst.order, 3);
        assert!((worst.frequency - (RATE - 3.0 * f)).abs() < 1e-6);
        assert!((worst.db - 20.0 * 0.025f64.log10()).abs() < 0.01, "{}", worst.db);
        assert!(a.harmonics_db < -150.0, "no harmonic below Nyquist: {}", a.harmonics_db);
        assert!(a.rest_db < -120.0, "{}", a.rest_db);
    }

    #[test]
    fn a_clean_tone_has_no_aliases() {
        let f = alias_free(15000.0, RATE, N);
        let a = sort_aliasing(&spectrum(&sine(f, 0.0, N, RATE), RATE), f, RATE);
        assert!(a.worst().unwrap().db < -150.0, "{:?}", a.worst());
        assert!(a.fundamental_db.abs() < 0.01);
    }

    #[test]
    fn alias_free_tones_share_no_factor_with_the_length() {
        let f = alias_free(1000.0, RATE, N);
        let m = (f / (RATE / N as f64)).round() as usize;
        assert_eq!(gcd(m, N), 1);
        assert!((f - 1000.0).abs() < 2.0 * RATE / N as f64);
    }

    #[test]
    fn a_spectrogram_follows_a_tone() {
        let x = sine(3000.0, -6.0, 48000, RATE);
        let s = spectrogram(&x, RATE, 2048, 10, 20.0, 100);
        let distance = |f: f64| (f / 3000.0).ln().abs();
        let row = (0..100)
            .min_by(|&a, &b| distance(s.frequencies[a]).total_cmp(&distance(s.frequencies[b])))
            .unwrap();
        for c in 0..10 {
            assert!((s.db[row * 10 + c] + 6.0).abs() < 0.5, "{}", s.db[row * 10 + c]);
        }
        assert!(s.db[10 * 10] < -100.0);
    }
}

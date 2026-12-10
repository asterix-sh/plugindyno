mod fixture;

use dyno_analysis::{Limits, on_bin, spectrum, tone_harmonics};
use dyno_measure::{Measured, Request, measure};
use dyno_signal::{db_to_gain, gain_to_db, sine};
use fixture::{RATE, load, verdict};

fn harmonics(name: &str) -> Measured {
    let mut plugin = load(name);
    measure(
        &mut plugin,
        name,
        &Request::Harmonics(Default::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap()
}

#[test]
fn the_quadratics_second_harmonic_is_exact() {
    let a = harmonics("DynoQuadratic");
    // x + 0.1 x²: a sine of amplitude A gives a second harmonic of 0.05 A².
    let expected = gain_to_db(0.05 * db_to_gain(-6.0));
    let (h2, _) = verdict(&a, "tone.h2_dbc");
    assert!((h2 - expected).abs() < 0.1, "H2 {h2} dBc, exactly {expected}");
}

#[test]
fn the_saturators_thd_is_its_curves() {
    let a = harmonics("DynoSaturator");
    // The same tone through the same curve, here.
    let frames = (RATE / 2.0) as usize;
    let f = on_bin(1000.0, RATE, frames);
    let curved: Vec<f32> = sine(f, -6.0, frames, RATE)
        .iter()
        .map(|&x| ((2.0 * x as f64).tanh() / 2.0) as f32)
        .collect();
    let expected = gain_to_db(tone_harmonics(&spectrum(&curved, RATE), f).thd);
    let (thd, _) = verdict(&a, "tone.thd_db");
    assert!((thd - expected).abs() < 0.2, "THD {thd} dB, the curve gives {expected}");
}

#[test]
fn a_gain_adds_no_harmonics() {
    let a = harmonics("DynoGain");
    let (thd, _) = verdict(&a, "tone.thd_db");
    assert!(thd < -120.0, "{thd}");
    assert_eq!(a.figures.len(), 5);
}

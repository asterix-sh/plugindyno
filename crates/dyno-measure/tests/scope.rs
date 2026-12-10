mod fixture;

use dyno_analysis::{Limits, Verdict};
use dyno_measure::{Measured, Request, measure};
use fixture::{RATE, load, verdict};

fn scope(name: &str) -> Measured {
    let mut plugin = load(name);
    measure(
        &mut plugin,
        name,
        &Request::Scope(Default::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap()
}

#[test]
fn a_gain_passes_its_waves_through() {
    let a = scope("DynoGain");
    let (gain, _) = verdict(&a, "fundamental.gain_db");
    assert!(gain.abs() < 0.01, "{gain}");
    assert_ne!(verdict(&a, "output.dc_dbfs").1, Verdict::Fail);
    let waves = &a.figures[0];
    assert_eq!(waves.traces[0].ys, waves.traces[1].ys, "the output is the input");
    let curve = &a.figures[1].traces[1];
    for (x, y) in curve.xs.iter().zip(&curve.ys) {
        assert!(
            (x - y).abs() < 1e-6,
            "the transfer curve is a straight line: {x} gives {y}"
        );
    }
}

#[test]
fn a_saturators_curve_bends() {
    let a = scope("DynoSaturator");
    let curve = &a.figures[1].traces[1];
    let top = curve.ys.iter().fold(0f64, |m, v| m.max(v.abs()));
    assert!(top < 0.5, "tanh(2x)/2 never reaches a half: {top}");
}

#[test]
fn a_gain_keeps_its_sides_apart() {
    use dyno_measure::{Feed, Scope, View};
    let mut gain = load("DynoGain");
    let only_left = |view| {
        Request::Scope(Scope {
            feed: Feed::Left,
            view,
            ..Scope::default()
        })
    };

    let right = measure(&mut gain, "DynoGain", &only_left(View::Right), RATE, &Limits::new()).unwrap();
    let (peak, _) = verdict(&right, "output.peak_dbfs");
    assert!(
        peak < -150.0,
        "nothing fed the right, so nothing comes out of it: {peak}"
    );

    let mid = measure(&mut gain, "DynoGain", &only_left(View::Mid), RATE, &Limits::new()).unwrap();
    let (gain_db, _) = verdict(&mid, "fundamental.gain_db");
    assert!(gain_db.abs() < 0.01, "the mid in and out are the same half: {gain_db}");
}

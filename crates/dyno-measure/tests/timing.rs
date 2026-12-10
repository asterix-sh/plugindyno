mod fixture;

use dyno_analysis::{Limits, Verdict};
use dyno_measure::{Request, Timing, measure};
use fixture::{RATE, load, verdict};

fn timing(name: &str) -> dyno_measure::Measured {
    let mut plugin = load(name);
    measure(
        &mut plugin,
        name,
        &Request::Timing(Timing::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap()
}

#[test]
fn the_plain_compressor_keeps_its_times_whatever_the_step() {
    let a = timing("DynoComp");
    let attack = &a.figures.iter().find(|f| f.id == "attack").unwrap().traces[0];
    let release = &a.figures.iter().find(|f| f.id == "release").unwrap().traces[0];
    // A 6 dB step from -30 dBFS only reaches the -24 dB threshold, so it moves nothing.
    assert_eq!(attack.xs, [12.0, 18.0, 24.0, 30.0]);
    assert_eq!(release.xs.len(), 4);

    let mean = |ys: &[f64]| ys.iter().sum::<f64>() / ys.len() as f64;
    let (attack_spread, _) = verdict(&a, "attack.spread_ms");
    assert!(
        attack_spread < 0.25 * mean(&attack.ys),
        "{attack_spread} of {:?}",
        attack.ys
    );
    let (release_spread, _) = verdict(&a, "release.spread_ms");
    assert!(
        release_spread < 0.25 * mean(&release.ys),
        "{release_spread} of {:?}",
        release.ys
    );

    assert_eq!(a.verdict, Verdict::Pass, "{:#?}", a.metrics);
    let envelopes = a.figures.iter().find(|f| f.id == "envelopes").unwrap();
    assert_eq!(envelopes.traces.len(), 5);
    assert_eq!(envelopes.traces[4].name, "30 dB");
}

#[test]
fn the_faulty_compressor_fails_on_overshoot() {
    let a = timing("DynoCompFaulty");
    let (overshoot, v) = verdict(&a, "attack.overshoot_db");
    assert_eq!(v, Verdict::Fail, "worst overshoot {overshoot} dB");
    let figure = a.figures.iter().find(|f| f.id == "overshoot").unwrap();
    assert!(!figure.marks.is_empty() && figure.marks.iter().all(|m| m.fault));
    assert_eq!(figure.limits.len(), 1);
}

mod fixture;

use dyno_analysis::Limits;
use dyno_measure::{Curve, Request, measure};
use fixture::{RATE, load, verdict};

#[test]
fn the_plain_compressor_shows_its_threshold_and_ratio() {
    let mut plugin = load("DynoComp");
    let a = measure(
        &mut plugin,
        "DynoComp",
        &Request::Curve(Curve::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap();

    let (threshold, _) = verdict(&a, "curve.threshold_dbfs");
    assert!((threshold + 24.0).abs() < 1.0, "threshold {threshold}, set to -24");
    let (ratio, _) = verdict(&a, "curve.ratio");
    assert!((ratio - 4.0).abs() < 0.3, "ratio {ratio}, set to 4");
    let (knee, _) = verdict(&a, "curve.knee_db");
    assert!(knee < 3.0, "a hard knee, not {knee} dB");
    // 0 dBFS is 24 dB over the threshold; at 4:1 it comes out 18 dB lower.
    let (top, _) = verdict(&a, "curve.top_dbfs");
    assert!((top + 18.0).abs() < 1.0, "{top}");
    assert_eq!(a.figures[0].traces[0].ys, a.figures[0].traces[0].xs, "the 1:1 line");
}

#[test]
fn a_gain_is_a_straight_line() {
    let mut plugin = load("DynoGain");
    let a = measure(
        &mut plugin,
        "DynoGain",
        &Request::Curve(Curve::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap();

    assert!(a.metric("curve.threshold_dbfs").is_none(), "{:#?}", a.metrics);
    let (ratio, _) = verdict(&a, "curve.ratio");
    assert!((ratio - 1.0).abs() < 0.001, "{ratio}");
    let (departure, _) = verdict(&a, "curve.departure_db");
    assert!(departure < 0.01, "{departure}");
    let (top, _) = verdict(&a, "curve.top_dbfs");
    assert!(top.abs() < 0.01, "{top}");
    let gain = &a.figures[1].traces[0];
    assert!(gain.ys.iter().all(|g| g.abs() < 0.01), "{:?}", gain.ys);
}

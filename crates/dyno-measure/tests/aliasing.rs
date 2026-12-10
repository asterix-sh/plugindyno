mod fixture;

use dyno_analysis::Limits;
use dyno_measure::{Measured, Request, measure};
use fixture::{RATE, load, verdict};

fn aliasing(name: &str) -> Measured {
    let mut plugin = load(name);
    measure(
        &mut plugin,
        name,
        &Request::Aliasing(Default::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap()
}

#[test]
fn a_saturator_without_oversampling_aliases() {
    let (worst, _) = verdict(&aliasing("DynoSaturator"), "alias.worst_dbfs");
    assert!(worst > -100.0, "{worst}");
}

#[test]
fn a_gain_does_not() {
    let (worst, _) = verdict(&aliasing("DynoGain"), "alias.worst_dbfs");
    assert!(worst < -140.0, "{worst}");
}

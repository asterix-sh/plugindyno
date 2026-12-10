//! Measurements through the real host, on the test plugins in `host/fixtures`. Build them first:
//! `ninja -C build/host`.

use std::path::PathBuf;

use dyno_analysis::{Limits, StepAnalysis, Verdict};
use dyno_host::{Plugin, find_helper};
use dyno_signal::Step;

const RATE: f64 = 48000.0;

fn load(name: &str) -> Plugin {
    let artefacts =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../build/host/fixtures/{name}_artefacts"));
    let path = ["Release", "RelWithDebInfo", "Debug"]
        .iter()
        .map(|config| artefacts.join(config).join("VST3").join(format!("{name}.vst3")))
        .find(|path| path.exists())
        .unwrap_or_else(|| panic!("{name}.vst3 is not built: run `ninja -C build/host`"));
    let mut plugin = Plugin::load(
        &find_helper().expect("dyno-host is built"),
        &path.display().to_string(),
        RATE,
        512,
    )
    .expect("loads");
    plugin.prepare(RATE, 512, 2, false).expect("prepares");
    plugin
}

fn verdict(a: &StepAnalysis, id: &str) -> (f64, Verdict) {
    let m = a
        .metrics
        .iter()
        .find(|m| m.id == id)
        .unwrap_or_else(|| panic!("no {id} in {:#?}", a.metrics));
    (m.value, m.verdict)
}

#[test]
fn the_plain_compressor_passes_its_level_step() {
    let mut comp = load("DynoComp");
    let a = dyno_measure::step(&mut comp, &Step::default(), RATE, &Limits::new()).unwrap();

    // -6 dBFS is 18 dB over its -24 dB threshold; at 4:1 that is 13.5 dB of reduction.
    assert!((a.hold_db + 13.5).abs() < 0.3, "{}", a.hold_db);
    let (attack, _) = verdict(&a, "attack.time_ms");
    assert!((0.5..2.5).contains(&attack), "attack {attack} ms, set to 1 ms");
    let (release, _) = verdict(&a, "release.time_ms");
    assert!((60.0..110.0).contains(&release), "release {release} ms, set to 80 ms");
    assert!(a.metrics.iter().all(|m| m.verdict != Verdict::Fail), "{:#?}", a.metrics);
}

#[test]
fn the_faulty_compressor_fails_on_both_faults() {
    let mut comp = load("DynoCompFaulty");
    let a = dyno_measure::step(&mut comp, &Step::default(), RATE, &Limits::new()).unwrap();

    let (overshoot, v) = verdict(&a, "attack.overshoot_db");
    assert_eq!(v, Verdict::Fail, "attack overshoot {overshoot} dB");
    let (dip, v) = verdict(&a, "release.undershoot_db");
    assert_eq!(v, Verdict::Fail, "release dip {dip} dB");
    assert!(dip > 3.0, "{dip}");
}

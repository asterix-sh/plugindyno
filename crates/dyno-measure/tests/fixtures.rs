//! Measurements through the real host, on the test plugins in `host/fixtures`. Build them first:
//! `ninja -C build/host`.

use std::path::PathBuf;

use dyno_analysis::{Limits, Verdict};
use dyno_host::{Plugin, find_helper};
use dyno_measure::{Measured, Request, compare, measure};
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

fn verdict(a: &Measured, id: &str) -> (f64, Verdict) {
    let m = a.metric(id).unwrap_or_else(|| panic!("no {id} in {:#?}", a.metrics));
    (m.value, m.verdict)
}

fn step(name: &str) -> Measured {
    let mut plugin = load(name);
    measure(&mut plugin, name, &Request::Step(Step::default()), RATE, &Limits::new()).unwrap()
}

#[test]
fn the_plain_compressor_passes_its_level_step() {
    let a = step("DynoComp");

    // -6 dBFS is 18 dB over its -24 dB threshold; at 4:1 that is 13.5 dB of reduction.
    let (change, _) = verdict(&a, "attack.change_db");
    assert!((change + 13.5).abs() < 0.3, "{change}");
    assert_eq!(a.verdict, Verdict::Pass);
    let (attack, _) = verdict(&a, "attack.time_ms");
    assert!((0.5..2.5).contains(&attack), "attack {attack} ms, set to 1 ms");
    let (release, _) = verdict(&a, "release.time_ms");
    assert!((60.0..110.0).contains(&release), "release {release} ms, set to 80 ms");
    assert!(a.metrics.iter().all(|m| m.verdict != Verdict::Fail), "{:#?}", a.metrics);
}

#[test]
fn the_faulty_compressor_fails_on_both_faults() {
    let a = step("DynoCompFaulty");
    assert_eq!(a.verdict, Verdict::Fail);
    assert_eq!(a.failures(), 2);
    assert_eq!(a.figures[0].marks.len(), 2, "both faults are marked where they happen");

    let (overshoot, v) = verdict(&a, "attack.overshoot_db");
    assert_eq!(v, Verdict::Fail, "attack overshoot {overshoot} dB");
    let (dip, v) = verdict(&a, "release.undershoot_db");
    assert_eq!(v, Verdict::Fail, "release dip {dip} dB");
    assert!(dip > 3.0, "{dip}");
}

#[test]
fn a_comparison_lays_the_reference_over() {
    let both = compare(step("DynoCompFaulty"), &step("DynoComp"));
    assert_eq!(both.reference.as_deref(), Some("DynoComp"));
    let gain = &both.figures[0];
    assert_eq!(gain.traces.len(), 2);
    assert_eq!(gain.traces[1].role, dyno_plot::Role::Reference);
    let dip = both.metric("release.undershoot_db").unwrap();
    assert!(dip.reference.unwrap() < 0.1, "the reference does not dip");
    assert_eq!(both.verdict, Verdict::Fail);
}

#[test]
fn a_plugin_that_changes_nothing_says_so_first_even_beside_a_reference() {
    let alone = step("DynoGain");
    assert!(
        alone.findings[0]
            .text
            .starts_with("Its output is its input, bit for bit"),
        "{:?}",
        alone.findings
    );
    let both = compare(step("DynoGain"), &step("DynoComp"));
    assert_eq!(both.findings[0], alone.findings[0], "{:?}", both.findings);
    assert!(
        both.findings
            .iter()
            .filter(|f| f.text.starts_with("Its output is its input"))
            .count()
            == 1,
        "{:?}",
        both.findings
    );
}

#[test]
fn settings_too_short_for_their_tone_are_refused_before_rendering() {
    let mut plugin = load("DynoComp");
    let short = Request::Step(Step {
        frequency: 50.0,
        before: 0.1,
        ..Step::default()
    });
    match measure(&mut plugin, "DynoComp", &short, RATE, &Limits::new()) {
        Err(dyno_host::Error::Refused(why)) => assert!(why.starts_with("before must last"), "{why}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

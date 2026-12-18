mod fixture;

use dyno_analysis::{Limits, Verdict};
use dyno_measure::{Behaviour, Check, Measured, Request, Skip, measure};
use fixture::{RATE, load, verdict};

fn checked(name: &str, settings: Behaviour) -> Measured {
    let mut plugin = load(name);
    let a = measure(&mut plugin, name, &Request::Behaviour(settings), RATE, &Limits::new()).unwrap();
    assert_eq!((plugin.rate(), plugin.block()), (RATE, 512), "prepared again as it was");
    a
}

fn with_swell() -> Behaviour {
    Behaviour {
        presses: vec!["Swell".into()],
        ..Default::default()
    }
}

/// Each faulty build fails the check made for its fault.
fn fails(name: &str, id: &str) {
    let a = checked(name, with_swell());
    let (value, v) = verdict(&a, id);
    assert_eq!(v, Verdict::Fail, "{name}: {id} is {value}; {:#?}", a.metrics);
    assert_eq!(a.verdict, Verdict::Fail);
}

#[test]
fn the_clean_build_passes_every_check() {
    let a = checked("DynoFaults", with_swell());
    for id in [
        "first_sample.difference_db",
        "reset.leak_db",
        "press.difference_db",
        "jumps.step_ratio",
        "corners.nonfinite",
        "corners.pinned_percent",
        "rates.difference_db",
        "bypass.difference_db",
        "blocks.difference_dbfs",
    ] {
        let (value, v) = verdict(&a, id);
        assert!(matches!(v, Verdict::Pass), "{id} is {value} ({v:?}); {:#?}", a.metrics);
    }
    assert_eq!(a.verdict, Verdict::Pass);
}

#[test]
fn settings_gliding_in_from_their_defaults_fail() {
    fails("DynoFaultsGlide", "first_sample.difference_db");
}

#[test]
fn a_stop_that_keeps_old_sound_fails() {
    fails("DynoFaultsStale", "reset.leak_db");
}

#[test]
fn a_press_saved_on_that_acts_fails() {
    fails("DynoFaultsPress", "press.difference_db");
}

#[test]
fn a_level_that_jumps_fails() {
    fails("DynoFaultsClick", "jumps.step_ratio");
}

#[test]
fn a_filter_tuned_for_48_khz_fails() {
    fails("DynoFaultsRates", "rates.difference_db");
}

#[test]
fn a_bypass_on_time_fails() {
    fails("DynoFaultsBypass", "bypass.difference_db");
}

#[test]
fn smoothing_once_a_block_fails() {
    fails("DynoFaultsBlocks", "blocks.difference_dbfs");
}

#[test]
fn a_clipper_fails_unless_it_says_so() {
    fails("DynoFaultsFlat", "corners.pinned_percent");
    let said = checked(
        "DynoFaultsFlat",
        Behaviour {
            clips: true,
            checks: vec![Check::Corners],
            ..Default::default()
        },
    );
    assert_eq!(verdict(&said, "corners.pinned_percent").1, Verdict::Info);
    assert_eq!(said.verdict, Verdict::Pass, "{:#?}", said.metrics);
}

#[test]
fn a_parameter_left_out_is_said_and_one_not_there_is_refused() {
    let a = checked(
        "DynoFaultsClick",
        Behaviour {
            checks: vec![Check::Jumps],
            skip: vec![Skip {
                parameter: "Level".into(),
                checks: vec![Check::Jumps],
                why: "a test".into(),
            }],
            ..Default::default()
        },
    );
    assert_eq!(verdict(&a, "jumps.step_ratio").1, Verdict::Pass, "{:#?}", a.metrics);
    assert!(
        a.findings
            .iter()
            .any(|f| f.text.contains("Level is left out of Jumps: a test")),
        "{:#?}",
        a.findings
    );

    let mut plugin = load("DynoFaults");
    let refused = measure(
        &mut plugin,
        "DynoFaults",
        &Request::Behaviour(Behaviour {
            presses: vec!["Freeze".into()],
            ..Default::default()
        }),
        RATE,
        &Limits::new(),
    );
    assert!(refused.is_err());
}

#[test]
fn switches_not_listed_as_presses_are_said() {
    let a = checked(
        "DynoFaults",
        Behaviour {
            checks: vec![Check::Press],
            ..Default::default()
        },
    );
    assert!(
        a.findings.iter().any(|f| f.text.contains("switches: Swell;")),
        "{:#?}",
        a.findings
    );
}

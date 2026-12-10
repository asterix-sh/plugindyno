mod fixture;

use dyno_analysis::{Limits, Verdict};
use dyno_measure::{Latency, Measured, Request, measure};
use fixture::{RATE, load, verdict};

fn latency(name: &str) -> Measured {
    let mut plugin = load(name);
    let a = measure(
        &mut plugin,
        name,
        &Request::Latency(Latency::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap();
    assert_eq!((plugin.rate(), plugin.block()), (RATE, 512), "prepared again as it was");
    a
}

#[test]
fn a_delay_that_reports_its_latency_passes() {
    let a = latency("DynoDelay");
    let (measured, _) = verdict(&a, "latency.measured_samples");
    assert!((measured - 64.0).abs() < 0.05, "{measured}");
    assert_eq!(verdict(&a, "latency.reported_samples").0, 64.0);
    assert_eq!(verdict(&a, "latency.difference_samples").1, Verdict::Pass);
    assert_eq!(a.verdict, Verdict::Pass, "{:#?}", a.metrics);
    let measured = a.figures[0].traces.iter().filter(|t| t.role == dyno_plot::Role::Plugin);
    assert!(measured.flat_map(|t| &t.ys).all(|y| (y - 64.0).abs() < 0.05));
}

#[test]
fn a_delay_that_hides_its_latency_fails() {
    let a = latency("DynoLiar");
    let (measured, _) = verdict(&a, "latency.measured_samples");
    assert!((measured - 64.0).abs() < 0.05, "{measured}");
    assert_eq!(verdict(&a, "latency.reported_samples").0, 0.0);
    let (difference, v) = verdict(&a, "latency.difference_samples");
    assert_eq!(v, Verdict::Fail, "{difference}");
    assert_eq!(a.figures[0].marks.len(), 1);
}

#[test]
fn a_gain_gives_the_same_output_in_any_blocks() {
    let a = latency("DynoGain");
    assert!(verdict(&a, "latency.measured_samples").0.abs() < 0.05);
    let (difference, v) = verdict(&a, "blocks.difference_dbfs");
    assert_eq!(v, Verdict::Pass, "{difference}");
    // Two block sizes against the smallest, at three rates.
    assert_eq!(a.figures[1].traces.len(), 6);
}

#[test]
fn a_delay_that_moves_is_judged_against_its_whole_swing_and_says_so() {
    // DynoWander: 64 samples at 48 kHz, 8 either way at 0.7 Hz, reporting its centre. Measured where the swing is
    // largest in samples, at 96 kHz: 128, 16 either way.
    let a = latency("DynoWander");
    assert_eq!(
        verdict(&a, "latency.difference_samples").1,
        Verdict::Pass,
        "{:#?}",
        a.metrics
    );
    let (moves, _) = verdict(&a, "latency.moves_samples");
    assert!((26.0..=33.0).contains(&moves), "{moves}");
    assert!(a.findings[0].text.starts_with("The delay moves"), "{:?}", a.findings);

    let still = latency("DynoDelay");
    assert!(verdict(&still, "latency.moves_samples").0 < 0.05);
    assert!(still.findings.iter().all(|f| !f.text.starts_with("The delay moves")));
}

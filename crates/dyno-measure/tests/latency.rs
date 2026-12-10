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

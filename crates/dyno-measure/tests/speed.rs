mod fixture;

use dyno_analysis::{Limits, Verdict};
use dyno_measure::{Request, Speed, measure};
use fixture::{RATE, load, verdict};

fn speed(name: &str) -> dyno_measure::Measured {
    let mut plugin = load(name);
    let settings = Speed {
        seconds: 1.0,
        ..Speed::default()
    };
    let a = measure(&mut plugin, name, &Request::Speed(settings), RATE, &Limits::new()).unwrap();
    assert_eq!((plugin.rate(), plugin.block()), (RATE, 512), "prepared again as it was");
    a
}

#[test]
fn a_gain_runs_far_faster_than_real_time() {
    let a = speed("DynoGain");
    assert_eq!(a.verdict, Verdict::Info, "speed has no default limits");
    for block in [64, 256, 1024] {
        let (mean, _) = verdict(&a, &format!("block{block}.mean_us"));
        let (worst, _) = verdict(&a, &format!("block{block}.worst_us"));
        let (factor, _) = verdict(&a, &format!("block{block}.realtime_x"));
        let (cpu, _) = verdict(&a, &format!("block{block}.cpu_percent"));
        assert!(mean > 0.0 && worst >= mean, "{block}: {mean} {worst}");
        assert!(factor > 10.0, "{block}: {factor}");
        assert!((cpu * factor - 100.0).abs() < 1e-6);
    }
    let blocks = &a.figures[0];
    assert_eq!(blocks.traces.len(), 3);
    assert_eq!(blocks.traces[0].xs.len(), 750, "a second at 48 kHz in blocks of 64");
}

#[test]
fn the_compressor_keeps_up() {
    let a = speed("DynoComp");
    assert!(verdict(&a, "block64.realtime_x").0 > 1.0);
}

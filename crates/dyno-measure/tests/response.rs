//! The frequency response through the real host, on the test plugins in `host/fixtures`. Build them first:
//! `ninja -C build/host`.

use std::f64::consts::FRAC_1_SQRT_2;
use std::path::PathBuf;

use dyno_analysis::{Biquad, Limits};
use dyno_host::{Plugin, find_helper};
use dyno_measure::{Measured, Request, Response, measure};
use dyno_plot::Role;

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

fn response(name: &str, settings: Response) -> Measured {
    let mut plugin = load(name);
    measure(&mut plugin, name, &Request::Response(settings), RATE, &Limits::new()).unwrap()
}

/// The figure's first curve, as (frequency, value) pairs from `from` to `to` Hz.
fn curve(a: &Measured, figure: &str, from: f64, to: f64) -> Vec<(f64, f64)> {
    let f = a.figures.iter().find(|f| f.id == figure).unwrap();
    let t = &f.traces[0];
    t.xs.iter()
        .copied()
        .zip(t.ys.iter().copied())
        .filter(|(x, _)| (from..=to).contains(x))
        .collect()
}

#[test]
fn a_response_needs_only_its_kind() {
    let request: Request = serde_json::from_str(r#"{"kind": "response"}"#).unwrap();
    assert_eq!(request, Request::Response(Response::default()));
}

#[test]
fn the_gain_is_flat_with_no_phase() {
    let a = response("DynoGain", Response::default());
    for (f, db) in curve(&a, "magnitude", 10.0, 22000.0) {
        assert!(db.abs() < 0.01, "{db} dB at {f} Hz");
    }
    for (f, degrees) in curve(&a, "phase", 10.0, 22000.0) {
        assert!(degrees.abs() < 0.1, "{degrees} degrees at {f} Hz");
    }
    assert!(a.metric("response.deviation_db").unwrap().value.abs() < 0.01);
    let ids: Vec<&str> = a.figures.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["magnitude", "phase", "group_delay", "impulse"]);
}

#[test]
fn the_filter_matches_its_biquads() {
    let a = response("DynoFilter", Response::default());
    let shelf = Biquad::low_shelf(200.0, FRAC_1_SQRT_2, 6.0, RATE);
    let low_pass = Biquad::low_pass(8000.0, FRAC_1_SQRT_2, RATE);
    let known = |f: f64| shelf.response(f, RATE) * low_pass.response(f, RATE);

    let (mut worst_db, mut worst_degrees) = (0f64, 0f64);
    for (f, db) in curve(&a, "magnitude", 20.0, 16000.0) {
        let expected = 20.0 * known(f).norm().log10();
        assert!((db - expected).abs() < 0.2, "{db} not {expected} dB at {f} Hz");
        worst_db = worst_db.max((db - expected).abs());
    }
    for (f, degrees) in curve(&a, "phase", 20.0, 16000.0) {
        let expected = known(f).arg().to_degrees();
        assert!(
            (degrees - expected).abs() < 3.0,
            "{degrees} not {expected} degrees at {f} Hz"
        );
        worst_degrees = worst_degrees.max((degrees - expected).abs());
    }

    let upper = a.metric("high.minus_3db_hz").unwrap().value;
    assert!((7000.0..9000.0).contains(&upper), "{upper}");
    assert!(a.metric("low.minus_3db_hz").is_none(), "a shelf up has no lower cut");
}

#[test]
fn levels_show_a_compressor_moving_its_response() {
    let a = response(
        "DynoComp",
        Response {
            levels: vec![-40.0, -6.0],
            ..Response::default()
        },
    );
    let magnitude = &a.figures[0];
    let names: Vec<&str> = magnitude.traces.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["-40 dBFS", "-6 dBFS"]);
    assert!(magnitude.traces.iter().all(|t| t.role == Role::Part));
    // 18 dB over a -24 dB threshold at 4:1 is 13.5 dB down; under it, nothing.
    let change = a.metric("response.level_change_db").unwrap().value;
    assert!(change > 10.0, "{change}");
}

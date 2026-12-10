//! The decay of a tail through the real host, on the test plugins in `host/fixtures`. Build them first:
//! `ninja -C build/host`.

use std::path::PathBuf;

use dyno_analysis::{BANDS, Limits};
use dyno_host::{Plugin, find_helper};
use dyno_measure::{Decay, Request, measure};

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

#[test]
fn a_decay_needs_only_its_kind() {
    let request: Request = serde_json::from_str(r#"{"kind": "decay"}"#).unwrap();
    assert_eq!(request, Request::Decay(Decay::default()));
}

#[test]
fn the_reverb_decays_in_its_one_second() {
    let mut plugin = load("DynoReverb");
    let a = measure(
        &mut plugin,
        "DynoReverb",
        &Request::Decay(Decay::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap();

    let t30 = a.metric("decay.t30_s").unwrap().value;
    let t20 = a.metric("decay.t20_s").unwrap().value;
    assert!((t30 - 1.0).abs() < 0.1, "T30 {t30} s, built for 1.0 s");
    assert!((t20 - 1.0).abs() < 0.1, "T20 {t20} s, built for 1.0 s");
    for centre in BANDS {
        let t = a.metric(&format!("band_{centre}.t30_s")).unwrap().value;
        assert!((t - 1.0).abs() < 0.1, "T30 {t} s at {centre} Hz");
    }

    let ids: Vec<&str> = a.figures.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["energy_decay", "decay_time", "waterfall"]);
    assert_eq!(a.figures[0].traces.len(), 1 + BANDS.len());
    assert!(a.figures[1].bars);
    let heat = a.figures[2].heat.as_ref().unwrap();
    assert_eq!(heat.values.len(), heat.xs.len() * heat.ys.len());
}

//! Loads the test plugins in `host/fixtures` for the measurements' tests. Build them first: `ninja -C build/host`.

use std::path::PathBuf;

use dyno_analysis::Verdict;
use dyno_host::{Plugin, find_helper};
use dyno_measure::Measured;

pub const RATE: f64 = 48000.0;

/// A fixture loaded and prepared at 48 kHz in blocks of 512, as the window would hand it over.
pub fn load(name: &str) -> Plugin {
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

pub fn verdict(a: &Measured, id: &str) -> (f64, Verdict) {
    let m = a.metric(id).unwrap_or_else(|| panic!("no {id} in {:#?}", a.metrics));
    (m.value, m.verdict)
}

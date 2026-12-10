//! `dyno` itself, run on the test plugins in `host/fixtures` (build them first: `ninja -C build/host`).

use std::path::PathBuf;
use std::process::Command;

fn fixture(name: &str) -> String {
    let artefacts =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../build/host/fixtures/{name}_artefacts"));
    ["Release", "RelWithDebInfo", "Debug"]
        .iter()
        .map(|config| artefacts.join(config).join("VST3").join(format!("{name}.vst3")))
        .find(|path| path.exists())
        .unwrap_or_else(|| panic!("{name}.vst3 is not built: run `ninja -C build/host`"))
        .display()
        .to_string()
}

fn dyno(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_dyno"))
        .args(args)
        .output()
        .expect("dyno runs");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dyno-cli-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn a_fault_exits_one_and_writes_its_report() {
    let out = scratch("fault");
    let (code, json) = dyno(&[
        "--json",
        "measure",
        "step",
        &fixture("DynoCompFaulty"),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 1);
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["schema"], "dyno.report/1");
    assert_eq!(report["verdict"], "fail");
    for file in [
        "report.json",
        "summary.md",
        "level-step.gain.svg",
        "level-step.gain.png",
    ] {
        assert!(out.join(file).exists(), "{file}");
    }
}

#[test]
fn a_clean_plugin_exits_zero() {
    let out = scratch("clean");
    let (code, _) = dyno(&["measure", "step", &fixture("DynoComp"), "--out", out.to_str().unwrap()]);
    assert_eq!(code, 0);
}

#[test]
fn a_spec_runs_with_its_own_limits() {
    let out = scratch("spec");
    std::fs::create_dir_all(&out).unwrap();
    let spec = out.join("spec.toml");
    std::fs::write(
        &spec,
        format!(
            "plugin = '{}'\n[[measure]]\nname = 'tight'\nkind = 'step'\nlimits.\"release.time_ms\" = {{ max = 60.0 }}\n",
            fixture("DynoComp")
        ),
    )
    .unwrap();
    let (code, json) = dyno(&[
        "--json",
        "run",
        spec.to_str().unwrap(),
        "--out",
        out.join("report").to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "the compressor releases in about 90 ms");
    assert!(json.contains("release.time_ms"));
}

#[test]
fn an_unknown_kind_is_a_usage_error() {
    let (code, _) = dyno(&["measure", "nonsense", &fixture("DynoGain")]);
    assert_eq!(code, 3);
}

#[test]
fn a_crash_is_unmeasured() {
    let (code, _) = dyno(&[
        "measure",
        "step",
        &fixture("DynoCrash"),
        "--out",
        scratch("crash").to_str().unwrap(),
    ]);
    assert_eq!(code, 2);
}

#[test]
fn a_plugin_nulls_against_itself_as_the_reference() {
    let gain = fixture("DynoGain");
    let out = scratch("null-pair");
    let (code, json) = dyno(&[
        "--json",
        "measure",
        "null",
        &gain,
        "--ref",
        &gain,
        "--with",
        r#"{"against": "reference"}"#,
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    let rms = report["measurements"][0]["metrics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "null.rms_dbfs")
        .unwrap()["value"]
        .as_f64()
        .unwrap();
    assert!(rms < -150.0, "{rms}");
}

#[test]
fn plugins_in_a_row_are_measured_as_one() {
    let chain = format!("{} + {}", fixture("DynoDelay"), fixture("DynoDelay"));
    let out = scratch("series");
    // Turned down, as two delays that report their latency otherwise change nothing once it is taken off.
    let (code, json) = dyno(&[
        "--json",
        "measure",
        "latency",
        &chain,
        "--set",
        "Gain=-6",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{json}");
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    let metric = |id: &str| {
        report["measurements"][0]["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == id)
            .unwrap()["value"]
            .as_f64()
            .unwrap()
    };
    assert_eq!(metric("latency.reported_samples"), 128.0);
    assert!((metric("latency.measured_samples") - 128.0).abs() < 0.25);
    assert_eq!(report["measurements"][0]["plugin"], "DynoDelay + DynoDelay");
}

#[test]
fn an_interface_that_is_not_there_is_unmeasured() {
    let (code, _) = dyno(&[
        "measure",
        "step",
        "hw:No Such Interface",
        "--out",
        scratch("hw").to_str().unwrap(),
    ]);
    assert_eq!(code, 2);
    let (code, _) = dyno(&[
        "measure",
        "step",
        "hw:Anything:out=1",
        "--out",
        scratch("hw2").to_str().unwrap(),
    ]);
    assert_eq!(code, 3, "one channel where two are needed is a usage error");
}

#[test]
fn compact_is_small_and_curve_looks_closer() {
    let out = scratch("compact");
    let (code, json) = dyno(&[
        "--json",
        "--compact",
        "measure",
        "response",
        &fixture("DynoFilter"),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{json}");
    assert!(json.len() < 5000, "{} bytes", json.len());
    let compact: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(compact["schema"], "dyno.compact/1");
    // Findings come before the curves, for an agent reading from the top.
    assert!(json.find("\"findings\"").unwrap() < json.find("\"figures\"").unwrap());
    assert!(out.join("compact.json").exists());

    let (code, json) = dyno(&[
        "--json",
        "curve",
        out.to_str().unwrap(),
        "response",
        "magnitude",
        "DynoFilter",
        "--from",
        "5000",
        "--to",
        "12000",
        "--points",
        "6",
    ]);
    assert_eq!(code, 0, "{json}");
    let slice: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(slice["points"].as_array().unwrap().len(), 6);
    let (code, _) = dyno(&["curve", out.to_str().unwrap(), "response", "nothing", "DynoFilter"]);
    assert_eq!(code, 3, "a figure that is not there is a usage error");
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn a_plugin_that_changes_nothing_says_so_beside_a_reference() {
    let out = scratch("unchanged-ref");
    let (code, json) = dyno(&[
        "--json",
        "measure",
        "response",
        &fixture("DynoGain"),
        "--ref",
        &fixture("DynoFilter"),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{json}");
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    let first = report["measurements"][0]["findings"][0]["text"].as_str().unwrap();
    assert!(first.starts_with("Its output is its input, bit for bit"), "{first}");
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn a_plugin_that_changes_nothing_fails_unless_its_spec_expects_passthrough() {
    let out = scratch("passthrough");
    std::fs::create_dir_all(&out).unwrap();
    let spec = |passthrough: &str| {
        let path = out.join("spec.toml");
        std::fs::write(
            &path,
            format!(
                "plugin = '{}'\n[[measure]]\nname = 'unity'\nkind = 'step'\n{passthrough}",
                fixture("DynoGain")
            ),
        )
        .unwrap();
        let (code, json) = dyno(&[
            "--json",
            "run",
            path.to_str().unwrap(),
            "--out",
            out.join("report").to_str().unwrap(),
        ]);
        (code, serde_json::from_str::<serde_json::Value>(&json).unwrap())
    };

    let (code, report) = spec("");
    assert_eq!(code, 1, "{report}");
    assert_eq!(report["verdict"], "fail");
    let summary = report["summary"].as_str().unwrap();
    assert!(
        summary.contains("\"unity\" failed: Its output is its input"),
        "{summary}"
    );
    let findings = report["measurements"][0]["findings"].as_array().unwrap();
    assert_eq!(findings[0]["verdict"], "fail");
    assert!(
        findings.iter().all(|f| f["verdict"] == "fail"),
        "no all-clear beside it: {findings:?}"
    );

    let (code, report) = spec("passthrough = true\n");
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["measurements"][0]["findings"][0]["verdict"], "info");
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn a_value_a_parameter_does_not_take_is_named_with_the_ones_it_does() {
    let out = scratch("misspelt");
    let mut command = Command::new(env!("CARGO_BIN_EXE_dyno"));
    command.args([
        "measure",
        "step",
        &fixture("DynoGain"),
        "--set",
        "Mode=Fsat",
        "--out",
        out.to_str().unwrap(),
    ]);
    let done = command.output().unwrap();
    let said = String::from_utf8_lossy(&done.stderr);
    assert_eq!(done.status.code(), Some(3), "{said}");
    assert!(said.contains("it takes Plain, Fast"), "{said}");

    let (code, _) = dyno(&[
        "measure",
        "step",
        &fixture("DynoGain"),
        "--set",
        "Nothing=1",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 3, "a parameter no plugin has");
}

#[test]
fn a_step_too_short_for_its_tone_is_a_usage_error() {
    let (code, json) = dyno(&[
        "--json",
        "measure",
        "step",
        &fixture("DynoComp"),
        "--with",
        r#"{"frequency": 50, "before": 0.1}"#,
        "--out",
        scratch("short").to_str().unwrap(),
    ]);
    assert_eq!(code, 3, "{json}");
    assert!(json.contains("before must last"), "{json}");
}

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

fn write_wav(path: &std::path::Path, channels: &[Vec<f32>], rate: u32) {
    let spec = hound::WavSpec {
        channels: channels.len() as u16,
        sample_rate: rate,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..channels[0].len() {
        for channel in channels {
            writer.write_sample((channel[i] * 8_388_608.0) as i32).unwrap();
        }
    }
    writer.finalize().unwrap();
}

fn read_wav(path: &std::path::Path) -> (hound::WavSpec, Vec<Vec<f32>>) {
    let mut reader = hound::WavReader::open(path).unwrap();
    let spec = reader.spec();
    let all: Vec<f32> = reader.samples::<f32>().map(Result::unwrap).collect();
    let n = spec.channels as usize;
    let each = (0..n)
        .map(|c| all.iter().skip(c).step_by(n).copied().collect())
        .collect();
    (spec, each)
}

/// A quiet chord at 44.1 kHz, different on each side.
fn chord(frames: usize) -> Vec<Vec<f32>> {
    let tone = |f: f32, i: usize| 0.2 * (std::f32::consts::TAU * f * i as f32 / 44100.0).sin();
    vec![
        (0..frames).map(|i| tone(220.0, i) + tone(330.0, i)).collect(),
        (0..frames).map(|i| tone(277.0, i) + tone(415.0, i)).collect(),
    ]
}

#[test]
fn a_file_is_rendered_through_a_program_and_a_setting_over_it() {
    let dir = scratch("render-program");
    std::fs::create_dir_all(&dir).unwrap();
    let (dry, half, quarter) = (dir.join("dry.wav"), dir.join("half.wav"), dir.join("quarter.wav"));
    let input = chord(44100);
    write_wav(&dry, &input, 44100);

    let plugin = fixture("DynoPrograms");
    let (code, json) = dyno(&[
        "--json",
        "render",
        &plugin,
        "--in",
        dry.to_str().unwrap(),
        "--out",
        half.to_str().unwrap(),
        "--preset",
        "Half",
    ]);
    assert_eq!(code, 0, "{json}");
    let answer: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(answer["program"], "Half");

    let (spec, wet) = read_wav(&half);
    assert_eq!(spec.sample_rate, 44100);
    assert_eq!(spec.sample_format, hound::SampleFormat::Float);
    assert_eq!(wet[0].len(), 44100, "a gain has no tail");
    let g = 10f32.powf(-6.02 / 20.0);
    for (w, d) in wet.iter().zip(&input) {
        for (w, d) in w.iter().zip(d) {
            assert!((w - d * g).abs() < 1e-6, "{w} is not {d} at -6.02 dB");
        }
    }

    let (code, _) = dyno(&[
        "render",
        &plugin,
        "--in",
        dry.to_str().unwrap(),
        "--out",
        quarter.to_str().unwrap(),
        "--preset",
        "Half",
        "--set",
        "Gain=-12.04",
    ]);
    assert_eq!(code, 0);
    let (_, wet) = read_wav(&quarter);
    let g = 10f32.powf(-12.04 / 20.0);
    assert!((wet[1][1000] - input[1][1000] * g).abs() < 1e-6);
}

#[test]
fn a_render_takes_off_the_latency_the_plugin_reports() {
    let dir = scratch("render-latency");
    std::fs::create_dir_all(&dir).unwrap();
    let (dry, wet) = (dir.join("dry.wav"), dir.join("wet.wav"));
    let input = chord(30_000);
    write_wav(&dry, &input, 44100);

    let (code, json) = dyno(&[
        "--json",
        "render",
        &fixture("DynoDelay"),
        "--in",
        dry.to_str().unwrap(),
        "--out",
        wet.to_str().unwrap(),
        "--block",
        "100",
    ]);
    assert_eq!(code, 0, "{json}");
    assert!(json.contains("\"latency\": 64"), "{json}");
    let (_, out) = read_wav(&wet);
    for (w, d) in out.iter().zip(&input) {
        assert_eq!(w.len(), d.len());
        assert!(
            w.iter().zip(d).all(|(w, d)| (w - d).abs() < 1e-6),
            "lined up with the input"
        );
    }
}

#[test]
fn a_render_keeps_the_tail_until_it_falls_silent() {
    let dir = scratch("render-tail");
    std::fs::create_dir_all(&dir).unwrap();
    let (dry, wet, cut) = (dir.join("dry.wav"), dir.join("wet.wav"), dir.join("cut.wav"));
    write_wav(&dry, &chord(4410), 44100);

    let reverb = fixture("DynoReverb");
    let (code, _) = dyno(&[
        "render",
        &reverb,
        "--in",
        dry.to_str().unwrap(),
        "--out",
        wet.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    let (_, out) = read_wav(&wet);
    let tail = out[0].len() as f64 / 44100.0 - 0.1;
    // 60 dB a second from about -10 dBFS reaches -120 dBFS after about 1.8 s, and the plugin promises 2 s at most.
    assert!((1.5..=2.001).contains(&tail), "a tail of {tail} s");
    assert!(
        out[0][out[0].len() - 200..].iter().any(|s| *s != 0.0),
        "cut where it falls silent, not after"
    );

    let (code, _) = dyno(&[
        "render",
        &reverb,
        "--in",
        dry.to_str().unwrap(),
        "--out",
        cut.to_str().unwrap(),
        "--tail",
        "0",
    ]);
    assert_eq!(code, 0);
    assert_eq!(read_wav(&cut).1[0].len(), 4410);
}

#[test]
fn a_preset_the_plugin_does_not_have_is_refused_with_the_ones_it_does() {
    let dir = scratch("render-refused");
    std::fs::create_dir_all(&dir).unwrap();
    let dry = dir.join("dry.wav");
    write_wav(&dry, &chord(1000), 44100);
    let (code, json) = dyno(&[
        "--json",
        "render",
        &fixture("DynoPrograms"),
        "--in",
        dry.to_str().unwrap(),
        "--out",
        dir.join("wet.wav").to_str().unwrap(),
        "--preset",
        "Twice",
    ]);
    assert_eq!(code, 2);
    assert!(json.contains("Unity, Half, Quarter"), "{json}");
    assert!(!dir.join("wet.wav").exists());
}

/// Refusals come before a plugin is loaded, so these need no helper: one that is not there shows how far they got.
fn render_without_helper(
    dir: &std::path::Path,
    dry: &std::path::Path,
    wet: &std::path::Path,
    more: &[&str],
) -> (i32, String) {
    let host = dir.join("no-helper");
    let mut args = vec![
        "--json",
        "--host",
        host.to_str().unwrap(),
        "render",
        "vst3:Anything",
        "--in",
        dry.to_str().unwrap(),
        "--out",
        wet.to_str().unwrap(),
    ];
    args.extend_from_slice(more);
    dyno(&args)
}

#[test]
fn a_render_never_writes_over_its_own_input() {
    let dir = scratch("render-onto-input");
    std::fs::create_dir_all(&dir).unwrap();
    let dry = dir.join("dry.wav");
    write_wav(&dry, &chord(1000), 44100);
    let before = std::fs::read(&dry).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&dry, dir.join("alias.wav")).unwrap();

    let mut outs = vec![dry.clone(), dir.join(".").join("dry.wav")];
    if cfg!(unix) {
        outs.push(dir.join("alias.wav"));
    }
    for wet in outs {
        let (code, json) = render_without_helper(&dir, &dry, &wet, &["--overwrite"]);
        assert_eq!(code, 3, "{}: {json}", wet.display());
        assert!(json.contains("is the input"), "{json}");
        assert_eq!(std::fs::read(&dry).unwrap(), before);
    }
}

#[test]
fn a_render_replaces_an_existing_output_only_when_told_to() {
    let dir = scratch("render-existing");
    std::fs::create_dir_all(&dir).unwrap();
    let dry = dir.join("dry.wav");
    write_wav(&dry, &chord(1000), 44100);
    let wet = dir.join("wet.wav");
    std::fs::write(&wet, b"kept").unwrap();

    let (code, json) = render_without_helper(&dir, &dry, &wet, &[]);
    assert_eq!(code, 3, "{json}");
    assert!(json.contains("--overwrite"), "{json}");
    assert_eq!(std::fs::read(&wet).unwrap(), b"kept");

    // Past the check, the render fails on the missing helper, and a failed render leaves the old output whole.
    let (code, json) = render_without_helper(&dir, &dry, &wet, &["--overwrite"]);
    assert_eq!(code, 2, "{json}");
    assert!(json.contains("\"spawn\""), "{json}");
    assert_eq!(std::fs::read(&wet).unwrap(), b"kept");
}

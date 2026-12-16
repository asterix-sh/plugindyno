//! The host against the test plugins in `host/fixtures`, whose right answers are known. Build them first:
//! `cmake -S host -B build/host -G Ninja && ninja -C build/host`.

use std::path::PathBuf;
use std::time::Duration;

use dyno_host::{Audio, Error, Plugin, find_helper};

const RATE: f64 = 48000.0;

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

fn load(name: &str) -> Plugin {
    let helper = find_helper().expect("dyno-host is not built: run `ninja -C build/host`");
    let mut plugin = Plugin::load(&helper, &fixture(name), RATE, 512).expect("loads");
    plugin.prepare(RATE, 512, 2, false).expect("prepares");
    plugin
}

/// Two different channels of noise from a fixed seed, so a swap or a mix of channels would show.
fn noise(frames: usize) -> Audio {
    let mut state = 0x2545_f491_u32;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state as f32 / u32::MAX as f32) * 1.6 - 0.8
    };
    let left: Vec<f32> = (0..frames).map(|_| next()).collect();
    let right: Vec<f32> = (0..frames).map(|_| next()).collect();
    Audio::from_channels(&[left, right])
}

#[test]
fn unity_gain_passes_audio_through_bit_for_bit() {
    let mut gain = load("DynoGain");
    let input = noise(48000 + 123);
    let output = gain.render(&input, None).unwrap();
    assert_eq!(output, input);
}

#[test]
fn block_size_does_not_change_the_output() {
    let mut gain = load("DynoGain");
    gain.set_text("Gain", "-6").unwrap();
    let input = noise(10_000);
    let big = gain.render(&input, None).unwrap();
    let small = gain.render(&input, Some(37)).unwrap();
    assert_eq!(big, small);
}

#[test]
fn a_timed_render_gives_each_block_its_time() {
    let mut gain = load("DynoGain");
    let input = noise(10_000);
    let (output, timings) = gain.render_timed(&input, Some(100)).unwrap();
    assert_eq!(output, input, "timing changes nothing in the sound");
    assert_eq!(timings.len(), 100);
    assert!(timings.iter().all(|t| t.is_finite() && *t >= 0.0), "{timings:?}");
    assert!(timings.iter().sum::<f64>() < 1e6, "a gain takes well under a second");
}

#[test]
fn a_parameter_is_set_from_its_own_text() {
    let mut gain = load("DynoGain");
    let set = gain.set_text("Gain", "-6").unwrap();
    assert_eq!(set.text, "-6.00", "the plugin reads back what it was given");

    let input = noise(4800);
    let output = gain.render(&input, None).unwrap();
    let expected = 10f32.powf(-6.0 / 20.0);
    for (o, i) in output.samples.iter().zip(&input.samples) {
        assert!((o - i * expected).abs() < 1e-6, "{o} is not {i} at -6 dB");
    }
}

#[test]
fn parameters_are_described() {
    let mut gain = load("DynoGain");
    let (info, parameters) = gain.describe().unwrap();
    assert_eq!(info.name, "DynoGain");
    assert_eq!(info.format, "vst3");
    let p = parameters.iter().find(|p| p.name == "Gain").expect("a Gain parameter");
    assert_eq!(p.default_text.parse::<f32>().unwrap(), 0.0, "{}", p.default_text);
    assert_eq!(p.label, "dB");
}

#[test]
fn a_delay_reports_its_latency_and_delays_by_it() {
    let mut delay = load("DynoDelay");
    assert_eq!(delay.info().latency, 64);
    let input = noise(2000);
    let output = delay.render(&input, None).unwrap();
    for ch in 0..2 {
        assert!(output.channel(ch)[..64].iter().all(|&s| s == 0.0));
        assert_eq!(output.channel(ch)[64..], input.channel(ch)[..2000 - 64]);
    }
}

#[test]
fn a_liar_reports_no_latency_but_delays() {
    let mut liar = load("DynoLiar");
    assert_eq!(liar.info().latency, 0);
    let input = noise(2000);
    let output = liar.render(&input, None).unwrap();
    assert_eq!(output.channel(0)[64..], input.channel(0)[..2000 - 64]);
}

#[test]
fn a_crash_is_reported_and_takes_nothing_else_with_it() {
    let mut gain = load("DynoGain");
    let mut crash = load("DynoCrash");

    match crash.render(&noise(512), None) {
        Err(Error::Crashed { command, status, .. }) => {
            assert_eq!(command, "render");
            assert!(status.contains("signal 11"), "{status}");
        }
        other => panic!("expected a crash, got {other:?}"),
    }

    assert!(
        matches!(crash.render(&noise(512), None), Err(Error::Protocol(_))),
        "a dead helper stays dead"
    );

    let input = noise(512);
    assert_eq!(gain.render(&input, None).unwrap(), input, "another plugin carries on");
}

#[test]
fn a_hang_times_out_and_the_helper_is_stopped() {
    let mut hang = load("DynoHang");
    hang.set_timeout(Duration::from_secs(2));

    match hang.render(&noise(512), None) {
        Err(Error::TimedOut { command, after }) => {
            assert_eq!(command, "render");
            assert_eq!(after, Duration::from_secs(2));
        }
        other => panic!("expected a timeout, got {other:?}"),
    }
}

#[test]
fn an_unknown_plugin_is_refused_with_a_reason() {
    let helper = find_helper().unwrap();
    match Plugin::load(&helper, "vst3:/nowhere/Nothing.vst3", RATE, 512) {
        Err(Error::Refused(reason)) => assert!(reason.contains("no plugin at"), "{reason}"),
        Err(other) => panic!("expected a refusal, got {other}"),
        Ok(_) => panic!("expected a refusal, got a plugin"),
    }
}

#[test]
fn warming_up_a_ready_plugin_is_immediate() {
    let mut gain = load("DynoGain");
    let took = gain.warm_up().unwrap().expect("makes sound");
    assert!(took < Duration::from_millis(100), "{took:?}");
}

#[test]
fn a_plugin_saying_its_latency_changed_is_an_event() {
    let helper = find_helper().unwrap();
    let mut delay = Plugin::load(&helper, &fixture("DynoDelay"), RATE, 512).unwrap();
    let events = delay.take_events().expect("the events are there to take");
    delay.prepare(RATE, 512, 2, false).unwrap();
    // The plugin says so through its own message queue, so the event may come a little after prepare answers.
    let mut seen = Vec::new();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !seen.contains(&dyno_host::Event::Latency(64)) {
        let left = until.saturating_duration_since(std::time::Instant::now());
        match events.recv_timeout(left) {
            Ok(event) => seen.push(event),
            Err(_) => panic!("no latency event in 5 s: {seen:?}"),
        }
    }
}

#[test]
fn the_helpers_own_settings_are_not_events() {
    let helper = find_helper().unwrap();
    let mut gain = Plugin::load(&helper, &fixture("DynoGain"), RATE, 512).unwrap();
    let events = gain.take_events().unwrap();
    gain.set_text("Gain", "-6").unwrap();
    gain.describe().unwrap();
    assert!(
        events
            .try_iter()
            .all(|e| !matches!(e, dyno_host::Event::Parameter { .. }))
    );
}

#[test]
fn a_plugin_without_a_window_says_so() {
    let mut gain = load("DynoGain");
    match gain.open_editor() {
        Err(Error::Refused(reason)) => assert!(reason.contains("no window"), "{reason}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn plugins_in_a_row_add_their_latencies_and_their_effects() {
    use dyno_host::{Processor, Series};
    let helper = find_helper().unwrap();
    let mut chain = Series(vec![
        Box::new(Plugin::load(&helper, &fixture("DynoDelay"), RATE, 512).unwrap()),
        Box::new(Plugin::load(&helper, &fixture("DynoGain"), RATE, 512).unwrap()),
        Box::new(Plugin::load(&helper, &fixture("DynoDelay"), RATE, 512).unwrap()),
    ]);
    chain.0[1].set_text("Gain", "-6").unwrap();
    Processor::prepare(&mut chain, RATE, 512, 2, false).unwrap();
    assert_eq!(chain.latency(), 128);

    let input = noise(2000);
    let output = Processor::render(&mut chain, &input, None).unwrap();
    let g = 10f32.powf(-6.0 / 20.0);
    for (o, i) in output.channel(0)[128..].iter().zip(&input.channel(0)[..2000 - 128]) {
        assert!((o - i * g).abs() < 1e-6, "{o} is not {i} delayed by 128 at -6 dB");
    }
}

#[test]
fn a_parameter_is_set_by_its_index_not_by_an_id_that_reads_as_that_number() {
    let mut gain = load("DynoGain");
    let (_, parameters) = gain.describe().unwrap();
    let mode = parameters.iter().find(|p| p.name == "Mode").expect("a Mode parameter");
    assert_eq!(mode.id.as_deref(), Some("0"), "the fixture gives Mode the id 0");
    let gain_index = parameters.iter().find(|p| p.name == "Gain").unwrap().index;
    assert_eq!(gain_index, 0);

    let set = gain.set_value_at(gain_index, 0.25).unwrap();
    assert_eq!(set.name, "Gain");
    assert_eq!(set.text, "-12.00");
}

#[test]
fn a_word_a_parameter_does_not_take_is_refused_with_the_words_it_does() {
    let mut gain = load("DynoGain");
    match gain.set_text("Mode", "Fsat") {
        Err(Error::Refused(reason)) => {
            assert!(reason.contains("Plain, Fast"), "{reason}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(gain.set_text("Mode", "fast").unwrap().text, "Fast");
    assert_eq!(gain.set_text("Mode", "Plain").unwrap().text, "Plain");
}

#[test]
fn a_block_of_nothing_is_refused_not_hung() {
    let mut gain = load("DynoGain");
    for (rate, block) in [(RATE, 0), (0.0, 512)] {
        match gain.prepare(rate, block, 2, false) {
            Err(Error::Refused(reason)) => assert!(reason.contains("must be"), "{reason}"),
            other => panic!("expected a refusal at {rate} Hz in blocks of {block}, got {other:?}"),
        }
    }
    let helper = find_helper().unwrap();
    assert!(matches!(
        Plugin::load(&helper, &fixture("DynoGain"), RATE, 0),
        Err(Error::Refused(_))
    ));
}

#[test]
fn a_program_is_chosen_by_name_and_sets_what_it_holds() {
    let mut gain = load("DynoPrograms");
    let (names, current) = gain.programs().unwrap();
    assert_eq!(names, ["Unity", "Half", "Quarter"]);
    assert_eq!(current, Some(0));

    assert_eq!(gain.select_program("quarter").unwrap(), 2);
    let (_, parameters) = gain.describe().unwrap();
    let level = parameters.iter().find(|p| p.name == "Gain").unwrap();
    assert_eq!(level.text, "-12.04");
    assert_eq!(gain.programs().unwrap().1, Some(2));
}

#[test]
fn a_program_it_does_not_have_is_refused_with_the_ones_it_does() {
    let mut gain = load("DynoPrograms");
    match gain.select_program("Twice") {
        Err(Error::Refused(reason)) => assert!(reason.contains("Unity, Half, Quarter"), "{reason}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(load("DynoGain").programs().unwrap().0.is_empty());
}

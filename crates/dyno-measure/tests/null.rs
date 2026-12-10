mod fixture;

use dyno_analysis::{Limits, Verdict};
use dyno_measure::{Against, Null, Request, changes_nothing, measure, null_pair};
use fixture::{RATE, load, verdict};

fn null(name: &str, gain: Option<&str>, against: Against) -> dyno_measure::Measured {
    let mut plugin = load(name);
    if let Some(gain) = gain {
        plugin.set_text("Gain", gain).unwrap();
    }
    let settings = Null {
        against,
        ..Null::default()
    };
    measure(&mut plugin, name, &Request::Null(settings), RATE, &Limits::new()).unwrap()
}

#[test]
fn unity_gain_nulls_against_dry() {
    let a = null("DynoGain", None, Against::Dry);
    let (rms, _) = verdict(&a, "null.rms_dbfs");
    let (peak, _) = verdict(&a, "null.peak_dbfs");
    assert!(rms < -150.0 && peak < -150.0, "{rms} {peak}");
}

#[test]
fn a_plugin_that_changes_nothing_says_so_first() {
    let a = null("DynoGain", None, Against::Dry);
    assert!(
        a.findings[0].text.starts_with("Its output is its input, bit for bit"),
        "{:?}",
        a.findings
    );

    let b = null("DynoGain", Some("-6"), Against::Dry);
    assert!(
        b.findings
            .iter()
            .all(|f| !f.text.starts_with("Its output is its input")),
        "{:?}",
        b.findings
    );
}

#[test]
fn six_db_down_leaves_half_the_signal() {
    let a = null("DynoGain", Some("-6"), Against::Dry);
    // The output is the input times 10^(-6/20), so what is left is the input times 1 - 0.50119, 6.04 dB below
    // the noise's -18 dBFS.
    let expected = -18.0 + 20.0 * (1.0 - 10f64.powf(-6.0 / 20.0)).log10();
    let (rms, _) = verdict(&a, "null.rms_dbfs");
    assert!((rms - expected).abs() < 0.05, "{rms}, not {expected}");
    assert_eq!(a.verdict, Verdict::Info, "against dry nothing is judged by default");
}

#[test]
fn a_plugin_nulls_against_itself() {
    let a = null("DynoComp", None, Against::Itself);
    let (peak, v) = verdict(&a, "null.peak_dbfs");
    assert_eq!(v, Verdict::Pass, "{peak}");
    assert!(peak <= -200.0);
}

#[test]
fn two_plugins_null_against_each_other() {
    let (mut a, mut b) = (load("DynoGain"), load("DynoDelay"));
    let pair = null_pair(
        &mut a,
        "DynoGain",
        &mut b,
        "DynoDelay",
        &Null::default(),
        RATE,
        &Limits::new(),
    )
    .unwrap();
    assert_eq!(pair.reference.as_deref(), Some("DynoDelay"));
    let (rms, _) = verdict(&pair, "null.rms_dbfs");
    assert!(rms < -150.0, "the delay reports its latency, so it lines up: {rms}");

    b.set_text("Gain", "-6").unwrap();
    let pair = null_pair(
        &mut a,
        "DynoGain",
        &mut b,
        "DynoDelay",
        &Null::default(),
        RATE,
        &Limits::new(),
    )
    .unwrap();
    let (rms, _) = verdict(&pair, "null.rms_dbfs");
    assert!((rms + 24.04).abs() < 0.05, "{rms}");
}

/// An expander that mutes any 512 samples quieter than -40 dBFS and passes everything louder untouched.
struct QuietGate;

impl dyno_host::Processor for QuietGate {
    fn name(&self) -> String {
        "QuietGate".into()
    }
    fn latency(&self) -> i64 {
        0
    }
    fn input_channels(&self) -> usize {
        2
    }
    fn rate(&self) -> f64 {
        RATE
    }
    fn block(&self) -> usize {
        512
    }
    fn channels(&self) -> usize {
        2
    }
    fn realtime(&self) -> bool {
        false
    }
    fn prepare(&mut self, _: f64, _: usize, _: usize, _: bool) -> dyno_host::Result<()> {
        Ok(())
    }
    fn render(&mut self, input: &dyno_host::Audio, _: Option<usize>) -> dyno_host::Result<dyno_host::Audio> {
        let gated: Vec<Vec<f32>> = (0..input.channels)
            .map(|c| {
                input
                    .channel(c)
                    .chunks(512)
                    .flat_map(|block| {
                        let rms = (block.iter().map(|v| v * v).sum::<f32>() / block.len() as f32).sqrt();
                        let open = rms >= 0.01;
                        block.iter().map(move |&v| if open { v } else { 0.0 })
                    })
                    .collect()
            })
            .collect();
        Ok(dyno_host::Audio::from_channels(&gated))
    }
    fn render_timed(
        &mut self,
        input: &dyno_host::Audio,
        block: Option<usize>,
    ) -> dyno_host::Result<(dyno_host::Audio, Vec<f64>)> {
        Ok((self.render(input, block)?, vec![]))
    }
    fn reset(&mut self) -> dyno_host::Result<()> {
        Ok(())
    }
    fn warm_up(&mut self) -> dyno_host::Result<Option<std::time::Duration>> {
        Ok(Some(std::time::Duration::ZERO))
    }
}

#[test]
fn a_gate_that_acts_only_on_quiet_sound_is_not_called_unchanged() {
    assert!(changes_nothing(&mut QuietGate, RATE).unwrap().is_none());
    let mut gain = load("DynoGain");
    assert!(
        changes_nothing(&mut gain, RATE).unwrap().is_some(),
        "unity gain changes nothing"
    );
}

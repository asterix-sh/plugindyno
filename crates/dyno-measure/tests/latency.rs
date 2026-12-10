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
    assert!(
        a.findings[0].text.starts_with("Where the output peaks moves"),
        "{:?}",
        a.findings
    );

    let still = latency("DynoDelay");
    assert!(verdict(&still, "latency.moves_samples").0 < 0.05);
    assert!(
        still
            .findings
            .iter()
            .all(|f| !f.text.starts_with("Where the output peaks moves"))
    );
}

/// A voice in a wood: the direct sound through a steep band-pass at -15 dB (its first sample about 1 % of its peak),
/// then louder echoes from 14 ms, reporting no latency, as Understory at full distance does.
struct Room {
    rate: f64,
}

impl dyno_host::Processor for Room {
    fn name(&self) -> String {
        "Room".into()
    }
    fn latency(&self) -> i64 {
        0
    }
    fn input_channels(&self) -> usize {
        2
    }
    fn rate(&self) -> f64 {
        self.rate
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
    fn prepare(&mut self, rate: f64, _: usize, _: usize, _: bool) -> dyno_host::Result<()> {
        self.rate = rate;
        Ok(())
    }
    fn render(&mut self, input: &dyno_host::Audio, _: Option<usize>) -> dyno_host::Result<dyno_host::Audio> {
        let rate = self.rate;
        let stages = [
            dyno_analysis::Biquad::high_pass(300.0, 0.5412, rate),
            dyno_analysis::Biquad::high_pass(300.0, 1.3066, rate),
            dyno_analysis::Biquad::low_pass(3000.0, 0.5412, rate),
            dyno_analysis::Biquad::low_pass(3000.0, 1.3066, rate),
        ];
        let echoes = [(0.014, 1.0), (0.023, 0.8), (0.037, 0.9), (0.052, 0.6), (0.071, 0.7)];
        let channels: Vec<Vec<f32>> = (0..input.channels)
            .map(|c| {
                let mut voice: Vec<f64> = input.channel(c).iter().map(|&v| v as f64).collect();
                for stage in &stages {
                    voice = stage.process(&voice);
                }
                let mut out: Vec<f64> = voice.iter().map(|v| v * 10f64.powf(-15.0 / 20.0)).collect();
                for (seconds, gain) in echoes {
                    let lag = (seconds * rate) as usize;
                    for t in lag..out.len() {
                        out[t] += gain * voice[t - lag];
                    }
                }
                out.iter().map(|&v| v as f32).collect()
            })
            .collect();
        Ok(dyno_host::Audio::from_channels(&channels))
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
fn a_quiet_direct_sound_under_louder_echoes_starts_on_time() {
    let mut room = Room { rate: RATE };
    let a = measure(
        &mut room,
        "Room",
        &Request::Latency(Latency::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap();
    assert_eq!(verdict(&a, "latency.starts_samples").0, 0.0, "{:#?}", a.metrics);
    assert_eq!(verdict(&a, "latency.difference_samples").1, Verdict::Pass);
}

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

/// The direct sound through a steep band-pass at -20 dB (its first sample a small part of its peak), then louder
/// echoes from 10 ms, reporting no latency.
struct Echoes {
    rate: f64,
}

impl dyno_host::Processor for Echoes {
    fn name(&self) -> String {
        "Echoes".into()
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
            dyno_analysis::Biquad::high_pass(200.0, 0.5412, rate),
            dyno_analysis::Biquad::high_pass(200.0, 1.3066, rate),
            dyno_analysis::Biquad::low_pass(4000.0, 0.5412, rate),
            dyno_analysis::Biquad::low_pass(4000.0, 1.3066, rate),
        ];
        let echoes = [(0.010, 1.0), (0.020, 0.5), (0.030, 0.8), (0.050, 0.5), (0.080, 0.6)];
        let channels: Vec<Vec<f32>> = (0..input.channels)
            .map(|c| {
                let mut direct: Vec<f64> = input.channel(c).iter().map(|&v| v as f64).collect();
                for stage in &stages {
                    direct = stage.process(&direct);
                }
                let mut out: Vec<f64> = direct.iter().map(|v| v * 10f64.powf(-20.0 / 20.0)).collect();
                for (seconds, gain) in echoes {
                    let lag = (seconds * rate) as usize;
                    for t in lag..out.len() {
                        out[t] += gain * direct[t - lag];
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
    let mut echoes = Echoes { rate: RATE };
    let a = measure(
        &mut echoes,
        "Echoes",
        &Request::Latency(Latency::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap();
    assert_eq!(verdict(&a, "latency.starts_samples").0, 0.0, "{:#?}", a.metrics);
    assert_eq!(verdict(&a, "latency.difference_samples").1, Verdict::Pass);
}

/// Its input with hiss at about -80 dBFS from a generator never started again, so no two renders are the same.
struct Hiss {
    rate: f64,
    state: u32,
}

impl dyno_host::Processor for Hiss {
    fn name(&self) -> String {
        "Hiss".into()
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
        let channels: Vec<Vec<f32>> = (0..input.channels)
            .map(|c| {
                input
                    .channel(c)
                    .iter()
                    .map(|&x| {
                        self.state ^= self.state << 13;
                        self.state ^= self.state >> 17;
                        self.state ^= self.state << 5;
                        x + (self.state as f32 / u32::MAX as f32 - 0.5) * 2e-4
                    })
                    .collect()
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
fn randomness_is_not_blamed_on_the_block_size() {
    let mut hiss = Hiss {
        rate: RATE,
        state: 0x2545_f491,
    };
    let a = measure(
        &mut hiss,
        "Hiss",
        &Request::Latency(Latency::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap();
    let (repeat, _) = verdict(&a, "blocks.repeat_dbfs");
    assert!(repeat > -100.0, "{repeat}");
    let (difference, v) = verdict(&a, "blocks.difference_dbfs");
    assert_eq!(v, Verdict::Pass, "{difference} against {repeat}");
    assert!(
        a.findings[0].text.starts_with("Two renders of the same noise"),
        "{:?}",
        a.findings
    );

    let still = latency("DynoGain");
    assert!(still.findings.iter().all(|f| !f.text.starts_with("Two renders")));
    assert_eq!(verdict(&still, "blocks.difference_dbfs").1, Verdict::Pass);
}

#[test]
fn a_reverbs_tail_is_not_read_as_unreported_latency() {
    // DynoReverb: eight combs, no dry sound, its first echo 25 ms in, reporting no latency, rightly: that start is
    // its own sound, not a delay a host should take off.
    let a = latency("DynoReverb");
    assert_eq!(
        verdict(&a, "latency.difference_samples").1,
        Verdict::Pass,
        "{:#?}\n{:#?}",
        a.metrics,
        a.findings
    );
    assert!(
        verdict(&a, "latency.starts_samples").0 > 1000.0,
        "where it really starts is still said"
    );
    assert!(a.findings[0].text.contains("echoes and a tail"), "{:?}", a.findings);
}

/// A linear-phase low-pass at 1 kHz, 1025 taps, so 512 samples late, that reports no latency: a faint pre-ring, and
/// nearly all its energy at the peak.
struct Fir {
    rate: f64,
    taps: Vec<f32>,
    history: Vec<Vec<f32>>,
}

impl Fir {
    fn new() -> Self {
        let n = 1025;
        let cut = 1000.0 / RATE;
        let taps = (0..n)
            .map(|i| {
                let x = i as f64 - (n / 2) as f64;
                let sinc = if x == 0.0 {
                    2.0 * cut
                } else {
                    (2.0 * std::f64::consts::PI * cut * x).sin() / (std::f64::consts::PI * x)
                };
                let window = 0.42 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos()
                    + 0.08 * (4.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos();
                (sinc * window) as f32
            })
            .collect();
        Fir {
            rate: RATE,
            taps,
            history: vec![vec![0.0; 1025]; 2],
        }
    }
}

impl dyno_host::Processor for Fir {
    fn name(&self) -> String {
        "Fir".into()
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
        self.history = vec![vec![0.0; self.taps.len()]; 2];
        Ok(())
    }
    fn render(&mut self, input: &dyno_host::Audio, _: Option<usize>) -> dyno_host::Result<dyno_host::Audio> {
        let n = self.taps.len();
        let channels: Vec<Vec<f32>> = (0..input.channels)
            .map(|c| {
                let history = &mut self.history[c.min(1)];
                input
                    .channel(c)
                    .iter()
                    .map(|&x| {
                        history.rotate_right(1);
                        history[0] = x;
                        (0..n).map(|k| history[k] * self.taps[k]).sum()
                    })
                    .collect()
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
        self.history = vec![vec![0.0; self.taps.len()]; 2];
        Ok(())
    }
    fn warm_up(&mut self) -> dyno_host::Result<Option<std::time::Duration>> {
        Ok(Some(std::time::Duration::ZERO))
    }
}

#[test]
fn a_linear_phase_filter_that_hides_its_latency_fails() {
    // At the rate the filter was designed for: there its start is a faint pre-ring, and almost nothing follows it
    // closely, which once read as a reverb's tail and let any latency from none to the peak pass.
    let settings = Latency {
        rates: vec![RATE],
        blocks: vec![512],
        ..Latency::default()
    };
    let a = measure(
        &mut Fir::new(),
        "Fir",
        &Request::Latency(settings),
        RATE,
        &Limits::new(),
    )
    .unwrap();
    assert_eq!(
        verdict(&a, "latency.difference_samples").1,
        Verdict::Fail,
        "{:#?}",
        a.findings
    );
    assert!(
        !a.findings.iter().any(|f| f.text.contains("echoes and a tail")),
        "{:?}",
        a.findings
    );
}

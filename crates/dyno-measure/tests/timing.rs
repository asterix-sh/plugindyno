mod fixture;

use dyno_analysis::{Limits, Verdict};
use dyno_measure::{Request, Timing, measure};
use fixture::{RATE, load, verdict};

fn timing(name: &str) -> dyno_measure::Measured {
    let mut plugin = load(name);
    measure(
        &mut plugin,
        name,
        &Request::Timing(Timing::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap()
}

#[test]
fn the_plain_compressor_keeps_its_times_whatever_the_step() {
    let a = timing("DynoComp");
    let attack = &a.figures.iter().find(|f| f.id == "attack").unwrap().traces[0];
    let release = &a.figures.iter().find(|f| f.id == "release").unwrap().traces[0];
    // A 6 dB step from -30 dBFS only reaches the -24 dB threshold, so it moves nothing.
    assert_eq!(attack.xs, [12.0, 18.0, 24.0, 30.0]);
    assert_eq!(release.xs.len(), 4);

    let mean = |ys: &[f64]| ys.iter().sum::<f64>() / ys.len() as f64;
    let (attack_spread, _) = verdict(&a, "attack.spread_ms");
    assert!(
        attack_spread < 0.25 * mean(&attack.ys),
        "{attack_spread} of {:?}",
        attack.ys
    );
    let (release_spread, _) = verdict(&a, "release.spread_ms");
    assert!(
        release_spread < 0.25 * mean(&release.ys),
        "{release_spread} of {:?}",
        release.ys
    );

    assert_eq!(a.verdict, Verdict::Pass, "{:#?}", a.metrics);
    let envelopes = a.figures.iter().find(|f| f.id == "envelopes").unwrap();
    assert_eq!(envelopes.traces.len(), 5);
    assert_eq!(envelopes.traces[4].name, "30 dB");
}

#[test]
fn the_faulty_compressor_fails_on_overshoot() {
    let a = timing("DynoCompFaulty");
    let (overshoot, v) = verdict(&a, "attack.overshoot_db");
    assert_eq!(v, Verdict::Fail, "worst overshoot {overshoot} dB");
    let figure = a.figures.iter().find(|f| f.id == "overshoot").unwrap();
    assert!(!figure.marks.is_empty() && figure.marks.iter().all(|m| m.fault));
    assert_eq!(figure.limits.len(), 1);
}

/// An expander whose gain opens 12 dB when the level passes -24 dBFS and rings 4 dB past it as it does: a level
/// step would hold it to no compressor's defaults.
struct RingingExpander {
    gain: f64,
    speed: f64,
}

impl dyno_host::Processor for RingingExpander {
    fn name(&self) -> String {
        "RingingExpander".into()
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
        let (w, damping, dt) = (std::f64::consts::TAU * 30.0, 0.25, 1.0 / RATE);
        let fall = (-1.0 / (0.010 * RATE)).exp();
        let mut peak = 0.0f64;
        let gains: Vec<f64> = input
            .channel(0)
            .iter()
            .map(|&x| {
                peak = (x.abs() as f64).max(peak * fall);
                let target = if 20.0 * peak.log10() > -24.0 { 0.0 } else { -12.0 };
                self.speed += (w * w * (target - self.gain) - 2.0 * damping * w * self.speed) * dt;
                self.gain += self.speed * dt;
                10f64.powf(self.gain / 20.0)
            })
            .collect();
        let channels: Vec<Vec<f32>> = (0..input.channels)
            .map(|c| {
                input
                    .channel(c)
                    .iter()
                    .zip(&gains)
                    .map(|(&x, g)| (x as f64 * g) as f32)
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
        (self.gain, self.speed) = (-12.0, 0.0);
        Ok(())
    }
    fn warm_up(&mut self) -> dyno_host::Result<Option<std::time::Duration>> {
        Ok(Some(std::time::Duration::ZERO))
    }
}

#[test]
fn an_expander_is_held_to_no_compressor_defaults_as_a_step_is_not() {
    let mut expander = RingingExpander {
        gain: -12.0,
        speed: 0.0,
    };
    let a = measure(
        &mut expander,
        "RingingExpander",
        &Request::Timing(Timing::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap();
    let (overshoot, v) = verdict(&a, "attack.overshoot_db");
    assert!(overshoot > 1.0, "it rings past where it opens: {overshoot}");
    assert_eq!(v, Verdict::Info, "{:#?}", a.metrics);
    assert!(
        a.findings[0].text.starts_with("Its gain rose with the level"),
        "{:?}",
        a.findings
    );
    assert_ne!(a.verdict, Verdict::Fail);
}

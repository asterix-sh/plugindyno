use dyno_analysis::Limits;
use dyno_measure::{Request, measure};
use dyno_signal::Step;

const RATE: f64 = 48000.0;

/// Its input, a hair louder (0.0016 dB) on every sample above -20 dBFS: a gain that moves with the level by far less
/// than anyone could hear.
struct Nudge {
    rate: f64,
}

impl dyno_host::Processor for Nudge {
    fn name(&self) -> String {
        "Nudge".into()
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
        let nudge = 10f32.powf(0.0016 / 20.0);
        let channels: Vec<Vec<f32>> = (0..input.channels)
            .map(|c| {
                input
                    .channel(c)
                    .iter()
                    .map(|&x| if x.abs() > 0.1 { x * nudge } else { x })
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
fn a_gain_that_moves_by_a_hair_has_not_risen() {
    let mut nudge = Nudge { rate: RATE };
    let a = measure(
        &mut nudge,
        "Nudge",
        &Request::Step(Step::default()),
        RATE,
        &Limits::new(),
    )
    .unwrap();
    let change = a.metric("attack.change_db").unwrap().value;
    assert!(change > 0.0 && change < 0.01, "{change}");
    assert!(
        a.findings.iter().all(|f| !f.text.starts_with("Its gain rose")),
        "{:?}",
        a.findings
    );
}

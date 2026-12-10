use std::ops::DerefMut;
use std::time::Duration;

use crate::{Audio, Plugin, Result};

/// What a measurement needs of what it measures: one plugin, or several in a row.
pub trait Processor {
    /// What to call it in figures and findings: a plugin by its own name, as `describe` gives it; plugins in a row
    /// joined by " + ".
    fn name(&self) -> String;
    /// The latency reported, in samples: for plugins in a row, all of theirs added.
    fn latency(&self) -> i64;
    /// How many channels the first plugin takes in.
    fn input_channels(&self) -> usize;
    /// How it was last prepared.
    fn rate(&self) -> f64;
    fn block(&self) -> usize;
    fn channels(&self) -> usize;
    fn realtime(&self) -> bool;
    fn prepare(&mut self, rate: f64, block: usize, channels: usize, realtime: bool) -> Result<()>;
    fn render(&mut self, input: &Audio, block: Option<usize>) -> Result<Audio>;
    /// Renders, and gives each block's processing time in microseconds as well.
    fn render_timed(&mut self, input: &Audio, block: Option<usize>) -> Result<(Audio, Vec<f64>)>;
    fn reset(&mut self) -> Result<()>;
    /// See [`Plugin::warm_up`]; for plugins in a row, `None` if any of them stays silent.
    fn warm_up(&mut self) -> Result<Option<Duration>>;
}

impl Processor for Plugin {
    fn name(&self) -> String {
        self.info().name.clone()
    }

    fn latency(&self) -> i64 {
        self.info().latency
    }

    fn input_channels(&self) -> usize {
        self.info().inputs.first().map_or(2, |b| b.channels.max(1))
    }

    fn rate(&self) -> f64 {
        Plugin::rate(self)
    }

    fn block(&self) -> usize {
        Plugin::block(self)
    }

    fn channels(&self) -> usize {
        Plugin::channels(self)
    }

    fn realtime(&self) -> bool {
        Plugin::realtime(self)
    }

    fn prepare(&mut self, rate: f64, block: usize, channels: usize, realtime: bool) -> Result<()> {
        Plugin::prepare(self, rate, block, channels, realtime).map(|_| ())
    }

    fn render(&mut self, input: &Audio, block: Option<usize>) -> Result<Audio> {
        Plugin::render(self, input, block)
    }

    fn render_timed(&mut self, input: &Audio, block: Option<usize>) -> Result<(Audio, Vec<f64>)> {
        Plugin::render_timed(self, input, block)
    }

    fn reset(&mut self) -> Result<()> {
        Plugin::reset(self)
    }

    fn warm_up(&mut self) -> Result<Option<Duration>> {
        Plugin::warm_up(self)
    }
}

/// Plugins in a row, each in its own helper, the output of one the input of the next, as a chain in a DAW. Holds
/// whatever leads to each one: a box, or a lock's guard. Anything measurable can be in the row, an audio interface
/// included.
pub struct Series<P>(pub Vec<P>)
where
    P: DerefMut,
    P::Target: Processor;

/// `audio` with `channels` channels: extra ones dropped, missing ones repeated from those there are.
fn fit(audio: Audio, channels: usize) -> Audio {
    if audio.channels == channels || audio.channels == 0 {
        return audio;
    }
    let each: Vec<Vec<f32>> = (0..channels)
        .map(|c| audio.channel(c % audio.channels).to_vec())
        .collect();
    Audio::from_channels(&each)
}

impl<P> Processor for Series<P>
where
    P: DerefMut,
    P::Target: Processor,
{
    fn name(&self) -> String {
        self.0.iter().map(|p| p.name()).collect::<Vec<_>>().join(" + ")
    }

    fn latency(&self) -> i64 {
        self.0.iter().map(|p| p.latency()).sum()
    }

    fn input_channels(&self) -> usize {
        self.0.first().map_or(2, |p| p.input_channels())
    }

    fn rate(&self) -> f64 {
        self.0.first().map_or(48000.0, |p| p.rate())
    }

    fn block(&self) -> usize {
        self.0.first().map_or(512, |p| p.block())
    }

    fn channels(&self) -> usize {
        self.0.first().map_or(2, |p| p.channels())
    }

    fn realtime(&self) -> bool {
        self.0.first().is_some_and(|p| p.realtime())
    }

    fn prepare(&mut self, rate: f64, block: usize, channels: usize, realtime: bool) -> Result<()> {
        self.0
            .iter_mut()
            .try_for_each(|p| p.prepare(rate, block, channels, realtime))
    }

    fn render(&mut self, input: &Audio, block: Option<usize>) -> Result<Audio> {
        let mut audio = input.clone();
        for p in &mut self.0 {
            let wanted = p.input_channels();
            audio = p.render(&fit(audio, wanted), block)?;
        }
        Ok(audio)
    }

    fn render_timed(&mut self, input: &Audio, block: Option<usize>) -> Result<(Audio, Vec<f64>)> {
        let mut audio = input.clone();
        let mut total: Vec<f64> = Vec::new();
        for p in &mut self.0 {
            let wanted = p.input_channels();
            let (out, times) = p.render_timed(&fit(audio, wanted), block)?;
            total.resize(total.len().max(times.len()), 0.0);
            total.iter_mut().zip(&times).for_each(|(t, x)| *t += x);
            audio = out;
        }
        Ok((audio, total))
    }

    fn reset(&mut self) -> Result<()> {
        self.0.iter_mut().try_for_each(|p| p.reset())
    }

    fn warm_up(&mut self) -> Result<Option<Duration>> {
        let mut longest = Duration::ZERO;
        for p in &mut self.0 {
            match p.warm_up()? {
                Some(took) => longest = longest.max(took),
                None => return Ok(None),
            }
        }
        Ok(Some(longest))
    }
}

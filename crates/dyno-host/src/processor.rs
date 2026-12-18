use std::ops::DerefMut;
use std::time::Duration;

use crate::{Audio, Error, Parameter, Plugin, Result};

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
    /// What a DAW does when its transport stops, which is all most do between playing: for a plugin, its reset and
    /// nothing more. [`Processor::reset`] prepares it again as well, which hides a reset that forgets to clear.
    fn stop(&mut self) -> Result<()> {
        self.reset()
    }
    /// See [`Plugin::warm_up`]; for plugins in a row, `None` if any of them stays silent.
    fn warm_up(&mut self) -> Result<Option<Duration>>;

    // What the behaviour checks need besides: one plugin's controls, its saved state and its host bypass. Plugins in
    // a row or an audio interface have none of them to give.
    fn parameters(&mut self) -> Result<Vec<Parameter>> {
        Err(not_one_plugin("its parameters"))
    }
    fn set_at(&mut self, _index: usize, _value: f32) -> Result<()> {
        Err(not_one_plugin("setting a parameter"))
    }
    fn state(&mut self) -> Result<String> {
        Err(not_one_plugin("its saved state"))
    }
    fn restore(&mut self, _state: &str) -> Result<()> {
        Err(not_one_plugin("restoring a saved state"))
    }
    fn render_bypassed(&mut self, _input: &Audio, _block: Option<usize>) -> Result<Audio> {
        Err(not_one_plugin("a host's bypass"))
    }
}

fn not_one_plugin(what: &str) -> Error {
    Error::Refused(format!(
        "{what} needs one plugin, not plugins in a row or an audio interface"
    ))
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

    fn stop(&mut self) -> Result<()> {
        Plugin::stop(self)
    }

    fn parameters(&mut self) -> Result<Vec<Parameter>> {
        Plugin::describe(self).map(|(_, parameters)| parameters)
    }

    fn set_at(&mut self, index: usize, value: f32) -> Result<()> {
        Plugin::set_value_at(self, index, value).map(|_| ())
    }

    fn state(&mut self) -> Result<String> {
        Plugin::state(self)
    }

    fn restore(&mut self, state: &str) -> Result<()> {
        Plugin::restore(self, state)
    }

    fn render_bypassed(&mut self, input: &Audio, block: Option<usize>) -> Result<Audio> {
        Plugin::render_bypassed(self, input, block)
    }
}

/// Plugins in a row, each in its own helper, the output of one the input of the next, as a chain in a DAW. Holds
/// whatever leads to each one: a box, or a lock's guard. Anything measurable can be in the row, an audio interface
/// included.
pub struct Series<P>(pub Vec<P>)
where
    P: DerefMut,
    P::Target: Processor;

impl<P> Series<P>
where
    P: DerefMut,
    P::Target: Processor,
{
    /// The one processor in a row of one, which is how a single plugin is loaded for measuring.
    fn only(&mut self, what: &str) -> Result<&mut P::Target> {
        match self.0.as_mut_slice() {
            [one] => Ok(&mut **one),
            _ => Err(not_one_plugin(what)),
        }
    }
}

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

    fn stop(&mut self) -> Result<()> {
        self.0.iter_mut().try_for_each(|p| p.stop())
    }

    fn parameters(&mut self) -> Result<Vec<Parameter>> {
        self.only("its parameters")?.parameters()
    }

    fn set_at(&mut self, index: usize, value: f32) -> Result<()> {
        self.only("setting a parameter")?.set_at(index, value)
    }

    fn state(&mut self) -> Result<String> {
        self.only("its saved state")?.state()
    }

    fn restore(&mut self, state: &str) -> Result<()> {
        self.only("restoring a saved state")?.restore(state)
    }

    fn render_bypassed(&mut self, input: &Audio, block: Option<usize>) -> Result<Audio> {
        let wanted = self.input_channels();
        self.only("a host's bypass")?
            .render_bypassed(&fit(input.clone(), wanted), block)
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

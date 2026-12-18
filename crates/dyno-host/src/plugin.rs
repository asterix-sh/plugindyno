use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Audio, Error, Helper, Result};

const LOAD_TIMEOUT: Duration = Duration::from_secs(60);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const WARM_UP_LIMIT: Duration = Duration::from_secs(5);

/// What a plugin says about itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Info {
    pub name: String,
    pub manufacturer: String,
    pub version: String,
    pub format: String,
    /// The bundle's path for a VST3, the component's identifier for an Audio Unit.
    pub id: String,
    pub category: String,
    pub inputs: Vec<Bus>,
    pub outputs: Vec<Bus>,
    /// The latency the plugin reports, in samples. Read it again after `prepare`: many report only then.
    pub latency: i64,
    /// Seconds of sound after the input stops; `None` when the plugin says it never stops (Auto-Tune does).
    pub tail: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bus {
    pub name: String,
    pub channels: usize,
    pub layout: String,
    pub enabled: bool,
    pub main: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Parameter {
    pub index: usize,
    /// The format's own id for the parameter (a number for VST3 and AU), when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub label: String,
    /// Normalised, 0 to 1.
    pub value: f32,
    pub text: String,
    pub default: f32,
    pub default_text: String,
    pub steps: i64,
    pub discrete: bool,
    pub boolean: bool,
    pub automatable: bool,
    /// The bypass the format gives the host (a VST3's bypass parameter), not one of the plugin's own controls.
    #[serde(default)]
    pub bypass: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetResult {
    pub index: usize,
    pub name: String,
    pub value: f32,
    pub text: String,
}

/// A plugin found installed, not loaded.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Listed {
    pub format: String,
    pub name: String,
    pub id: String,
}

/// The plugins installed where each format looks, read without loading any. `format` is "vst3" or "au", or
/// `None` for both.
pub fn list(helper: &Path, format: Option<&str>) -> Result<Vec<Listed>> {
    let mut helper = Helper::start(helper)?;
    let mut request = json!({ "cmd": "list" });
    if let Some(format) = format {
        request["format"] = json!(format);
    }
    let (answer, _) = helper.request(request, None, LOAD_TIMEOUT)?;
    parse(&answer["plugins"])
}

/// One plugin in its own helper process.
pub struct Plugin {
    helper: Helper,
    info: Info,
    rate: f64,
    block: usize,
    channels: usize,
    realtime: bool,
    timeout: Duration,
}

impl Plugin {
    /// Starts a helper and loads `plugin` into it: `vst3:Name`, `vst3:/path/To.vst3`, `/path/To.vst3`, `au:Name` or
    /// `au:aufx,Subt,Manu`.
    pub fn load(helper: &Path, plugin: &str, rate: f64, block: usize) -> Result<Self> {
        let mut helper = Helper::start(helper)?;
        let (answer, _) = helper.request(
            json!({ "cmd": "load", "plugin": plugin, "rate": rate, "block": block }),
            None,
            LOAD_TIMEOUT,
        )?;
        let info = parse(&answer)?;
        Ok(Self {
            helper,
            info,
            rate,
            block,
            channels: 2,
            realtime: false,
            timeout: COMMAND_TIMEOUT,
        })
    }

    pub fn info(&self) -> &Info {
        &self.info
    }

    /// The rate it was last prepared at, or loaded at before that; the block size likewise. A measurement that
    /// prepares it differently reads these to put it back.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    pub fn block(&self) -> usize {
        self.block
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn realtime(&self) -> bool {
        self.realtime
    }

    pub fn helper(&self) -> &Helper {
        &self.helper
    }

    /// How long a command may take before the plugin counts as hung (15 s unless set). A render may also take five
    /// times its own length.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    pub fn describe(&mut self) -> Result<(Info, Vec<Parameter>)> {
        let (answer, _) = self.helper.request(json!({ "cmd": "describe" }), None, self.timeout)?;
        let parameters = serde_json::from_value(answer["parameters"].clone())
            .map_err(|e| Error::Protocol(format!("parameters: {e}")))?;
        Ok((parse(&answer)?, parameters))
    }

    /// Sets a parameter, named by the format's id or its name, from the plugin's own text for a value ("4:1",
    /// "250 µs", "-6 dB"). A value it cannot take is refused, with the values it can when it has a list of them.
    pub fn set_text(&mut self, parameter: &str, text: &str) -> Result<SetResult> {
        self.set(json!({ "cmd": "set", "param": parameter, "text": text }))
    }

    /// Sets a parameter to a normalised value, 0 to 1.
    pub fn set_value(&mut self, parameter: &str, value: f32) -> Result<SetResult> {
        self.set(json!({ "cmd": "set", "param": parameter, "value": value }))
    }

    /// Sets the parameter at `index` (as [`Plugin::describe`] lists them) to a normalised value, 0 to 1.
    pub fn set_value_at(&mut self, index: usize, value: f32) -> Result<SetResult> {
        self.set(json!({ "cmd": "set", "param": index, "value": value }))
    }

    /// The plugin's own programs, its factory presets as a host lists them, and the index of the one chosen (`None`
    /// when it says none is, as after a user preset).
    pub fn programs(&mut self) -> Result<(Vec<String>, Option<usize>)> {
        let (answer, _) = self.helper.request(json!({ "cmd": "programs" }), None, self.timeout)?;
        let names = parse(&answer["programs"])?;
        let current = answer["current"].as_u64().map(|i| i as usize);
        Ok((names, current))
    }

    /// Chooses one of its programs by name, in any case. A name it does not have is refused, with the ones it has.
    /// Returns the index chosen.
    pub fn select_program(&mut self, name: &str) -> Result<usize> {
        let (answer, _) = self
            .helper
            .request(json!({ "cmd": "program", "name": name }), None, self.timeout)?;
        parse(&answer["index"])
    }

    /// The tempo the host reports to the plugin from now on, in beats a minute (120 unless set).
    pub fn set_tempo(&mut self, bpm: f64) -> Result<()> {
        self.helper
            .request(json!({ "cmd": "tempo", "bpm": bpm }), None, self.timeout)
            .map(|_| ())
    }

    fn set(&mut self, request: Value) -> Result<SetResult> {
        let (answer, _) = self.helper.request(request, None, self.timeout)?;
        parse(&answer)
    }

    /// Readies the plugin to render: main buses at `channels` (1 or 2), others off where it allows, and told it is
    /// bouncing offline unless `realtime`.
    pub fn prepare(&mut self, rate: f64, block: usize, channels: usize, realtime: bool) -> Result<&Info> {
        let (answer, _) = self.helper.request(
            json!({ "cmd": "prepare", "rate": rate, "block": block, "channels": channels, "realtime": realtime }),
            None,
            self.timeout,
        )?;
        self.info = parse(&answer)?;
        self.rate = rate;
        self.block = block;
        self.channels = channels;
        self.realtime = realtime;
        Ok(&self.info)
    }

    /// Puts `input` through the plugin in blocks of the prepared size, or of `block` if smaller.
    pub fn render(&mut self, input: &Audio, block: Option<usize>) -> Result<Audio> {
        self.render_with(input, block, false).map(|(audio, _)| audio)
    }

    /// Puts `input` through the plugin as a host's bypass does (`processBlockBypassed`): a plugin is expected to pass
    /// it untouched, as late as the latency it reports.
    pub fn render_bypassed(&mut self, input: &Audio, block: Option<usize>) -> Result<Audio> {
        let mut request = json!({ "cmd": "render", "bypassed": true });
        if let Some(block) = block {
            request["block"] = json!(block);
        }
        let real_time = Duration::from_secs_f64(input.frames as f64 / self.rate);
        let (_, audio) = self
            .helper
            .request(request, Some(input), self.timeout.max(real_time * 5))?;
        audio.ok_or_else(|| Error::Protocol("render answered without audio".into()))
    }

    /// The plugin's saved state, as a host keeps it in a project: opaque, in base64.
    pub fn state(&mut self) -> Result<String> {
        let (answer, _) = self.helper.request(json!({ "cmd": "state" }), None, self.timeout)?;
        parse(&answer["state"])
    }

    /// Gives back a state [`Plugin::state`] gave, as a host does when it opens a project.
    pub fn restore(&mut self, state: &str) -> Result<()> {
        self.helper
            .request(json!({ "cmd": "restore", "state": state }), None, self.timeout)
            .map(|_| ())
    }

    /// Renders as [`Plugin::render`] does, and gives how long the plugin took over each block, in microseconds.
    pub fn render_timed(&mut self, input: &Audio, block: Option<usize>) -> Result<(Audio, Vec<f64>)> {
        let (audio, answer) = self.render_with(input, block, true)?;
        let timings = parse(&answer["timings"])?;
        Ok((audio, timings))
    }

    fn render_with(&mut self, input: &Audio, block: Option<usize>, timings: bool) -> Result<(Audio, Value)> {
        let mut request = json!({ "cmd": "render" });
        if let Some(block) = block {
            request["block"] = json!(block);
        }
        if timings {
            request["timings"] = json!(true);
        }

        // Offline rendering is usually far faster than real time; five times real time is a hang.
        let real_time = Duration::from_secs_f64(input.frames as f64 / self.rate);
        let (answer, audio) = self
            .helper
            .request(request, Some(input), self.timeout.max(real_time * 5))?;
        if let Some(latency) = answer["latency"].as_i64() {
            self.info.latency = latency;
        }
        let audio = audio.ok_or_else(|| Error::Protocol("render answered without audio".into()))?;
        Ok((audio, answer))
    }

    /// Opens the plugin's own window, in its helper's process. Parameters moved there arrive as events.
    pub fn open_editor(&mut self) -> Result<()> {
        self.helper
            .request(json!({ "cmd": "open_editor" }), None, self.timeout)
            .map(|_| ())
    }

    pub fn close_editor(&mut self) -> Result<()> {
        self.helper
            .request(json!({ "cmd": "close_editor" }), None, self.timeout)
            .map(|_| ())
    }

    /// What the plugin does by itself from now on: see [`Helper::take_events`].
    pub fn take_events(&mut self) -> Option<std::sync::mpsc::Receiver<crate::Event>> {
        self.helper.take_events()
    }

    pub fn reset(&mut self) -> Result<()> {
        self.helper
            .request(json!({ "cmd": "reset" }), None, self.timeout)
            .map(|_| ())
    }

    /// What a DAW does when its transport stops: a VST3 has its processing turned off and on, which calls its reset
    /// and nothing more; an Audio Unit is reset. Unlike [`Plugin::reset`] it is not prepared again.
    pub fn stop(&mut self) -> Result<()> {
        self.helper
            .request(json!({ "cmd": "reset", "stop": true }), None, self.timeout)
            .map(|_| ())
    }

    /// Some plugins give silence for a while after preparing (UADx Audio Units wait for their engine, about a
    /// quarter of a second of wall-clock time, however fast they are fed). Probes with a quiet tone until sound
    /// comes back, then resets. Returns how long that took, or `None` if it stayed silent: a plugin that is not
    /// signed in, or one that only makes sound from MIDI.
    pub fn warm_up(&mut self) -> Result<Option<Duration>> {
        let channels = self.info.inputs.first().map_or(2, |b| b.channels.max(1));
        let probe = Audio::repeated(&dyno_signal::sine(1000.0, -20.0, self.block, self.rate), channels);
        let started = Instant::now();

        let result = loop {
            if self.render(&probe, None)?.peak() > 0.0 {
                break Some(started.elapsed());
            }
            if started.elapsed() > WARM_UP_LIMIT {
                break None;
            }
            thread::sleep(Duration::from_millis(25));
        };

        // Prepared again, not only reset: a reset is the plugin's to honour, and an Audio Unit's delay line (Apple's
        // AUSampleDelay) kept the warm-up tone through one, so the first samples of a measurement differed by block size.
        let (rate, block, channels, realtime) = (self.rate, self.block, self.channels, self.realtime);
        self.prepare(rate, block, channels, realtime)?;
        Ok(result)
    }
}

fn parse<T: for<'de> Deserialize<'de>>(answer: &Value) -> Result<T> {
    serde_json::from_value(answer.clone()).map_err(|e| Error::Protocol(format!("{e} in {answer}")))
}

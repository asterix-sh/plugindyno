//! Loads plugins through `dyno-host`, the C++ helper in this repository's `host/` folder, one helper process per
//! plugin. A plugin that crashes or hangs takes only its helper with it: the caller gets [`Error::Crashed`] or
//! [`Error::TimedOut`] and can carry on.

mod helper;
mod plugin;
mod processor;

pub use helper::{Helper, find_helper};
pub use plugin::{Bus, Info, Listed, Parameter, Plugin, SetResult, list};
pub use processor::{Processor, Series};

use std::time::Duration;

/// Audio as it crosses the pipe: planar 32-bit floats, one channel after another.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Audio {
    pub channels: usize,
    pub frames: usize,
    pub samples: Vec<f32>,
}

impl Audio {
    pub fn from_channels(channels: &[Vec<f32>]) -> Self {
        let frames = channels.first().map_or(0, Vec::len);
        assert!(channels.iter().all(|c| c.len() == frames), "channels differ in length");
        Self {
            channels: channels.len(),
            frames,
            samples: channels.concat(),
        }
    }

    /// The same signal on every channel.
    pub fn repeated(signal: &[f32], channels: usize) -> Self {
        Self {
            channels,
            frames: signal.len(),
            samples: signal.repeat(channels),
        }
    }

    pub fn channel(&self, index: usize) -> &[f32] {
        &self.samples[index * self.frames..(index + 1) * self.frames]
    }

    pub fn peak(&self) -> f32 {
        self.samples.iter().fold(0.0, |m, s| m.max(s.abs()))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not start the helper at {path}: {source}")]
    Spawn { path: String, source: std::io::Error },

    #[error("the plugin took the helper down during \"{command}\" ({status}){}", tail_note(.stderr_tail))]
    Crashed {
        command: String,
        status: String,
        stderr_tail: Vec<String>,
    },

    #[error("\"{command}\" did not answer within {:.1} s, so the helper was stopped", .after.as_secs_f64())]
    TimedOut { command: String, after: Duration },

    #[error("{0}")]
    Refused(String),

    #[error("the helper broke the protocol: {0}")]
    Protocol(String),
}

fn tail_note(tail: &[String]) -> String {
    match tail.last() {
        Some(line) => format!("; its last words: {line}"),
        None => String::new(),
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Something a plugin did by itself, not in answer to a command.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A parameter moved, in the plugin's own window or by the plugin: its index, normalised value and text.
    Parameter { index: usize, value: f32, text: String },
    /// The latency it reports changed, in samples.
    Latency(i64),
}

impl Event {
    fn from_line(line: &serde_json::Value) -> Option<Self> {
        match line["event"].as_str()? {
            "parameter" => Some(Event::Parameter {
                index: line["index"].as_u64()? as usize,
                value: line["value"].as_f64()? as f32,
                text: line["text"].as_str().unwrap_or_default().to_owned(),
            }),
            "latency" => Some(Event::Latency(line["latency"].as_i64()?)),
            _ => None,
        }
    }
}

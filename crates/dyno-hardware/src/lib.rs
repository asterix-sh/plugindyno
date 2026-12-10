//! An audio interface measured as a plugin is: each test signal played out of two of its outputs, through whatever
//! is patched between them and two of its inputs (a compressor, a preamp, a cable), and recorded as it comes back.
//! The round trip is measured once with noise and reported as the latency, so every measurement takes it off as it
//! would a plugin's. Playing and recording start apart by up to a buffer, differently every time, so each render
//! ends with a burst of the same noise, found again in what came back, and is moved to that round trip.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use dyno_host::{Audio, Error, Processor, Result};

/// Seconds of noise played to find the round trip, and the longest round trip looked for.
const CALIBRATION: f64 = 0.5;
const LONGEST_ROUND_TRIP: f64 = 0.5;
/// Seconds of noise after each render, to line it up by, and of silence before it, so what the render left ringing
/// has died down.
const MARKER: f64 = 0.1;
const MARKER_GAP: f64 = 0.25;

/// Something that plays and records at once.
pub trait Duplex: Send {
    fn name(&self) -> String;
    fn rate(&self) -> f64;
    /// Plays `audio`'s first two channels out and records two inputs from the moment playing starts, for as long as
    /// `audio` and `tail` frames more.
    fn play_record(&mut self, audio: &Audio, tail: usize) -> std::result::Result<Audio, String>;
}

/// A [`Duplex`] measured as a plugin.
pub struct Hardware<D: Duplex> {
    device: D,
    latency: i64,
    block: usize,
    marker: Vec<f32>,
}

impl<D: Duplex> Hardware<D> {
    /// Takes the device and finds its round trip. Fails when nothing comes back: the loop is not patched, or the
    /// level is too low to hear.
    pub fn new(mut device: D) -> std::result::Result<Self, String> {
        let rate = device.rate();
        let noise = dyno_signal::white_noise(-20.0, (CALIBRATION * rate) as usize, 7);
        let sent = Audio::repeated(&noise, 2);
        let tail = (LONGEST_ROUND_TRIP * rate) as usize;
        let back = device.play_record(&sent, tail)?;
        let lag = dyno_analysis::delay(&noise, back.channel(0), tail)
            .ok_or("nothing came back from the interface: is the loop patched, and its level up?")?;
        Ok(Self {
            device,
            latency: lag.round() as i64,
            block: 512,
            marker: dyno_signal::white_noise(-20.0, (MARKER * rate) as usize, 11),
        })
    }
}

impl<D: Duplex> Processor for Hardware<D> {
    fn name(&self) -> String {
        self.device.name()
    }

    fn latency(&self) -> i64 {
        self.latency
    }

    fn input_channels(&self) -> usize {
        2
    }

    fn rate(&self) -> f64 {
        self.device.rate()
    }

    fn block(&self) -> usize {
        self.block
    }

    fn channels(&self) -> usize {
        2
    }

    fn realtime(&self) -> bool {
        true
    }

    fn prepare(&mut self, rate: f64, block: usize, _channels: usize, _realtime: bool) -> Result<()> {
        if (rate - self.device.rate()).abs() > 0.5 {
            return Err(Error::Refused(format!(
                "the interface runs at {} Hz, not {rate}",
                self.device.rate()
            )));
        }
        self.block = block;
        Ok(())
    }

    fn render(&mut self, input: &Audio, _block: Option<usize>) -> Result<Audio> {
        let rate = self.device.rate();
        let marker_at = input.frames + (MARKER_GAP * rate) as usize;
        let tail = (LONGEST_ROUND_TRIP * rate) as usize;
        let sent: Vec<Vec<f32>> = (0..2)
            .map(|c| {
                let mut x = input.channel(c.min(input.channels - 1)).to_vec();
                x.resize(marker_at, 0.0);
                x.extend(&self.marker);
                x
            })
            .collect();
        let back = self
            .device
            .play_record(&Audio::from_channels(&sent), tail)
            .map_err(Error::Refused)?;
        let channels = back.channels.min(2);
        let found = dyno_analysis::delay(&self.marker, &back.channel(0)[marker_at.min(back.frames)..], tail)
            .ok_or_else(|| {
                Error::Refused("the noise played after the signal did not come back: is the loop still patched?".into())
            })?;
        // Moved so the round trip is the one calibrated, as the latency reported says.
        let shift = found.round() as i64 - self.latency;
        let take = |c: usize| -> Vec<f32> {
            let channel = back.channel(c.min(channels - 1));
            (0..input.frames as i64)
                .map(|n| {
                    usize::try_from(n + shift)
                        .ok()
                        .and_then(|i| channel.get(i))
                        .copied()
                        .unwrap_or(0.0)
                })
                .collect()
        };
        Ok(Audio::from_channels(&[take(0), take(1)]))
    }

    fn render_timed(&mut self, _: &Audio, _: Option<usize>) -> Result<(Audio, Vec<f64>)> {
        Err(Error::Refused(
            "an audio interface has no processing time of its own to measure".into(),
        ))
    }

    fn reset(&mut self) -> Result<()> {
        Ok(())
    }

    fn warm_up(&mut self) -> Result<Option<Duration>> {
        Ok(Some(Duration::ZERO))
    }
}

/// An audio interface on this machine that both plays and records.
#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceInfo {
    pub name: String,
    pub outputs: usize,
    pub inputs: usize,
    pub rate: f64,
}

/// The interfaces that can play and record, by name.
pub fn interfaces() -> Vec<InterfaceInfo> {
    let host = cpal::default_host();
    let Ok(devices) = host.devices() else { return vec![] };
    devices
        .filter_map(|d| {
            let name = d.description().ok()?.name().to_owned();
            let out = d.default_output_config().ok()?;
            let inp = d.default_input_config().ok()?;
            Some(InterfaceInfo {
                name,
                outputs: out.channels() as usize,
                inputs: inp.channels() as usize,
                rate: out.sample_rate() as f64,
            })
        })
        .collect()
}

/// One interface through cpal: two outputs played, two inputs recorded, both at the interface's own rate.
pub struct Interface {
    name: String,
    device: cpal::Device,
    outputs: [usize; 2],
    inputs: [usize; 2],
    rate: f64,
}

impl Interface {
    /// Opens the interface called `name`, playing out of `outputs` and recording `inputs` (counted from 0).
    pub fn open(name: &str, outputs: [usize; 2], inputs: [usize; 2]) -> std::result::Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .devices()
            .map_err(|e| e.to_string())?
            .find(|d| d.description().is_ok_and(|desc| desc.name() == name))
            .ok_or_else(|| format!("no audio interface called {name}"))?;
        let out = device
            .default_output_config()
            .map_err(|e| format!("{name} cannot play: {e}"))?;
        let inp = device
            .default_input_config()
            .map_err(|e| format!("{name} cannot record: {e}"))?;
        if out.sample_rate() != inp.sample_rate() {
            return Err(format!(
                "{name} plays at {} Hz and records at {} Hz",
                out.sample_rate(),
                inp.sample_rate()
            ));
        }
        // An interface with one channel uses it for both sides.
        let fit = |pair: [usize; 2], has: u16| pair.map(|c| if has == 1 { 0 } else { c });
        let (outputs, inputs) = (fit(outputs, out.channels()), fit(inputs, inp.channels()));
        for (what, chosen, has) in [("output", outputs, out.channels()), ("input", inputs, inp.channels())] {
            if chosen.iter().any(|&c| c >= has as usize) {
                return Err(format!("{name} has {has} {what}s, counted from 0"));
            }
        }
        Ok(Self {
            name: name.to_owned(),
            device,
            outputs,
            inputs,
            rate: out.sample_rate() as f64,
        })
    }
}

impl Duplex for Interface {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn rate(&self) -> f64 {
        self.rate
    }

    fn play_record(&mut self, audio: &Audio, tail: usize) -> std::result::Result<Audio, String> {
        let out_config = self.device.default_output_config().map_err(|e| e.to_string())?;
        let in_config = self.device.default_input_config().map_err(|e| e.to_string())?;
        if out_config.sample_format() != cpal::SampleFormat::F32 || in_config.sample_format() != cpal::SampleFormat::F32
        {
            return Err("the interface does not take 32-bit float samples".into());
        }
        let (out_channels, in_channels) = (out_config.channels() as usize, in_config.channels() as usize);
        let frames = audio.frames;
        let total = frames + tail;
        let left = audio.channel(0).to_vec();
        let right = audio.channel(1.min(audio.channels - 1)).to_vec();
        let (outputs, inputs) = (self.outputs, self.inputs);

        let started = Arc::new(AtomicBool::new(false));
        let recorded = Arc::new(Mutex::new((Vec::with_capacity(total), Vec::with_capacity(total))));
        let failed = Arc::new(Mutex::new(None::<String>));

        let playing = Arc::clone(&started);
        let mut position = 0;
        let output = self
            .device
            .build_output_stream(
                out_config.config(),
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    playing.store(true, Ordering::Release);
                    for frame in data.chunks_mut(out_channels) {
                        frame.fill(0.0);
                        if position < frames {
                            frame[outputs[0]] = left[position];
                            frame[outputs[1]] = right[position];
                        }
                        position += 1;
                    }
                },
                {
                    let failed = Arc::clone(&failed);
                    move |e| *failed.lock().unwrap() = Some(e.to_string())
                },
                None,
            )
            .map_err(|e| e.to_string())?;

        let listening = Arc::clone(&started);
        let into = Arc::clone(&recorded);
        let input = self
            .device
            .build_input_stream(
                in_config.config(),
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    if !listening.load(Ordering::Acquire) {
                        return;
                    }
                    let mut store = into.lock().unwrap();
                    for frame in data.chunks(in_channels) {
                        if store.0.len() < total {
                            store.0.push(frame[inputs[0]]);
                            store.1.push(frame[inputs[1]]);
                        }
                    }
                },
                {
                    let failed = Arc::clone(&failed);
                    move |e| *failed.lock().unwrap() = Some(e.to_string())
                },
                None,
            )
            .map_err(|e| e.to_string())?;

        input.play().map_err(|e| e.to_string())?;
        output.play().map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs_f64(total as f64 / self.rate + 2.0);
        while recorded.lock().unwrap().0.len() < total {
            if let Some(e) = failed.lock().unwrap().take() {
                return Err(e);
            }
            if Instant::now() > deadline {
                return Err("the interface stopped recording".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        drop((output, input));

        let (l, r) = std::mem::take(&mut *recorded.lock().unwrap());
        Ok(Audio::from_channels(&[l, r]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A patch of known delay and gain, standing in for an interface with something in its loop. Each run after
    /// the first starts recording `jitter` later than the one before, as separate input and output callbacks do.
    struct Loop {
        delay: usize,
        gain: f32,
        jitter: usize,
        runs: usize,
    }

    fn patch(delay: usize, gain: f32) -> Loop {
        Loop {
            delay,
            gain,
            jitter: 0,
            runs: 0,
        }
    }

    impl Duplex for Loop {
        fn name(&self) -> String {
            "Loop".into()
        }

        fn rate(&self) -> f64 {
            48000.0
        }

        fn play_record(&mut self, audio: &Audio, tail: usize) -> std::result::Result<Audio, String> {
            let delay = self.delay + self.jitter * self.runs;
            self.runs += 1;
            let back = |c: usize| -> Vec<f32> {
                (0..audio.frames + tail)
                    .map(|n| {
                        n.checked_sub(delay)
                            .and_then(|i| audio.channel(c).get(i))
                            .map_or(0.0, |x| x * self.gain)
                    })
                    .collect()
            };
            Ok(Audio::from_channels(&[back(0), back(1.min(audio.channels - 1))]))
        }
    }

    #[test]
    fn the_round_trip_is_found_and_reported_as_latency() {
        let hardware = Hardware::new(patch(317, 0.5)).unwrap();
        assert_eq!(hardware.latency(), 317);
    }

    #[test]
    fn an_unpatched_loop_says_so() {
        match Hardware::new(patch(0, 0.0)) {
            Err(e) => assert!(e.contains("nothing came back"), "{e}"),
            Ok(_) => panic!("silence is not a loop"),
        }
    }

    #[test]
    fn a_measurement_through_the_loop_reads_the_patch() {
        let mut hardware = Hardware::new(patch(100, 0.5)).unwrap();
        let tone = dyno_signal::sine(1000.0, -6.0, 4800, 48000.0);
        let mut padded = tone.clone();
        padded.resize(tone.len() + 100, 0.0);
        let out = hardware.render(&Audio::repeated(&padded, 2), None).unwrap();
        for (o, i) in out.channel(0)[100..].iter().zip(&tone) {
            assert!((o - i * 0.5).abs() < 1e-6);
        }
    }

    #[test]
    fn every_render_is_lined_up_however_late_recording_starts() {
        let mut hardware = Hardware::new(Loop {
            jitter: 37,
            ..patch(100, 0.5)
        })
        .unwrap();
        assert_eq!(hardware.latency(), 100);
        let tone = dyno_signal::sine(1000.0, -6.0, 4800, 48000.0);
        let mut padded = tone.clone();
        padded.resize(tone.len() + 100, 0.0);
        for run in 1..4 {
            let out = hardware.render(&Audio::repeated(&padded, 2), None).unwrap();
            assert_eq!(out.frames, padded.len());
            for (o, i) in out.channel(0)[100..].iter().zip(&tone) {
                assert!((o - i * 0.5).abs() < 1e-6, "run {run}: {o} is not {}", i * 0.5);
            }
        }
    }

    #[test]
    fn interfaces_can_be_listed() {
        // Whatever this machine has; the call itself must not fail or hang.
        let _ = interfaces();
    }
}

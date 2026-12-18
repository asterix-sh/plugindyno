use dyno_analysis::{
    Limit, Limits, Metric, Verdict, difference_db, largest_difference_dbfs, largest_level_difference, largest_step,
    level_db, pinned_percent, rms,
};
use dyno_host::{Audio, Error, Parameter, Processor};
use dyno_signal::{full_scale_noise, sine, white_noise};
use serde::{Deserialize, Serialize};

use crate::{Finding, Measured, Request};

/// How a plugin behaves as a host drives it, beyond what it does to steady sound: the faults reviews of real plugins
/// keep finding. Each check is one judged number, and every parameter the plugin has is driven, read from the plugin
/// itself, so a parameter added later is covered with nothing written.
///
/// - `first_sample`: settings saved in a project apply from the first sample, not gliding in from their defaults.
/// - `reset`: after a host stops (what a DAW's stop does: the plugin's reset), nothing from before is heard. (Settings
///   changed while stopped reach a VST3 only with the next block, so a glide there is right, and not checked.)
/// - `press`: a switch that acts on its press (a freeze, a capture), saved on, does nothing until pressed again.
/// - `jumps`: each parameter thrown from end to end mid-sound makes no step far beyond the sound's own.
/// - `corners`: full-scale noise at each parameter's ends stays finite and is not flattened against a ceiling.
/// - `rates`: the same sound at 44.1 and 192 kHz has the same level over time (nothing counted in samples).
/// - `bypass`: the host's bypass passes the sound untouched, as late as the latency the plugin reports.
/// - `blocks`: with the same automation at the same samples, the block size a host uses changes nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Behaviour {
    /// Which checks to run; all of them unless set.
    pub checks: Vec<Check>,
    /// Parameters, by name or id, that act on their press (from off to on) rather than on being on.
    pub presses: Vec<String>,
    /// Parameters left out of some checks, each with the reason, which the findings say.
    pub skip: Vec<Skip>,
    /// The plugin clips on purpose (a clipper, a hard saturator), so full scale flattened is its sound.
    pub clips: bool,
    /// Seconds of sound in each render.
    pub seconds: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    FirstSample,
    Reset,
    Press,
    Jumps,
    Corners,
    Rates,
    Bypass,
    Blocks,
}

const ALL: [Check; 8] = [
    Check::FirstSample,
    Check::Reset,
    Check::Press,
    Check::Jumps,
    Check::Corners,
    Check::Rates,
    Check::Bypass,
    Check::Blocks,
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skip {
    pub parameter: String,
    /// The checks it is left out of; all of them if empty.
    #[serde(default)]
    pub checks: Vec<Check>,
    pub why: String,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            checks: ALL.to_vec(),
            presses: vec![],
            skip: vec![],
            clips: false,
            seconds: 1.0,
        }
    }
}

impl Behaviour {
    pub fn check(&self) -> Result<(), String> {
        if !(self.seconds.is_finite() && self.seconds >= 0.5) {
            return Err(format!("seconds must be at least 0.5, not {}", self.seconds));
        }
        Ok(())
    }
}

/// The limits held when a spec sets none.
pub fn default_behaviour_limits() -> Limits {
    [
        (
            "first_sample.difference_db",
            1.0,
            "a default: settings in a saved project are heard from the first sample",
        ),
        (
            "reset.leak_db",
            1.0,
            "a default: after a stop nothing from before it is heard (dB above the plugin's own sound in silence)",
        ),
        (
            "press.difference_db",
            1.0,
            "a default: a press saved on does nothing until it is pressed again",
        ),
        (
            "jumps.step_ratio",
            3.0,
            "a default: a parameter thrown end to end steps no more than three times the sound's own largest step",
        ),
        (
            "corners.nonfinite",
            0.0,
            "a default: no setting gives infinities or not-a-numbers",
        ),
        (
            "corners.pinned_percent",
            1.0,
            "a default: full-scale noise is not flattened against a ceiling (noise left whole has about 0.01 % there)",
        ),
        (
            "rates.difference_db",
            1.5,
            "a default: the same sound at 44.1 and 192 kHz has the same level over time",
        ),
        (
            "bypass.difference_db",
            -60.0,
            "a default: the host's bypass passes the input untouched, as late as the latency reported",
        ),
        (
            "blocks.difference_dbfs",
            -120.0,
            "a default: the block size a host uses must not change the output",
        ),
        (
            "blocks.level_difference_db",
            1.0,
            "a default: for a plugin with randomness of its own, block size must not change its level over time",
        ),
    ]
    .into_iter()
    .map(|(id, max, why)| (id.to_owned(), Limit::max(max, why)))
    .collect()
}

/// Levels are compared in windows of this many seconds.
const WINDOW: f64 = 0.02;
/// The first-sample and reset checks compare this many windows from the start.
const FIRST_WINDOWS: usize = 10;
/// A parameter is thrown from end to end this often, in seconds.
const JUMP_EVERY: f64 = 0.05;
/// The noise most checks play, in dBFS RMS.
const NOISE_DB: f64 = -18.0;
/// The two rates compared.
const RATES: [f64; 2] = [44100.0, 192000.0];
/// The block sizes compared with automation (the helper's largest is the size prepared).
const BLOCKS: [usize; 4] = [512, 1, 17, 64];
/// A plugin whose output differs between two renders of the same thing by more than this has randomness of its own.
const RANDOM_DBFS: f64 = -120.0;

/// The plugin's controls as the checks drive them: the host's bypass left out.
struct Controls {
    all: Vec<Parameter>,
    presses: Vec<usize>,
    initial: String,
    rate: f64,
    block: usize,
    channels: usize,
    notes: Vec<String>,
}

impl Controls {
    fn read(plugin: &mut dyn Processor, settings: &Behaviour) -> Result<Self, Error> {
        let all: Vec<Parameter> = plugin
            .parameters()?
            .into_iter()
            .filter(|p| !p.bypass && p.automatable)
            .collect();
        let mut notes = Vec::new();
        let mut presses = Vec::new();
        for name in &settings.presses {
            match all.iter().find(|p| named(p, name)) {
                Some(p) => presses.push(p.index),
                None => {
                    return Err(Error::Refused(format!(
                        "presses names {name}, which the plugin has no parameter called"
                    )));
                }
            }
        }
        for skip in &settings.skip {
            if !all.iter().any(|p| named(p, &skip.parameter)) {
                return Err(Error::Refused(format!(
                    "skip names {}, which the plugin has no parameter called",
                    skip.parameter
                )));
            }
            let checks = if skip.checks.is_empty() {
                "every check".to_owned()
            } else {
                skip.checks
                    .iter()
                    .map(|c| format!("{c:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            notes.push(format!("{} is left out of {checks}: {}.", skip.parameter, skip.why));
        }
        let unlisted: Vec<&str> = all
            .iter()
            // A hosted VST3 says it has two steps rather than that it is a switch.
            .filter(|p| (p.boolean || (p.discrete && p.steps == 2)) && !presses.contains(&p.index))
            .map(|p| p.name.as_str())
            .collect();
        if settings.checks.contains(&Check::Press) && presses.is_empty() && !unlisted.is_empty() {
            notes.push(format!(
                "No switch is listed as acting on its press, so none was checked for it (switches: {}; list any that \
                 act on their press in presses).",
                unlisted.join(", ")
            ));
        }
        Ok(Self {
            all,
            presses,
            initial: plugin.state()?,
            rate: plugin.rate(),
            block: plugin.block(),
            channels: plugin.channels(),
            notes,
        })
    }

    /// The parameters a check drives: not the presses (but for jumps), nor any left out of it.
    fn driven<'a>(&'a self, settings: &'a Behaviour, check: Check) -> impl Iterator<Item = &'a Parameter> + 'a {
        self.all.iter().filter(move |p| {
            (check == Check::Jumps || !self.presses.contains(&p.index))
                && !settings
                    .skip
                    .iter()
                    .any(|s| named(p, &s.parameter) && (s.checks.is_empty() || s.checks.contains(&check)))
        })
    }

    /// The plugin as it was loaded, its state given back, prepared at `rate` and `block` and fed nothing yet.
    fn fresh(&self, plugin: &mut dyn Processor, rate: f64, block: usize) -> Result<(), Error> {
        plugin.restore(&self.initial)?;
        plugin.prepare(rate, block, self.channels, false)
    }

    /// As [`Controls::fresh`], with `values` set first and saved, as a project saved at those settings is opened.
    fn opened(&self, plugin: &mut dyn Processor, values: &[(usize, f32)], rate: f64) -> Result<(), Error> {
        plugin.restore(&self.initial)?;
        set(plugin, values)?;
        // A VST3 is handed a change of a parameter with its next block, so its saved state has the change only after
        // one. What that block plays is cleared again when it is prepared.
        render(plugin, &[0.0; 64], self.channels, None)?;
        let saved = plugin.state()?;
        plugin.restore(&saved)?;
        plugin.prepare(rate, self.block, self.channels, false)
    }
}

fn named(p: &Parameter, name: &str) -> bool {
    p.name.eq_ignore_ascii_case(name) || p.id.as_deref() == Some(name)
}

fn set(plugin: &mut dyn Processor, values: &[(usize, f32)]) -> Result<(), Error> {
    values
        .iter()
        .try_for_each(|&(index, value)| plugin.set_at(index, value))
}

/// Each driven parameter at the end farthest from its default.
fn away(parameters: &[&Parameter]) -> Vec<(usize, f32)> {
    parameters
        .iter()
        .map(|p| (p.index, if p.default < 0.5 { 1.0 } else { 0.0 }))
        .collect()
}

fn mono(audio: &Audio) -> Vec<f32> {
    audio.channel(0).to_vec()
}

fn frames(seconds: f64, rate: f64) -> usize {
    (seconds * rate).round() as usize
}

fn latency(plugin: &dyn Processor) -> usize {
    plugin.latency().max(0) as usize
}

fn render(
    plugin: &mut dyn Processor,
    signal: &[f32],
    channels: usize,
    block: Option<usize>,
) -> Result<Vec<f32>, Error> {
    Ok(mono(&plugin.render(&Audio::repeated(signal, channels), block)?))
}

fn name_of(controls: &Controls, index: usize) -> String {
    controls
        .all
        .iter()
        .find(|p| p.index == index)
        .map_or_else(|| format!("#{index}"), |p| p.name.clone())
}

pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    settings: &Behaviour,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    let defaults = default_behaviour_limits();
    let limit = |id: &str| limits.get(id).or_else(|| defaults.get(id));
    let controls = Controls::read(plugin, settings)?;
    let mut metrics = Vec::new();
    let mut notes = controls.notes.clone();
    let window = frames(WINDOW, rate).max(1);
    let length = frames(settings.seconds, rate);
    let channels = controls.channels;
    let noise = white_noise(NOISE_DB, length, 1);

    // The reference the first check is held to: a plugin prepared, given the settings, and let settle in
    // silence before the sound starts, so any glide is over and nothing has been heard.
    let settled = |plugin: &mut dyn Processor, values: &[(usize, f32)]| -> Result<Vec<f32>, Error> {
        controls.fresh(plugin, rate, controls.block)?;
        set(plugin, values)?;
        render(plugin, &vec![0.0; frames(2.0, rate)], channels, None)?;
        render(plugin, &noise, channels, None)
    };
    let first_parameters: Vec<&Parameter> = controls.driven(settings, Check::FirstSample).collect();
    let targets = away(&first_parameters);

    // First, before anything else has been played through it.
    if settings.checks.contains(&Check::FirstSample) && !targets.is_empty() {
        controls.opened(plugin, &targets, rate)?;
        let heard = render(plugin, &noise, channels, None)?;
        let reference = settled(plugin, &targets)?;
        let start = latency(plugin);
        let (difference, at) = largest_level_difference(
            &heard[..(start + window * FIRST_WINDOWS).min(heard.len())],
            &reference,
            start,
            window,
        );
        metrics.push(
            Metric::new(
                "first_sample.difference_db",
                "Settings from the first sample",
                difference,
                "dB",
                "How far the level of the first 200 ms of a project saved with every parameter away from its default \
                 strays from the same settings once settled: a setting gliding in from its default reads here",
            )
            .at(at as f64 * WINDOW)
            .judged(limit("first_sample.difference_db")),
        );
    }

    if settings.checks.contains(&Check::Reset) {
        // What it plays for silence of its own (hiss, a model's noise), so only more than that counts as left over.
        controls.fresh(plugin, rate, controls.block)?;
        let silence = vec![0.0; length];
        let own = level_db(rms(&render(plugin, &silence, channels, None)?[latency(plugin)..]));
        render(plugin, &white_noise(-6.0, length / 2, 2), channels, None)?;
        plugin.stop()?;
        let after = render(plugin, &silence, channels, None)?;
        let leak = level_db(rms(&after[latency(plugin)..]));
        metrics.push(
            Metric::new(
                "reset.leak_db",
                "Sound left after a stop",
                leak.max(-120.0) - own.max(-120.0),
                "dB",
                "The level of what comes out of silence after loud noise and a stop, above what the plugin plays for \
                 silence of its own: sound from before the stop, still heard",
            )
            .judged(limit("reset.leak_db")),
        );
    }

    if settings.checks.contains(&Check::Press) && !controls.presses.is_empty() {
        let input: Vec<f32> = sine(220.0, -12.0, length, rate)
            .iter()
            .zip(&noise)
            .map(|(a, b)| a + b)
            .collect();
        let mut worst: Option<(f64, usize)> = None;
        for &index in &controls.presses {
            controls.opened(plugin, &[(index, 0.0)], rate)?;
            let off = render(plugin, &input, channels, None)?;
            controls.opened(plugin, &[(index, 1.0)], rate)?;
            let on = render(plugin, &input, channels, None)?;
            let (difference, _) = largest_level_difference(&on, &off, latency(plugin), window);
            if worst.is_none_or(|(d, _)| difference > d) {
                worst = Some((difference, index));
            }
        }
        let (difference, index) = worst.expect("one press at least");
        metrics.push(
            Metric::new(
                "press.difference_db",
                "A press saved on",
                difference,
                "dB",
                &format!(
                    "How far the sound with a press saved on strays from it saved off, window by window, before \
                     anyone presses it; worst: {}",
                    name_of(&controls, index)
                ),
            )
            .judged(limit("press.difference_db")),
        );
    }

    if settings.checks.contains(&Check::Jumps) {
        let tone = sine(220.0, -6.0, frames(0.3 + 20.0 * JUMP_EVERY, rate), rate);
        let settle = frames(0.3, rate);
        let every = frames(JUMP_EVERY, rate);
        let mut worst: Option<(f64, usize)> = None;
        for p in controls.driven(settings, Check::Jumps) {
            // The sound's own largest step at either end, held, against the largest while thrown between them.
            let mut own = 0.0f64;
            for end in [0.0, 1.0] {
                controls.fresh(plugin, rate, controls.block)?;
                plugin.set_at(p.index, end)?;
                let held = render(plugin, &tone, channels, None)?;
                own = own.max(largest_step(&held[settle..]));
            }
            controls.fresh(plugin, rate, controls.block)?;
            let mut thrown = render(plugin, &tone[..settle], channels, None)?;
            for (k, part) in tone[settle..].chunks(every).enumerate() {
                plugin.set_at(p.index, if k % 2 == 0 { 1.0 } else { 0.0 })?;
                thrown.extend(render(plugin, part, channels, None)?);
            }
            let step = largest_step(&thrown[settle..]);
            let ratio = if own > 1e-9 {
                step / own
            } else if step > 1e-6 {
                f64::INFINITY
            } else {
                1.0
            };
            if worst.is_none_or(|(r, _)| ratio > r) {
                worst = Some((ratio, p.index));
            }
        }
        if let Some((ratio, index)) = worst {
            metrics.push(
                Metric::new(
                    "jumps.step_ratio",
                    "Parameters thrown about",
                    ratio,
                    "x",
                    &format!(
                        "The largest step from one sample to the next while a parameter is thrown from end to end every \
                         50 ms over a tone, against the largest with it held at either end; worst: {}",
                        name_of(&controls, index)
                    ),
                )
                .judged(limit("jumps.step_ratio")),
            );
        }
    }

    if settings.checks.contains(&Check::Corners) {
        let loud = full_scale_noise(length, 4);
        let driven: Vec<&Parameter> = controls.driven(settings, Check::Corners).collect();
        let mut corners: Vec<(String, Vec<(usize, f32)>)> = vec![
            (
                "every parameter at its bottom".into(),
                driven.iter().map(|p| (p.index, 0.0)).collect(),
            ),
            (
                "every parameter at its top".into(),
                driven.iter().map(|p| (p.index, 1.0)).collect(),
            ),
        ];
        for p in &driven {
            corners.push((format!("{} at its bottom", p.name), vec![(p.index, 0.0)]));
            corners.push((format!("{} at its top", p.name), vec![(p.index, 1.0)]));
        }
        let (mut nonfinite, mut pinned, mut peak) =
            (0usize, (0.0f64, String::new()), (f64::NEG_INFINITY, String::new()));
        for (what, values) in &corners {
            controls.fresh(plugin, rate, controls.block)?;
            set(plugin, values)?;
            let out = render(plugin, &loud, channels, None)?;
            let out = &out[latency(plugin).min(out.len())..];
            if out.iter().any(|s| !s.is_finite()) {
                nonfinite += 1;
                continue;
            }
            let share = pinned_percent(out, 0.1);
            if share > pinned.0 {
                pinned = (share, what.clone());
            }
            let top = level_db(out.iter().fold(0f32, |m, s| m.max(s.abs())) as f64);
            if top > peak.0 {
                peak = (top, what.clone());
            }
        }
        metrics.push(
            Metric::new(
                "corners.nonfinite",
                "Settings that break",
                nonfinite as f64,
                "settings",
                "How many of the corners (each parameter at either end, then all at their bottoms and tops) give \
                 infinities or not-a-numbers for full-scale noise",
            )
            .judged(limit("corners.nonfinite")),
        );
        let pinned_limit = if settings.clips {
            None
        } else {
            limit("corners.pinned_percent")
        };
        metrics.push(
            Metric::new(
                "corners.pinned_percent",
                "Full scale flattened",
                pinned.0,
                "%",
                &format!(
                    "The share of full-scale noise coming out within 0.1 dB of its own peak, at the corner where it is \
                     most{}: a ceiling the sound is flattened against reads here; worst: {}",
                    if settings.clips {
                        " (this plugin clips on purpose, so it is not judged)"
                    } else {
                        ""
                    },
                    pinned.1
                ),
            )
            .judged(pinned_limit),
        );
        metrics.push(Metric::new(
            "corners.peak_dbfs",
            "Loudest corner",
            peak.0,
            "dBFS",
            &format!("The largest sample out for full-scale noise, at {}", peak.1),
        ));
    }

    if settings.checks.contains(&Check::Rates) {
        let driven: Vec<&Parameter> = controls.driven(settings, Check::Rates).collect();
        let mut settings_list: Vec<(String, Vec<(usize, f32)>)> = vec![("its defaults".into(), vec![])];
        for p in &driven {
            settings_list.push((format!("{} at its bottom", p.name), vec![(p.index, 0.0)]));
            settings_list.push((format!("{} at its top", p.name), vec![(p.index, 1.0)]));
        }
        let mut worst = (0.0f64, String::new());
        for (what, values) in &settings_list {
            let mut levels = Vec::new();
            for rate in RATES {
                controls.fresh(plugin, rate, controls.block)?;
                set(plugin, values)?;
                let out = render(plugin, &bursts(rate, settings.seconds.max(1.0) * 2.0), channels, None)?;
                levels.push((out, latency(plugin), frames(WINDOW * 1.5, rate)));
            }
            let a = dyno_analysis::window_levels(&levels[0].0, levels[0].1, levels[0].2);
            let b = dyno_analysis::window_levels(&levels[1].0, levels[1].1, levels[1].2);
            let difference = a
                .iter()
                .zip(&b)
                .filter(|(x, y)| **x > -80.0 || **y > -80.0)
                .map(|(x, y)| (x.max(-80.0) - y.max(-80.0)).abs())
                .fold(0.0, f64::max);
            if difference > worst.0 || worst.1.is_empty() {
                worst = (difference, what.clone());
            }
        }
        controls.fresh(plugin, controls.rate, controls.block)?;
        metrics.push(
            Metric::new(
                "rates.difference_db",
                "44.1 against 192 kHz",
                worst.0,
                "dB",
                &format!(
                    "How far the level over time of the same decaying noise bursts strays between 44.1 and 192 kHz, in \
                     30 ms windows, at the defaults and each parameter's ends: a time counted in samples reads here; \
                     worst: {}",
                    worst.1
                ),
            )
            .judged(limit("rates.difference_db")),
        );
    }

    if settings.checks.contains(&Check::Bypass) {
        controls.fresh(plugin, rate, controls.block)?;
        let delay = latency(plugin);
        let out = mono(&plugin.render_bypassed(&Audio::repeated(&noise, channels), None)?);
        let mut expected = vec![0.0f32; delay.min(noise.len())];
        expected.extend_from_slice(&noise[..noise.len() - expected.len()]);
        metrics.push(
            Metric::new(
                "bypass.difference_db",
                "The host's bypass",
                difference_db(&out, &expected),
                "dB",
                &format!(
                    "What the host's bypass gives, less the input {delay} samples late (the latency reported), \
                     against the input: a bypass not delayed as the plugin is, or not untouched, reads here"
                ),
            )
            .judged(limit("bypass.difference_db")),
        );
    }

    if settings.checks.contains(&Check::Blocks) {
        let driven: Vec<&Parameter> = controls.driven(settings, Check::Blocks).collect();
        let largest = controls.block.max(BLOCKS[0]);
        let part = frames(0.1, rate);
        // The same automation each time: at the start of every part one parameter moves to a new place.
        let run = |plugin: &mut dyn Processor, sizes: &[usize]| -> Result<Vec<f32>, Error> {
            controls.fresh(plugin, rate, largest)?;
            let mut out = Vec::with_capacity(noise.len());
            for (k, piece) in noise.chunks(part).enumerate() {
                if !driven.is_empty() {
                    let p = driven[k % driven.len()];
                    plugin.set_at(p.index, ((k * 37 % 11) as f32) / 10.0)?;
                }
                out.extend(render(plugin, piece, channels, Some(sizes[k % sizes.len()]))?);
            }
            Ok(out)
        };
        let reference = run(plugin, &[BLOCKS[0]])?;
        let repeat = largest_difference_dbfs(&run(plugin, &[BLOCKS[0]])?, &reference);
        let mut tried: Vec<Vec<usize>> = BLOCKS[1..].iter().map(|&b| vec![b]).collect();
        tried.push(BLOCKS.to_vec());
        let random = repeat > RANDOM_DBFS;
        let mut worst = (f64::NEG_INFINITY, String::new());
        for sizes in &tried {
            let out = run(plugin, sizes)?;
            let difference = if random {
                largest_level_difference(&out, &reference, 0, window).0
            } else {
                largest_difference_dbfs(&out, &reference)
            };
            if difference > worst.0 {
                let what = if sizes.len() == 1 {
                    format!("blocks of {}", sizes[0])
                } else {
                    "mixed block sizes".into()
                };
                worst = (difference, what);
            }
        }
        controls.fresh(plugin, controls.rate, controls.block)?;
        let about = format!(
            "How far the output with blocks of 1, 17, 64 and mixed sizes strays from blocks of {}, with the same \
             parameter moves at the same samples; worst: {}",
            BLOCKS[0], worst.1
        );
        metrics.push(if random {
            notes.push(format!(
                "Two renders of the same thing differ by {repeat:.0} dBFS, so the plugin has randomness of its own and \
                 block sizes were compared by level over time."
            ));
            Metric::new("blocks.level_difference_db", "Block sizes", worst.0, "dB", &about)
                .judged(limit("blocks.level_difference_db"))
        } else {
            Metric::new("blocks.difference_dbfs", "Block sizes", worst.0, "dBFS", &about)
                .judged(limit("blocks.difference_dbfs"))
        });
    }

    controls.fresh(plugin, controls.rate, controls.block)?;
    let mut measured = Measured::new(name, request, rate, metrics, vec![]);
    measured.findings.extend(notes.into_iter().map(|text| Finding {
        verdict: Verdict::Info,
        text,
        metric: None,
        figure: None,
        at: None,
    }));
    Ok(measured)
}

/// Bursts that die away, a quarter of a second each with half a second between their starts, of 24 tones from 100 Hz
/// to 16 kHz: broad enough that any filter or time counted in samples moves their level, and the same sound at any
/// rate (white noise is not: at 192 kHz most of its power is above hearing).
fn bursts(rate: f64, seconds: f64) -> Vec<f32> {
    let tones: Vec<(f64, f64)> = (0..24)
        .map(|k| (100.0 * 160f64.powf(k as f64 / 23.0), k as f64 * 2.399))
        .collect();
    let gain = dyno_signal::db_to_gain(-12.0) * (2.0 / tones.len() as f64).sqrt();
    (0..frames(seconds, rate))
        .map(|i| {
            let t = i as f64 / rate;
            let since = t % 0.5;
            if since >= 0.25 {
                return 0.0;
            }
            let sum: f64 = tones
                .iter()
                .map(|(f, phase)| (std::f64::consts::TAU * f * t + phase).sin())
                .sum();
            (sum * gain * (-since / 0.06).exp()) as f32
        })
        .collect()
}

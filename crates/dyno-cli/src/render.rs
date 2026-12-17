//! `dyno render`: a sound file put through a plugin, as a DAW bounces it offline.

use std::collections::hash_map::RandomState;
use std::fs::OpenOptions;
use std::hash::{BuildHasher, Hasher};
use std::io::BufWriter;
use std::path::Path;

use dyno_host::{Audio, Plugin};
use serde_json::{Value, json};

use crate::{Found, Problem, UNMEASURED, parse_sets};

/// Rendered in pieces this long, so a long file never crosses the pipe in one go.
const PIECE_SECONDS: f64 = 10.0;
/// The most tail rendered after the input when the plugin's own is longer, or endless.
const LONGEST_TAIL: f64 = 30.0;
/// A tail is cut where every channel stays below this (-120 dBFS) to its end.
const SILENT: f32 = 1.0e-6;

pub struct Settings<'a> {
    pub preset: Option<&'a str>,
    pub sets: &'a [String],
    pub block: usize,
    pub bpm: Option<f64>,
    pub tail: Option<f64>,
    pub overwrite: bool,
}

pub fn render(helper: &Path, plugin: &str, input: &Path, out: &Path, settings: &Settings) -> Result<Found, Problem> {
    if settings.block == 0 {
        return Err(Problem::usage("the block size must be at least 1 sample"));
    }
    if let Some(tail) = settings.tail.filter(|t| !(*t >= 0.0 && t.is_finite())) {
        return Err(Problem::usage(format!("--tail is seconds, 0 or more, not {tail}")));
    }
    let sets = parse_sets(settings.sets)?;
    if same_file(input, out) {
        return Err(Problem::usage(format!(
            "{} is the input: give the output another name",
            out.display()
        )));
    }
    if !settings.overwrite && out.symlink_metadata().is_ok() {
        return Err(Problem::usage(format!(
            "{} is already there: --overwrite replaces it",
            out.display()
        )));
    }
    let (dry, rate) = read_wav(input)?;

    let mut loaded = Plugin::load(helper, plugin, rate, settings.block)?;
    let program = match settings.preset {
        Some(name) => {
            let index = loaded.select_program(name)?;
            Some(loaded.programs()?.0.swap_remove(index))
        }
        None => None,
    };
    // Over the preset, as a person would turn a knob after choosing one.
    let mut applied = Vec::new();
    for (name, text) in &sets {
        applied.push(loaded.set_text(name, text)?);
    }
    if let Some(bpm) = settings.bpm {
        loaded.set_tempo(bpm)?;
    }

    let info = loaded.prepare(rate, settings.block, 2, false)?.clone();
    let warm_up = loaded.warm_up()?;
    let latency = loaded.info().latency.max(0) as usize;

    // The plugin's own tail is its promise of how long it rings; one that never stops is given the longest.
    let tail_seconds = settings
        .tail
        .unwrap_or_else(|| info.tail.unwrap_or(LONGEST_TAIL).clamp(0.0, LONGEST_TAIL));
    let tail = (tail_seconds * rate).round() as usize;

    // Latency compensation: fed that much silence more, and the first that many samples of the output dropped.
    let frames = dry.frames + latency + tail;
    let piece = ((PIECE_SECONDS * rate) as usize).max(settings.block);
    let mut wet: Vec<Vec<f32>> = Vec::new();
    for start in (0..frames).step_by(piece) {
        let n = piece.min(frames - start);
        let chunk: Vec<Vec<f32>> = (0..dry.channels)
            .map(|c| {
                let source = dry.channel(c);
                (start..start + n)
                    .map(|i| source.get(i).copied().unwrap_or(0.0))
                    .collect()
            })
            .collect();
        let rendered = loaded.render(&Audio::from_channels(&chunk), None)?;
        wet.resize(rendered.channels, Vec::with_capacity(frames));
        for (c, channel) in wet.iter_mut().enumerate() {
            channel.extend_from_slice(rendered.channel(c));
        }
    }

    let reported = loaded.info().latency.max(0) as usize;
    if reported != latency {
        return Err(Problem {
            code: UNMEASURED,
            kind: "latency_changed",
            message: format!(
                "{} reported {latency} samples of latency before rendering and {reported} after, so the output \
                 cannot be lined up with the input",
                info.name
            ),
        });
    }

    for channel in &mut wet {
        channel.drain(..latency.min(channel.len()));
    }
    // The tail ends where the last channel falls silent for good, never inside the input's own length.
    let sounding = wet
        .iter()
        .filter_map(|c| c.iter().rposition(|s| s.abs() >= SILENT))
        .max()
        .map_or(0, |last| last + 1);
    let length = sounding.clamp(dry.frames, dry.frames + tail);
    for channel in &mut wet {
        channel.truncate(length);
    }
    let wet = Audio::from_channels(&wet);

    if wet.samples.iter().any(|s| !s.is_finite()) {
        return Err(unrendered(&info.name, "its output holds NaN or infinity"));
    }
    if wet.peak() == 0.0 && dry.peak() > 0.0 {
        return Err(unrendered(
            &info.name,
            "its output is silent: is it signed in, or bypassed?",
        ));
    }

    write_wav(out, &wet, rate)?;

    let db = |x: f32| if x > 0.0 { json!(20.0 * x.log10()) } else { Value::Null };
    let seconds = |frames: usize| frames as f64 / rate;
    let mut text = vec![format!(
        "{} by {}: {} ({:.2} s) to {} ({:.2} s, {:.2} s of tail)",
        info.name,
        info.manufacturer,
        input.display(),
        seconds(dry.frames),
        out.display(),
        seconds(wet.frames),
        seconds(wet.frames - dry.frames),
    )];
    if let Some(name) = &program {
        text.push(format!("  program {name}"));
    }
    for s in &applied {
        text.push(format!("  set {} to {}", s.name, s.text));
    }
    if latency > 0 {
        text.push(format!("  {latency} samples of latency taken off"));
    }
    if warm_up.is_none() {
        text.push("  stayed silent while warming up: listen to the start".into());
    }

    Ok(Found {
        json: json!({
            "ok": true,
            "plugin": info,
            "input": input,
            "output": out,
            "rate": rate,
            "channels": wet.channels,
            "input_frames": dry.frames,
            "output_frames": wet.frames,
            "tail_seconds": seconds(wet.frames - dry.frames),
            "latency": latency,
            "program": program,
            "set": applied,
            "bpm": settings.bpm,
            "warmed_up": warm_up.is_some(),
            "input_peak_db": db(dry.peak()),
            "output_peak_db": db(wet.peak()),
        }),
        compact: None,
        text,
        code: 0,
    })
}

fn unrendered(name: &str, why: &str) -> Problem {
    Problem {
        code: UNMEASURED,
        kind: "unrendered",
        message: format!("{name} rendered nothing usable: {why}"),
    }
}

/// A WAV file as planar floats, and its rate. Integer samples are scaled to -1 to 1.
fn read_wav(path: &Path) -> Result<(Audio, f64), Problem> {
    let reader = hound::WavReader::open(path).map_err(|e| Problem::usage(format!("{}: {e}", path.display())))?;
    let spec = reader.spec();
    let channels = spec.channels as usize;
    if !(1..=2).contains(&channels) {
        return Err(Problem::usage(format!(
            "{} has {channels} channels: give a mono or stereo file",
            path.display()
        )));
    }
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.into_samples::<f32>().collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .into_samples::<i32>()
                .map(|s| s.map(|s| s as f32 * scale))
                .collect::<Result<_, _>>()
        }
    }
    .map_err(|e| Problem::usage(format!("{}: {e}", path.display())))?;
    if interleaved.is_empty() {
        return Err(Problem::usage(format!("{} holds no sound", path.display())));
    }

    let each: Vec<Vec<f32>> = (0..channels)
        .map(|c| interleaved.iter().skip(c).step_by(channels).copied().collect())
        .collect();
    Ok((Audio::from_channels(&each), spec.sample_rate as f64))
}

/// Whether two paths name one file, however they get there (a link, `..`, another spelling).
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((a.metadata(), b.metadata()), (Ok(a), Ok(b)) if a.dev() == b.dev() && a.ino() == b.ino())
    }
    #[cfg(not(unix))]
    {
        matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
    }
}

/// Written beside the output and moved over it once whole, so a failed write never leaves half a file there.
fn write_wav(path: &Path, audio: &Audio, rate: f64) -> Result<(), Problem> {
    let failed = |e: hound::Error| Problem {
        code: UNMEASURED,
        kind: "write",
        message: format!("could not write {}: {e}", path.display()),
    };
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder).map_err(|e| failed(e.into()))?;
    }
    // A name nobody can guess ahead, as std's hasher keys are random, and opened only if nothing is there yet.
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let key = RandomState::new().build_hasher().finish();
    let part = path.with_file_name(format!(".{name}.{}.{key:016x}.part", std::process::id()));
    write_via(&part, path, audio, rate).map_err(failed)
}

fn write_via(part: &Path, path: &Path, audio: &Audio, rate: f64) -> Result<(), hound::Error> {
    let file = OpenOptions::new().write(true).create_new(true).open(part)?;
    let spec = hound::WavSpec {
        channels: audio.channels as u16,
        sample_rate: rate.round() as u32,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let written = (|| {
        let mut writer = hound::WavWriter::new(BufWriter::new(file), spec)?;
        for i in 0..audio.frames {
            for c in 0..audio.channels {
                writer.write_sample(audio.channel(c)[i])?;
            }
        }
        writer.finalize()?;
        std::fs::rename(part, path).map_err(hound::Error::from)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(part);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_replaces_the_file_whole_and_leaves_nothing_beside_it() {
        let dir = std::env::temp_dir().join(format!("dyno-render-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wet = dir.join("wet.wav");
        std::fs::write(&wet, b"old").unwrap();

        write_wav(
            &wet,
            &Audio::from_channels(&[vec![0.25; 100], vec![-0.5; 100]]),
            48000.0,
        )
        .map_err(|p| p.message)
        .unwrap();
        let (audio, rate) = read_wav(&wet).map_err(|p| p.message).unwrap();
        assert_eq!((audio.channels, audio.frames, rate), (2, 100, 48000.0));
        assert_eq!(audio.channel(1)[99], -0.5);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["wet.wav"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_never_goes_through_whatever_is_already_at_its_part_file() {
        let dir = std::env::temp_dir().join(format!("dyno-render-part-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (victim, part, wet) = (dir.join("victim"), dir.join(".wet.wav.part"), dir.join("wet.wav"));
        std::fs::write(&victim, b"victim").unwrap();
        let audio = Audio::from_channels(&[vec![0.25; 100]]);

        std::fs::write(&part, b"there").unwrap();
        assert!(write_via(&part, &wet, &audio, 48000.0).is_err());
        assert_eq!(std::fs::read(&part).unwrap(), b"there");

        #[cfg(unix)]
        {
            std::fs::remove_file(&part).unwrap();
            std::os::unix::fs::symlink(&victim, &part).unwrap();
            assert!(write_via(&part, &wet, &audio, 48000.0).is_err());
            assert!(part.symlink_metadata().unwrap().file_type().is_symlink());
        }
        assert_eq!(std::fs::read(&victim).unwrap(), b"victim");
        assert!(!wet.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

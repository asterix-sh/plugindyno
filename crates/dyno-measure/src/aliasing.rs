use dyno_analysis::{Limits, Metric, Verdict, alias_free, sort_aliasing, spectrogram, spectrum};
use dyno_host::{Error, Processor};
use dyno_plot::{Axis, Figure, Heat, Mark, Role, Trace};
use dyno_signal::{Sweep, sine};
use serde::{Deserialize, Serialize};

use crate::harmonics::{FLOOR_DB, fault_label, spaced, span};
use crate::latency::prepare_as;
use crate::{Measured, Request, render_aligned};

/// Samples read from each tone: fine enough bins that aliases near each other and near harmonics stay apart.
const FRAMES: usize = 32768;
const SETTLE: f64 = 0.1;
const SWEEP_SECONDS: f64 = 2.0;
/// How many aliases the worst tone's spectrum names.
const NAMED: usize = 12;

/// Harmonics above the Nyquist frequency folding back below it, over high tones and levels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Aliasing {
    /// This many tones, log-spaced from `from` to `to` Hz (kept below Nyquist), each moved to the nearest bin where
    /// no alias can land on a harmonic. The spectrogram's sweep covers the same span at `high_db`.
    pub from: f64,
    pub to: f64,
    pub tones: usize,
    /// At this many levels from `low_db` to `high_db`.
    pub low_db: f64,
    pub high_db: f64,
    pub levels: usize,
    /// The rate the plugin runs at for this measurement, whatever it was prepared at: aliasing depends on it.
    pub rate: f64,
}

impl Default for Aliasing {
    fn default() -> Self {
        Self {
            from: 2000.0,
            to: 20000.0,
            tones: 10,
            low_db: -24.0,
            high_db: 0.0,
            levels: 5,
            rate: 48000.0,
        }
    }
}

pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    settings: &Aliasing,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    if settings.rate == rate {
        return run(plugin, name, request, settings, limits);
    }
    // Warmed up both ways, as latency and speed are, and put back as it was found: a plugin silent for a while
    // after preparing would score its first tones as clean, and the window keeps the plugin loaded.
    let (block, realtime) = (plugin.block(), plugin.realtime());
    prepare_as(plugin, settings.rate, block, realtime)?;
    let measured = run(plugin, name, request, settings, limits);
    let restored = prepare_as(plugin, rate, block, realtime);
    let measured = measured?;
    restored?;
    Ok(measured)
}

fn run(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    settings: &Aliasing,
    limits: &Limits,
) -> Result<Measured, Error> {
    let rate = settings.rate;
    let nyquist = rate / 2.0;
    let top = settings.to.min(0.95 * nyquist);
    let mut frequencies: Vec<f64> = spaced(settings.from, top, settings.tones, true)
        .into_iter()
        .map(|f| alias_free(f, rate, FRAMES))
        .collect();
    frequencies.dedup();
    let levels = spaced(settings.low_db, settings.high_db, settings.levels, false);

    let settle = (SETTLE * rate) as usize;
    let mut values = Vec::with_capacity(levels.len() * frequencies.len());
    let mut worst: Option<(f64, f64, f64, Vec<f32>)> = None;
    for &db in &levels {
        for &f in &frequencies {
            let output = render_aligned(plugin, &sine(f, db, settle + FRAMES, rate))?;
            let read = output[settle..].to_vec();
            let alias = sort_aliasing(&spectrum(&read, rate), f, rate)
                .worst()
                .map_or(FLOOR_DB, |a| a.db.max(FLOOR_DB));
            values.push(alias);
            if worst.as_ref().is_none_or(|w| alias > w.0) {
                worst = Some((alias, f, db, read));
            }
        }
    }
    let (_, worst_f, worst_db, read) = worst.expect("at least one tone");
    let s = spectrum(&read, rate);
    let sorted = sort_aliasing(&s, worst_f, rate);

    let mut metrics = vec![];
    if let Some(a) = sorted.worst() {
        metrics.push(
            Metric::new(
                "alias.worst_dbfs",
                "Worst alias",
                a.db.max(FLOOR_DB),
                "dBFS",
                "the loudest harmonic folded back from above Nyquist, of every tone and level",
            )
            .at(a.frequency),
        );
        metrics.push(Metric::new(
            "alias.at_hz",
            "Worst alias lands at",
            a.frequency,
            "Hz",
            "where the loudest alias was heard",
        ));
        metrics.push(Metric::new(
            "alias.order",
            "Worst alias is harmonic",
            a.order as f64,
            "",
            "which harmonic of the tone the loudest alias is",
        ));
    }
    metrics.push(Metric::new(
        "alias.tone_hz",
        "Worst alias from a tone at",
        worst_f,
        "Hz",
        "the tone whose aliases were loudest",
    ));
    metrics.push(Metric::new(
        "alias.level_dbfs",
        "Worst alias from a level of",
        worst_db,
        "dBFS",
        "the level whose aliases were loudest",
    ));
    let metrics: Vec<Metric> = metrics
        .into_iter()
        .map(|m| {
            let limit = limits.get(&m.id);
            m.judged(limit)
        })
        .collect();

    let half = |values: &[f64], log: bool| -> (f64, f64) {
        let (first, last) = (values[0], values[values.len() - 1]);
        match (values.len(), log) {
            (1, true) => (first / 1.2, last * 1.2),
            (1, false) => (first - 3.0, last + 3.0),
            (n, true) => {
                let step = (last / first).powf(0.5 / (n - 1) as f64);
                (first / step, last * step)
            }
            (n, false) => {
                let step = (last - first) / (n - 1) as f64 / 2.0;
                (first - step, last + step)
            }
        }
    };
    let ((x0, x1), (y0, y1)) = (half(&frequencies, true), half(&levels, false));
    let map = Figure {
        id: "alias_map".into(),
        title: "Worst alias by tone and level".into(),
        x: Axis::log("Frequency", "Hz", x0, x1),
        y: Axis::linear("Level", "dBFS", y0, y1),
        traces: vec![],
        limits: vec![],
        marks: vec![],
        heat: Some(Heat {
            xs: frequencies.clone(),
            ys: levels.clone(),
            values,
            unit: "dBFS".into(),
            min: -160.0,
            max: 0.0,
        }),
        bars: false,
    };

    let (xs, ys) = s.log_bands(10.0, nyquist, 2000);
    let (low, high) = span(ys.iter().copied(), 0.0);
    let worst_fails = metrics
        .iter()
        .find(|m| m.id == "alias.worst_dbfs")
        .filter(|m| m.verdict == Verdict::Fail);
    let marks = sorted
        .aliases
        .iter()
        .take(NAMED)
        .filter(|a| a.db > FLOOR_DB)
        .enumerate()
        .map(|(i, a)| Mark {
            x: a.frequency,
            y: a.db.max(low),
            label: match worst_fails {
                Some(m) if i == 0 => fault_label(m),
                _ => format!("H{} alias", a.order),
            },
            fault: i == 0 && worst_fails.is_some(),
        })
        .collect();
    let spectrum_figure = Figure {
        id: "alias_spectrum".into(),
        title: format!("Spectrum of {worst_f:.0} Hz at {worst_db:.1} dBFS"),
        x: Axis::log("Frequency", "Hz", 10.0, nyquist),
        y: Axis::linear("Level", "dBFS", low, high),
        traces: vec![Trace::new(name, Role::Plugin, xs, ys)],
        limits: vec![],
        marks,
        heat: None,
        bars: false,
    };

    let sweep = Sweep {
        from: settings.from,
        to: top,
        seconds: SWEEP_SECONDS,
        db: settings.high_db,
    };
    let output = render_aligned(plugin, &sweep.render(rate))?;
    let gram = spectrogram(&output, rate, 2048, 160, 20.0, 160);
    let times = spaced(0.0, SWEEP_SECONDS, 100, false);
    let swept = times
        .iter()
        .map(|t| sweep.from * (sweep.to / sweep.from).powf(t / SWEEP_SECONDS))
        .collect();
    let spectrogram_figure = Figure {
        id: "spectrogram".into(),
        title: format!("Sweep at {:.1} dBFS", settings.high_db),
        x: Axis::linear("Time", "s", 0.0, SWEEP_SECONDS),
        y: Axis::log("Frequency", "Hz", 20.0, nyquist),
        traces: vec![Trace::new("input", Role::Input, times, swept)],
        limits: vec![],
        marks: vec![],
        heat: Some(Heat {
            xs: gram.times,
            ys: gram.frequencies,
            values: gram.db.iter().map(|v| v.max(FLOOR_DB)).collect(),
            unit: "dBFS".into(),
            min: -140.0,
            max: 0.0,
        }),
        bars: false,
    };

    Ok(Measured::new(
        name,
        request,
        rate,
        metrics,
        vec![map, spectrum_figure, spectrogram_figure],
    ))
}

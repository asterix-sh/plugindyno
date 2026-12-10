use dyno_analysis::{Limits, Metric, Spectrum, Verdict, harmonic_responses, on_bin, spectrum, tone_harmonics};
use dyno_host::{Error, Processor};
use dyno_plot::{Axis, Figure, Mark, Role, Trace};
use dyno_signal::{Sweep, gain_to_db, sine};
use serde::{Deserialize, Serialize};

use crate::{Finding, Measured, Request, render_aligned};

/// Seconds each tone plays before the half second that is read, for the plugin to settle.
const SETTLE: f64 = 0.25;
/// Long enough that each harmonic's impulse response stands clear of the next one's.
const SWEEP_SECONDS: f64 = 4.0;
/// Below this a level is the floor of the arithmetic, not something the plugin made.
pub(crate) const FLOOR_DB: f64 = -200.0;

/// A tone's harmonics, and the distortion across frequency and level.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Harmonics {
    /// The tone whose spectrum is read, in Hz and dBFS. The sweeps are at this level, and the levels at this
    /// frequency.
    pub frequency: f64,
    pub db: f64,
    /// THD against frequency: this many tones, log-spaced from `from` to `to` Hz. Tones whose second harmonic would
    /// pass the Nyquist frequency are left out. The harmonics' sweep starts at `from`.
    pub from: f64,
    pub to: f64,
    pub tones: usize,
    /// THD against level: this many tones from `low_db` to `high_db`.
    pub low_db: f64,
    pub high_db: f64,
    pub levels: usize,
}

impl Default for Harmonics {
    fn default() -> Self {
        Self {
            frequency: 1000.0,
            db: -6.0,
            from: 20.0,
            to: 10000.0,
            tones: 31,
            low_db: -40.0,
            high_db: 0.0,
            levels: 21,
        }
    }
}

/// A tone through the plugin: the frequency it was moved to, on a bin, and the spectrum of half a second of it.
fn tone(plugin: &mut dyn Processor, frequency: f64, db: f64, rate: f64) -> Result<(f64, Spectrum), Error> {
    let frames = (rate / 2.0).round() as usize;
    let f = on_bin(frequency, rate, frames);
    let settle = (SETTLE * rate) as usize;
    let output = render_aligned(plugin, &sine(f, db, settle + frames, rate))?;
    Ok((f, spectrum(&output[settle..], rate)))
}

/// `count` values from `from` to `to`, spaced evenly or by ratio.
pub(crate) fn spaced(from: f64, to: f64, count: usize, log: bool) -> Vec<f64> {
    let last = count.saturating_sub(1).max(1) as f64;
    (0..count.max(1))
        .map(|i| {
            let t = i as f64 / last;
            if log {
                from * (to / from).powf(t)
            } else {
                from + (to - from) * t
            }
        })
        .collect()
}

/// An axis's span around `values`, to whole tens of dB, no lower than the floor.
pub(crate) fn span(values: impl Iterator<Item = f64>, top: f64) -> (f64, f64) {
    let (lo, hi) = values
        .filter(|v| v.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
    if !lo.is_finite() {
        return (FLOOR_DB, top);
    }
    (
        ((lo - 5.0) / 10.0).floor().max(FLOOR_DB / 10.0) * 10.0,
        ((hi + 5.0) / 10.0).ceil().max(top / 10.0) * 10.0,
    )
}

pub(crate) fn fault_label(m: &Metric) -> String {
    let limit = m.limit.as_ref().and_then(|l| l.max.or(l.min));
    let limit = limit.map(|l| format!(", limit {l:.1}")).unwrap_or_default();
    format!("{} {:.1} {}{limit}", m.name, m.value, m.unit)
}

pub fn measure(
    plugin: &mut dyn Processor,
    name: &str,
    request: &Request,
    settings: &Harmonics,
    rate: f64,
    limits: &Limits,
) -> Result<Measured, Error> {
    let nyquist = rate / 2.0;
    let (f, s) = tone(plugin, settings.frequency, settings.db, rate)?;
    let t = tone_harmonics(&s, f);

    let mut by_frequency = (vec![], vec![]);
    for wanted in spaced(settings.from, settings.to, settings.tones, true) {
        if 2.0 * wanted < nyquist {
            let (f, s) = tone(plugin, wanted, settings.db, rate)?;
            by_frequency.0.push(f);
            by_frequency.1.push(gain_to_db(tone_harmonics(&s, f).thd));
        }
    }
    let mut by_level = (vec![], vec![]);
    for db in spaced(settings.low_db, settings.high_db, settings.levels, false) {
        let (f, s) = tone(plugin, settings.frequency, db, rate)?;
        by_level.0.push(db);
        by_level.1.push(gain_to_db(tone_harmonics(&s, f).thd));
    }

    let sweep = Sweep {
        from: settings.from,
        to: 0.45 * rate,
        seconds: SWEEP_SECONDS,
        db: settings.db,
    };
    let mut signal = sweep.render(rate);
    signal.resize(signal.len() + (rate / 2.0) as usize, 0.0);
    let responses = harmonic_responses(&render_aligned(plugin, &signal)?, &sweep, rate, 5, 200);

    let mut metrics = vec![
        Metric::new(
            "tone.thd_pct",
            "THD",
            100.0 * t.thd,
            "%",
            "the harmonics' summed amplitude over the fundamental's",
        ),
        Metric::new(
            "tone.thd_db",
            "THD",
            gain_to_db(t.thd),
            "dB",
            "the harmonics' summed level against the fundamental",
        ),
        Metric::new(
            "tone.thdn_db",
            "THD+N",
            gain_to_db(t.thd_n),
            "dB",
            "everything but the fundamental and DC, against the fundamental",
        ),
    ];
    for (k, ordinal) in [(2, "second"), (3, "third"), (4, "fourth"), (5, "fifth")] {
        if let Some(&dbc) = t.harmonics_dbc.get(k - 2) {
            metrics.push(
                Metric::new(
                    &format!("tone.h{k}_dbc"),
                    &format!("H{k}"),
                    dbc,
                    "dBc",
                    &format!("the {ordinal} harmonic against the fundamental"),
                )
                .at(k as f64),
            );
        }
    }
    let worst = |(xs, ys): &(Vec<f64>, Vec<f64>)| {
        xs.iter()
            .zip(ys)
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(&x, &y)| (x, y))
    };
    if let Some((at, thd)) = worst(&by_frequency) {
        metrics.push(
            Metric::new(
                "by_frequency.worst_thd_db",
                "Worst THD across frequency",
                thd,
                "dB",
                "the highest THD of the tones across frequency",
            )
            .at(at),
        );
        metrics.push(Metric::new(
            "by_frequency.worst_at_hz",
            "Worst THD at",
            at,
            "Hz",
            "the tone with the highest THD",
        ));
    }
    if let Some((at, thd)) = worst(&by_level) {
        metrics.push(
            Metric::new(
                "by_level.worst_thd_db",
                "Worst THD across level",
                thd,
                "dB",
                "the highest THD of the tones across level",
            )
            .at(at),
        );
        metrics.push(Metric::new(
            "by_level.worst_at_dbfs",
            "Worst THD at level",
            at,
            "dBFS",
            "the level with the highest THD",
        ));
    }
    let metrics: Vec<Metric> = metrics
        .into_iter()
        .map(|m| {
            let limit = limits.get(&m.id);
            m.judged(limit)
        })
        .collect();

    let (xs, ys) = s.log_bands(10.0, nyquist, 2000);
    let (low, high) = span(ys.iter().copied(), 0.0);
    let mut spectrum_figure = Figure {
        id: "spectrum".into(),
        title: format!("Spectrum of {f:.0} Hz at {:.1} dBFS", settings.db),
        x: Axis::log("Frequency", "Hz", 10.0, nyquist),
        y: Axis::linear("Level", "dBFS", low, high),
        traces: vec![Trace::new(name, Role::Plugin, xs, ys)],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };
    let shown = t.harmonics_dbc.iter().take(9).enumerate().map(|(i, &dbc)| (i + 2, dbc));
    spectrum_figure.marks = shown
        .clone()
        .map(|(k, dbc)| Mark {
            x: k as f64 * f,
            y: (t.fundamental_db + dbc).max(low),
            label: format!("H{k}"),
            fault: false,
        })
        .collect();

    let (bar_xs, bar_ys): (Vec<f64>, Vec<f64>) = shown.map(|(k, dbc)| (k as f64, dbc.max(FLOOR_DB))).unzip();
    let (low, _) = span(bar_ys.iter().copied(), 0.0);
    let mut bars = Figure {
        id: "harmonics".into(),
        title: "Harmonics".into(),
        x: Axis::linear("Harmonic", "", 1.5, 10.5),
        y: Axis::linear("Level", "dBc", low, 0.0),
        traces: vec![Trace::new(name, Role::Plugin, bar_xs, bar_ys)],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: true,
    };

    let (low, high) = span(by_frequency.1.iter().copied(), FLOOR_DB);
    let mut thd_frequency = Figure {
        id: "thd_frequency".into(),
        title: format!("THD across frequency at {:.1} dBFS", settings.db),
        x: Axis::log("Frequency", "Hz", settings.from, settings.to.min(nyquist / 2.0)),
        y: Axis::linear("THD", "dB", low, high),
        traces: vec![Trace::new(name, Role::Plugin, by_frequency.0, by_frequency.1)],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };
    let (low, high) = span(by_level.1.iter().copied(), FLOOR_DB);
    let mut thd_level = Figure {
        id: "thd_level".into(),
        title: format!("THD across level at {f:.0} Hz"),
        x: Axis::linear("Level", "dBFS", settings.low_db, settings.high_db),
        y: Axis::linear("THD", "dB", low, high),
        traces: vec![Trace::new(name, Role::Plugin, by_level.0, by_level.1)],
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };

    let (low, high) = span(responses.iter().flat_map(|r| r.dbc.iter().copied()), FLOOR_DB);
    let responses_figure = Figure {
        id: "harmonic_responses".into(),
        title: format!("Harmonics across frequency at {:.1} dBFS", settings.db),
        x: Axis::log("Frequency", "Hz", 2.0 * settings.from, nyquist),
        y: Axis::linear("Level", "dBc", low.max(-160.0), high),
        traces: responses
            .into_iter()
            .map(|r| Trace::new(&format!("H{}", r.order), Role::Part, r.frequencies, r.dbc))
            .collect(),
        limits: vec![],
        marks: vec![],
        heat: None,
        bars: false,
    };

    for m in metrics.iter().filter(|m| m.verdict == Verdict::Fail) {
        let mark = |x: f64, y: f64| Mark {
            x,
            y,
            label: fault_label(m),
            fault: true,
        };
        match m.id.as_str() {
            "by_frequency.worst_thd_db" => thd_frequency.marks.push(mark(m.at.unwrap_or(f), m.value)),
            "by_level.worst_thd_db" => thd_level.marks.push(mark(m.at.unwrap_or(settings.db), m.value)),
            id if id.starts_with("tone.h") => bars.marks.push(mark(m.at.unwrap_or(2.0), m.value)),
            id if id.starts_with("tone.") => spectrum_figure.marks.push(mark(f, t.fundamental_db)),
            _ => {}
        }
    }

    let mut measured = Measured::new(
        name,
        request,
        rate,
        metrics,
        vec![spectrum_figure, bars, thd_frequency, thd_level, responses_figure],
    );

    if let Some(finding) = moves_pitch(&t.harmonics_dbc, gain_to_db(t.thd_n)) {
        measured.findings.insert(0, finding);
    }
    Ok(measured)
}

/// A harmonic louder than the tone put in, or everything but the tone louder than it: the plugin moved the pitch (a
/// shifter, an octaver, a pitch corrector pulling it to a note) or made a tone of its own, so THD is not distortion
/// here. Said first, before any number is taken for one.
fn moves_pitch(harmonics_dbc: &[f64], thd_n_db: f64) -> Option<Finding> {
    let Some((k, &dbc)) = harmonics_dbc.iter().enumerate().find(|(_, dbc)| **dbc > 0.0) else {
        return (thd_n_db > 0.0).then(|| Finding {
            verdict: Verdict::Info,
            text: format!(
                "The tone put in is mostly gone from the output, everything else {thd_n_db:.1} dB above it: the \
                 plugin moves the pitch (a corrector pulling it to a note, a shifter) or replaces it, so these \
                 harmonics and THD do not describe distortion."
            ),
            metric: Some("tone.thdn_db".into()),
            figure: None,
            at: None,
        });
    };
    let ordinal = match k + 2 {
        2 => "second".to_owned(),
        3 => "third".to_owned(),
        n => format!("{n}th"),
    };
    Some(Finding {
        verdict: Verdict::Info,
        text: format!(
            "Its strongest tone is the {ordinal} harmonic of the tone put in, {dbc:.1} dB above it: the plugin moves \
             the pitch or makes a tone of its own, so these harmonics and THD do not describe distortion."
        ),
        metric: Some(format!("tone.h{}_dbc", k + 2)),
        figure: None,
        at: None,
    })
}

#[cfg(test)]
mod tests {
    use super::moves_pitch;

    #[test]
    fn a_harmonic_louder_than_the_tone_is_said_to_move_the_pitch() {
        let up_an_octave = moves_pitch(&[80.1, -16.0, -40.0], 80.0).expect("said");
        assert!(
            up_an_octave
                .text
                .starts_with("Its strongest tone is the second harmonic"),
            "{}",
            up_an_octave.text
        );
        assert_eq!(up_an_octave.metric.as_deref(), Some("tone.h2_dbc"));
        assert!(
            moves_pitch(&[-55.7, -74.2, -76.9], -55.0).is_none(),
            "ordinary distortion says nothing"
        );
        let corrected = moves_pitch(&[-116.2, -124.9], 18.9).expect("said");
        assert!(
            corrected.text.starts_with("The tone put in is mostly gone"),
            "{}",
            corrected.text
        );
    }
}

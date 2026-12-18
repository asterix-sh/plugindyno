//! What a plugin did, worked out from what went in and what came out. Nothing here knows about plugins or hosts:
//! everything takes plain samples, so it is tested on signals whose answers are exact.

mod aliasing;
mod behaviour;
mod curve;
mod decay;
mod envelope;
mod fft;
mod filter;
mod harmonics;
mod latency;
mod metric;
mod null;
mod response;
mod scope;
mod step;

pub use aliasing::{Alias, Aliasing, Spectrogram, alias_free, folded, sort_aliasing, spectrogram};
pub use behaviour::{
    QUIET_DB, difference_db, largest_difference_dbfs, largest_level_difference, largest_step, pinned_percent,
    window_levels,
};
pub use curve::{CurveFit, fit_curve};
pub use decay::{BANDS, DecayAnalysis, analyse_decay, band_name};
pub use envelope::amplitude;
pub use fft::{Spectrum, blackman_harris, convolve, spectrum};
pub use filter::{Biquad, octave_band};
pub use harmonics::{HarmonicResponse, LOBE, Tone, harmonic_responses, on_bin, tone_harmonics};
pub use latency::{delay, onset, share_near};
pub use metric::{Limit, Limits, Metric, Verdict, judge};
pub use null::{Residue, SILENT_DB, level_db, residue, rms};
pub use response::{ResponseAnalysis, analyse_response, deconvolve};
pub use scope::{analyse_scope, default_scope_limits, transfer};
pub use step::{REACTED_DB, StepAnalysis, analyse_step, default_step_limits};

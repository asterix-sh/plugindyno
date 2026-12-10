//! What a plugin did, worked out from what went in and what came out. Nothing here knows about plugins or hosts:
//! everything takes plain samples, so it is tested on signals whose answers are exact.

mod curve;
mod envelope;
mod fft;
mod latency;
mod metric;
mod null;
mod step;

pub use curve::{CurveFit, fit_curve};
pub use envelope::amplitude;
pub use fft::{Spectrum, blackman_harris, convolve, spectrum};
pub use latency::delay;
pub use metric::{Limit, Limits, Metric, Verdict, judge};
pub use null::{Residue, SILENT_DB, level_db, residue, rms};
pub use step::{StepAnalysis, analyse_step, default_step_limits};

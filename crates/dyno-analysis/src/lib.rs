//! What a plugin did, worked out from what went in and what came out. Nothing here knows about plugins or hosts:
//! everything takes plain samples, so it is tested on signals whose answers are exact.

mod decay;
mod envelope;
mod fft;
mod filter;
mod metric;
mod response;
mod step;

pub use decay::{BANDS, DecayAnalysis, analyse_decay, band_name};
pub use envelope::amplitude;
pub use fft::{Spectrum, blackman_harris, convolve, spectrum};
pub use filter::{Biquad, octave_band};
pub use metric::{Limit, Limits, Metric, Verdict, judge};
pub use response::{ResponseAnalysis, analyse_response, deconvolve};
pub use step::{StepAnalysis, analyse_step, default_step_limits};

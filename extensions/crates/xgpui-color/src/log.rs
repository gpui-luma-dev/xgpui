//! ACES log encodings for grading and for shaping 1D/3D LUT inputs.
//!
//! Both follow the ACES reference CTL (aces-dev) and the OpenColorIO ACES
//! configs, so values agree with other tools:
//!
//! - [`acescct_encode`] / [`acescct_decode`]: ACEScct (S-2016-001), the
//!   grading log space of ACES. The linear toe below linear 2⁻⁷ keeps negative
//!   values and has an exact inverse.
//! - [`Log2Shaper`]: the `lin_to_log2` / `log2_to_lin` shaper used to put an
//!   HDR scene-linear range into the 0–1 input of a LUT, normalized from
//!   `min_exposure` to `max_exposure` stops around middle grey.
//!
//! The same functions exist in [`WGSL_COLOR_MATH`](crate::WGSL_COLOR_MATH) as
//! `acescct_encode`, `acescct_decode`, `log2_shaper_encode` and
//! `log2_shaper_decode`. NaN propagates through the CPU functions; WGSL inputs
//! must be finite.
//!
//! ```
//! use xgpui_color::log::{Log2Shaper, acescct_decode, acescct_encode};
//!
//! // Middle grey in ACEScct, and back.
//! let grey = acescct_encode(0.18);
//! assert!((grey - 0.4135884).abs() < 1e-7);
//! assert!((acescct_decode(grey) - 0.18).abs() < 1e-15);
//! // The toe keeps negative values.
//! assert!(acescct_encode(-0.01) < acescct_encode(0.));
//!
//! // Middle grey sits at the centre of the 48-nit shaper's ±6.5 stops.
//! assert!((Log2Shaper::ACES_48_NITS.encode(0.18) - 0.5).abs() < 1e-15);
//! ```
use crate::{ColorError, Result};

/// Linear value where ACEScct switches from the toe to the log segment, 2⁻⁷.
pub const ACESCCT_LINEAR_BREAK: f64 = 0.0078125;
/// ACEScct value at [`ACESCCT_LINEAR_BREAK`]: `(log2(2⁻⁷) + 9.72) / 17.52`.
pub const ACESCCT_ENCODED_BREAK: f64 = 0.155251141552511;
// Toe slope, as published in S-2016-001 and the ACEScct CTL. The published
// toe offset, 0.0729055341958355, follows from the break.
const TOE_A: f64 = 10.5402377416545;

/// Scene-linear ACES (AP1, as in ACEScg) to ACEScct. Above
/// [`ACESCCT_LINEAR_BREAK`] this is `(log2(x) + 9.72) / 17.52`; at and below
/// it, the linear toe `10.5402377416545 x + 0.0729055341958355`, which
/// continues through zero into negative values. Not clamped at either end.
///
/// Like OCIO, which derives the toe from the log segment, the two segments
/// meet exactly at the break and the curve is monotonic in f64 and in the f32
/// WGSL version. Results match the published formulas to about 1e-15.
pub fn acescct_encode(linear: f64) -> f64 {
    // Both segments are written relative to the break, so they meet exactly
    // and stay monotonic after rounding (the published decimals alone are off
    // by a few ulp there). This equals the published formulas to ~1e-15.
    if linear <= ACESCCT_LINEAR_BREAK {
        ACESCCT_ENCODED_BREAK + TOE_A * (linear - ACESCCT_LINEAR_BREAK)
    } else {
        ACESCCT_ENCODED_BREAK + (linear.log2() + 7.) / 17.52
    }
}

/// ACEScct to scene-linear: the inverse of [`acescct_encode`], with the same
/// break at [`ACESCCT_ENCODED_BREAK`]. Not clamped.
pub fn acescct_decode(acescct: f64) -> f64 {
    if acescct > ACESCCT_ENCODED_BREAK {
        ACESCCT_LINEAR_BREAK * ((acescct - ACESCCT_ENCODED_BREAK) * 17.52).exp2()
    } else {
        ACESCCT_LINEAR_BREAK + (acescct - ACESCCT_ENCODED_BREAK) / TOE_A
    }
}

/// A log2 shaper: `(log2(x / middle_grey) - min_exposure) / (max_exposure -
/// min_exposure)`, the ACES `lin_to_log2` function OCIO configs use to feed a
/// LUT. Middle grey encodes at the fraction of the range it sits at, and
/// `max_exposure` stops above it encodes as 1.
///
/// Following the reference, encoding clamps zero, negative values and values
/// below `min_exposure` to 0, but does not clamp above 1. Decoding returns 0 for
/// inputs below 0 and `middle_grey · 2^min_exposure` at 0, so it inverts
/// encoding exactly for linear values from that floor upwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Log2Shaper {
    middle_grey: f64,
    min_exposure: f64,
    max_exposure: f64,
}

impl Log2Shaper {
    /// The ACES 1.x 48-nit SDR shaper: 0.18 middle grey, −6.5 to +6.5 stops
    /// (linear 0.00199 to 16.29).
    pub const ACES_48_NITS: Self = Self {
        middle_grey: 0.18,
        min_exposure: -6.5,
        max_exposure: 6.5,
    };

    /// A shaper over `min_exposure..max_exposure` stops relative to
    /// `middle_grey`. Rejects nonfinite values, `middle_grey <= 0` and
    /// `min_exposure >= max_exposure`.
    pub fn new(middle_grey: f64, min_exposure: f64, max_exposure: f64) -> Result<Self> {
        let finite = [middle_grey, min_exposure, max_exposure]
            .iter()
            .all(|v| v.is_finite());
        if !finite || middle_grey <= 0. || min_exposure >= max_exposure {
            return Err(ColorError);
        }
        Ok(Self {
            middle_grey,
            min_exposure,
            max_exposure,
        })
    }

    pub fn middle_grey(self) -> f64 {
        self.middle_grey
    }
    pub fn min_exposure(self) -> f64 {
        self.min_exposure
    }
    pub fn max_exposure(self) -> f64 {
        self.max_exposure
    }

    /// Scene-linear to the shaper's normalized log value.
    pub fn encode(self, linear: f64) -> f64 {
        if linear <= 0. {
            return 0.;
        }
        let stops = (linear / self.middle_grey).log2();
        let normalized = (stops - self.min_exposure) / (self.max_exposure - self.min_exposure);
        if normalized < 0. { 0. } else { normalized }
    }

    /// The shaper's normalized log value to scene-linear.
    pub fn decode(self, encoded: f64) -> f64 {
        if encoded < 0. {
            return 0.;
        }
        let stops = encoded * (self.max_exposure - self.min_exposure) + self.min_exposure;
        stops.exp2() * self.middle_grey
    }
}

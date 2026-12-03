//! CIELAB and CIE LCh relative to a chosen reference white.
use super::*;

/// CIE ε = 216/24389 and κ = 24389/27, the exact rationals CSS Color 4 uses.
const EPSILON: f64 = 216. / 24389.;
const KAPPA: f64 = 24389. / 27.;

/// CIELAB (CIE 1976 L\*a\*b\*) relative to `white`, with L on the CSS scale:
/// 0 is black and 100 is the reference white. Values are not bounded.
///
/// CSS `lab()` uses [`WhitePoint::D50`]. Colors convert from relative XYZ/D65
/// by one Bradford adaptation to `white` (none for [`WhitePoint::D65`]), then
/// the CIE formulas. Their linear segment near black also handles negative
/// XYZ, so out-of-gamut colors round-trip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lab {
    components: [f64; 3],
    white: WhitePoint,
}

/// CIE LCh: the polar form of [`Lab`], with nonnegative chroma and hue in
/// degrees normalized to [0,360). As for [`Oklch`], exact zero chroma has
/// canonical hue zero. CSS `lch()` uses [`WhitePoint::D50`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lch {
    components: [f64; 3],
    white: WhitePoint,
}

impl Lab {
    /// `[L, a, b]`, any finite values.
    pub fn new(white: WhitePoint, components: [f64; 3]) -> Result<Self> {
        Ok(Self {
            components: finite(components)?,
            white,
        })
    }
    /// `[L, a, b]`.
    pub fn components(self) -> [f64; 3] {
        self.components
    }
    pub fn white(self) -> WhitePoint {
        self.white
    }
    /// CSS Color 4 `Lab_to_XYZ`, then Bradford from `white` to D65.
    pub fn to_xyz(self) -> Result<XyzD65> {
        let [l, a, b] = self.components;
        let f1 = (l + 16.) / 116.;
        let f0 = a / 500. + f1;
        let f2 = f1 - b / 200.;
        let cube_or_linear = |f: f64| {
            let cube = f * f * f;
            if cube > EPSILON {
                cube
            } else {
                (116. * f - 16.) / KAPPA
            }
        };
        let y = if l > KAPPA * EPSILON {
            f1 * f1 * f1
        } else {
            l / KAPPA
        };
        let relative = [cube_or_linear(f0), y, cube_or_linear(f2)];
        let w = self.white.xyz();
        let xyz = std::array::from_fn(|i| relative[i] * w[i]);
        XyzD65::new(BradfordAdaptation::new(self.white, WhitePoint::D65).apply(xyz)?)
    }
    pub fn to_linear(self, space: RgbSpace) -> Result<LinearRgb> {
        self.to_xyz()?.to_linear(space)
    }
    pub fn to_lch(self) -> Result<Lch> {
        let [l, a, b] = self.components;
        Lch::new(self.white, l, a.hypot(b), b.atan2(a).to_degrees())
    }
}

impl Lch {
    /// Rejects negative chroma; wraps any finite hue into [0,360).
    pub fn new(white: WhitePoint, l: f64, c: f64, h: f64) -> Result<Self> {
        finite([l, c, h])?;
        if c < 0. {
            return Err(ColorError);
        }
        let hue = h.rem_euclid(360.);
        // A tiny negative angle can round up to exactly 360 in floating point.
        Ok(Self {
            components: [l, c, if c == 0. || hue >= 360. { 0. } else { hue }],
            white,
        })
    }
    /// `[L, C, h]`.
    pub fn components(self) -> [f64; 3] {
        self.components
    }
    pub fn white(self) -> WhitePoint {
        self.white
    }
    pub fn to_lab(self) -> Result<Lab> {
        let [l, c, h] = self.components;
        let h = h.to_radians();
        Lab::new(self.white, [l, c * h.cos(), c * h.sin()])
    }
}

impl XyzD65 {
    /// Bradford from D65 to `white`, then CSS Color 4 `XYZ_to_Lab`.
    pub fn to_lab(self, white: WhitePoint) -> Result<Lab> {
        let xyz = BradfordAdaptation::new(WhitePoint::D65, white).apply(self.0)?;
        let w = white.xyz();
        let f = |i: usize| {
            let v = xyz[i] / w[i];
            if v > EPSILON {
                v.cbrt()
            } else {
                (KAPPA * v + 16.) / 116.
            }
        };
        let (f0, f1, f2) = (f(0), f(1), f(2));
        Lab::new(white, [116. * f1 - 16., 500. * (f0 - f1), 200. * (f1 - f2)])
    }
}

impl LinearRgb {
    /// [`LinearRgb::to_xyz`] then [`XyzD65::to_lab`].
    pub fn to_lab(self, white: WhitePoint) -> Result<Lab> {
        self.to_xyz()?.to_lab(white)
    }
}

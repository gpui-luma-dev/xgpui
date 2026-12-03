//! HSL and HSV of encoded RGB, unbounded (CSS Color 4 §7.1 extended).
use super::*;

/// HSL of encoded RGB in `space`, as CSS Color 4 defines it for sRGB: hue in
/// degrees [0,360), saturation and lightness as fractions. Values are not
/// bounded: a color outside the RGB cube has saturation above 1 or lightness
/// outside 0..1 instead of being clipped.
///
/// Hue is powerless at saturation 0. [`EncodedRgb::to_hsl`] gives such colors
/// hue 0, while [`Hsl::new`] keeps the hue it is given, so an editor can carry
/// its hue across grays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsl {
    components: [f64; 3],
    space: RgbSpace,
}

/// HSV (HSB) of encoded RGB in `space`: hue in degrees [0,360), saturation
/// and value as fractions, unbounded like [`Hsl`] and with the same hue. It
/// is derived from HSL (`v = l + s·min(l, 1 − l)`), so it inverts for any
/// color HSL does. Saturation is negative only for colors whose HSL
/// lightness is above 1; turning the hue would not keep HSV invertible.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsv {
    components: [f64; 3],
    space: RgbSpace,
}

/// Finite components with hue normalized to [0,360), optionally saturation >= 0.
fn cylinder([hue, saturation, third]: [f64; 3], signed: bool) -> Result<[f64; 3]> {
    finite([hue, saturation, third])?;
    if saturation < 0. && !signed {
        return Err(ColorError);
    }
    let hue = hue.rem_euclid(360.);
    // A tiny negative angle can round up to exactly 360 in floating point.
    Ok([if hue >= 360. { 0. } else { hue }, saturation, third])
}

impl Hsl {
    /// `saturation` must be >= 0; any finite hue is wrapped into [0,360).
    pub fn new(space: RgbSpace, hue: f64, saturation: f64, lightness: f64) -> Result<Self> {
        Ok(Self {
            components: cylinder([hue, saturation, lightness], false)?,
            space,
        })
    }
    /// `[hue, saturation, lightness]`.
    pub fn components(self) -> [f64; 3] {
        self.components
    }
    pub fn space(self) -> RgbSpace {
        self.space
    }
    /// CSS Color 4 `hslToRgb`, without clipping.
    pub fn to_rgb(self) -> Result<EncodedRgb> {
        let [hue, saturation, lightness] = self.components;
        let a = saturation * lightness.min(1. - lightness);
        let f = |n: f64| {
            let k = (n + hue / 30.) % 12.;
            lightness - a * (k - 3.).min(9. - k).clamp(-1., 1.)
        };
        EncodedRgb::new(self.space, [f(0.), f(8.), f(4.)])
    }
    pub fn to_hsv(self) -> Result<Hsv> {
        let [hue, saturation, lightness] = self.components;
        let value = lightness + saturation * lightness.min(1. - lightness);
        let saturation = if value == 0. {
            0.
        } else {
            2. * (1. - lightness / value)
        };
        Hsv::new(self.space, hue, saturation, value)
    }
}

impl Hsv {
    /// Any finite values; hue is wrapped into [0,360).
    pub fn new(space: RgbSpace, hue: f64, saturation: f64, value: f64) -> Result<Self> {
        Ok(Self {
            components: cylinder([hue, saturation, value], true)?,
            space,
        })
    }
    /// `[hue, saturation, value]`.
    pub fn components(self) -> [f64; 3] {
        self.components
    }
    pub fn space(self) -> RgbSpace {
        self.space
    }
    pub fn to_hsl(self) -> Result<Hsl> {
        let [hue, saturation, value] = self.components;
        let lightness = value * (1. - saturation / 2.);
        let denominator = lightness.min(1. - lightness);
        let saturation = if denominator == 0. {
            0.
        } else {
            (value - lightness) / denominator
        };
        // A negative HSL saturation is the same color with the hue turned half
        // a turn, as in EncodedRgb::to_hsl. -0.0 becomes 0.
        if saturation < 0. {
            Hsl::new(self.space, hue + 180., -saturation, lightness)
        } else {
            Hsl::new(self.space, hue, saturation.abs(), lightness)
        }
    }
    pub fn to_rgb(self) -> Result<EncodedRgb> {
        self.to_hsl()?.to_rgb()
    }
}

impl EncodedRgb {
    /// CSS Color 4 `rgbToHsl`, without clipping. A negative saturation, which
    /// only colors outside the cube produce, becomes positive with the hue
    /// turned half a turn, as the spec does. At lightness 0 or 1 an
    /// out-of-cube color keeps only its lightness, again as the spec does.
    pub fn to_hsl(self) -> Result<Hsl> {
        let [r, g, b] = self.components();
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let lightness = (min + max) / 2.;
        let d = max - min;
        let (mut hue, mut saturation) = (0., 0.);
        if d != 0. {
            let denominator = lightness.min(1. - lightness);
            if denominator != 0. {
                saturation = (max - lightness) / denominator;
            }
            hue = if max == r {
                (g - b) / d + if g < b { 6. } else { 0. }
            } else if max == g {
                (b - r) / d + 2.
            } else {
                (r - g) / d + 4.
            } * 60.;
        }
        if saturation < 0. {
            hue += 180.;
            saturation = -saturation;
        }
        Hsl::new(self.space(), hue, saturation, lightness)
    }
    /// HSV through [`EncodedRgb::to_hsl`], with the same hue.
    pub fn to_hsv(self) -> Result<Hsv> {
        self.to_hsl()?.to_hsv()
    }
}

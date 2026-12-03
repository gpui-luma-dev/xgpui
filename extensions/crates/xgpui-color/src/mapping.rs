use super::*;

/// Explicit policies for producing bounded SDR RGB. Neither is an ICC intent.
/// New policies may be added; match with a wildcard arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GamutMapping {
    /// Clip destination linear channels independently to [0,1].
    Clip,
    /// Reduce OkLCh chroma at fixed lightness/hue using a bounded binary search.
    /// Lightness <=0 becomes black; >=1 becomes white. This is not CSS MINDE;
    /// see [`GamutMapping::CssLocalMinde`].
    /// Out-of-gamut values cost about log2(chroma / 1e-7) conversions (20–23
    /// typically, at most 64); in-gamut values return after one bounds check.
    ReduceChroma,
    /// CSS Color 4 gamut mapping (§14.2.2, binary search with local MINDE), as
    /// browsers apply it to CSS colors. Like `ReduceChroma` it lowers OkLCh
    /// chroma at fixed lightness and hue, but it stops at the first clipped
    /// color within a just-noticeable difference (deltaEOK 0.02) of the reduced
    /// one, so results keep more chroma and may shift hue and lightness
    /// slightly. Lightness <=0 becomes black; >=1 becomes white. A CPU UI-color
    /// policy, not a photographic rendering intent; it has no WGSL version.
    /// Out-of-gamut values cost about log2(chroma / 1e-4) steps (about 12),
    /// each one OkLCh-to-RGB and one RGB-to-OkLab conversion.
    CssLocalMinde,
}
impl LinearRgb {
    /// True only when every channel is in the closed destination RGB cube.
    pub fn is_in_gamut(self) -> bool {
        self.components.iter().all(|v| (0.0..=1.0).contains(v))
    }

    /// Convert first, then apply an explicit bounded-SDR policy.
    /// Already in-gamut destination values are returned unchanged.
    pub fn map_gamut(self, destination: RgbSpace, policy: GamutMapping) -> Result<Self> {
        let rgb = self.convert(destination)?;
        if rgb.is_in_gamut() {
            return Ok(rgb);
        }
        if policy == GamutMapping::Clip {
            return rgb.clip();
        }
        let origin = rgb.to_oklab()?;
        let [l, c, h] = origin.to_oklch()?.components();
        if l <= 0. {
            return Self::new(destination, [0.; 3]);
        }
        if l >= 1. {
            return Self::new(destination, [1.; 3]);
        }
        if policy == GamutMapping::CssLocalMinde {
            return css_local_minde(destination, origin, rgb.clip()?, [l, c, h]);
        }
        let clip = Self::clip;
        // Start with a neutral fallback; clipping absorbs rounded OkLab matrix error.
        let mut best = clip(Oklch::new(l, 0., h)?.to_oklab()?.to_linear(destination)?)?;
        let mut low = 0.;
        let mut high = c;
        // Absolute chroma tolerance, at most 64 iterations even for extreme inputs.
        // Search assumes the neutral-connected in-gamut segment at fixed L/h.
        for _ in 0..64 {
            if high - low <= 1e-7 {
                break;
            }
            let mid = low + (high - low) * 0.5;
            let candidate = Oklch::new(l, mid, h)?.to_oklab()?.to_linear(destination)?;
            if candidate.is_in_gamut() {
                low = mid;
                best = candidate;
            } else {
                high = mid;
            }
        }
        Ok(best)
    }
}
impl LinearRgb {
    /// Clip each channel to [0,1] in this color's own space.
    fn clip(self) -> Result<Self> {
        Self::new(self.space, self.components.map(|v| v.clamp(0., 1.)))
    }
}

/// CSS Color 4 §14.2.2 with constants JND 0.02 and epsilon 0.0001. `clipped` is
/// the origin clipped to `destination`. Clipping linear channels equals
/// clipping encoded ones: each transfer maps [0,1] onto itself monotonically.
fn css_local_minde(
    destination: RgbSpace,
    origin: Oklab,
    mut clipped: LinearRgb,
    [l, c, h]: [f64; 3],
) -> Result<LinearRgb> {
    const JND: f64 = 0.02;
    const EPSILON: f64 = 0.0001;
    let delta_eok = |reference: Oklab, clipped: LinearRgb| -> Result<f64> {
        let (a, b) = (reference.components(), clipped.to_oklab()?.components());
        Ok(((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt())
    };
    if delta_eok(origin, clipped)? < JND {
        return Ok(clipped);
    }
    let (mut min, mut max, mut min_in_gamut) = (0., c, true);
    // About 12 steps for chroma up to 0.4; the bound covers extended chroma.
    for _ in 0..64 {
        if max - min <= EPSILON {
            break;
        }
        let chroma = min + (max - min) * 0.5;
        let current = Oklch::new(l, chroma, h)?.to_oklab()?;
        let candidate = current.to_linear(destination)?;
        if min_in_gamut && candidate.is_in_gamut() {
            min = chroma;
            continue;
        }
        clipped = candidate.clip()?;
        let difference = delta_eok(current, clipped)?;
        if difference < JND {
            if JND - difference < EPSILON {
                return Ok(clipped);
            }
            min_in_gamut = false;
            min = chroma;
        } else {
            max = chroma;
        }
    }
    Ok(clipped)
}

//! Correlated color temperature (CCT) and Duv, and the CIE daylight locus.
//!
//! [`Cct`] places a white on the Planckian (blackbody) locus by temperature and
//! moves it off the locus by Duv, the signed distance in the CIE 1960 uv
//! diagram: positive Duv is above the locus (greener), negative is below it
//! (pinker). The conventions follow Ohno (2013) and ANSI C78.377, the same ones
//! colour-science implements.
//!
//! - The locus integrates Planck's law (c2 = 1.4388e-2 m·K, CIE 015) against
//!   the CIE 1931 2° observer, 360–780 nm at 1 nm.
//! - [`Cct::to_xy`] offsets along the locus normal, as Ohno (2013) does, but
//!   from the analytic derivative rather than a 0.01 K finite difference.
//!   colour-science's finite difference differs by up to about 1e-7 in uv.
//! - [`Cct::from_xy`] finds the nearest locus point exactly, rather than with
//!   Ohno's table search, so it inverts [`Cct::to_xy`] to rounding error.
//!   That costs about 300 locus evaluations of 421 wavelengths each: call it
//!   per interaction (an eyedropper, a slider), not per pixel.
//!
//! [`daylight_xy`] is the separate CIE daylight (D-series) locus, defined from
//! 4000 K to 25000 K; D65 is daylight at about 6504 K.
//!
//! A photo editor's Temp and Tint controls map onto CCT and Duv. Tint is
//! usually a scaled −Duv, so that positive tint is magenta.
//!
//! ```
//! use xgpui_color::WhitePoint;
//! use xgpui_color::cct::{Cct, daylight_xy};
//!
//! // A warm, slightly magenta white, as an adaptation source.
//! let white = Cct::new(3200., -0.004)?.white_point()?;
//! let back = white.cct()?;
//! assert!((back.kelvin() - 3200.).abs() < 1e-6 && (back.duv() + 0.004).abs() < 1e-12);
//!
//! // D65 sits about 0.003 above the Planckian locus at 6504 K.
//! let d65 = WhitePoint::D65.cct()?;
//! assert!((d65.kelvin() - 6504.).abs() < 1. && (d65.duv() - 0.0032).abs() < 1e-4);
//! // The daylight formula at 6504 K is within 2e-4 of D65's tabulated xy.
//! let [x, y] = daylight_xy(6504.)?;
//! assert!((x - 0.3127).abs() < 2e-4 && (y - 0.3290).abs() < 2e-4);
//! # Ok::<(), xgpui_color::ColorError>(())
//! ```
use crate::cie1931::CIE1931_2DEG;
use crate::{ColorError, Result, WhitePoint};
use std::ops::RangeInclusive;

/// Second radiation constant, m·K (CIE 015).
const C2: f64 = 1.4388e-2;

/// A white given by correlated color temperature and Duv.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cct {
    kelvin: f64,
    duv: f64,
}

impl Cct {
    /// Supported temperatures, in kelvin.
    pub const KELVIN: RangeInclusive<f64> = 1000.0..=25000.0;
    /// Largest supported |Duv|: the range Ohno (2013) validates CCT for.
    pub const MAX_DUV: f64 = 0.05;

    /// Rejects nonfinite values, temperatures outside [`Self::KELVIN`] and
    /// |Duv| above [`Self::MAX_DUV`].
    pub fn new(kelvin: f64, duv: f64) -> Result<Self> {
        if !(Self::KELVIN.contains(&kelvin) && duv.abs() <= Self::MAX_DUV) {
            return Err(ColorError);
        }
        Ok(Self { kelvin, duv })
    }

    pub fn kelvin(self) -> f64 {
        self.kelvin
    }
    pub fn duv(self) -> f64 {
        self.duv
    }

    /// CIE 1931 xy: the Planckian point at this temperature, moved Duv along
    /// the locus normal in CIE 1960 uv (Ohno 2013). Below about 2000 K, a
    /// positive Duv can leave the spectral locus (x + y > 1); such a point has
    /// no [`WhitePoint`].
    pub fn to_xy(self) -> [f64; 2] {
        let p = planck(self.kelvin);
        let [nu, nv] = p.normal();
        uv_to_xy([p.uv[0] + self.duv * nu, p.uv[1] + self.duv * nv])
    }

    /// The nearest Planckian temperature and the signed distance from it, for
    /// CIE 1931 xy. Rejects input whose CCT is outside [`Self::KELVIN`] or
    /// whose |Duv| is above [`Self::MAX_DUV`], and nonfinite input.
    pub fn from_xy(x: f64, y: f64) -> Result<Self> {
        // Low temperatures with positive Duv lie outside the spectral locus
        // (x + y > 1), so only require a point the uv projection accepts.
        if !(x.is_finite() && y.is_finite() && y > 0. && -2. * x + 12. * y + 3. > 0.) {
            return Err(ColorError);
        }
        let uv = xy_to_uv([x, y]);
        // Scan in mired (1e6 / K), where the locus is close to evenly spaced,
        // one step beyond each end so an out-of-range nearest point shows.
        let (low, high) = (1e6 / Self::KELVIN.end(), 1e6 / Self::KELVIN.start());
        const STEPS: usize = 240;
        let step = (high - low) / STEPS as f64;
        let mireds = |i: usize| low + (i as f64 - 1.) * step;
        let distance = |m: f64| {
            let [u, v] = planck(1e6 / m).uv;
            (uv[0] - u).hypot(uv[1] - v)
        };
        let nearest = (0..=STEPS + 2)
            .map(|i| (i, distance(mireds(i))))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
            .ok_or(ColorError)?;
        if nearest == 0 || nearest == STEPS + 2 {
            return Err(ColorError);
        }
        // The nearest point is where uv − P(T) is normal to the locus:
        // bisect the tangential component between the scan neighbours.
        let along = |m: f64| {
            let p = planck(1e6 / m);
            (uv[0] - p.uv[0]) * p.duv_dt[0] + (uv[1] - p.uv[1]) * p.duv_dt[1]
        };
        let (mut a, mut b) = (mireds(nearest - 1), mireds(nearest + 1));
        let (mut fa, fb) = (along(a), along(b));
        if fa == 0. {
            b = a;
        } else if fb != 0. {
            if fa.signum() == fb.signum() {
                return Err(ColorError);
            }
            loop {
                let mid = 0.5 * (a + b);
                if mid <= a.min(b) || mid >= a.max(b) {
                    break;
                }
                let fm = along(mid);
                if fm == 0. {
                    (a, b) = (mid, mid);
                    break;
                }
                if fm.signum() == fa.signum() {
                    (a, fa) = (mid, fm);
                } else {
                    b = mid;
                }
            }
        }
        let kelvin = 1e6 / (0.5 * (a + b));
        // Signed distance along the same normal `to_xy` uses.
        let p = planck(kelvin);
        let [nu, nv] = p.normal();
        let duv = (uv[0] - p.uv[0]) * nu + (uv[1] - p.uv[1]) * nv;
        // Snap rounding error at the ends of both ranges; reject anything more.
        let (start, end) = (*Self::KELVIN.start(), *Self::KELVIN.end());
        let snap = |bound: f64| (kelvin - bound).abs() <= bound * 1e-12;
        let kelvin = if snap(start) {
            start
        } else if snap(end) {
            end
        } else {
            kelvin
        };
        let duv = if (duv.abs() - Self::MAX_DUV).abs() <= 1e-12 {
            Self::MAX_DUV.copysign(duv)
        } else {
            duv
        };
        Self::new(kelvin, duv)
    }

    /// This white as a validated [`WhitePoint`].
    pub fn white_point(self) -> Result<WhitePoint> {
        let [x, y] = self.to_xy();
        WhitePoint::from_xy(x, y)
    }
}

impl WhitePoint {
    /// This white's CCT and Duv; see [`Cct::from_xy`].
    pub fn cct(self) -> Result<Cct> {
        let [x, y] = self.xy();
        Cct::from_xy(x, y)
    }
}

/// CIE daylight (D-series) chromaticity at `kelvin`, from 4000 K to 25000 K
/// (CIE 015). Below 4000 K there is no daylight locus; use [`Cct`] instead.
pub fn daylight_xy(kelvin: f64) -> Result<[f64; 2]> {
    if !(4000.0..=25000.0).contains(&kelvin) {
        return Err(ColorError);
    }
    let t = kelvin;
    let x = if t <= 7000. {
        -4.6070e9 / t.powi(3) + 2.9678e6 / t.powi(2) + 0.09911e3 / t + 0.244063
    } else {
        -2.0064e9 / t.powi(3) + 1.9018e6 / t.powi(2) + 0.24748e3 / t + 0.237040
    };
    Ok([x, -3.000 * x * x + 2.870 * x - 0.275])
}

struct Planck {
    /// CIE 1960 uv.
    uv: [f64; 2],
    /// d(uv)/dT, analytic.
    duv_dt: [f64; 2],
}

impl Planck {
    /// Unit normal pointing above the locus (towards green): the tangent
    /// (increasing temperature) turned clockwise in uv.
    fn normal(&self) -> [f64; 2] {
        let [tu, tv] = self.duv_dt;
        let h = tu.hypot(tv);
        [tv / h, -tu / h]
    }
}

/// The Planckian locus point at `kelvin`, and its derivative.
fn planck(kelvin: f64) -> Planck {
    let mut xyz = [0f64; 3];
    let mut dxyz = [0f64; 3];
    for (i, cmf) in CIE1931_2DEG.iter().enumerate() {
        let wavelength = (360 + i) as f64 * 1e-9;
        let exponent = C2 / (wavelength * kelvin);
        let em1 = exponent.exp_m1();
        // Planck's law without c1, which cancels in chromaticity.
        let radiance = 1. / (wavelength.powi(5) * em1);
        let d_radiance = radiance * exponent / kelvin * (em1 + 1.) / em1;
        for c in 0..3 {
            xyz[c] += cmf[c] * radiance;
            dxyz[c] += cmf[c] * d_radiance;
        }
    }
    let [x, y, z] = xyz;
    let [dx, dy, dz] = dxyz;
    let d = x + 15. * y + 3. * z;
    let dd = dx + 15. * dy + 3. * dz;
    Planck {
        uv: [4. * x / d, 6. * y / d],
        duv_dt: [
            4. * (dx * d - x * dd) / (d * d),
            6. * (dy * d - y * dd) / (d * d),
        ],
    }
}

fn xy_to_uv([x, y]: [f64; 2]) -> [f64; 2] {
    let d = -2. * x + 12. * y + 3.;
    [4. * x / d, 6. * y / d]
}

fn uv_to_xy([u, v]: [f64; 2]) -> [f64; 2] {
    let d = 2. * u - 8. * v + 4.;
    [3. * u / d, 2. * v / d]
}

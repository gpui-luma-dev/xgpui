//! Explicit Bradford adaptation between validated reference whites.
use crate::{ColorError, Result, finite, inverse, mul};

const BRADFORD: [[f64; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

/// A validated reference white: relative XYZ normalized to Y = 1, with
/// positive X, Y, Z and positive Bradford cone responses.
///
/// This is the white of a colorant matrix or XYZ coordinate system, not a
/// monitor mode or ICC label. The named whites use these chromaticities:
///
/// | Constant | xy | Source |
/// | --- | --- | --- |
/// | [`Self::D50`] | (0.3457, 0.3585) | CSS Color 4 |
/// | [`Self::D65`] | (0.3127, 0.3290) | CSS Color 4 |
/// | [`Self::ACES`] | (0.32168, 0.33767) | SMPTE ST 2065-1 (≈ D60) |
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WhitePoint {
    xyz: [f64; 3],
}
// Every constructor validates finite, positive components, so no NaN can
// occur and `PartialEq` is a full equivalence.
impl Eq for WhitePoint {}

impl WhitePoint {
    pub const D50: Self = Self::from_xy_unchecked(0.3457, 0.3585);
    pub const D65: Self = Self::from_xy_unchecked(0.3127, 0.3290);
    /// The ACES white of AP0 and AP1, close to but not exactly CIE D60.
    pub const ACES: Self = Self::from_xy_unchecked(0.32168, 0.33767);

    const fn from_xy_unchecked(x: f64, y: f64) -> Self {
        Self {
            xyz: [x / y, 1., (1. - x - y) / y],
        }
    }

    /// A white from CIE 1931 xy chromaticity. Rejects nonfinite values,
    /// `x <= 0`, `y <= 0`, `x + y >= 1`, and whites whose Bradford cone
    /// responses are not all positive.
    pub fn from_xy(x: f64, y: f64) -> Result<Self> {
        if !(x.is_finite() && y.is_finite() && x > 0. && y > 0. && x + y < 1.) {
            return Err(ColorError);
        }
        Self::validated(Self::from_xy_unchecked(x, y).xyz)
    }

    /// A white from relative XYZ with any positive Y, for example an ICC PCS
    /// illuminant. It is divided by Y; a Y = 1 input is kept exactly.
    pub fn from_xyz(xyz: [f64; 3]) -> Result<Self> {
        finite(xyz)?;
        if xyz.iter().any(|v| *v <= 0.) {
            return Err(ColorError);
        }
        Self::validated(finite(xyz.map(|v| v / xyz[1]))?)
    }

    fn validated(xyz: [f64; 3]) -> Result<Self> {
        let cone = finite(mul(BRADFORD, xyz))?;
        if xyz.iter().chain(cone.iter()).any(|v| *v <= 0.) {
            return Err(ColorError);
        }
        Ok(Self { xyz })
    }

    /// Relative XYZ normalized to Y = 1.
    pub fn xyz(self) -> [f64; 3] {
        self.xyz
    }

    /// CIE 1931 xy chromaticity.
    pub fn xy(self) -> [f64; 2] {
        let [x, y, z] = self.xyz;
        let sum = x + y + z;
        [x / sum, y / sum]
    }
}

/// Linear chromatic adaptation only. No clipping, transfer curves or alpha.
/// D50/D65 agree with CSS Color 4's Bradford conversion convention; ACES to
/// D65 matches the ACES 1.x CTL (ACES 2.0 uses CAT02 instead).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BradfordAdaptation {
    matrix: [[f64; 3]; 3],
    identity: bool,
}
impl BradfordAdaptation {
    /// Adapt from `source` to `destination`. Equal whites give the identity.
    pub fn new(source: WhitePoint, destination: WhitePoint) -> Self {
        if source == destination {
            return Self {
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                identity: true,
            };
        }
        // Validated whites have positive cone responses, so the ratios exist,
        // and they stay finite: positive cones bound a Y = 1 white to about
        // X < 3.3 and Z < 20, and the smallest reachable response is about
        // 5e-17 (rounding near the cone boundary), so every ratio is below
        // about 1e18. Whites that close to the boundary give finite but
        // extreme matrices; `apply` still rejects overflowing results.
        let a = mul(BRADFORD, source.xyz());
        let b = mul(BRADFORD, destination.xyz());
        let scaled: [[f64; 3]; 3] = std::array::from_fn(|i| BRADFORD[i].map(|v| v * b[i] / a[i]));
        let inv = inverse(BRADFORD);
        let matrix = std::array::from_fn(|i| {
            std::array::from_fn(|j| (0..3).map(|k| inv[i][k] * scaled[k][j]).sum())
        });
        Self {
            matrix,
            identity: false,
        }
    }
    pub fn matrix(self) -> [[f64; 3]; 3] {
        self.matrix
    }
    /// Adapt finite relative XYZ; negative and above-one values are retained.
    /// Reject nonfinite inputs and arithmetic overflow.
    pub fn apply(self, xyz: [f64; 3]) -> Result<[f64; 3]> {
        finite(xyz)?;
        if self.identity {
            return Ok(xyz);
        }
        finite(mul(self.matrix, xyz))
    }
    /// Adapt each column of a row-major RGB → XYZ colorant matrix.
    /// The supplied matrix must be relative to this adaptation's source white.
    pub fn apply_colorants(self, matrix: [[f64; 3]; 3]) -> Result<[[f64; 3]; 3]> {
        for row in matrix {
            finite(row)?;
        }
        let mut result = [[0.; 3]; 3];
        for column in 0..3 {
            let adapted = self.apply(std::array::from_fn(|row| matrix[row][column]))?;
            for row in 0..3 {
                result[row][column] = adapted[row];
            }
        }
        Ok(result)
    }
}

//! ICC v4 export for the white-balance tab: a working space's matrix/TRC
//! profile, at its own white or at the white picked on the diagram, written
//! with `xgpui_color::icc::IccRgbProfile::encode_v4` and parsed back to check.
use xgpui_color::icc::{IccProfileInfo, IccRgbProfile};
use xgpui_color::{ACES_AP1, ParametricCurve, RgbCurve, RgbDefinition, RgbSpace, WhitePoint};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportSpace {
    Srgb,
    DisplayP3,
    Rec2020,
    AcesCg,
}

impl ExportSpace {
    pub(crate) const ALL: [Self; 4] = [Self::Srgb, Self::DisplayP3, Self::Rec2020, Self::AcesCg];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Srgb => "sRGB",
            Self::DisplayP3 => "Display P3",
            Self::Rec2020 => "BT.2020",
            Self::AcesCg => "ACEScg",
        }
    }

    fn file_stem(self) -> &'static str {
        match self {
            Self::Srgb => "srgb",
            Self::DisplayP3 => "display-p3",
            Self::Rec2020 => "bt2020",
            Self::AcesCg => "acescg",
        }
    }

    fn curve(self) -> RgbCurve {
        match self {
            Self::Srgb | Self::DisplayP3 => RgbCurve::Srgb,
            // BT.709/BT.2020 inverse OETF.
            Self::Rec2020 => RgbCurve::Parametric(
                ParametricCurve::new([
                    1. / 0.45,
                    1. / 1.099,
                    0.099 / 1.099,
                    1. / 4.5,
                    0.081,
                    0.,
                    0.,
                ])
                .expect("valid BT.2020 curve"),
            ),
            Self::AcesCg => RgbCurve::Linear,
        }
    }

    /// xy primaries: red, green, blue.
    fn primaries(self) -> [[f64; 2]; 3] {
        let space = match self {
            Self::AcesCg => return ACES_AP1,
            Self::Srgb => RgbSpace::Srgb,
            Self::DisplayP3 => RgbSpace::DisplayP3,
            Self::Rec2020 => RgbSpace::Rec2020,
        };
        let m = space.linear_to_xyz_matrix();
        let xy = |j: usize| {
            let sum = m[0][j] + m[1][j] + m[2][j];
            [m[0][j] / sum, m[1][j] / sum]
        };
        [xy(0), xy(1), xy(2)]
    }

    /// The space's primaries and curve at `white`, or at its own white.
    pub(crate) fn definition(self, white: Option<WhitePoint>) -> Result<RgbDefinition, String> {
        let curves = [0, 1, 2].map(|_| self.curve());
        match (self, white) {
            (Self::AcesCg, None) => Ok(RgbDefinition::acescg()),
            (_, None) => RgbDefinition::new_d65(
                match self {
                    Self::Srgb => RgbSpace::Srgb,
                    Self::DisplayP3 => RgbSpace::DisplayP3,
                    _ => RgbSpace::Rec2020,
                }
                .linear_to_xyz_matrix(),
                curves,
            )
            .map_err(|e| e.to_string()),
            (_, Some(white)) => RgbDefinition::from_primaries(self.primaries(), white, curves)
                .map_err(|e| format!("{} primaries at this white: {e}", self.label())),
        }
    }
}

/// An encoded profile and what parsing it back gave.
pub(crate) struct Exported {
    pub(crate) bytes: Vec<u8>,
    pub(crate) file_name: String,
    pub(crate) description: String,
    /// Largest difference between the D65 matrix written and the one parsed.
    pub(crate) matrix_error: f64,
}

/// Encode `space`, at `white` (with its CCT/Duv for the name) or its own white.
pub(crate) fn export(
    space: ExportSpace,
    white: Option<(WhitePoint, f64, f64)>,
    created: [u16; 6],
) -> Result<Exported, String> {
    let definition = space.definition(white.map(|(w, ..)| w))?;
    let (description, file_name) = match white {
        Some((_, kelvin, duv)) => (
            format!(
                "{} primaries, {kelvin:.0} K Duv {duv:+.4} white",
                space.label()
            ),
            format!("{}-{kelvin:.0}K.icc", space.file_stem()),
        ),
        None => (
            format!("{} (xgpui color-lab)", space.label()),
            format!("{}.icc", space.file_stem()),
        ),
    };
    let bytes = IccRgbProfile::encode_v4(
        &definition,
        IccProfileInfo {
            description: &description,
            copyright: "No copyright, use freely",
            created,
        },
    )
    .map_err(|e| e.to_string())?;
    let parsed = IccRgbProfile::parse(&bytes).map_err(|e| e.to_string())?;
    let (a, b) = (
        definition.linear_to_xyz_d65_matrix(),
        parsed.rgb_definition().linear_to_xyz_d65_matrix(),
    );
    let matrix_error = a
        .as_flattened()
        .iter()
        .zip(b.as_flattened())
        .map(|(x, y)| (x - y).abs())
        .fold(0., f64::max);
    Ok(Exported {
        bytes,
        file_name,
        description,
        matrix_error,
    })
}

/// The current UTC time as ICC header fields.
pub(crate) fn utc_now() -> [u16; 6] {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rest) = (seconds / 86400, seconds % 86400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    [
        year as u16,
        month as u16,
        day as u16,
        (rest / 3600) as u16,
        (rest / 60 % 60) as u16,
        (rest % 60) as u16,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use xgpui_color::cct::Cct;

    #[test]
    fn every_space_exports_at_its_own_and_a_picked_white() {
        let warm = Cct::new(3200., -0.004).unwrap();
        let picked = (warm.white_point().unwrap(), warm.kelvin(), warm.duv());
        for space in ExportSpace::ALL {
            for white in [None, Some(picked)] {
                let exported = export(space, white, [2026, 12, 2, 0, 0, 0]).unwrap();
                assert!(exported.matrix_error < 1. / 65536., "{space:?}");
                assert!(exported.file_name.ends_with(".icc"));
            }
        }
        let named = export(ExportSpace::Srgb, Some(picked), [2026, 12, 2, 0, 0, 0]).unwrap();
        assert_eq!(named.file_name, "srgb-3200K.icc");
        assert_eq!(
            named.description,
            "sRGB primaries, 3200 K Duv -0.0040 white"
        );
    }

    #[test]
    fn standard_spaces_keep_their_white() {
        // At its own white, sRGB maps RGB(1,1,1) to D65.
        let srgb = ExportSpace::Srgb.definition(None).unwrap();
        let white: Vec<f64> = srgb
            .linear_to_xyz_d65_matrix()
            .iter()
            .map(|row| row.iter().sum())
            .collect();
        for (a, b) in white.iter().zip(WhitePoint::D65.xyz()) {
            assert!((a - b).abs() < 1e-12);
        }
    }

    #[test]
    fn utc_now_is_a_valid_date() {
        let [year, month, day, hour, minute, second] = utc_now();
        assert!(year >= 2024 && (1..=12).contains(&month) && (1..=31).contains(&day));
        assert!(hour < 24 && minute < 60 && second < 60);
    }
}

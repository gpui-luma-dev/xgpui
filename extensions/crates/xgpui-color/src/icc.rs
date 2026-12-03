//! Optional bounded RGB matrix/TRC profiles: moxcms parses, this crate evaluates
//! and writes.
use crate::{
    BradfordAdaptation, ColorError, ParametricCurve, RgbCurve, RgbDefinition, SampledCurve,
    WhitePoint, finite, mul,
};
use moxcms::{ColorProfile, DataColorSpace, ParsingOptions, ToneReprCurve};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IccError {
    Limit,
    Unsupported,
    Malformed,
    InvalidColor,
}
impl fmt::Display for IccError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Limit => "ICC profile exceeds bounded adapter limits",
            Self::Unsupported => "unsupported ICC profile or metadata",
            Self::Malformed => "malformed ICC profile",
            Self::InvalidColor => "invalid ICC color definition or pixel",
        })
    }
}
impl std::error::Error for IccError {}
impl From<ColorError> for IccError {
    fn from(_: ColorError) -> Self {
        Self::InvalidColor
    }
}
type Result<T> = std::result::Result<T, IccError>;

/// Validated SDR RGB matrix/TRC profile. No file decoding, transform engine,
/// monitor selection, rendering intents, or black-point compensation.
#[derive(Clone, Debug)]
pub struct IccRgbProfile {
    definition: RgbDefinition,
    colorants: [[f64; 3]; 3],
    pcs_white: [f64; 3],
}
impl IccRgbProfile {
    pub const MAX_PROFILE_BYTES: usize = 512 * 1024;
    pub const MAX_TAGS: usize = 32;
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        preflight(bytes)?;
        let profile = ColorProfile::new_from_slice_with_options(
            bytes,
            ParsingOptions {
                max_profile_size: Self::MAX_PROFILE_BYTES + 1,
                max_allowed_clut_size: 0,
                max_allowed_trc_size: SampledCurve::MAX_SAMPLES,
            },
        )
        .map_err(|_| IccError::Malformed)?;
        if profile.color_space != DataColorSpace::Rgb
            || profile.pcs != DataColorSpace::Xyz
            || profile.cicp.is_some()
        {
            return Err(IccError::Unsupported);
        }
        let convert = |curve: Option<ToneReprCurve>| -> Result<RgbCurve> {
            match curve.ok_or(IccError::Malformed)? {
                ToneReprCurve::Lut(values) => match values.len() {
                    0 => Ok(RgbCurve::Linear),
                    1 => {
                        let gamma = f64::from(values[0]) / 256.;
                        if gamma <= 0. {
                            return Err(IccError::InvalidColor);
                        }
                        Ok(RgbCurve::Gamma(gamma))
                    }
                    _ => Ok(RgbCurve::Sampled(SampledCurve::new(values)?)),
                },
                ToneReprCurve::Parametric(values) => {
                    // s15Fixed16 coefficients with |value|<128 are exact in f32.
                    // Reject larger ones rather than accept parser precision loss.
                    if values.iter().any(|v| !v.is_finite() || v.abs() >= 128.) {
                        return Err(IccError::Unsupported);
                    }
                    let p: Vec<f64> = values.into_iter().map(f64::from).collect();
                    let coefficients = match p.as_slice() {
                        [g] => [*g, 1., 0., 0., 0., 0., 0.],
                        [g, a, b, c, d] => [*g, *a, *b, *c, *d, 0., 0.],
                        [g, a, b, c, d, e, f] => [*g, *a, *b, *c, *d, *e, *f],
                        _ => return Err(IccError::Unsupported),
                    };
                    Ok(RgbCurve::Parametric(ParametricCurve::new(coefficients)?))
                }
            }
        };
        let curves = [
            convert(profile.red_trc)?,
            convert(profile.green_trc)?,
            convert(profile.blue_trc)?,
        ];
        let columns = [
            profile.red_colorant,
            profile.green_colorant,
            profile.blue_colorant,
        ]
        .map(|v| [v.x, v.y, v.z]);
        let colorants = std::array::from_fn(|i| std::array::from_fn(|j| columns[j][i]));
        let pcs_white = [
            profile.white_point.x,
            profile.white_point.y,
            profile.white_point.z,
        ];
        // Matrix tags already describe the PCS. chad describes their history;
        // applying it again would double-adapt. Use the header PCS illuminant,
        // not the media-white tag or matrix sum, as the adaptation reference.
        // Real profiles need not map RGB(1,1,1) exactly to that reference white.
        // The header illuminant is encoded with Y = 1; reject any other.
        if pcs_white[1] != 1. {
            return Err(ColorError.into());
        }
        let white = WhitePoint::from_xyz(pcs_white)?;
        let definition = RgbDefinition::from_relative_xyz_matrix(colorants, curves, white)?;
        Ok(Self {
            definition,
            colorants,
            pcs_white,
        })
    }
    pub fn rgb_definition(&self) -> &RgbDefinition {
        &self.definition
    }
    pub fn into_rgb_definition(self) -> RgbDefinition {
        self.definition
    }
    pub fn pcs_white(&self) -> [f64; 3] {
        self.pcs_white
    }
    pub fn colorants(&self) -> [[f64; 3]; 3] {
        self.colorants
    }
    /// Decode bounded encoded RGB into the profile's relative XYZ PCS.
    /// Alpha stays with the caller. No clipping of XYZ/working RGB.
    pub fn decode_to_pcs(&self, rgb: [f64; 3]) -> Result<[f64; 3]> {
        if rgb
            .iter()
            .any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
        {
            return Err(IccError::InvalidColor);
        }
        let c = self.definition.curves();
        Ok(finite(mul(
            self.colorants,
            [
                c[0].decode(rgb[0])?,
                c[1].decode(rgb[1])?,
                c[2].decode(rgb[2])?,
            ],
        ))?)
    }
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<usize> {
    let data = bytes.get(offset..offset + 4).ok_or(IccError::Malformed)?;
    Ok(u32::from_be_bytes(data.try_into().map_err(|_| IccError::Malformed)?) as usize)
}
fn preflight(bytes: &[u8]) -> Result<()> {
    if bytes.len() > IccRgbProfile::MAX_PROFILE_BYTES {
        return Err(IccError::Limit);
    }
    if bytes.len() < 132 || u32_at(bytes, 0)? != bytes.len() || &bytes[36..40] != b"acsp" {
        return Err(IccError::Malformed);
    }
    if ![2, 4].contains(&bytes[8])
        || ![b"mntr", b"scnr"].contains(&bytes[12..16].try_into().map_err(|_| IccError::Malformed)?)
        || &bytes[16..20] != b"RGB "
        || &bytes[20..24] != b"XYZ "
    {
        return Err(IccError::Unsupported);
    }
    for (at, expected) in [(68, 0x0000f6d6usize), (72, 0x00010000), (76, 0x0000d32d)] {
        if u32_at(bytes, at)? != expected {
            return Err(IccError::Unsupported);
        }
    }
    let count = u32_at(bytes, 128)?;
    if count > IccRgbProfile::MAX_TAGS {
        return Err(IccError::Limit);
    }
    let end = 132 + count * 12;
    if end > bytes.len() {
        return Err(IccError::Malformed);
    }
    let mut signatures = Vec::with_capacity(count);
    let mut ranges = Vec::with_capacity(count);
    for index in 0..count {
        let at = 132 + index * 12;
        let sig = &bytes[at..at + 4];
        let offset = u32_at(bytes, at + 4)?;
        let size = u32_at(bytes, at + 8)?;
        let finish = offset.checked_add(size).ok_or(IccError::Malformed)?;
        if offset < end
            || offset % 4 != 0
            || size < 8
            || finish > bytes.len()
            || signatures.contains(&sig)
        {
            return Err(IccError::Malformed);
        }
        for &(a, b) in &ranges {
            if offset < b && a < finish && (a, b) != (offset, finish) {
                return Err(IccError::Malformed);
            }
        }
        signatures.push(sig);
        ranges.push((offset, finish));
        if ![
            b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC", b"bTRC", b"wtpt", b"chad", b"desc",
            b"cprt", b"dmnd", b"dmdd", b"chrm", b"lumi", b"meas", b"bkpt", b"tech", b"vued",
        ]
        .contains(&sig.try_into().map_err(|_| IccError::Malformed)?)
        {
            return Err(IccError::Unsupported);
        }
        // Descriptive/display-measurement metadata does not alter this adapter's
        // relative matrix/TRC decoding. In particular, do not apply black-point
        // compensation or absolute display luminance to supplied source pixels.
        if [
            b"desc", b"cprt", b"dmnd", b"dmdd", b"chrm", b"lumi", b"meas", b"bkpt", b"tech",
            b"vued",
        ]
        .contains(&sig.try_into().map_err(|_| IccError::Malformed)?)
            && size > 4096
        {
            return Err(IccError::Limit);
        }
        if [b"rTRC", b"gTRC", b"bTRC"].contains(&sig.try_into().map_err(|_| IccError::Malformed)?) {
            let kind = &bytes[offset..offset + 4];
            if kind == b"curv" {
                if size < 12 {
                    return Err(IccError::Malformed);
                }
                let entries = u32_at(bytes, offset + 8)?;
                if entries > SampledCurve::MAX_SAMPLES {
                    return Err(IccError::Limit);
                }
                if 12 + entries * 2 > size {
                    return Err(IccError::Malformed);
                }
            } else if kind == b"para" {
                if size < 12 {
                    return Err(IccError::Malformed);
                }
                let function = u16::from_be_bytes([bytes[offset + 8], bytes[offset + 9]]);
                if ![0, 3, 4].contains(&function) {
                    return Err(IccError::Unsupported);
                }
                let params = match function {
                    0 => 1,
                    3 => 5,
                    _ => 7,
                };
                if size < 12 + params * 4 {
                    return Err(IccError::Malformed);
                }
                for i in 0..params {
                    let start = offset + 12 + i * 4;
                    let coefficient = i32::from_be_bytes(
                        bytes[start..start + 4]
                            .try_into()
                            .map_err(|_| IccError::Malformed)?,
                    );
                    if f64::from(coefficient).abs() >= 128. * 65536. {
                        return Err(IccError::Unsupported);
                    }
                }
            } else {
                return Err(IccError::Unsupported);
            }
        }
    }
    Ok(())
}

/// Text and creation time for a written profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IccProfileInfo<'a> {
    /// The `desc` tag: the name applications show.
    pub description: &'a str,
    /// The `cprt` tag.
    pub copyright: &'a str,
    /// UTC creation time for the header: year, month, day, hour, minute, second.
    /// The caller supplies it so output is reproducible.
    pub created: [u16; 6],
}

impl IccRgbProfile {
    /// Longest description or copyright, in UTF-16 code units. It keeps each
    /// text tag within the 4 KiB [`Self::parse`] admits for informational tags.
    pub const MAX_TEXT_UNITS: usize = 2034;

    /// Encode `definition` as an ICC v4.4 display (`mntr`) matrix/TRC profile
    /// that [`Self::parse`] accepts.
    ///
    /// The profile follows the ICC v4 conventions for display profiles:
    /// - The XYZ/D50 PCS. The colorants (`rXYZ`, `gXYZ`, `bXYZ`) are this
    ///   definition's D65 matrix, Bradford-adapted to the encoded D50 header
    ///   illuminant, and `chad` records that D65 to D50 adaptation.
    ///   [`RgbDefinition`] keeps only D65-relative colorants, not the white
    ///   it was built from, so `chad` names D65 as the source white even for
    ///   a space defined at another white (ACEScg, ProPhoto, a custom white).
    ///   Relative colorimetric and perceptual transforms are exact; an
    ///   absolute colorimetric CMM that undoes `chad` gets D65 as the
    ///   unadapted white.
    /// - `wtpt` is the D50 PCS white, as v4 requires when `chad` is present.
    /// - Curves keep their form: linear is an empty `curv`; a gamma that is a
    ///   multiple of 1/256 is a one-entry `curv`, and any other is `para`
    ///   function 0; sRGB is `para` function 3 with the IEC 61966-2-1
    ///   coefficients; sampled curves are `curv` tables; parametric curves
    ///   are `para` function 0, 3 or 4. Equal curves share one tag.
    /// - `desc` and `cprt` are `mluc` (en-US). The profile ID is left zero
    ///   (not computed), which v4 permits.
    ///
    /// Encoding rounds each number to s15Fixed16 (1/65536), so parsing the
    /// result back gives colorants and parametric curves within about that
    /// step of the input, not bit-identical values. ICC curves cover 0 to 1:
    /// the signed extension of sRGB and gamma curves is not represented.
    ///
    /// Rejects `para` values of magnitude 128 or more ([`IccError::Unsupported`],
    /// as [`Self::parse`] does). That covers parametric curves and gammas
    /// that are not a multiple of 1/256; a gamma that is one is written as a
    /// one-entry `curv` and admits values up to 255. Also rejects text longer
    /// than [`Self::MAX_TEXT_UNITS`] ([`IccError::Limit`]), a date that does
    /// not exist, such as 31 April or 29 February 2026
    /// ([`IccError::Unsupported`]), and anything that would not parse back.
    pub fn encode_v4(definition: &RgbDefinition, info: IccProfileInfo<'_>) -> Result<Vec<u8>> {
        let [year, month, day, hour, minute, second] = info.created;
        if year == 0
            || !(1..=12).contains(&month)
            || !(1..=days_in_month(year, month)).contains(&day)
            || hour > 23
            || minute > 59
            || second > 59
        {
            return Err(IccError::Unsupported);
        }
        let pcs = icc_d50();
        let adaptation = BradfordAdaptation::new(WhitePoint::D65, WhitePoint::from_xyz(pcs)?);
        let colorants = adaptation.apply_colorants(definition.linear_to_xyz_d65_matrix())?;

        let mut tags: Vec<([u8; 4], Vec<u8>)> = vec![
            (*b"desc", mluc(info.description)?),
            (*b"cprt", mluc(info.copyright)?),
            (*b"wtpt", xyz_tag(pcs)?),
            (*b"chad", sf32_tag(adaptation.matrix())?),
        ];
        for (signature, column) in [(*b"rXYZ", 0), (*b"gXYZ", 1), (*b"bXYZ", 2)] {
            tags.push((signature, xyz_tag(colorants.map(|row| row[column]))?));
        }
        for (signature, curve) in [*b"rTRC", *b"gTRC", *b"bTRC"]
            .into_iter()
            .zip(definition.curves())
        {
            tags.push((signature, trc_tag(curve)?));
        }

        // Header, tag table, then 4-byte-aligned tag data. Identical data is
        // written once and shared, which the parser admits for exact ranges.
        let table_end = 132 + tags.len() * 12;
        let mut data: Vec<u8> = Vec::new();
        let mut placed: Vec<(usize, usize)> = Vec::with_capacity(tags.len());
        for (index, (_, bytes)) in tags.iter().enumerate() {
            let shared = (0..index).find(|&other| tags[other].1 == *bytes);
            let place = match shared {
                Some(other) => placed[other],
                None => {
                    let offset = table_end + data.len();
                    data.extend_from_slice(bytes);
                    data.resize(data.len().next_multiple_of(4), 0);
                    (offset, bytes.len())
                }
            };
            placed.push(place);
        }
        let size = table_end + data.len();
        if size > Self::MAX_PROFILE_BYTES {
            return Err(IccError::Limit);
        }
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(&(size as u32).to_be_bytes());
        out.extend_from_slice(&[0; 4]); // preferred CMM: none
        out.extend_from_slice(&[4, 0x40, 0, 0]); // version 4.4
        out.extend_from_slice(b"mntrRGB XYZ ");
        for value in info.created {
            out.extend_from_slice(&value.to_be_bytes());
        }
        out.extend_from_slice(b"acsp");
        // Platform, flags, manufacturer, model, attributes and rendering
        // intent (perceptual) are all zero.
        out.resize(68, 0);
        for value in pcs {
            out.extend_from_slice(&s15_fixed16(value)?.to_be_bytes());
        }
        // Creator, profile ID (not computed) and reserved bytes.
        out.resize(128, 0);
        out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
        for ((signature, _), (offset, length)) in tags.iter().zip(&placed) {
            out.extend_from_slice(signature);
            out.extend_from_slice(&(*offset as u32).to_be_bytes());
            out.extend_from_slice(&(*length as u32).to_be_bytes());
        }
        out.extend_from_slice(&data);
        debug_assert_eq!(out.len(), size);
        // Guarantee the output is something this crate reads back.
        Self::parse(&out)?;
        Ok(out)
    }
}

/// Days in `month` (1–12) of the Gregorian `year`.
fn days_in_month(year: u16, month: u16) -> u16 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => 31,
    }
}

/// The ICC PCS illuminant as every profile header encodes it: 0.9642, 1 and
/// 0.8249 rounded to s15Fixed16. The parser requires exactly these values.
fn icc_d50() -> [f64; 3] {
    [0x0000_f6d6, 0x0001_0000, 0x0000_d32d].map(|v: i32| f64::from(v) / 65536.)
}

fn s15_fixed16(value: f64) -> Result<i32> {
    let scaled = (value * 65536.).round();
    if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&scaled) {
        return Err(IccError::Unsupported);
    }
    Ok(scaled as i32)
}

fn tag_header(kind: &[u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(kind);
    out.extend_from_slice(&[0; 4]);
    out
}

fn xyz_tag(xyz: [f64; 3]) -> Result<Vec<u8>> {
    let mut out = tag_header(b"XYZ ");
    for value in xyz {
        out.extend_from_slice(&s15_fixed16(value)?.to_be_bytes());
    }
    Ok(out)
}

fn sf32_tag(matrix: [[f64; 3]; 3]) -> Result<Vec<u8>> {
    let mut out = tag_header(b"sf32");
    for value in matrix.as_flattened() {
        out.extend_from_slice(&s15_fixed16(*value)?.to_be_bytes());
    }
    Ok(out)
}

fn mluc(text: &str) -> Result<Vec<u8>> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() > IccRgbProfile::MAX_TEXT_UNITS {
        return Err(IccError::Limit);
    }
    let mut out = tag_header(b"mluc");
    out.extend_from_slice(&1u32.to_be_bytes()); // one record
    out.extend_from_slice(&12u32.to_be_bytes()); // record size
    out.extend_from_slice(b"enUS");
    out.extend_from_slice(&(units.len() as u32 * 2).to_be_bytes());
    out.extend_from_slice(&28u32.to_be_bytes()); // string offset in the tag
    for unit in units {
        out.extend_from_slice(&unit.to_be_bytes());
    }
    Ok(out)
}

fn trc_tag(curve: &RgbCurve) -> Result<Vec<u8>> {
    let para = |function: u16, values: &[f64]| -> Result<Vec<u8>> {
        // The parser's bound, which keeps its f32 coefficients exact.
        if values.iter().any(|v| !v.is_finite() || v.abs() >= 128.) {
            return Err(IccError::Unsupported);
        }
        let mut out = tag_header(b"para");
        out.extend_from_slice(&function.to_be_bytes());
        out.extend_from_slice(&[0; 2]);
        for value in values {
            out.extend_from_slice(&s15_fixed16(*value)?.to_be_bytes());
        }
        Ok(out)
    };
    let curv = |entries: &[u16]| {
        let mut out = tag_header(b"curv");
        out.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for entry in entries {
            out.extend_from_slice(&entry.to_be_bytes());
        }
        out
    };
    match curve {
        RgbCurve::Linear => Ok(curv(&[])),
        RgbCurve::Gamma(gamma) => {
            let fixed = gamma * 256.;
            if fixed.fract() == 0. && (1. ..=65535.).contains(&fixed) {
                Ok(curv(&[fixed as u16]))
            } else {
                para(0, &[*gamma])
            }
        }
        RgbCurve::Srgb => para(3, &[2.4, 1. / 1.055, 0.055 / 1.055, 1. / 12.92, 0.04045]),
        RgbCurve::Sampled(table) => Ok(curv(table.samples())),
        RgbCurve::Parametric(curve) => match curve.coefficients() {
            [g, 1., 0., 0., 0., 0., 0.] => para(0, &[g]),
            [g, a, b, c, d, 0., 0.] => para(3, &[g, a, b, c, d]),
            all => para(4, &all),
        },
    }
}

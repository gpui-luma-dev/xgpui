#![cfg(feature = "icc")]
//! ICC v4 writer: round trips through `IccRgbProfile::parse`, structure, and
//! cross-checks against moxcms and published v4 profiles.
use moxcms::{ColorProfile, Layout, ProfileText, TransformOptions};
use xgpui_color::icc::{IccError, IccProfileInfo, IccRgbProfile};
use xgpui_color::{ParametricCurve, RgbCurve, RgbDefinition, RgbSpace, SampledCurve};

/// One s15Fixed16 step.
const STEP: f64 = 1. / 65536.;

const INFO: IccProfileInfo<'static> = IccProfileInfo {
    description: "xgpui test",
    copyright: "No copyright, use freely",
    created: [2026, 12, 2, 9, 30, 0],
};

fn encode(definition: &RgbDefinition) -> Vec<u8> {
    IccRgbProfile::encode_v4(definition, INFO).unwrap()
}

fn named(space: RgbSpace, curve: RgbCurve) -> RgbDefinition {
    RgbDefinition::new_d65(
        space.linear_to_xyz_matrix(),
        [0, 1, 2].map(|_| curve.clone()),
    )
    .unwrap()
}

/// BT.2020 inverse OETF as `para` function 3, with the 12-bit constants
/// `RgbSpace::Rec2020` uses.
fn bt709_curve() -> RgbCurve {
    RgbCurve::Parametric(
        ParametricCurve::new([
            1. / 0.45,
            1. / 1.09929682680944,
            0.09929682680944 / 1.09929682680944,
            1. / 4.5,
            0.018053968510807 * 4.5,
            0.,
            0.,
        ])
        .unwrap(),
    )
}

fn definitions() -> Vec<(&'static str, RgbDefinition)> {
    let sampled = RgbCurve::Sampled(
        SampledCurve::new(
            (0..1024)
                .map(|i| ((i as f64 / 1023.).powf(2.6) * 65535.).round() as u16)
                .collect(),
        )
        .unwrap(),
    );
    // Function 4: offset toe and shoulder, as some camera profiles carry.
    let offset = RgbCurve::Parametric(
        ParametricCurve::new([2.2, 0.95, 0.05, 0.08, 0.04, -0.002, 0.001]).unwrap(),
    );
    vec![
        ("sRGB", named(RgbSpace::Srgb, RgbCurve::Srgb)),
        ("Display P3", named(RgbSpace::DisplayP3, RgbCurve::Srgb)),
        ("BT.2020", named(RgbSpace::Rec2020, bt709_curve())),
        (
            "Adobe RGB",
            named(RgbSpace::AdobeRgb1998, RgbCurve::Gamma(563. / 256.)),
        ),
        (
            "ProPhoto",
            named(RgbSpace::ProPhotoRgb, RgbCurve::Gamma(1.8)),
        ),
        ("ACEScg", RgbDefinition::acescg()),
        ("ACES2065-1", RgbDefinition::aces2065_1()),
        (
            "mixed curves",
            RgbDefinition::new_d65(
                RgbSpace::Srgb.linear_to_xyz_matrix(),
                [sampled, offset, RgbCurve::Gamma(2.)],
            )
            .unwrap(),
        ),
    ]
}

#[test]
fn written_profiles_parse_back_within_quantization() {
    let mut worst_matrix = 0f64;
    let mut worst_curve = 0f64;
    for (name, definition) in definitions() {
        let bytes = encode(&definition);
        let parsed = IccRgbProfile::parse(&bytes).unwrap();
        let back = parsed.rgb_definition();
        // Each colorant is rounded once to s15Fixed16 (half a step) in D50,
        // then Bradford-adapted back to D65; the adaptation's rows sum to
        // at most about 1.1 in magnitude, so allow one full step.
        let (a, b) = (
            definition.linear_to_xyz_d65_matrix(),
            back.linear_to_xyz_d65_matrix(),
        );
        for (row_a, row_b) in a.iter().zip(b) {
            for (x, y) in row_a.iter().zip(row_b) {
                worst_matrix = worst_matrix.max((x - y).abs());
                assert!((x - y).abs() < STEP, "{name}: {a:?} vs {b:?}");
            }
        }
        // Curves: sampled tables and u8Fixed8 gammas are exact. Parametric
        // coefficients are rounded by at most half a step each; for these
        // curves that moves a decoded value by less than one step.
        for (channel, (curve, curve_back)) in
            definition.curves().iter().zip(back.curves()).enumerate()
        {
            for i in 0..=1024 {
                let x = i as f64 / 1024.;
                let (expected, actual) = (curve.decode(x).unwrap(), curve_back.decode(x).unwrap());
                worst_curve = worst_curve.max((expected - actual).abs());
                assert!(
                    (expected - actual).abs() < STEP,
                    "{name} channel {channel} at {x}: {expected} vs {actual}"
                );
            }
        }
    }
    eprintln!("round trip: worst matrix {worst_matrix:e}, worst curve {worst_curve:e}");
}

#[test]
fn curves_keep_their_encoding() {
    for (name, definition) in definitions() {
        let parsed = IccRgbProfile::parse(&encode(&definition)).unwrap();
        for (curve, back) in definition
            .curves()
            .iter()
            .zip(parsed.rgb_definition().curves())
        {
            match (curve, back) {
                (RgbCurve::Linear, RgbCurve::Linear) => {}
                (RgbCurve::Sampled(a), RgbCurve::Sampled(b)) => assert_eq!(a, b, "{name}"),
                // 563/256 and 2 are u8Fixed8 values: one-entry curv, exact.
                (RgbCurve::Gamma(a), RgbCurve::Gamma(b)) => assert_eq!(a, b, "{name}"),
                // 1.8 is not, so it is para function 0.
                (RgbCurve::Gamma(g), RgbCurve::Parametric(p)) => {
                    let [pg, rest @ ..] = p.coefficients();
                    assert!((g - pg).abs() <= STEP / 2. && rest == [1., 0., 0., 0., 0., 0.]);
                }
                (RgbCurve::Srgb, RgbCurve::Parametric(p)) => {
                    let expected = [2.4, 1. / 1.055, 0.055 / 1.055, 1. / 12.92, 0.04045, 0., 0.];
                    for (a, b) in expected.iter().zip(p.coefficients()) {
                        assert!((a - b).abs() <= STEP / 2., "{name}: {p:?}");
                    }
                }
                (RgbCurve::Parametric(a), RgbCurve::Parametric(b)) => {
                    for (x, y) in a.coefficients().iter().zip(b.coefficients()) {
                        assert!((x - y).abs() <= STEP / 2., "{name}: {a:?} vs {b:?}");
                    }
                }
                other => panic!("{name}: {other:?}"),
            }
        }
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn tags(bytes: &[u8]) -> Vec<([u8; 4], usize, usize)> {
    (0..u32_at(bytes, 128) as usize)
        .map(|i| {
            let at = 132 + i * 12;
            (
                bytes[at..at + 4].try_into().unwrap(),
                u32_at(bytes, at + 4) as usize,
                u32_at(bytes, at + 8) as usize,
            )
        })
        .collect()
}

fn fixed(bytes: &[u8], at: usize) -> f64 {
    f64::from(i32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())) / 65536.
}

#[test]
fn header_and_tags_follow_icc_v4_display_conventions() {
    let definitions = definitions();
    let srgb = encode(&definitions[0].1);
    assert_eq!(u32_at(&srgb, 0) as usize, srgb.len());
    assert_eq!(srgb.len() % 4, 0);
    assert_eq!(&srgb[8..12], &[4, 0x40, 0, 0]);
    assert_eq!(&srgb[12..24], b"mntrRGB XYZ ");
    assert_eq!(&srgb[24..36], &[0x07, 0xea, 0, 12, 0, 2, 0, 9, 0, 30, 0, 0]);
    assert_eq!(&srgb[36..40], b"acsp");
    assert_eq!(
        &srgb[68..80],
        &[0, 0, 0xf6, 0xd6, 0, 1, 0, 0, 0, 0, 0xd3, 0x2d]
    );
    // Profile ID: zero, not computed.
    assert!(srgb[84..100].iter().all(|&b| b == 0));
    let table = tags(&srgb);
    let signatures: Vec<&[u8]> = table.iter().map(|(s, ..)| s.as_slice()).collect();
    assert_eq!(
        signatures,
        [
            b"desc", b"cprt", b"wtpt", b"chad", b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC",
            b"bTRC"
        ]
    );
    for &(signature, offset, _) in &table {
        assert_eq!(offset % 4, 0, "{signature:?}");
    }
    let find = |s: &[u8; 4]| table.iter().find(|(t, ..)| t == s).copied().unwrap();
    // Equal curves share one tag.
    assert_eq!(find(b"rTRC").1, find(b"gTRC").1);
    assert_eq!(find(b"rTRC").1, find(b"bTRC").1);
    // v4 display: wtpt is the D50 PCS white.
    let (_, wtpt, _) = find(b"wtpt");
    assert_eq!(&srgb[wtpt..wtpt + 4], b"XYZ ");
    assert_eq!(&srgb[wtpt + 8..wtpt + 20], &srgb[68..80]);
    // chad is the Bradford adaptation from D65 to the header's D50: it maps
    // D65 to the PCS white, to the rounding of its s15Fixed16 entries.
    let (_, chad, _) = find(b"chad");
    assert_eq!(&srgb[chad..chad + 4], b"sf32");
    let d65 = xgpui_color::WhitePoint::D65.xyz();
    for row in 0..3 {
        let mapped: f64 = (0..3)
            .map(|j| fixed(&srgb, chad + 8 + 12 * row + 4 * j) * d65[j])
            .sum();
        assert!(
            (mapped - fixed(&srgb, 68 + 4 * row)).abs() < 2. * STEP,
            "chad row {row}"
        );
    }
    // Different curves get their own tags.
    let mixed = encode(&definitions[7].1);
    let table = tags(&mixed);
    let curves: Vec<usize> = table.iter().skip(7).map(|t| t.1).collect();
    assert!(curves[0] != curves[1] && curves[1] != curves[2] && curves[0] != curves[2]);
    // Output is reproducible.
    assert_eq!(encode(&definitions[0].1), srgb);
}

fn text(text: &Option<ProfileText>) -> String {
    match text {
        Some(ProfileText::Localizable(records)) => records[0].value.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn moxcms_reads_the_same_profile() {
    for (name, definition) in definitions() {
        let bytes = encode(&definition);
        let profile = ColorProfile::new_from_slice(&bytes).unwrap();
        assert_eq!(text(&profile.description), INFO.description, "{name}");
        assert_eq!(text(&profile.copyright), INFO.copyright, "{name}");
        let ours = IccRgbProfile::parse(&bytes).unwrap();
        let columns = [
            profile.red_colorant,
            profile.green_colorant,
            profile.blue_colorant,
        ];
        for (j, column) in columns.iter().enumerate() {
            for (i, value) in [column.x, column.y, column.z].into_iter().enumerate() {
                assert_eq!(value, ours.colorants()[i][j], "{name}");
            }
        }
    }
    // Non-ASCII text survives as UTF-16.
    let info = IccProfileInfo {
        description: "Écran — 色域 🎨",
        ..INFO
    };
    let bytes = IccRgbProfile::encode_v4(&definitions()[0].1, info).unwrap();
    let profile = ColorProfile::new_from_slice(&bytes).unwrap();
    assert_eq!(text(&profile.description), info.description);
}

/// moxcms as an independent CMM: transform between two written profiles and
/// compare with this crate's own f64 decode and matrix composition.
#[test]
fn moxcms_transforms_agree_with_this_crate() {
    let definitions = definitions();
    let get = |name: &str| {
        definitions
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap()
            .1
            .clone()
    };
    let linear = |definition: RgbDefinition| {
        RgbDefinition::new_d65(
            definition.linear_to_xyz_d65_matrix(),
            [const { RgbCurve::Linear }; 3],
        )
        .unwrap()
    };
    let options = TransformOptions {
        allow_use_cicp_transfer: false,
        prefer_fixed_point: false,
        ..TransformOptions::default()
    };
    // Wider destinations, so little needs clipping.
    for (source, destination) in [
        ("sRGB", "Display P3"),
        ("Display P3", "BT.2020"),
        ("Adobe RGB", "ProPhoto"),
        ("mixed curves", "ACES2065-1"),
        ("BT.2020", "ACES2065-1"),
    ] {
        let (source, name) = (get(source), format!("{source} to {destination}"));
        let destination = linear(get(destination));
        let profile = |d: &RgbDefinition| ColorProfile::new_from_slice(&encode(d)).unwrap();
        let transform = profile(&source)
            .create_transform_f64(Layout::Rgb, &profile(&destination), Layout::Rgb, options)
            .unwrap();
        let pixels: Vec<[f64; 3]> = (0..9 * 9 * 9)
            .map(|i| [i % 9, i / 9 % 9, i / 81].map(|v| v as f64 / 8.))
            .collect();
        let mut out = vec![0.; pixels.len() * 3];
        transform
            .transform(pixels.as_flattened(), &mut out)
            .unwrap();
        let matrix = source.linear_to_linear_matrix(&destination);
        let mut worst = 0f64;
        for (rgb, actual) in pixels.iter().zip(out.as_chunks::<3>().0) {
            let decoded: Vec<f64> = rgb
                .iter()
                .zip(source.curves())
                .map(|(v, curve)| curve.decode(*v).unwrap())
                .collect();
            for (row, value) in matrix.iter().zip(actual) {
                let expected: f64 = row.iter().zip(&decoded).map(|(m, v)| m * v).sum();
                // moxcms clips its output; P3 red is just outside BT.2020.
                let expected = expected.clamp(0., 1.);
                worst = worst.max((expected - value).abs());
            }
        }
        eprintln!("{name}: worst {worst:e}");
        // Both sides read the same quantized tags; the difference is moxcms's
        // own evaluation (its f64 path still treats curves as 16-bit).
        assert!(worst < 1e-4, "{name}: {worst:e}");
    }
}

/// moxcms's built-in profiles take D65 from the daylight formula at 6504 K
/// and D50 as xy (0.34567, 0.3585), not the tabulated D65 and the ICC header
/// D50 this crate uses, so their colorants differ by up to about 3e-4.
#[test]
fn colorants_are_close_to_moxcms_builtins() {
    let definitions = definitions();
    for (name, builtin) in [
        ("sRGB", ColorProfile::new_srgb()),
        ("Display P3", ColorProfile::new_display_p3()),
        ("BT.2020", ColorProfile::new_bt2020()),
        ("ACEScg", ColorProfile::new_aces_cg_linear()),
        ("ACES2065-1", ColorProfile::new_aces_aces_2065_1_linear()),
    ] {
        let definition = &definitions.iter().find(|(n, _)| *n == name).unwrap().1;
        let ours = ColorProfile::new_from_slice(&encode(definition)).unwrap();
        let mut worst = 0f64;
        for (a, b) in [
            (ours.red_colorant, builtin.red_colorant),
            (ours.green_colorant, builtin.green_colorant),
            (ours.blue_colorant, builtin.blue_colorant),
        ] {
            for (x, y) in [(a.x, b.x), (a.y, b.y), (a.z, b.z)] {
                worst = worst.max((x - y).abs());
            }
        }
        eprintln!("{name}: moxcms built-in colorants {worst:e}");
        assert!(worst < 5e-4, "{name}: {worst:e}");
    }
}

/// Published v4 profiles (ICC sRGB, Apple Display P3): colorants and curves.
#[test]
fn profiles_match_published_v4_profiles() {
    let definitions = definitions();
    for (name, published) in [
        (
            "sRGB",
            include_bytes!("reference/real-icc/sRGB-v4.icc").as_slice(),
        ),
        (
            "Display P3",
            include_bytes!("reference/real-icc/DisplayP3-v4.icc"),
        ),
    ] {
        let definition = &definitions.iter().find(|(n, _)| *n == name).unwrap().1;
        let ours = IccRgbProfile::parse(&encode(definition)).unwrap();
        let reference = IccRgbProfile::parse(published).unwrap();
        let mut worst = 0f64;
        for (a, b) in ours.colorants().iter().zip(reference.colorants()) {
            for (x, y) in a.iter().zip(b) {
                worst = worst.max((x - y).abs());
            }
        }
        let mut worst_curve = 0f64;
        for i in 0..=255 {
            let x = i as f64 / 255.;
            let a = ours.rgb_definition().curves()[0].decode(x).unwrap();
            let b = reference.rgb_definition().curves()[0].decode(x).unwrap();
            worst_curve = worst_curve.max((a - b).abs());
        }
        eprintln!("{name}: published colorants {worst:e}, curve {worst_curve:e}");
        assert!(worst < 1e-4, "{name}: {worst:e}");
        assert!(worst_curve < 1e-4, "{name}: {worst_curve:e}");
    }
}

#[test]
fn unencodable_input_is_rejected() {
    let srgb = named(RgbSpace::Srgb, RgbCurve::Srgb);
    // The parser's `para` coefficient bound.
    let steep = named(RgbSpace::Srgb, RgbCurve::Gamma(200.3));
    assert_eq!(
        IccRgbProfile::encode_v4(&steep, INFO).unwrap_err(),
        IccError::Unsupported
    );
    // A multiple of 1/256 is a u8Fixed8 `curv` entry, which goes to 255.
    let steep_curv = named(RgbSpace::Srgb, RgbCurve::Gamma(200.));
    let parsed =
        IccRgbProfile::parse(&IccRgbProfile::encode_v4(&steep_curv, INFO).unwrap()).unwrap();
    assert_eq!(parsed.rgb_definition().curves()[0], RgbCurve::Gamma(200.));
    let wide = RgbCurve::Parametric(ParametricCurve::new([2.2, 130., 0., 0., 0., 0., 0.]).unwrap());
    assert_eq!(
        IccRgbProfile::encode_v4(&named(RgbSpace::Srgb, wide), INFO).unwrap_err(),
        IccError::Unsupported
    );
    let long = "x".repeat(IccRgbProfile::MAX_TEXT_UNITS + 1);
    for info in [
        IccProfileInfo {
            description: &long,
            ..INFO
        },
        IccProfileInfo {
            copyright: &long,
            ..INFO
        },
    ] {
        assert_eq!(
            IccRgbProfile::encode_v4(&srgb, info).unwrap_err(),
            IccError::Limit
        );
    }
    let longest = "x".repeat(IccRgbProfile::MAX_TEXT_UNITS);
    IccRgbProfile::encode_v4(
        &srgb,
        IccProfileInfo {
            description: &longest,
            copyright: &longest,
            ..INFO
        },
    )
    .unwrap();
    for created in [
        [0, 1, 1, 0, 0, 0],
        [2026, 13, 1, 0, 0, 0],
        [2026, 1, 0, 0, 0, 0],
        [2026, 1, 1, 24, 0, 0],
        [2026, 1, 1, 0, 60, 0],
        [2026, 1, 1, 0, 0, 60],
        [2026, 2, 29, 0, 0, 0],
        [2100, 2, 29, 0, 0, 0],
        [2026, 4, 31, 0, 0, 0],
        [2026, 11, 31, 0, 0, 0],
    ] {
        assert_eq!(
            IccRgbProfile::encode_v4(&srgb, IccProfileInfo { created, ..INFO }).unwrap_err(),
            IccError::Unsupported,
            "{created:?}"
        );
    }
    for created in [
        [2028, 2, 29, 0, 0, 0],
        [2000, 2, 29, 23, 59, 59],
        [2026, 12, 31, 0, 0, 0],
    ] {
        IccRgbProfile::encode_v4(&srgb, IccProfileInfo { created, ..INFO }).unwrap();
    }
}

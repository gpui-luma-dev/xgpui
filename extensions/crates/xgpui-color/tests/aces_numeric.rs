//! ACES AP0/AP1, arbitrary white points and matrix composition, checked
//! against published ACES values (TB-2014-004, S-2014-004, aces-dev CTL).
use xgpui_color::{
    ACES_AP0, ACES_AP1, BradfordAdaptation, RgbCurve, RgbDefinition, RgbSpace, WhitePoint,
};

type M = [[f64; 3]; 3];

fn assert_close(actual: M, expected: M, tolerance: f64, what: &str) {
    for (r, (a, e)) in actual.iter().zip(expected).enumerate() {
        for c in 0..3 {
            assert!(
                (a[c] - e[c]).abs() <= tolerance,
                "{what}[{r}][{c}]: {} vs {}",
                a[c],
                e[c]
            );
        }
    }
}

fn mul(a: M, b: M) -> M {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

const IDENTITY: M = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

/// The native (ACES-white) RGB → XYZ matrix, undoing the stored D65 adaptation.
fn native(definition: &RgbDefinition) -> M {
    BradfordAdaptation::new(WhitePoint::D65, WhitePoint::ACES)
        .apply_colorants(definition.linear_to_xyz_d65_matrix())
        .unwrap()
}

// Published to 10 decimals, so agreement is limited to about 5e-11.
const PUBLISHED: f64 = 1e-9;

#[test]
fn ap0_matches_the_published_normalized_primary_matrix() {
    let ap0 = RgbDefinition::aces2065_1();
    let npm = [
        [0.9525523959, 0.0000000000, 0.0000936786],
        [0.3439664498, 0.7281660966, -0.0721325464],
        [0.0000000000, 0.0000000000, 1.0088251844],
    ];
    let inverse = [
        [1.0498110175, 0.0000000000, -0.0000974845],
        [-0.4959030231, 1.3733130458, 0.0982400361],
        [0.0000000000, 0.0000000000, 0.9912520182],
    ];
    assert_close(native(&ap0), npm, PUBLISHED, "AP0 NPM");
    let to_native = BradfordAdaptation::new(WhitePoint::ACES, WhitePoint::D65).matrix();
    assert_close(
        mul(ap0.xyz_d65_to_linear_matrix(), to_native),
        inverse,
        PUBLISHED,
        "AP0 inverse NPM",
    );
}

#[test]
fn ap1_matches_the_published_normalized_primary_matrix() {
    let ap1 = RgbDefinition::acescg();
    let npm = [
        [0.6624541811, 0.1340042065, 0.1561876870],
        [0.2722287168, 0.6740817658, 0.0536895174],
        [-0.0055746495, 0.0040607335, 1.0103391003],
    ];
    let inverse = [
        [1.6410233797, -0.3248032942, -0.2364246952],
        [-0.6636628587, 1.6153315917, 0.0167563477],
        [0.0117218943, -0.0082844420, 0.9883948585],
    ];
    assert_close(native(&ap1), npm, PUBLISHED, "AP1 NPM");
    let to_native = BradfordAdaptation::new(WhitePoint::ACES, WhitePoint::D65).matrix();
    assert_close(
        mul(ap1.xyz_d65_to_linear_matrix(), to_native),
        inverse,
        PUBLISHED,
        "AP1 inverse NPM",
    );
}

#[test]
fn ap0_to_ap1_matches_the_ctl_and_round_trips() {
    let (ap0, ap1) = (RgbDefinition::aces2065_1(), RgbDefinition::acescg());
    // aces-dev ACESlib.Transform_Common.ctl AP0_2_AP1_MAT. Both spaces share
    // the ACES white, so the D65 detour cancels.
    let ap0_to_ap1 = [
        [1.4514393161, -0.2365107469, -0.2149285693],
        [-0.0765537734, 1.1762296998, -0.0996759264],
        [0.0083161484, -0.0060324498, 0.9977163014],
    ];
    // Same white, so every row sums to 1.
    for row in ap0_to_ap1 {
        assert!((row.iter().sum::<f64>() - 1.).abs() < 2e-10);
    }
    let forward = ap0.linear_to_linear_matrix(&ap1);
    assert_close(forward, ap0_to_ap1, PUBLISHED, "AP0 to AP1");
    let back = ap1.linear_to_linear_matrix(&ap0);
    assert_close(mul(back, forward), IDENTITY, 1e-12, "AP0 round trip");
    assert_close(mul(forward, back), IDENTITY, 1e-12, "AP1 round trip");
    assert_eq!(ap0.linear_to_linear_matrix(&ap0), IDENTITY);
}

#[test]
fn aces_white_to_d65_matches_the_aces_1_bradford_cat() {
    // aces-dev ACESlib.Utilities_Color.ctl D60_2_D65_CAT, printed to 6 digits.
    let published = [
        [0.987224, -0.00611327, 0.0159533],
        [-0.00759836, 1.00186, 0.00533002],
        [0.00307257, -0.00509595, 1.08168],
    ];
    let cat = BradfordAdaptation::new(WhitePoint::ACES, WhitePoint::D65).matrix();
    assert_close(cat, published, 5e-6, "D60 to D65");
}

#[test]
fn aces_rgb_white_is_the_aces_white_and_d65_after_adaptation() {
    for (definition, primaries) in [
        (RgbDefinition::aces2065_1(), ACES_AP0),
        (RgbDefinition::acescg(), ACES_AP1),
    ] {
        let white = definition.decode_to_xyz_d65([1.; 3]).unwrap().components();
        for (a, b) in white.into_iter().zip(WhitePoint::D65.xyz()) {
            assert!((a - b).abs() < 1e-15, "{a} {b}");
        }
        // Each primary column has the published chromaticity.
        let m = native(&definition);
        for (column, [x, y]) in primaries.into_iter().enumerate() {
            let sum: f64 = (0..3).map(|row| m[row][column]).sum();
            assert!((m[0][column] / sum - x).abs() < 1e-12);
            assert!((m[1][column] / sum - y).abs() < 1e-12);
        }
        assert_eq!(definition.curves(), &[const { RgbCurve::Linear }; 3]);
    }
}

#[test]
fn from_primaries_reproduces_the_named_spaces() {
    let srgb = RgbDefinition::from_primaries(
        [[0.64, 0.33], [0.3, 0.6], [0.15, 0.06]],
        WhitePoint::D65,
        [const { RgbCurve::Linear }; 3],
    )
    .unwrap();
    assert_close(
        srgb.linear_to_xyz_d65_matrix(),
        RgbSpace::Srgb.linear_to_xyz_matrix(),
        1e-15,
        "sRGB",
    );
    let p3 = RgbDefinition::linear_space(RgbSpace::DisplayP3);
    assert_close(
        srgb.linear_to_linear_matrix(&p3),
        RgbSpace::Srgb.linear_to_linear_matrix(RgbSpace::DisplayP3),
        1e-15,
        "sRGB to P3",
    );
    let linear = || [const { RgbCurve::Linear }; 3];
    // Degenerate and invalid primaries are rejected.
    for primaries in [
        [[0.64, 0.33], [0.64, 0.33], [0.15, 0.06]],
        [[0.64, 0.], [0.3, 0.6], [0.15, 0.06]],
        [[f64::NAN, 0.33], [0.3, 0.6], [0.15, 0.06]],
        // Collinear primaries.
        [[0.1, 0.1], [0.2, 0.2], [0.3, 0.3]],
    ] {
        assert!(RgbDefinition::from_primaries(primaries, WhitePoint::D65, linear()).is_err());
    }
}

#[test]
fn white_points_validate_and_round_trip() {
    for white in [WhitePoint::D50, WhitePoint::D65, WhitePoint::ACES] {
        let [x, y] = white.xy();
        assert_eq!(WhitePoint::from_xy(x, y).unwrap().xyz()[1], 1.);
        let again = WhitePoint::from_xy(x, y).unwrap().xyz();
        for (a, b) in again.into_iter().zip(white.xyz()) {
            assert!((a - b).abs() < 1e-15);
        }
        assert_eq!(WhitePoint::from_xyz(white.xyz()).unwrap(), white);
        let identity = BradfordAdaptation::new(white, white);
        assert_eq!(identity.matrix(), IDENTITY);
    }
    assert_eq!(
        WhitePoint::from_xy(0.3127, 0.3290).unwrap(),
        WhitePoint::D65
    );
    // xy survives the XYZ round trip to within an ulp or two.
    let [x, y] = WhitePoint::ACES.xy();
    assert!((x - 0.32168).abs() < 1e-15 && (y - 0.33767).abs() < 1e-15);
    for (x, y) in [
        (0., 0.3),
        (0.3, 0.),
        (-0.1, 0.3),
        (0.6, 0.5),
        (f64::NAN, 0.3),
        (0.3, f64::INFINITY),
        // Valid chromaticity, but a negative Bradford cone response.
        (0.1, 0.01),
    ] {
        assert!(WhitePoint::from_xy(x, y).is_err(), "{x} {y}");
    }
    for xyz in [
        [0., 1., 1.],
        [1., -1., 1.],
        [f64::MAX, f64::MIN_POSITIVE, 1.],
    ] {
        assert!(WhitePoint::from_xyz(xyz).is_err(), "{xyz:?}");
    }
}

/// Whites at the edge of positive cone responses still give finite
/// adaptation matrices in both directions.
#[test]
fn boundary_whites_give_finite_matrices() {
    // Step X across the zero of the second (rho) cone response at Y = Z = 1,
    // and Z across the zero of the first at X = 1e-300.
    let mut boundary = Vec::new();
    let x0: f64 = (1.7135 + 0.0367) / 0.7502;
    let z0: f64 = (0.8951e-300 + 0.2664) / 0.1614;
    for k in -64i64..64 {
        let x = f64::from_bits(x0.to_bits().wrapping_add_signed(k));
        let z = f64::from_bits(z0.to_bits().wrapping_add_signed(k));
        boundary.extend(WhitePoint::from_xyz([x, 1., 1.]));
        boundary.extend(WhitePoint::from_xyz([1e-300, 1., z]));
    }
    assert!(boundary.len() > 64, "expected whites on the valid side");
    for white in boundary {
        for adaptation in [
            BradfordAdaptation::new(white, WhitePoint::D65),
            BradfordAdaptation::new(WhitePoint::D65, white),
        ] {
            assert!(
                adaptation
                    .matrix()
                    .as_flattened()
                    .iter()
                    .all(|v| v.is_finite()),
                "{white:?}"
            );
        }
    }
}

#[test]
fn custom_whites_adapt_like_named_ones() {
    // D50 given as xy behaves exactly like the named constant.
    let d50 = WhitePoint::from_xy(0.3457, 0.3585).unwrap();
    assert_eq!(
        BradfordAdaptation::new(d50, WhitePoint::D65),
        BradfordAdaptation::new(WhitePoint::D50, WhitePoint::D65)
    );
    // A white maps to the destination white, and back again.
    let warm = WhitePoint::from_xy(0.4476, 0.4074).unwrap(); // illuminant A
    let to_d65 = BradfordAdaptation::new(warm, WhitePoint::D65);
    let back = BradfordAdaptation::new(WhitePoint::D65, warm);
    for (a, b) in to_d65
        .apply(warm.xyz())
        .unwrap()
        .into_iter()
        .zip(WhitePoint::D65.xyz())
    {
        assert!((a - b).abs() < 1e-15);
    }
    assert_close(
        mul(back.matrix(), to_d65.matrix()),
        IDENTITY,
        1e-12,
        "A round trip",
    );
}

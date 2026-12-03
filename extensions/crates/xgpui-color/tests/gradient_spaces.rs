//! The EncodedRgb, Hsl and Lab gradient spaces (CSS `in srgb`, `in hsl`,
//! `in lab`), which xgpui-luma-color's `interpolate_source` offers today.
use xgpui_color::{
    ColorInterpolation, EncodedRgb, Hsl, HueInterpolation, Lab, LinearGradient, LinearRgb,
    LinearRgba, RgbSpace, WhitePoint,
};

fn encoded(space: RgbSpace, v: [f64; 3], alpha: f64) -> LinearRgba {
    let rgb = EncodedRgb::new(space, v).unwrap().decode().unwrap();
    LinearRgba::new(rgb, alpha).unwrap()
}

fn mix(a: LinearRgba, b: LinearRgba, space: ColorInterpolation, t: f64) -> [f64; 3] {
    let gradient = LinearGradient::new([0., 0.], [1., 0.], [a, b], RgbSpace::Srgb, space).unwrap();
    gradient
        .sample_at(t)
        .unwrap()
        .rgb()
        .encode()
        .unwrap()
        .components()
}

fn close(a: [f64; 3], b: [f64; 3], tolerance: f64) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
}

const SHORTER: HueInterpolation = HueInterpolation::Shorter;

#[test]
fn encoded_rgb_mixes_gamma_values() {
    let black = encoded(RgbSpace::Srgb, [0.; 3], 1.);
    let white = encoded(RgbSpace::Srgb, [1.; 3], 1.);
    let mid = mix(black, white, ColorInterpolation::EncodedRgb, 0.5);
    assert!(close(mid, [0.5; 3], 1e-12), "{mid:?}");
    // Linear RGB puts the midpoint at linear 0.5 instead, encoded about 0.735.
    let linear = mix(black, white, ColorInterpolation::LinearRgb, 0.5);
    assert!(close(linear, [0.735_356_6; 3], 1e-6), "{linear:?}");
}

#[test]
fn encoded_rgb_uses_the_output_space() {
    let a = LinearRgba::new(LinearRgb::new(RgbSpace::DisplayP3, [0.; 3]).unwrap(), 1.).unwrap();
    let b = LinearRgba::new(
        LinearRgb::new(RgbSpace::DisplayP3, [1., 0., 0.]).unwrap(),
        1.,
    )
    .unwrap();
    let gradient = LinearGradient::new(
        [0., 0.],
        [1., 0.],
        [a, b],
        RgbSpace::DisplayP3,
        ColorInterpolation::EncodedRgb,
    )
    .unwrap();
    let mid = gradient.sample_at(0.5).unwrap().rgb();
    assert_eq!(mid.space(), RgbSpace::DisplayP3);
    assert!(close(
        mid.encode().unwrap().components(),
        [0.5, 0., 0.],
        1e-12
    ));
}

#[test]
fn hsl_follows_css_hue_paths() {
    let red = encoded(RgbSpace::Srgb, [1., 0., 0.], 1.);
    let blue = encoded(RgbSpace::Srgb, [0., 0., 1.], 1.);
    // color-mix(in hsl, red, blue): hue 0 -> 240 the shorter way passes 300.
    let shorter = mix(red, blue, ColorInterpolation::Hsl(SHORTER), 0.5);
    assert!(close(shorter, [1., 0., 1.], 1e-12), "{shorter:?}");
    // The longer way passes 120, green.
    let longer = mix(
        red,
        blue,
        ColorInterpolation::Hsl(HueInterpolation::Longer),
        0.5,
    );
    assert!(close(longer, [0., 1., 0.], 1e-12), "{longer:?}");
}

#[test]
fn hsl_gray_takes_the_other_stops_hue() {
    let gray = encoded(RgbSpace::Srgb, [0.5; 3], 1.);
    let red = encoded(RgbSpace::Srgb, [1., 0., 0.], 1.);
    let mid = mix(gray, red, ColorInterpolation::Hsl(SHORTER), 0.5);
    let [h, s, l] = EncodedRgb::new(RgbSpace::Srgb, mid)
        .unwrap()
        .to_hsl()
        .unwrap()
        .components();
    assert!(h.abs() < 1e-9 && (s - 0.5).abs() < 1e-12 && (l - 0.5).abs() < 1e-12);
}

#[test]
fn lab_mixes_coordinates_under_the_chosen_white() {
    let a = encoded(RgbSpace::Srgb, [0.9, 0.2, 0.1], 1.);
    let b = encoded(RgbSpace::Srgb, [0.1, 0.4, 0.8], 1.);
    for white in [WhitePoint::D50, WhitePoint::D65] {
        let mid = mix(a, b, ColorInterpolation::Lab(white), 0.25);
        let lab = |c: LinearRgba| c.rgb().to_lab(white).unwrap().components();
        let (x, y) = (lab(a), lab(b));
        let expected = Lab::new(white, std::array::from_fn(|i| x[i] * 0.75 + y[i] * 0.25))
            .unwrap()
            .to_linear(RgbSpace::Srgb)
            .unwrap()
            .encode()
            .unwrap()
            .components();
        assert!(
            close(mid, expected, 1e-12),
            "{white:?}: {mid:?} {expected:?}"
        );
    }
}

#[test]
fn the_lab_white_changes_midpoints_visibly() {
    // Why the variant takes a white: CSS `in lab` (D50) and xgpui-luma's D65
    // Lab put the midpoint of saturated pairs visibly apart.
    let red = encoded(RgbSpace::Srgb, [1., 0., 0.], 1.);
    let blue = encoded(RgbSpace::Srgb, [0., 0., 1.], 1.);
    let lab65 = |v: [f64; 3]| {
        EncodedRgb::new(RgbSpace::Srgb, v)
            .unwrap()
            .decode()
            .unwrap()
            .to_lab(WhitePoint::D65)
            .unwrap()
            .components()
    };
    let d50 = lab65(mix(
        red,
        blue,
        ColorInterpolation::Lab(WhitePoint::D50),
        0.5,
    ));
    let d65 = lab65(mix(
        red,
        blue,
        ColorInterpolation::Lab(WhitePoint::D65),
        0.5,
    ));
    let distance = (0..3)
        .map(|i| (d50[i] - d65[i]).powi(2))
        .sum::<f64>()
        .sqrt();
    assert!(distance > 1., "{distance}");
}

#[test]
fn hue_is_not_premultiplied_and_endpoints_are_exact() {
    let red = encoded(RgbSpace::Srgb, [1., 0., 0.], 1.);
    let blue = encoded(RgbSpace::Srgb, [0., 0., 1.], 0.2);
    for space in [
        ColorInterpolation::EncodedRgb,
        ColorInterpolation::Hsl(SHORTER),
        ColorInterpolation::Lab(WhitePoint::D50),
    ] {
        assert!(close(mix(red, blue, space, 0.), [1., 0., 0.], 1e-12));
        assert!(close(mix(red, blue, space, 1.), [0., 0., 1.], 1e-12));
    }
    // With unequal alpha, the HSL hue still moves linearly in t: at t = 0.5
    // it is 300 whatever the alphas, while saturation and lightness are
    // premultiplied (both are equal here, so they stay 1 and 0.5).
    let mid = mix(red, blue, ColorInterpolation::Hsl(SHORTER), 0.5);
    let hsl = EncodedRgb::new(RgbSpace::Srgb, mid)
        .unwrap()
        .to_hsl()
        .unwrap()
        .components();
    assert!(close(hsl, [300., 1., 0.5], 1e-9), "{hsl:?}");
    assert_eq!(
        Hsl::new(RgbSpace::Srgb, 300., 1., 0.5)
            .unwrap()
            .to_rgb()
            .unwrap()
            .components(),
        [1., 0., 1.]
    );
}

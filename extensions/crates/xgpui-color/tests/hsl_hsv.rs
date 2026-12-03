//! Extended HSL and HSV, lifted from xgpui-luma's lab (`color_stop/hsl.rs`,
//! CSS Color 4 §7.1) and checked against Python's colorsys
//! (scripts/generate_hsl_hsv_references.py).
#[path = "reference/hsl_hsv.rs"]
mod reference;
use xgpui_color::{EncodedRgb, Hsl, Hsv, Oklch, RgbSpace};

const SPACES: [RgbSpace; 3] = [RgbSpace::Srgb, RgbSpace::DisplayP3, RgbSpace::Rec2020];

fn rgb(space: RgbSpace, v: [f64; 3]) -> EncodedRgb {
    EncodedRgb::new(space, v).unwrap()
}

fn close(a: [f64; 3], b: [f64; 3], tolerance: f64) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
}

/// Hue difference on the circle, so 359.9999 and 0 count as equal.
fn hue_close(a: f64, b: f64) -> bool {
    let d = (a - b).rem_euclid(360.);
    d.min(360. - d) < 1e-9
}

#[test]
fn matches_colorsys_inside_the_cube() {
    for (v, hsl, hsv) in reference::HSL_HSV {
        let source = rgb(RgbSpace::Srgb, v);
        let [h, s, l] = source.to_hsl().unwrap().components();
        let [hv, sv, vv] = source.to_hsv().unwrap().components();
        // colorsys gives grays hue 0, as the crate does.
        assert!(
            hue_close(h, hsl[0]) && hue_close(hv, hsv[0]),
            "{v:?}: {h} {hv}"
        );
        assert!(close([s, l, 0.], [hsl[1], hsl[2], 0.], 1e-12), "{v:?} HSL");
        assert!(
            close([sv, vv, 0.], [hsv[1], hsv[2], 0.], 1e-12),
            "{v:?} HSV"
        );
    }
}

#[test]
fn css_examples() {
    // CSS Color 4 §7: hsl(120deg 100% 25%) is rgb(0% 50% 0%).
    let green = Hsl::new(RgbSpace::Srgb, 120., 1., 0.25)
        .unwrap()
        .to_rgb()
        .unwrap();
    assert!(close(green.components(), [0., 0.5, 0.], 1e-15));
    let red = rgb(RgbSpace::Srgb, [1., 0., 0.]).to_hsl().unwrap();
    assert_eq!(red.components(), [0., 1., 0.5]);
    let gray = rgb(RgbSpace::Srgb, [0.5, 0.5, 0.5]).to_hsl().unwrap();
    assert_eq!(gray.components(), [0., 0., 0.5]);
}

#[test]
fn extended_values_round_trip_without_clipping() {
    // The lab's cases, plus colors far outside the cube.
    let cases = [
        [-1.2049, 0.7392, -0.922],
        [1.0931, -0.2267, -0.1501],
        [1.2, 1.1, -0.3],
        [0.2, 0.4, 0.7],
        [-0.4, -0.2, -0.1],
        [2.5, 1.5, 1.2],
        [0.3, -0.6, 1.7],
    ];
    for space in SPACES {
        for v in cases {
            let source = rgb(space, v);
            let hsl = source.to_hsl().unwrap();
            let hsv = source.to_hsv().unwrap();
            assert_eq!((hsl.space(), hsv.space()), (space, space));
            assert!(hsl.components()[1] >= 0.);
            // HSV saturation is negative only above HSL lightness 1.
            assert!(
                hsv.components()[1] >= 0. || hsl.components()[2] > 1.,
                "{v:?}"
            );
            for back in [hsl.to_rgb().unwrap(), hsv.to_rgb().unwrap()] {
                assert!(close(back.components(), v, 1e-12), "{v:?} -> {back:?}");
            }
            let hsl_again = hsv.to_hsl().unwrap().components();
            assert!(close(hsl_again, hsl.components(), 1e-12), "{v:?}");
        }
    }
}

#[test]
fn display_p3_red_has_saturation_above_one_in_srgb() {
    // sRGB coordinates of Display P3 red.
    let hsl = rgb(RgbSpace::Srgb, [1.0931, -0.2267, -0.1501])
        .to_hsl()
        .unwrap();
    assert!(hsl.components()[1] > 1.);
}

#[test]
fn wide_green_keeps_its_hue_where_palette_clips() {
    // xgpui-luma#143: palette turns Oklch(0.65 0.4 145) into hue 120°,
    // saturation 1 because it clips negative channels first.
    let srgb = Oklch::new(0.65, 0.4, 145.)
        .unwrap()
        .to_oklab()
        .unwrap()
        .to_linear(RgbSpace::Srgb)
        .unwrap()
        .encode()
        .unwrap();
    let [h, s, _] = srgb.to_hsl().unwrap().components();
    assert!(s > 1., "{s}");
    assert!((h - 120.).abs() > 1., "{h}");
    assert!(close(
        srgb.to_hsl().unwrap().to_rgb().unwrap().components(),
        srgb.components(),
        1e-12
    ));
}

#[test]
fn constructors_keep_hue_at_zero_saturation_and_wrap_it() {
    let gray = Hsl::new(RgbSpace::Srgb, 275., 0., 0.5).unwrap();
    assert_eq!(gray.components(), [275., 0., 0.5]);
    assert_eq!(gray.to_rgb().unwrap().components(), [0.5; 3]);
    assert_eq!(gray.to_hsv().unwrap().components()[0], 275.);
    let wrapped = Hsv::new(RgbSpace::Srgb, -30., 0.5, 0.5).unwrap();
    assert_eq!(wrapped.components()[0], 330.);
    assert_eq!(
        Hsl::new(RgbSpace::Srgb, 720., 0.5, 0.5)
            .unwrap()
            .components()[0],
        0.
    );
    assert!(Hsl::new(RgbSpace::Srgb, 0., -0.1, 0.5).is_err());
    assert!(Hsv::new(RgbSpace::Srgb, f64::NAN, 0.5, 0.5).is_err());
    // HSV allows negative saturation, which maps back through a turned HSL hue.
    let bright = Hsv::new(RgbSpace::Srgb, 30., -0.4, 1.2).unwrap();
    let rgb = bright.to_rgb().unwrap();
    assert!(close(
        rgb.to_hsv().unwrap().components(),
        bright.components(),
        1e-12
    ));
}

#[test]
fn hsv_matches_hsl_endpoints() {
    // Black, white and a pure hue at full value.
    for (v, hsv) in [
        ([0., 0., 0.], [0., 0., 0.]),
        ([1., 1., 1.], [0., 0., 1.]),
        ([0., 0., 1.], [240., 1., 1.]),
    ] {
        assert_eq!(rgb(RgbSpace::Srgb, v).to_hsv().unwrap().components(), hsv);
    }
}

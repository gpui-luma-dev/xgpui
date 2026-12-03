//! `GamutMapping::CssLocalMinde`, ported from xgpui-luma's SDK
//! (`crates/sdk/src/color/mapping.rs`) together with its tests, and checked
//! against an independent f64 grid (scripts/generate_css_gamut_references.py).
#[path = "reference/css_gamut.rs"]
mod reference;
use xgpui_color::{EncodedRgb, GamutMapping, LinearRgb, Oklch, RgbSpace};

const MINDE: GamutMapping = GamutMapping::CssLocalMinde;

fn oklch(l: f64, c: f64, h: f64) -> LinearRgb {
    Oklch::new(l, c, h)
        .unwrap()
        .to_oklab()
        .unwrap()
        .to_linear(RgbSpace::Srgb)
        .unwrap()
}

fn encoded(rgb: LinearRgb) -> [f64; 3] {
    rgb.encode().unwrap().components()
}

fn chroma(rgb: LinearRgb) -> f64 {
    rgb.to_oklab().unwrap().to_oklch().unwrap().components()[1]
}

fn in_cube(rgb: [f64; 3]) -> bool {
    rgb.iter().all(|v| (0.0..=1.0).contains(v))
}

#[test]
fn matches_the_sdk_f64_reference_samples() {
    // From xgpui-luma's SDK tests: CSS §14.2.2 evaluated independently in f64
    // with the published OkLab matrices, encoded sRGB.
    let samples = [
        ([0.7, 0.3, 30.0], [1.0, 0.34513507, 0.2645751]),
        ([0.6, 0.3, 145.0], [0.0, 0.6236596, 0.0]),
        ([0.8, 0.25, 280.0], [0.6822987, 0.7073379, 1.0]),
    ];
    for ([l, c, h], expected) in samples {
        let mapped = oklch(l, c, h).map_gamut(RgbSpace::Srgb, MINDE).unwrap();
        for (actual, expected) in encoded(mapped).into_iter().zip(expected) {
            assert!(
                (actual - expected).abs() < 1e-6,
                "{l}/{c}/{h}: {actual} != {expected}"
            );
        }
    }
}

#[test]
fn matches_the_independent_reference_grid() {
    for (p3, [l, c, h], expected) in reference::CSS_GAMUT {
        let destination = if p3 {
            RgbSpace::DisplayP3
        } else {
            RgbSpace::Srgb
        };
        let mapped = encoded(oklch(l, c, h).map_gamut(destination, MINDE).unwrap());
        for (actual, expected) in mapped.into_iter().zip(expected) {
            assert!(
                (actual - expected).abs() < 1e-6,
                "{destination:?} {l}/{c}/{h}: {mapped:?} != {expected:?}"
            );
        }
    }
}

#[test]
fn in_gamut_colors_are_unchanged() {
    let source = EncodedRgb::new(RgbSpace::Srgb, [0.2, 0.4, 0.7])
        .unwrap()
        .decode()
        .unwrap();
    assert_eq!(source.map_gamut(RgbSpace::Srgb, MINDE).unwrap(), source);
    // sRGB red lies inside Display P3: only the primaries change.
    let red = LinearRgb::new(RgbSpace::Srgb, [1., 0., 0.]).unwrap();
    assert_eq!(
        red.map_gamut(RgbSpace::DisplayP3, MINDE).unwrap(),
        red.convert(RgbSpace::DisplayP3).unwrap()
    );
}

#[test]
fn lightness_extremes_become_black_and_white() {
    for (l, expected) in [(-0.1, 0.), (1.1, 1.)] {
        let mapped = oklch(l, 0.3, 90.).map_gamut(RgbSpace::Srgb, MINDE).unwrap();
        assert_eq!(mapped.components(), [expected; 3]);
    }
}

#[test]
fn display_p3_red_keeps_more_than_clipping() {
    let p3_red = LinearRgb::new(RgbSpace::DisplayP3, [1., 0., 0.]).unwrap();
    let clipped = encoded(
        p3_red
            .map_gamut(RgbSpace::Srgb, GamutMapping::Clip)
            .unwrap(),
    );
    let mapped = encoded(p3_red.map_gamut(RgbSpace::Srgb, MINDE).unwrap());
    assert!(in_cube(mapped), "{mapped:?}");
    assert!(mapped[1] > clipped[1], "{mapped:?} vs {clipped:?}");
}

#[test]
fn wider_destinations_keep_more_chroma() {
    let p3_green = LinearRgb::new(RgbSpace::DisplayP3, [0., 1., 0.]).unwrap();
    let srgb = p3_green.map_gamut(RgbSpace::Srgb, MINDE).unwrap();
    let p3 = p3_green.map_gamut(RgbSpace::DisplayP3, MINDE).unwrap();
    assert!(chroma(p3) > chroma(srgb) + 0.02);
    // Rec. 2020-like chroma beyond P3 is bounded into the P3 cube.
    let wide = oklch(0.65, 0.4, 145.);
    let mapped = wide.map_gamut(RgbSpace::DisplayP3, MINDE).unwrap();
    assert!(in_cube(mapped.components()), "{mapped:?}");
}

#[test]
fn sweep_stays_in_gamut_and_keeps_more_chroma_than_reduce_chroma() {
    for destination in [RgbSpace::Srgb, RgbSpace::DisplayP3, RgbSpace::Rec2020] {
        let (mut minde_total, mut reduce_total) = (0., 0.);
        for l in [0.05, 0.2, 0.4, 0.6, 0.8, 0.95] {
            for h in (0..360).step_by(15) {
                let source = oklch(l, 0.5, f64::from(h));
                let minde = source.map_gamut(destination, MINDE).unwrap();
                let reduce = source
                    .map_gamut(destination, GamutMapping::ReduceChroma)
                    .unwrap();
                assert!(in_cube(minde.components()), "{destination:?} {l} {h}");
                minde_total += chroma(minde);
                reduce_total += chroma(reduce);
            }
        }
        assert!(
            minde_total > reduce_total,
            "{destination:?}: {minde_total} <= {reduce_total}"
        );
    }
}

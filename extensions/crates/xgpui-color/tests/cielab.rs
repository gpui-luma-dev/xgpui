//! CIELAB and LCh under D50 (CSS `lab()`) and D65 (xgpui-luma's Lab mode),
//! checked against an independent Python version of the CSS Color 4 sample
//! code (scripts/generate_cielab_references.py).
#[path = "reference/cielab.rs"]
mod reference;
use xgpui_color::{Lab, Lch, LinearRgb, RgbSpace, WhitePoint, XyzD65};

fn close(a: [f64; 3], b: [f64; 3], tolerance: f64) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
}

fn srgb(v: [f64; 3]) -> LinearRgb {
    LinearRgb::new(RgbSpace::Srgb, v).unwrap()
}

#[test]
fn matches_the_independent_reference() {
    for (rgb, d50, d65) in reference::CIELAB {
        for (white, expected) in [(WhitePoint::D50, d50), (WhitePoint::D65, d65)] {
            let lab = srgb(rgb).to_lab(white).unwrap();
            assert_eq!(lab.white(), white);
            assert!(
                close(lab.components(), expected, 1e-9),
                "{rgb:?} {white:?}: {:?} != {expected:?}",
                lab.components()
            );
        }
    }
}

#[test]
fn published_values_for_srgb_red() {
    let red = srgb([1., 0., 0.]);
    // Widely published sRGB red under D65 (CIE 1976, Y = 100).
    let d65 = red.to_lab(WhitePoint::D65).unwrap().components();
    assert!(close(d65, [53.24, 80.09, 67.20], 0.01), "{d65:?}");
    // CSS Color 4: red is about lab(54.29 80.80 69.89).
    let d50 = red.to_lab(WhitePoint::D50).unwrap().components();
    assert!(close(d50, [54.29, 80.80, 69.89], 0.01), "{d50:?}");
}

#[test]
fn whites_and_black() {
    for white in [WhitePoint::D50, WhitePoint::D65, WhitePoint::ACES] {
        // The adapted white maps to L 100 and neutral, whatever the white.
        let lab = srgb([1.; 3]).to_lab(white).unwrap().components();
        assert!(close(lab, [100., 0., 0.], 1e-9), "{white:?}: {lab:?}");
        let black = srgb([0.; 3]).to_lab(white).unwrap().components();
        assert!(close(black, [0., 0., 0.], 1e-12), "{white:?}: {black:?}");
    }
}

#[test]
fn round_trips_including_out_of_gamut_and_negative_xyz() {
    for (rgb, ..) in reference::CIELAB {
        for white in [WhitePoint::D50, WhitePoint::D65, WhitePoint::ACES] {
            let lab = srgb(rgb).to_lab(white).unwrap();
            let back = lab.to_linear(RgbSpace::Srgb).unwrap().components();
            assert!(close(back, rgb, 1e-12), "{rgb:?} {white:?}: {back:?}");
            let via_lch = lab.to_lch().unwrap().to_lab().unwrap().components();
            assert!(close(via_lch, lab.components(), 1e-12), "{rgb:?}");
        }
    }
    // XYZ with a negative component stays on the linear segment.
    let xyz = XyzD65::new([-0.05, 0.02, 0.3]).unwrap();
    let back = xyz.to_lab(WhitePoint::D50).unwrap().to_xyz().unwrap();
    assert!(close(back.components(), xyz.components(), 1e-14));
}

#[test]
fn lch_normalizes_hue_and_rejects_negative_chroma() {
    let d50 = WhitePoint::D50;
    assert_eq!(Lch::new(d50, 50., 20., -90.).unwrap().components()[2], 270.);
    assert_eq!(
        Lch::new(d50, 50., 0., 123.).unwrap().components(),
        [50., 0., 0.]
    );
    assert!(Lch::new(d50, 50., -1., 0.).is_err());
    assert!(Lab::new(d50, [f64::NAN, 0., 0.]).is_err());
    let lch = Lab::new(d50, [60., 0., 30.]).unwrap().to_lch().unwrap();
    assert!(close(lch.components(), [60., 30., 90.], 1e-12));
}

#[test]
fn d50_and_d65_differ_only_through_adaptation() {
    // The same color under two whites: different coordinates, same XYZ.
    let color = srgb([0.2, 0.5, 0.8]);
    let d50 = color.to_lab(WhitePoint::D50).unwrap();
    let d65 = color.to_lab(WhitePoint::D65).unwrap();
    assert!(!close(d50.components(), d65.components(), 0.1));
    let (a, b) = (d50.to_xyz().unwrap(), d65.to_xyz().unwrap());
    assert!(close(a.components(), b.components(), 1e-14));
}

//! CCT/Duv and the daylight locus against colour-science fixtures
//! (scripts/generate_cct_references.py), plus exact round trips.
use xgpui_color::WhitePoint;
use xgpui_color::cct::{Cct, daylight_xy};

#[allow(dead_code)]
#[path = "reference/cct.rs"]
mod reference;

fn xy_to_uv([x, y]: [f64; 2]) -> [f64; 2] {
    let d = -2. * x + 12. * y + 3.;
    [4. * x / d, 6. * y / d]
}

fn uv_distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (a, b) = (xy_to_uv(a), xy_to_uv(b));
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[test]
fn planckian_locus_matches_colour_science() {
    let mut worst = 0f64;
    for &(kelvin, uv) in reference::PLANCK_UV {
        let xy = Cct::new(kelvin, 0.).unwrap().to_xy();
        let uv_actual = xy_to_uv(xy);
        let error = (uv_actual[0] - uv[0]).hypot(uv_actual[1] - uv[1]);
        worst = worst.max(error);
        // Same table and constants; only summation order differs.
        assert!(error < 1e-14, "{kelvin}: {uv_actual:?} vs {uv:?}");
    }
    eprintln!("Planckian uv: worst {worst:e}");
}

#[test]
fn cct_to_xy_matches_colour_science() {
    let mut worst = 0f64;
    for &([kelvin, duv], xy) in reference::CCT_TO_XY {
        let actual = Cct::new(kelvin, duv).unwrap().to_xy();
        let error = uv_distance(actual, xy);
        worst = worst.max(error);
        // colour-science takes the normal from a 0.01 K finite difference,
        // which is up to ~5e-8 off the analytic tangent this crate uses.
        assert!(error < 1e-7, "{kelvin} K, {duv}: {actual:?} vs {xy:?}");
    }
    eprintln!("CCT to xy: worst uv error {worst:e}");
}

#[test]
fn xy_to_cct_agrees_with_ohno_2013() {
    let (mut worst_kelvin, mut worst_duv) = (0f64, 0f64);
    for &([x, y], [kelvin, duv]) in reference::XY_TO_CCT {
        let Ok(actual) = Cct::from_xy(x, y) else {
            // Ohno's estimate may land just outside the supported range.
            assert!(
                !(1000.01..=24999.0).contains(&kelvin),
                "{x} {y}: rejected, Ohno gives ({kelvin}, {duv})"
            );
            continue;
        };
        // Ohno's table search is approximate: compare relative CCT and Duv.
        let dk = (actual.kelvin() - kelvin).abs() / kelvin;
        let dd = (actual.duv() - duv).abs();
        worst_kelvin = worst_kelvin.max(dk);
        worst_duv = worst_duv.max(dd);
        assert!(
            dk < 1e-5 && dd < 1e-6,
            "{x} {y}: {actual:?} vs ({kelvin}, {duv})"
        );
    }
    eprintln!(
        "xy to CCT vs Ohno 2013: worst relative CCT {worst_kelvin:e}, worst Duv {worst_duv:e}"
    );
}

#[test]
fn xy_to_cct_inverts_cct_to_xy_exactly() {
    let mut worst = (0f64, 0f64);
    for &([kelvin, duv], _) in reference::CCT_TO_XY {
        let [x, y] = Cct::new(kelvin, duv).unwrap().to_xy();
        let back = Cct::from_xy(x, y).unwrap();
        let dk = (back.kelvin() - kelvin).abs() / kelvin;
        let dd = (back.duv() - duv).abs();
        worst = (worst.0.max(dk), worst.1.max(dd));
        assert!(dk < 1e-9 && dd < 1e-12, "{kelvin} {duv}: {back:?}");
    }
    eprintln!(
        "round trip: worst relative CCT {:e}, worst Duv {:e}",
        worst.0, worst.1
    );
}

#[test]
fn daylight_locus_matches_colour_science() {
    for &(kelvin, [x, y]) in reference::DAYLIGHT_XY {
        let [ax, ay] = daylight_xy(kelvin).unwrap();
        assert!((ax - x).abs() < 1e-15 && (ay - y).abs() < 1e-15, "{kelvin}");
    }
    // D65 is nominally daylight at 6504 K. Its tabulated xy (0.3127, 0.3290)
    // comes from the D65 spectrum; the CIE formula gives y = 0.32912.
    let [x, y] = daylight_xy(6504.).unwrap();
    assert!((x - 0.3127).abs() < 5e-5 && (y - 0.3290).abs() < 2e-4);
    for kelvin in [3999.9, 25000.1, f64::NAN, -6500.] {
        assert!(daylight_xy(kelvin).is_err(), "{kelvin}");
    }
}

#[test]
fn ranges_are_enforced() {
    for (kelvin, duv) in [
        (999.9, 0.),
        (25000.1, 0.),
        (6500., 0.0501),
        (6500., -0.0501),
        (f64::NAN, 0.),
        (6500., f64::INFINITY),
    ] {
        assert!(Cct::new(kelvin, duv).is_err(), "{kelvin} {duv}");
    }
    // The ends of the range round-trip.
    for kelvin in [1000., 25000.] {
        for duv in [-0.05, 0., 0.05] {
            let [x, y] = Cct::new(kelvin, duv).unwrap().to_xy();
            let back = Cct::from_xy(x, y).unwrap();
            assert!((back.kelvin() - kelvin).abs() < 1e-6, "{back:?}");
        }
    }
    // Far from the locus, or beyond either end, is rejected.
    for (x, y) in [
        (0.3127, 0.45),
        (0.3127, 0.2),
        (0.72, 0.27),
        (0.24, 0.23),
        (0.3, 0.),
        (f64::NAN, 0.3),
    ] {
        assert!(Cct::from_xy(x, y).is_err(), "{x} {y}");
    }
}

#[test]
fn white_points_convert_both_ways() {
    let d65 = WhitePoint::D65.cct().unwrap();
    // Close to D65's nominal 6504 K, above the Planckian locus.
    assert!((d65.kelvin() - 6504.).abs() < 1., "{d65:?}");
    assert!(d65.duv() > 0.003 && d65.duv() < 0.0033, "{d65:?}");
    let again = d65.white_point().unwrap();
    for (a, b) in again.xyz().into_iter().zip(WhitePoint::D65.xyz()) {
        assert!((a - b).abs() < 1e-12, "{a} {b}");
    }
    let tungsten = Cct::new(2856., 0.).unwrap().white_point().unwrap();
    let [x, y] = tungsten.xy();
    // CIE illuminant A.
    assert!(
        (x - 0.44757).abs() < 5e-5 && (y - 0.40745).abs() < 5e-5,
        "{x} {y}"
    );
}

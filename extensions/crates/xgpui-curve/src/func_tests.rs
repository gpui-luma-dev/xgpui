use super::*;

/// The PCHIP slopes in xgpui-luma `plot/src/render/interpolation.rs`, kept
/// here as the oracle for the plot migration.
fn plot_oracle(x: &[f64], y: &[f64]) -> Vec<f64> {
    let n = x.len();
    let h: Vec<f64> = (0..n - 1).map(|i| x[i + 1] - x[i]).collect();
    let s: Vec<f64> = (0..n - 1).map(|i| (y[i + 1] - y[i]) / h[i]).collect();
    let end = |h0: f64, h1: f64, d0: f64, d1: f64| {
        let d = ((2.0 * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
        if d.signum() != d0.signum() {
            0.0
        } else if d0.signum() != d1.signum() && d.abs() > 3.0 * d0.abs() {
            3.0 * d0
        } else {
            d
        }
    };
    let mut d = vec![0.0; n];
    d[0] = end(h[0], h[1], s[0], s[1]);
    for i in 1..n - 1 {
        let (l, r) = (s[i - 1], s[i]);
        if l != 0.0 && r != 0.0 && l.signum() == r.signum() {
            let w1 = 2.0 * h[i] + h[i - 1];
            let w2 = h[i] + 2.0 * h[i - 1];
            d[i] = (w1 + w2) / (w1 / l + w2 / r);
        }
    }
    let last = s.len() - 1;
    d[n - 1] = end(h[last], h[last - 1], s[last], s[last - 1]);
    d
}

fn pts(xy: &[(f64, f64)]) -> Vec<Point> {
    xy.iter().map(|&(x, y)| Point::new(x, y)).collect()
}

#[test]
fn pchip_matches_the_plot_implementation() {
    let cases: [&[(f64, f64)]; 4] = [
        &[(0., 0.), (1., 1.), (2., 0.5), (4., 3.), (5., 3.)],
        &[(0., 0.), (0.1, 5.), (3., 5.2), (3.5, -1.)],
        &[(0., 1.), (1., 1.), (2., 0.), (3., 0.)],
        &[(-2., 4.), (-1., 1.), (0., 0.), (1., 1.), (2., 4.)],
    ];
    for case in cases {
        let (x, y): (Vec<f64>, Vec<f64>) = case.iter().copied().unzip();
        let ours = pchip_slopes(&x, &y).unwrap();
        for (a, b) in ours.iter().zip(plot_oracle(&x, &y)) {
            assert!((a - b).abs() <= 1e-15 * (1. + b.abs()), "{case:?}");
        }
    }
}

#[test]
fn pchip_is_exact_on_lines_and_never_overshoots() {
    let line = FunctionalCurve::monotone(&pts(&[(0., 1.), (1., 3.), (3., 7.)])).unwrap();
    for i in 0..=30 {
        let x = i as f64 / 10.;
        assert!((line.eval(x) - (1. + 2. * x)).abs() < 1e-12);
    }
    // Step data: values stay within each interval's endpoints.
    let knots = pts(&[
        (0., 0.),
        (1., 0.),
        (1.5, 1.),
        (3., 1.),
        (3.2, 0.2),
        (5., 0.),
    ]);
    let step = FunctionalCurve::monotone(&knots).unwrap();
    for w in knots.windows(2) {
        let (lo, hi) = (w[0].y.min(w[1].y), w[0].y.max(w[1].y));
        for i in 0..=100 {
            let x = w[0].x + (w[1].x - w[0].x) * i as f64 / 100.;
            let y = step.eval(x);
            assert!(y >= lo - 1e-12 && y <= hi + 1e-12, "{x} {y}");
        }
    }
}

#[test]
fn derivatives_match_finite_differences() {
    let knots = pts(&[(0., 0.), (0.3, 0.6), (0.7, 0.65), (1., 1.)]);
    let curves = [
        FunctionalCurve::monotone(&knots).unwrap(),
        FunctionalCurve::linear(&knots).unwrap(),
        FunctionalCurve::bezier(
            &knots,
            &[
                (Point::new(0.1, 0.4), Point::new(0.2, 0.6)),
                (Point::new(0.4, 0.6), Point::new(0.6, 0.7)),
                (Point::new(0.8, 0.7), Point::new(0.9, 1.)),
            ],
        )
        .unwrap(),
    ];
    for curve in &curves {
        for x in [0.05, 0.2, 0.5, 0.65, 0.9] {
            let h = 1e-6;
            let fd = (curve.eval(x + h) - curve.eval(x - h)) / (2. * h);
            assert!((curve.eval_derivative(x) - fd).abs() < 1e-5, "{x}");
        }
    }
}

#[test]
fn clamped_bezier_handles_keep_one_y_per_x() {
    // Handles far outside the interval are clamped, so x(t) stays monotone.
    let curve = FunctionalCurve::bezier(
        &pts(&[(0., 0.), (1., 1.)]),
        &[(Point::new(5., 0.), Point::new(-5., 1.))],
    )
    .unwrap();
    let mut previous = curve.eval(0.);
    for i in 1..=1000 {
        let y = curve.eval(i as f64 / 1000.);
        assert!(y.is_finite() && y >= previous - 1e-12);
        previous = y;
    }
    assert_eq!(curve.eval(-1.), 0.);
    assert_eq!(curve.eval(2.), 1.);
}

#[test]
fn luts_are_finite_and_unit_range() {
    let curve = FunctionalCurve::monotone(&pts(&[(0., -0.2), (0.5, 0.4), (1., 1.4)])).unwrap();
    let lut = curve.to_lut_f32::<256>();
    assert!(lut.iter().all(|v| v.is_finite() && (0. ..=1.).contains(v)));
    assert_eq!(lut[0], 0.);
    assert_eq!(lut[255], 1.);
    let identity = FunctionalCurve::linear(&pts(&[(0., 0.), (1., 1.)])).unwrap();
    let lut = identity.to_lut_f32::<5>();
    assert_eq!(lut, [0., 0.25, 0.5, 0.75, 1.]);
}

#[test]
fn knot_validation() {
    assert_eq!(
        FunctionalCurve::linear(&pts(&[(0., 0.)])).unwrap_err(),
        CurveError::TooFewPoints {
            required: 2,
            actual: 1
        }
    );
    assert_eq!(
        FunctionalCurve::monotone(&pts(&[(0., 0.), (0., 1.)])).unwrap_err(),
        CurveError::NotIncreasing
    );
    assert_eq!(
        FunctionalCurve::monotone(&pts(&[(0., 0.), (f64::NAN, 1.)])).unwrap_err(),
        CurveError::NonFinite
    );
}

#[test]
fn css_cubic_bezier_matches_spec_shapes() {
    assert_eq!(Easing::EASE.eval(0.), 0.);
    assert_eq!(Easing::EASE.eval(1.), 1.);
    // ease at 0.5, from an independent 200-step bisection in f64.
    assert!((Easing::EASE.eval(0.5) - 0.802_403_387_584_857).abs() < 1e-9);
    // ease-in-out is point-symmetric about (0.5, 0.5).
    for x in [0.1, 0.25, 0.4] {
        assert!(
            (Easing::EASE_IN_OUT.eval(x) + Easing::EASE_IN_OUT.eval(1. - x) - 1.).abs() < 1e-12
        );
    }
    // Linear control points give the identity.
    let linear = Easing::cubic_bezier(0.25, 0.25, 0.75, 0.75).unwrap();
    assert!((linear.eval(0.3) - 0.3).abs() < 1e-12);
    // Extrapolation uses the end tangents.
    let overshoot = Easing::cubic_bezier(0.5, -0.5, 0.5, 1.5).unwrap();
    assert!((overshoot.eval(-1.) - 1.).abs() < 1e-12);
    // End slope (y2 − 1)/(x2 − 1) = −1.
    assert!(overshoot.eval(2.).abs() < 1e-12);
    assert!(Easing::cubic_bezier(1.2, 0., 0.5, 1.).is_err());
}

#[test]
fn css_steps_match_spec_examples() {
    let end = Easing::steps(4, StepPosition::JumpEnd).unwrap();
    assert_eq!(
        [0., 0.24, 0.25, 0.99, 1.].map(|x| end.eval(x)),
        [0., 0., 0.25, 0.75, 1.]
    );
    let start = Easing::steps(4, StepPosition::JumpStart).unwrap();
    assert_eq!(
        [0., 0.24, 0.25, 0.99, 1.].map(|x| start.eval(x)),
        [0.25, 0.25, 0.5, 1., 1.]
    );
    let none = Easing::steps(5, StepPosition::JumpNone).unwrap();
    assert_eq!(
        [0., 0.19, 0.2, 0.99, 1.].map(|x| none.eval(x)),
        [0., 0., 0.25, 1., 1.]
    );
    let both = Easing::steps(3, StepPosition::JumpBoth).unwrap();
    assert_eq!(
        [0., 0.33, 0.34, 1.].map(|x| both.eval(x)),
        [0.25, 0.25, 0.5, 1.]
    );
    assert!(Easing::steps(1, StepPosition::JumpNone).is_err());
    assert_eq!(Easing::STEP_START.eval(0.), 1.);
    assert_eq!(Easing::STEP_END.eval(0.99), 0.);
}

#[test]
fn css_linear_resolves_inputs_like_the_spec() {
    let stop = |output, input| LinearStop { output, input };
    // linear(0, 0.25, 1) → inputs 0, 0.5, 1.
    let e = Easing::linear_stops(&[stop(0., None), stop(0.25, None), stop(1., None)]).unwrap();
    assert_eq!(e, Easing::Piecewise(vec![(0., 0.), (0.5, 0.25), (1., 1.)]));
    assert!((e.eval(0.75) - 0.625).abs() < 1e-12);
    // Inputs never decrease: linear(0, 0.5 60%, 1 40%) clamps 40% up to 60%.
    let e =
        Easing::linear_stops(&[stop(0., None), stop(0.5, Some(0.6)), stop(1., Some(0.4))]).unwrap();
    assert_eq!(e, Easing::Piecewise(vec![(0., 0.), (0.6, 0.5), (0.6, 1.)]));
    assert_eq!(e.eval(0.6), 1.);
    assert_eq!(e.eval(0.7), 1.);
    // Extrapolates beyond the ends from the outer segments.
    let e = Easing::linear_stops(&[stop(0., None), stop(1., None)]).unwrap();
    assert_eq!(e.eval(1.5), 1.5);
    assert_eq!(e.eval(-0.5), -0.5);
}

fn tone_curves() -> Vec<FunctionalCurve> {
    let knots = pts(&[(0.1, -0.2), (0.3, 0.6), (0.7, 0.65), (0.9, 1.3)]);
    vec![
        FunctionalCurve::monotone(&knots).unwrap(),
        FunctionalCurve::linear(&knots).unwrap(),
        FunctionalCurve::bezier(
            &knots,
            &[
                (Point::new(0.15, 0.1), Point::new(0.2, 0.6)),
                (Point::new(0.4, 0.6), Point::new(0.6, 0.7)),
                (Point::new(0.8, 0.9), Point::new(0.85, 1.2)),
            ],
        )
        .unwrap(),
    ]
}

/// `fill_lut_f32` as it was before `LutOptions`: the oracle that the clamped
/// behaviour is unchanged.
fn clamped_lut_oracle(curve: &FunctionalCurve, n: usize) -> Vec<f32> {
    let (lo, hi) = curve.domain();
    (0..n)
        .map(|i| {
            let x = if n <= 1 {
                lo
            } else {
                lo + (hi - lo) * i as f64 / (n - 1) as f64
            };
            let y = curve.eval(x);
            if y.is_finite() {
                y.clamp(0., 1.) as f32
            } else {
                0.
            }
        })
        .collect()
}

#[test]
fn clamped_luts_are_unchanged() {
    for curve in tone_curves() {
        for n in [0, 1, 2, 5, 256] {
            let expected = clamped_lut_oracle(&curve, n);
            let mut lut = vec![f32::NAN; n];
            curve.fill_lut_f32(&mut lut);
            assert_eq!(lut, expected);
            let mut with = vec![f32::NAN; n];
            curve
                .fill_lut_f32_with(&mut with, LutOptions::default())
                .unwrap();
            assert_eq!(with, expected);
        }
    }
}

#[test]
fn unclamped_luts_match_eval_with() {
    let (lo, hi, n) = (-0.5, 2., 64);
    for curve in tone_curves() {
        for extrapolation in [Extrapolation::Hold, Extrapolation::Linear] {
            let mut lut = vec![0f32; n];
            let options = LutOptions {
                domain: Some((lo, hi)),
                clamp: None,
                extrapolation,
            };
            curve.fill_lut_f32_with(&mut lut, options).unwrap();
            for (i, v) in lut.iter().enumerate() {
                let x = lo + (hi - lo) * i as f64 / (n - 1) as f64;
                assert_eq!(*v, curve.eval_with(x, extrapolation) as f32, "{i}");
            }
            // Highlights above 1 and values below 0 survive.
            assert!(lut.iter().any(|v| *v > 1.) && lut.iter().any(|v| *v < 0.));
        }
    }
    // A clamp range other than [0, 1] is honoured.
    let curve = &tone_curves()[0];
    let mut lut = [0f32; 32];
    let options = LutOptions {
        clamp: Some((-0.1, 1.1)),
        ..LutOptions::unclamped((0., 1.))
    };
    curve.fill_lut_f32_with(&mut lut, options).unwrap();
    assert!(lut.iter().all(|v| (-0.1..=1.1).contains(v)));
    assert_eq!(lut[0], -0.1);
    assert_eq!(lut[31], 1.1);
}

#[test]
fn linear_extrapolation_continues_the_end_tangents() {
    for curve in tone_curves() {
        let (lo, hi) = curve.domain();
        let (s0, s1) = curve.end_slopes();
        // The extension is a line through the end value...
        for d in [0.01, 0.5, 3.] {
            let below = curve.eval_with(lo - d, Extrapolation::Linear);
            let above = curve.eval_with(hi + d, Extrapolation::Linear);
            assert!((below - (curve.eval(lo) - d * s0)).abs() < 1e-12);
            assert!((above - (curve.eval(hi) + d * s1)).abs() < 1e-12);
            assert_eq!(curve.eval_with(lo - d, Extrapolation::Hold), curve.eval(lo));
            assert_eq!(curve.eval_with(hi + d, Extrapolation::Hold), curve.eval(hi));
        }
        // ...whose slope continues the curve's (C1 at both end knots).
        let h = 1e-7;
        let inside0 = (curve.eval(lo + h) - curve.eval(lo)) / h;
        let inside1 = (curve.eval(hi) - curve.eval(hi - h)) / h;
        assert!((inside0 - s0).abs() < 1e-4, "{inside0} {s0}");
        assert!((inside1 - s1).abs() < 1e-4, "{inside1} {s1}");
        // Inside the knots nothing changes.
        for x in [lo, 0.5, hi] {
            assert_eq!(curve.eval_with(x, Extrapolation::Linear), curve.eval(x));
        }
        assert_eq!(
            curve.eval_with(f64::NAN, Extrapolation::Linear),
            curve.eval(lo)
        );
    }
}

#[test]
fn vertical_bezier_end_tangents_fall_back_to_the_secant() {
    let knots = pts(&[(0., 0.2), (1., 0.8)]);
    let secant = (0.8 - 0.2) / 1.;
    let close = |(a, b): (f64, f64)| (a - secant).abs() < 1e-12 && (b - secant).abs() < 1e-12;
    // Both handles straight up/down from their knots: vertical end tangents.
    let vertical =
        FunctionalCurve::bezier(&knots, &[(Point::new(0., 0.6), Point::new(1., 0.4))]).unwrap();
    assert_eq!(
        vertical.eval_derivative(0.),
        0.,
        "the documented derivative fallback"
    );
    assert!(close(vertical.end_slopes()));
    assert!((vertical.eval_with(2., Extrapolation::Linear) - (0.8 + secant)).abs() < 1e-12);
    // Handles pushed outside the segment are clamped to vertical too.
    let clamped =
        FunctionalCurve::bezier(&knots, &[(Point::new(-3., 0.6), Point::new(4., 0.4))]).unwrap();
    assert!(close(clamped.end_slopes()));
    // A zero-length handle defers to the next control point's direction.
    let collapsed =
        FunctionalCurve::bezier(&knots, &[(Point::new(0., 0.2), Point::new(0.5, 0.7))]).unwrap();
    assert!((collapsed.end_slopes().0 - 1.).abs() < 1e-12);
    // Both handles collapsed onto the ends: the curve is the chord.
    let chord =
        FunctionalCurve::bezier(&knots, &[(Point::new(0., 0.2), Point::new(1., 0.8))]).unwrap();
    assert!(close(chord.end_slopes()));
}

#[test]
fn lut_options_are_validated() {
    let curve = &tone_curves()[0];
    let mut lut = [0f32; 4];
    for domain in [(f64::NAN, 1.), (0., f64::INFINITY), (1., 0.)] {
        let options = LutOptions::unclamped(domain);
        assert!(
            curve.fill_lut_f32_with(&mut lut, options).is_err(),
            "{domain:?}"
        );
    }
    for clamp in [(1., 0.), (f32::NAN, 1.), (0., f32::INFINITY)] {
        let options = LutOptions {
            clamp: Some(clamp),
            ..LutOptions::default()
        };
        assert!(
            curve.fill_lut_f32_with(&mut lut, options).is_err(),
            "{clamp:?}"
        );
    }
    // A degenerate domain samples one point.
    curve
        .fill_lut_f32_with(&mut lut, LutOptions::unclamped((0.5, 0.5)))
        .unwrap();
    assert!(lut.iter().all(|v| *v == curve.eval(0.5) as f32));
    // Unclamped values beyond f32 saturate instead of becoming infinite.
    let steep = FunctionalCurve::linear(&pts(&[(0., 0.), (1., 1e300)])).unwrap();
    steep
        .fill_lut_f32_with(&mut lut, LutOptions::unclamped((0., 1.)))
        .unwrap();
    assert_eq!(lut[3], f32::MAX);
}

/// A linearly filtered, clamp-to-edge 1D texture lookup.
fn texture_sample(lut: &[f32], u: f64) -> f64 {
    let n = lut.len() as f64;
    let p = (u * n - 0.5).clamp(0., n - 1.);
    let i = (p.floor() as usize).min(lut.len() - 2);
    let t = p - i as f64;
    lut[i] as f64 * (1. - t) + lut[i + 1] as f64 * t
}

#[test]
fn the_documented_texel_mapping_hits_every_entry() {
    let curve = &tone_curves()[0];
    let (lo, hi, n) = (0., 1.5, 33);
    let mut lut = vec![0f32; n];
    curve
        .fill_lut_f32_with(&mut lut, LutOptions::unclamped((lo, hi)))
        .unwrap();
    let texel = |x: f64| (0.5 + (n - 1) as f64 * (x - lo) / (hi - lo)) / n as f64;
    for (i, v) in lut.iter().enumerate() {
        let x = lo + (hi - lo) * i as f64 / (n - 1) as f64;
        assert!(
            (texture_sample(&lut, texel(x)) - *v as f64).abs() < 1e-6,
            "{i}"
        );
    }
    // The naive mapping u = (x - lo) / (hi - lo) misses inside the range.
    let x = lo + 0.25 * (hi - lo);
    let miss = texture_sample(&lut, 0.25) - texture_sample(&lut, texel(x));
    assert!(miss.abs() > 1e-4, "{miss}");
}

//! Paint adapters for opt-in continuous corners. Native layout, masks and
//! opacity are still owned by the root Div.
use super::*;
use crate::Brush;
use xgpui_curve::{
    geom::{self, Affine, BezPath, Rect},
    gpui_paint,
    shape::Squircle,
};

impl Painted {
    // Replace only the root's decoration. Leave its layout border widths,
    // overflow mask and all ordinary children in place.
    pub(super) fn smooth_background(&mut self, geometry: Rc<Geometry>, smoothing: f32) {
        let style = &geometry.clip_style;
        let fill = self.background.take().or_else(|| {
            style
                .background
                .as_ref()?
                .color()
                .map(|bg| SurfacePaint::Paint(Paint::Native(bg)))
        });
        self.root.style().background = None;
        self.root.style().box_shadow = None;
        if fill.is_none() && !style.box_shadow.iter().any(|s| s.inset) {
            return;
        }
        self.root.extend([canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                let bounds = geometry.bounds.get();
                let radii = geometry.radii(window);
                if let Some(fill) = &fill {
                    fill.paint_smooth(window, bounds, radii, None, smoothing);
                }
                geometry.shadows(window, smoothing, true);
            },
        )
        .absolute()
        .size_0()
        .into_any_element()]);
    }
}

impl Geometry {
    fn radii(&self, window: &Window) -> Corners<Pixels> {
        self.clip_style
            .corner_radii
            .to_pixels(window.rem_size())
            .clamp_radii_for_quad_size(self.bounds.get().size)
            .map(|&r| r.max(px(0.)))
    }

    pub(super) fn shadows(&self, window: &mut Window, smoothing: f32, inset: bool) {
        let opacity = if inset {
            1.
        } else {
            self.clip_style.opacity.unwrap_or(1.).clamp(0., 1.)
        };
        for shadow in self
            .clip_style
            .box_shadow
            .iter()
            .filter(|s| s.inset == inset)
        {
            crate::instanced::paint_box_shadow(
                window,
                self.bounds.get(),
                self.radii(window),
                smoothing,
                shadow,
                opacity,
            )
            .expect("validated continuous shadow");
        }
    }
}

impl SurfacePaint {
    pub(super) fn paint_smooth(
        &self,
        window: &mut Window,
        bounds: Bounds<Pixels>,
        radii: Corners<Pixels>,
        border: Option<(Edges<Pixels>, BorderStyle)>,
        smoothing: f32,
    ) {
        if !self.visible()
            || bounds.is_empty()
            || border.is_some_and(|(w, _)| w == Edges::default())
        {
            return;
        }
        let radii = radii
            .clamp_radii_for_quad_size(bounds.size)
            .map(|&r| r.max(px(0.)));
        if !matches!(border, Some((_, BorderStyle::Dashed))) {
            let solid;
            let brush = match self {
                Self::Brush(brush) => Some(brush),
                Self::Paint(Paint::Native(bg)) => {
                    solid = bg.as_solid().and_then(|color| {
                        let c = color.to_rgb();
                        Brush::solid([c.r, c.g, c.b, c.a].map(|v| v.clamp(0., 1.))).ok()
                    });
                    solid.as_ref()
                }
                _ => None,
            };
            if let Some(brush) = brush {
                brush
                    .paint_smooth(window, bounds, radii, border.map(|b| b.0), smoothing)
                    .expect("validated continuous brush");
                return;
            }
        }
        // Custom producers (including media), native pattern/gradient fills
        // and dashes can all share the existing path coverage pipeline.
        let Some(path) = coverage_path(bounds, radii, border, smoothing, window.scale_factor())
        else {
            return;
        };
        match self {
            Self::Paint(paint) => window.paint_path_with_paint(path, paint.clone()),
            Self::Brush(brush) => brush
                .paint_path_native(window, path)
                .expect("continuous border mask"),
        }
    }
}

fn outline(bounds: Bounds<Pixels>, r: Corners<Pixels>, smoothing: f32, scale: f32) -> BezPath {
    let f = |p: Pixels| f32::from(p) as f64;
    let rect = Rect::new(
        f(bounds.left()),
        f(bounds.top()),
        f(bounds.right()),
        f(bounds.bottom()),
    );
    Squircle::with_radii(
        rect,
        [r.top_left, r.top_right, r.bottom_right, r.bottom_left].map(f),
        smoothing.into(),
    )
    .expect("finite layout")
    .to_path(0.01 / scale as f64)
}

fn inner_contour(
    bounds: Bounds<Pixels>,
    radii: Corners<Pixels>,
    w: Edges<Pixels>,
    points: &[geom::Point],
) -> Vec<geom::Point> {
    // If opposite widths consume the entire span, meet in proportion to the
    // two widths. Never pass an inverted interval to clamp.
    let px64 = |v: Pixels| f64::from(f32::from(v));
    let inset = |start: Pixels, end: Pixels, a: Pixels, b: Pixels| {
        let (start, end, a, b) = (px64(start), px64(end), px64(a), px64(b));
        if start + a > end - b {
            let meeting = start + (end - start) * a / (a + b);
            (meeting, meeting)
        } else {
            (start + a, end - b)
        }
    };
    let (left, right) = inset(bounds.left(), bounds.right(), w.left, w.right);
    let (top, bottom) = inset(bounds.top(), bounds.bottom(), w.top, w.bottom);
    if left == right || top == bottom {
        // No hole remains. Fan the strips to the common meeting point.
        return vec![geom::Point::new((left + right) * 0.5, (top + bottom) * 0.5); points.len()];
    }
    let n = points.len();
    let mut inner: Vec<_> = (0..n)
        .map(|i| {
            let p = points[i];
            let before = (p - points[(i + n - 1) % n]).normalize();
            let after = (points[(i + 1) % n] - p).normalize();
            let bisector = before + after;
            let normal = if bisector.hypot2() < 1e-12 {
                after
            } else {
                bisector.normalize()
            };
            let east = normal.y > 0.;
            let north = normal.x > 0.;
            let x = px64(if east { w.right } else { w.left });
            let y = px64(if north { w.top } else { w.bottom });
            let radius = px64(match (east, north) {
                (true, true) => radii.top_right,
                (true, false) => radii.bottom_right,
                (false, true) => radii.top_left,
                (false, false) => radii.bottom_left,
            });
            let inner = if x.min(y) >= radius {
                // With a square or consumed corner, projecting onto the inset
                // rectangle intersects both widths without averaging them.
                p
            } else {
                let offset = normal.y * normal.y * x + normal.x * normal.x * y;
                p + geom::Vec2::new(-normal.y, normal.x) * (offset / normal.dot(before).max(0.5))
            };
            geom::Point::new(inner.x.clamp(left, right), inner.y.clamp(top, bottom))
        })
        .collect();

    collapse_folded_strips(points, &mut inner);
    inner
}

fn collapse_folded_strips(points: &[geom::Point], inner: &mut [geom::Point]) {
    let n = points.len();
    // A normal offset can fold back past the center of curvature even
    // inside the inset rectangle. Coalesce neighboring runs until each
    // strip has a consistently oriented inner edge or a single apex.
    let reversed = |i: usize, a: geom::Point, b: geom::Point| {
        let j = (i + 1) % n;
        let edge = b - a;
        edge.dot(points[j] - points[i]) < -1e-9
            || edge.cross(a - points[i]) < -1e-9
            || edge.cross(b - points[j]) < -1e-9
    };
    if !(0..n).any(|i| reversed(i, inner[i], inner[(i + 1) % n])) {
        return;
    }
    let mut runs: std::collections::VecDeque<_> = inner.iter().map(|&p| (1usize, p)).collect();
    let mut start = 0;
    let mut valid = 0;
    while valid < runs.len() && runs.len() > 1 {
        let (count, a) = runs.pop_front().unwrap();
        let (next, b) = runs[0];
        let end = (start + count - 1) % n;
        if reversed(end, a, b) {
            let total = count + next;
            runs[0] = (total, a.lerp(b, next as f64 / total as f64));
            // Both neighboring strips now share a new vertex. Recheck
            // the previous strip first, including at the closing seam.
            valid = 0;
            runs.rotate_right(1);
            start = (start + n - runs[0].0) % n;
        } else {
            runs.push_back((count, a));
            start = (end + 1) % n;
            valid += 1;
        }
    }
    for (count, point) in runs {
        for _ in 0..count {
            inner[start] = point;
            start = (start + 1) % n;
        }
    }
}

fn coverage_path(
    bounds: Bounds<Pixels>,
    radii: Corners<Pixels>,
    border: Option<(Edges<Pixels>, BorderStyle)>,
    smoothing: f32,
    scale: f32,
) -> Option<Path<Pixels>> {
    let outer = outline(bounds, radii, smoothing, scale);
    let Some((w, style)) = border else {
        return gpui_paint::fill_path(&outer, Affine::IDENTITY);
    };
    // Split the flattened contour by arc length. Adjacent strips share
    // vertices and interpolate widths along the same normals as the shader.
    let mut points = geom::flatten_polylines(&outer, 0.04 / scale as f64).pop()?;
    // Meeting corners can leave a sub-ulp reversed line between the two
    // cubics. Merge it before normalizing the incoming and outgoing edges.
    let epsilon = 1e-5 / scale as f64;
    points.dedup_by(|a, b| a.distance(*b) <= epsilon);
    if points.first()?.distance(*points.last()?) <= epsilon {
        points.pop();
    }
    let n = points.len();
    if n < 3 {
        return None;
    }
    let mut builder = PathBuilder::fill();
    let dash = f32::from(w.top.max(w.right).max(w.bottom).max(w.left)).max(1. / scale) as f64 * 3.;
    let mut remaining = dash;
    let mut draw = true;
    let inner = inner_contour(bounds, radii, w, &points);
    let pt = |p: geom::Point| point(px(p.x as f32), px(p.y as f32));
    for i in 0..n {
        let next = (i + 1) % n;
        let (a, b) = (points[i], inner[i]);
        let (c, d) = (points[next], inner[next]);
        let len = a.distance(c);
        // Keep dash ends perpendicular on straight sides. A square
        // corner's inner vertex is inset along both axes, so interpolating
        // its tangential offset over the whole side would skew every dash.
        let inner_at = |t: f64| {
            let mut inner = b.lerp(d, t);
            if (a.y - c.y).abs() <= epsilon {
                inner.x = a.lerp(c, t).x.clamp(b.x.min(d.x), b.x.max(d.x));
            } else if (a.x - c.x).abs() <= epsilon {
                inner.y = a.lerp(c, t).y.clamp(b.y.min(d.y), b.y.max(d.y));
            }
            inner
        };
        let mut start = 0.;
        while start < len {
            let end = if style == BorderStyle::Dashed {
                len.min(start + remaining)
            } else {
                len
            };
            if end <= start {
                break;
            }
            if draw {
                builder.move_to(pt(a.lerp(c, start / len)));
                builder.line_to(pt(a.lerp(c, end / len)));
                builder.line_to(pt(inner_at(end / len)));
                builder.line_to(pt(inner_at(start / len)));
                builder.close();
            }
            if style == BorderStyle::Dashed {
                remaining -= end - start;
                if remaining < 1e-7 {
                    remaining = dash;
                    draw = !draw;
                }
            }
            start = end;
        }
    }
    builder.build().ok()
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn dashed_corner_sweep_through_touching_transitions() {
    // The short edge disappears when the two transition reaches meet.
    for x in [0., 672., 673.25] {
        let bounds = Bounds::new(point(px(x), px(564.)), size(px(168.), px(112.)));
        for radius in 0..=160 {
            let r = px(radius as f32 * 0.55).min(px(56.));
            let path = coverage_path(
                bounds,
                Corners::all(r),
                Some((Edges::all(px(2.)), BorderStyle::Dashed)),
                0.6,
                1.,
            )
            .expect("valid dashed border");
            assert!(
                path.vertices
                    .iter()
                    .all(|v| f32::from(v.xy_position.x).is_finite()
                        && f32::from(v.xy_position.y).is_finite())
            );
        }
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn corner_path_respects_inset_edges_at_square_and_thick_corners() {
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(96.), px(64.)));
    let widths = Edges {
        top: px(12.),
        right: px(2.),
        bottom: px(10.),
        left: px(9.),
    };
    let mut radii = Corners::all(px(6.));
    radii.top_right = px(0.);
    for smoothing in [0., 0.6, 1.] {
        for style in [BorderStyle::Dashed, BorderStyle::Solid] {
            let path = coverage_path(bounds, radii, Some((widths, style)), smoothing, 1.).unwrap();
            let has_vertex = |x, y| {
                path.vertices
                    .iter()
                    .any(|v| v.xy_position == point(px(x), px(y)))
            };
            assert!(
                has_vertex(94., 12.),
                "square corner must use both inset widths"
            );
            if style == BorderStyle::Solid {
                assert!(
                    has_vertex(9., 54.),
                    "thick left and bottom borders must meet"
                );
            }
        }
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn corner_strips_do_not_reverse_when_width_exceeds_radius() {
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(96.), px(64.)));
    for smoothing in [0., 0.6, 1.] {
        for radius in [2., 6., 12., 16., 22.] {
            let path = outline(bounds, Corners::all(px(radius)), smoothing, 1.);
            let mut points = geom::flatten_polylines(&path, 0.04).pop().unwrap();
            points.dedup_by(|a, b| a.distance(*b) < 1e-5);
            if points.first().unwrap().distance(*points.last().unwrap()) < 1e-5 {
                points.pop();
            }
            for width in [2., 8., 12., 16., 24., 36., 48., 58., 60.] {
                for w in [
                    Edges::all(px(width)),
                    Edges {
                        top: px(width),
                        right: px(2.),
                        bottom: px(5.),
                        left: px(width),
                    },
                ] {
                    let inner = inner_contour(bounds, Corners::all(px(radius)), w, &points);
                    for i in 0..points.len() {
                        let j = (i + 1) % points.len();
                        let outer = points[j] - points[i];
                        let inset = inner[j] - inner[i];
                        assert!(
                            outer.dot(inset) >= -1e-6
                                && inset.cross(inner[i] - points[i]) >= -1e-6
                                && inset.cross(inner[j] - points[j]) >= -1e-6,
                            "reversed strip s={smoothing} r={radius} w={w:?} at {:?}..{:?} inner {:?}..{:?}",
                            points[i],
                            points[j],
                            inner[i],
                            inner[j]
                        );
                    }
                }
            }
        }
    }
}

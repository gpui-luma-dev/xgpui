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
    let vertex = |i: usize| {
        let p = points[i];
        let before = (p - points[(i + n - 1) % n]).normalize();
        let after = (points[(i + 1) % n] - p).normalize();
        let bisector = before + after;
        let normal = if bisector.hypot2() < 1e-12 {
            after
        } else {
            bisector.normalize()
        };
        let x = f32::from(if normal.y > 0. { w.right } else { w.left }) as f64;
        let y = f32::from(if normal.x > 0. { w.top } else { w.bottom }) as f64;
        let offset = normal.y * normal.y * x + normal.x * normal.x * y;
        let inner =
            p + geom::Vec2::new(-normal.y, normal.x) * (offset / normal.dot(before).max(0.5));
        (p, inner)
    };
    let pt = |p: geom::Point| point(px(p.x as f32), px(p.y as f32));
    for i in 0..n {
        let (a, b) = vertex(i);
        let (c, d) = vertex((i + 1) % n);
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

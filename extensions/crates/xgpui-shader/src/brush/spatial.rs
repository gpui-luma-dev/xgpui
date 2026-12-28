//! Spatial color fields within the existing portable instance payload.
use super::*;

/// Maximum independently positioned freeform points. Four or more specialize
/// a program, keeping the portable instance payload at 128 bytes.
pub const MAX_FREEFORM_POINTS: usize = 16;

/// Normalized freeform control point and straight-alpha encoded-sRGB color.
/// Positions are in [0,1] of the full receiver, independent of clipping and DPI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushPoint {
    pub position: [f32; 2],
    pub color: [f32; 4],
}
impl BrushPoint {
    pub fn new(position: [f32; 2], color: [f32; 4]) -> Self {
        Self { position, color }
    }

    /// Set the axis and stretch in normalized receiver coordinates.
    /// The brush constructor validates the complete field.
    #[must_use]
    pub fn transformed(self, angle_degrees: f32, stretch: f32) -> TransformedBrushPoint {
        TransformedBrushPoint {
            point: self,
            angle_degrees,
            stretch,
        }
    }
}

/// Per-point shape in normalized receiver coordinates. Positive angles turn
/// clockwise from the right. A stretch of one is circular at every angle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformedBrushPoint {
    /// Center and straight-alpha encoded-sRGB color.
    pub point: BrushPoint,
    /// Finite clockwise degrees from positive X, repeating every 180 degrees.
    pub angle_degrees: f32,
    /// Axis scale ratio from 1/9 through 9. Values below one elongate
    /// the perpendicular axis. The ellipse preserves area.
    pub stretch: f32,
}

const SHAPED_DISTANCE: &str = include_str!("transformed.wgsl");

impl TransformedBrushPoint {
    /// Smallest supported axis ratio.
    pub const MIN_STRETCH: f32 = 1. / 9.;
    /// Largest supported axis ratio.
    pub const MAX_STRETCH: f32 = 9.;

    // Rotating diag(1/s, s) yields mean*I + [[b,c],[c,-b]].
    // |b|, |c| <= 40/9. Two biased 12-bit integers fit exactly in one
    // numeric f32, including room for the negative inline tag offset.
    fn pack(self) -> Result<f32> {
        ensure!(
            self.angle_degrees.is_finite(),
            "freeform angle must be finite"
        );
        ensure!(
            (Self::MIN_STRETCH..=Self::MAX_STRETCH).contains(&self.stretch),
            "freeform stretch must be in [1/9,9]"
        );
        let (sin, cos) = (2. * (self.angle_degrees % 180.).to_radians()).sin_cos();
        let scale = 225. * (self.stretch.recip() - self.stretch);
        let encode = |v: f32| (scale * v).round() + 2048.;
        Ok(encode(cos) + 4096. * encode(sin))
    }
}

impl Brush {
    /// Inverse-square freeform with independent area-preserving stretch
    /// (1/9 through 9). The two metric coefficients use 1/450 steps.
    /// Non-circular edits reuse a program for fixed positions and colors.
    /// Entirely circular fields use the ordinary freeform program. Use
    /// [Self::freeform_interactive] for a drag that crosses unit stretch.
    ///
    /// In local axes the squared distance is `x² / stretch + y² * stretch`.
    /// A single point always produces a solid color.
    ///
    /// # Errors
    /// Returns an error for invalid [Self::freeform] inputs, nonfinite
    /// angles or stretch outside the inclusive range above.
    ///
    /// ```
    /// use xgpui_shader::{Brush, BrushPoint};
    ///
    /// let points = [
    ///     BrushPoint::new([0.2, 0.3], [1., 0., 0., 1.]).transformed(30., 3.),
    ///     BrushPoint::new([0.8, 0.7], [0., 0., 1., 1.]).transformed(0., 1.),
    /// ];
    /// let field = Brush::freeform_transformed(&points)?;
    /// # Ok::<(), anyhow::Error>(())
    /// ```
    pub fn freeform_transformed(points: &[TransformedBrushPoint]) -> Result<Self> {
        Self::transformed_impl(points, false)
    }

    /// Keep the transformed program even when all points become circular.
    /// Use throughout a rotation/stretch gesture with fixed positions and
    /// colors to avoid pipeline switches when the handle passes through 1.
    /// Keep the current brush alive while constructing its replacement.
    /// Four or more points specialize the program by position and color.
    /// Validation and single-point behavior match [Self::freeform_transformed].
    pub fn freeform_interactive(points: &[TransformedBrushPoint]) -> Result<Self> {
        Self::transformed_impl(points, true)
    }

    fn transformed_impl(points: &[TransformedBrushPoint], interactive: bool) -> Result<Self> {
        ensure!(
            (1..=MAX_FREEFORM_POINTS).contains(&points.len()),
            "freeform brushes require 1..=16 points"
        );
        let mut codes = [0.; MAX_FREEFORM_POINTS];
        let mut plain = [points[0].point; MAX_FREEFORM_POINTS];
        let mut active = interactive;
        for (i, point) in points.iter().enumerate() {
            plain[i] = point.point;
            codes[i] = point.pack()?;
            active |= point.stretch != 1.;
        }
        Self::freeform_impl(
            &plain[..points.len()],
            (active && points.len() > 1).then_some(&codes),
        )
    }

    /// One to 16 inverse-square-distance control points. The field is a
    /// normalized blend of associated encoded-sRGB colors. Positions and
    /// straight RGBA components must be finite and in `[0, 1]`.
    /// Points must be separated by at least 0.0001 in normalized coordinates.
    /// Four or more points are full-precision program constants: retain the
    /// immutable brush instead of rebuilding/animating its points each frame.
    /// Only identical larger point sets share a program and instance batch.
    pub fn freeform(points: Vec<BrushPoint>) -> Result<Self> {
        Self::freeform_impl(&points, None)
    }

    fn freeform_impl(
        points: &[BrushPoint],
        codes: Option<&[f32; MAX_FREEFORM_POINTS]>,
    ) -> Result<Self> {
        ensure!(
            (1..=MAX_FREEFORM_POINTS).contains(&points.len()),
            "freeform brushes require 1..=16 points"
        );
        for (index, point) in points.iter().enumerate() {
            ensure!(
                point
                    .color
                    .iter()
                    .all(|v| v.is_finite() && (0. ..=1.).contains(v)),
                "freeform colors must be finite encoded-sRGB RGBA in [0,1]"
            );
            ensure!(
                point
                    .position
                    .iter()
                    .all(|v| v.is_finite() && (0. ..=1.).contains(v)),
                "freeform positions must be finite and in [0,1]"
            );
            for previous in &points[..index] {
                let dx = point.position[0] - previous.position[0];
                let dy = point.position[1] - previous.position[1];
                ensure!(
                    dx.hypot(dy) >= 0.0001,
                    "freeform points must be separated by at least 0.0001"
                );
            }
        }
        if points.len() > 3 {
            return specialized_freeform(points, codes);
        }
        let stops: Vec<_> = points
            .iter()
            .map(|point| BrushStop::new(0., point.color))
            .collect();
        let mut brush = Self::new(&stops, 0., [0.; 4])?;
        let second = points.get(1).unwrap_or(&points[0]);
        let third = points.get(2).unwrap_or(&points[0]);
        brush.parameters.stops = [
            points[0].position[0],
            points[0].position[1],
            second.position[0],
            second.position[1],
        ];
        brush.parameters.gradient = [third.position[0], third.position[1], 0., 0.];
        brush.parameters.options[0] = -(points.len() as f32);
        if let Some(codes) = codes {
            static INLINE: OnceLock<Result<Arc<BrushProgram>, String>> = OnceLock::new();
            let program = INLINE
                .get_or_init(|| {
                    let field = format!(
                        "{}\n{}",
                        SHAPED_DISTANCE,
                        include_str!("transformed_inline.wgsl")
                    );
                    BrushProgram::new(&field, MESH).map_err(|e| format!("{e:#}"))
                })
                .clone()
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            brush.program = program.clone();
            brush.unmodulated = program;
            brush.parameters.gradient[2..].copy_from_slice(&codes[..2]);
            // Preserve the negative freeform dispatch and reserve -4 for mesh.
            if points.len() == 3 {
                brush.parameters.options[0] = -6. - codes[2];
            }
        }
        Ok(brush)
    }
    /// Regular 2x2 Hermite color patch, in row-major order: top-left, top-right,
    /// bottom-left, bottom-right. Geometry stays a unit rectangle. Zero color
    /// derivatives at corners give the same Hermite color basis as MeshGradient.
    /// This does not implement distorted geometry, folds or larger patch grids.
    pub fn mesh(colors: [[f32; 4]; 4]) -> Result<Self> {
        for color in colors {
            ensure!(
                color
                    .iter()
                    .all(|v| v.is_finite() && (0. ..=1.).contains(v)),
                "mesh colors must be finite encoded-sRGB RGBA in [0,1]"
            );
        }
        let mut brush = Self::solid(colors[0])?;
        brush.parameters.second = colors[1];
        brush.parameters.third = colors[2];
        brush.parameters.stops = colors[3];
        brush.parameters.options[0] = -4.;
        Ok(brush)
    }
    /// Convert a 2x2 through 3x3 legacy grid without changing its opaque color field.
    /// A regular 2x2 grid shares the inline mesh program. Other accepted grids use
    /// the certified Hermite inverse; unsupported geometry returns an error.
    #[cfg(any(target_os = "macos", target_os = "windows", feature = "wgpu"))]
    pub fn from_mesh_grid(grid: &crate::MeshGrid) -> Result<Self> {
        ensure!(
            (2..=3).contains(&grid.width()) && (2..=3).contains(&grid.height()),
            "direct mesh brushes require 2..=3 rows and columns; use MeshGradient for larger grids"
        );
        let regular = grid.width() == 2
            && grid.height() == 2
            && grid.points().iter().enumerate().all(|(index, p)| {
                p.position == [(index % 2) as f32, (index / 2) as f32]
                    && p.u_tangent == [1., 0.]
                    && p.v_tangent == [0., 1.]
            });
        if regular {
            return Self::mesh(std::array::from_fn(|i| {
                let c = grid.points()[i].color;
                [c[0], c[1], c[2], 1.]
            }));
        }
        Self::hermite_mesh(
            grid.width(),
            grid.height(),
            grid.points()
                .iter()
                .map(|p| {
                    BrushMeshPoint::new(
                        p.position,
                        p.u_tangent,
                        p.v_tangent,
                        [p.color[0], p.color[1], p.color[2], 1.],
                    )
                })
                .collect(),
        )
    }
}

fn specialized_freeform(
    points: &[BrushPoint],
    codes: Option<&[f32; MAX_FREEFORM_POINTS]>,
) -> Result<Brush> {
    type Key = Vec<[u32; 6]>;
    type Programs = OnceLock<std::sync::Mutex<cache::LiveBrushCache<Key, 16>>>;
    static PLAIN: Programs = OnceLock::new();
    static SHAPED: Programs = OnceLock::new();
    let programs = if codes.is_some() { &SHAPED } else { &PLAIN };
    let key = points
        .iter()
        .map(|point| {
            [
                point.position[0],
                point.position[1],
                point.color[0],
                point.color[1],
                point.color[2],
                point.color[3],
            ]
            .map(|v| if v == 0. { 0 } else { v.to_bits() })
        })
        .collect();
    let mut programs = programs.get_or_init(Default::default).lock().unwrap();
    let program = if let Some(program) = programs.get(&key) {
        program
    } else {
        let positions = points
            .iter()
            .map(|p| format!("vec2<f32>({:?},{:?})", p.position[0], p.position[1]))
            .collect::<Vec<_>>()
            .join(",");
        let colors = points
            .iter()
            .map(|p| {
                format!(
                    "vec4<f32>({:?},{:?},{:?},{:?})",
                    p.color[0], p.color[1], p.color[2], p.color[3]
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let count = points.len();
        let (helper, setup, distance) = if codes.is_some() {
            (
                SHAPED_DISTANCE,
                // Avoid dynamically indexing both dimensions of a matrix on DirectX.
                "var codes = array<f32,16>(
                    p.first.x, p.first.y, p.first.z, p.first.w,
                    p.second.x, p.second.y, p.second.z, p.second.w,
                    p.third.x, p.third.y, p.third.z, p.third.w,
                    p.stops.x, p.stops.y, p.stops.z, p.stops.w);",
                "shaped_distance(delta, codes[i])",
            )
        } else {
            ("", "", "dot(delta,delta)")
        };
        let field = format!(
            r#"
{helper}
const FIELD_POSITIONS: array<vec2<f32>,{count}> = array<vec2<f32>,{count}>({positions});
const FIELD_COLORS: array<vec4<f32>,{count}> = array<vec4<f32>,{count}>({colors});
fn freeform_color(uv: vec2<f32>, p: Parameters) -> vec4<f32> {{
    {setup}
    var distances: array<f32,{count}>;
    var nearest = 1e30;
    for (var i = 0u; i < {count}u; i += 1u) {{
        let delta = uv-FIELD_POSITIONS[i];
        let distance = {distance};
        if (distance == 0.) {{ return straight(associated(FIELD_COLORS[i])); }}
        distances[i] = distance;
        nearest = min(nearest,distance);
    }}
    var color = vec4(0.);
    var total = 0.;
    for (var i = 0u; i < {count}u; i += 1u) {{
        let weight = nearest/distances[i];
        color += associated(FIELD_COLORS[i])*weight;
        total += weight;
    }}
    return straight(color/total);
}}
"#
        );
        let program = BrushProgram::new(&field, MESH)?;
        programs.insert(key, &program);
        program
    };
    let mut brush = Brush::solid(points[0].color)?;
    brush.parameters.options[0] = -5.;
    if let Some(codes) = codes {
        let p = &mut brush.parameters;
        for (slot, chunk) in [&mut p.first, &mut p.second, &mut p.third, &mut p.stops]
            .into_iter()
            .zip(codes.as_chunks::<4>().0)
        {
            *slot = *chunk;
        }
    }
    brush.unmodulated = program.clone();
    brush.program = program;
    Ok(brush)
}

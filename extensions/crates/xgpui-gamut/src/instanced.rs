//! Opt-in direct main-pass wide SDR fills. Retain a painter or clone it to share batches.
use crate::{WideColor, color::*};
use anyhow::{Result, ensure};
use gpui::{App, Bounds, BoxPainter, Corners, PaintedBox, Painter, Pixels, Window};
use std::sync::OnceLock;
use xgpui_shader::instanced::{InstanceField, ShaderInstance, ShaderProgram, WindowShaderExt};

#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Parameters {
    first: [f32; 4],
    second: [f32; 4],
    axis: [f32; 4],
    options: [f32; 4],
    shape: [f32; 4],
}
impl ShaderInstance for Parameters {
    const FIELDS: &'static [InstanceField] = &[
        InstanceField {
            name: "first",
            offset: 0,
            components: 4,
        },
        InstanceField {
            name: "second",
            offset: 16,
            components: 4,
        },
        InstanceField {
            name: "axis",
            offset: 32,
            components: 4,
        },
        InstanceField {
            name: "options",
            offset: 48,
            components: 4,
        },
        InstanceField {
            name: "shape",
            offset: 64,
            components: 4,
        },
    ];
}
/// Immutable two-stop linear gradient. Coordinates are normalized to fill bounds.
/// Stops remain extended linear P3 until interpolation and explicit output mapping.
#[derive(Clone, Debug)]
pub struct WideGradient {
    parameters: Parameters,
}
impl WideGradient {
    /// Construct a two-stop gradient with explicit interpolation and mapping.
    /// Coincident endpoints select the second stop; outside positions extend stops.
    /// Upload channels and projection coefficients must fit finite f32 with magnitude
    /// <=65504, keeping GPU intermediate arithmetic within the supported SDR range.
    /// The shader maps with `Clip` or `ReduceChroma`; other policies, such as the
    /// CPU-only `CssLocalMinde`, return an error.
    /// The shader interpolates in linear RGB, OkLab or OkLCh; other spaces, such
    /// as `EncodedRgb`, `Hsl` and `Lab`, return an error.
    pub fn linear(
        start: [f64; 2],
        end: [f64; 2],
        colors: [LinearRgba; 2],
        interpolation: ColorInterpolation,
        mapping: GamutMapping,
    ) -> Result<Self> {
        ensure!(
            start.into_iter().chain(end).all(f64::is_finite),
            "gradient geometry must be finite"
        );
        let dx = end[0] - start[0];
        let dy = end[1] - start[1];
        let axis = if start == end {
            [0., 0., 1., 0.]
        } else {
            let length = dx.hypot(dy);
            ensure!(
                length.is_finite() && length > 0.,
                "gradient axis cannot be represented"
            );
            let x = (dx / length) / length;
            let y = (dy / length) / length;
            [x, y, -start[0] * x - start[1] * y, 0.]
        };
        let upload = |color: LinearRgba| -> Result<[f32; 4]> {
            let [r, g, b] = color.rgb().convert(RgbSpace::DisplayP3)?.components();
            checked([r, g, b, color.alpha()])
        };
        let (model, hue) = match interpolation {
            ColorInterpolation::LinearRgb => (0., 0.),
            ColorInterpolation::Oklab => (1., 0.),
            ColorInterpolation::Oklch(hue) => (
                2.,
                match hue {
                    HueInterpolation::Shorter => 0.,
                    HueInterpolation::Longer => 1.,
                    HueInterpolation::Increasing => 2.,
                    HueInterpolation::Decreasing => 3.,
                },
            ),
            other => anyhow::bail!(
                "{other:?} interpolation has no WGSL version; use LinearRgb, Oklab or Oklch"
            ),
        };
        Ok(Self {
            parameters: Parameters {
                first: upload(colors[0])?,
                second: upload(colors[1])?,
                axis: checked(axis)?,
                options: [model, hue, shader_mapping(mapping)?, 0.],
                shape: [0.; 4],
            },
        })
    }
}
/// The WGSL `gamut_map` policy ID; the shader implements only these two.
fn shader_mapping(mapping: GamutMapping) -> Result<f32> {
    match mapping {
        GamutMapping::Clip => Ok(0.),
        GamutMapping::ReduceChroma => Ok(1.),
        other => anyhow::bail!("{other:?} has no WGSL version; use Clip or ReduceChroma"),
    }
}
fn checked(values: [f64; 4]) -> Result<[f32; 4]> {
    ensure!(
        values.iter().all(|v| v.is_finite() && v.abs() <= 65504.),
        "gradient upload exceeds finite SDR range (65504)"
    );
    Ok(values.map(|v| v as f32))
}
/// Shared compiled solid/gradient program. All painter instances share program
/// identity; consecutive compatible fills can batch without producer textures.
#[derive(Clone)]
pub struct WidePainter {
    program: ShaderProgram<Parameters>,
}
fn solid_parameters(color: &WideColor) -> Parameters {
    Parameters {
        first: color.rgba,
        second: color.rgba,
        axis: [0.; 4],
        options: [0.; 4],
        shape: [0.; 4],
    }
}

struct WideBackground {
    painter: WidePainter,
    parameters: Parameters,
}

impl BoxPainter for WideBackground {
    fn paint(&self, area: &PaintedBox, window: &mut Window, _: &mut App) {
        if let Err(error) =
            self.painter
                .paint(window, area.bounds, area.corner_radii, self.parameters)
        {
            eprintln!("wide background: {error}");
        }
    }
}

impl WidePainter {
    /// Requires a window presenting wide SDR.
    /// A Display P3 background for the receiving box's resolved corners and opacity.
    pub fn color_background(&self, color: &WideColor) -> Painter {
        WideBackground {
            painter: self.clone(),
            parameters: solid_parameters(color),
        }
        .into()
    }

    /// Requires a window presenting wide SDR.
    /// A two-stop wide background with the same interpolation as `paint_gradient`.
    pub fn gradient_background(&self, gradient: &WideGradient) -> Painter {
        WideBackground {
            painter: self.clone(),
            parameters: gradient.parameters,
        }
        .into()
    }

    pub fn new() -> Result<Self> {
        static PROGRAM: OnceLock<std::result::Result<ShaderProgram<Parameters>, String>> =
            OnceLock::new();
        let program = PROGRAM
            .get_or_init(|| {
                ShaderProgram::new_linear_p3(&format!(
                    "{WGSL_COLOR_MATH}\n{}",
                    include_str!("instanced.wgsl")
                ))
                .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(|e| anyhow::anyhow!("wide fill program: {e}"))?
            .clone();
        Ok(Self { program })
    }
    /// Paint a bounded P3 solid with a uniform logical-pixel corner radius.
    /// Host clipping and inherited opacity are applied by the shader SPI.
    pub fn paint_color(
        &self,
        window: &mut Window,
        bounds: Bounds<Pixels>,
        radius: Pixels,
        color: &WideColor,
    ) -> Result<()> {
        self.paint(
            window,
            bounds,
            Corners::all(radius),
            solid_parameters(color),
        )
    }
    /// Paint a two-stop gradient. Mapping precedes host output association.
    pub fn paint_gradient(
        &self,
        window: &mut Window,
        bounds: Bounds<Pixels>,
        radius: Pixels,
        gradient: &WideGradient,
    ) -> Result<()> {
        self.paint(window, bounds, Corners::all(radius), gradient.parameters)
    }
    fn paint(
        &self,
        window: &mut Window,
        bounds: Bounds<Pixels>,
        radii: Corners<Pixels>,
        mut parameters: Parameters,
    ) -> Result<()> {
        let [x, y, w, h] = [
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        ];
        let radii = [
            radii.top_left,
            radii.top_right,
            radii.bottom_right,
            radii.bottom_left,
        ]
        .map(f32::from);
        ensure!(
            [x, y, w, h].iter().all(|v| v.is_finite())
                && w >= 0.
                && h >= 0.
                && radii.iter().all(|r| r.is_finite() && *r >= 0.),
            "invalid wide fill bounds or radius"
        );
        if w == 0. || h == 0. {
            return Ok(());
        }
        parameters.shape = radii.map(|r| r.min(w.min(h) * 0.5));
        window.paint_custom_shader(bounds, &self.program, parameters)
    }
}

#[cfg(test)]
#[path = "instanced_tests.rs"]
mod tests;

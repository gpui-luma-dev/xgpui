use super::*;
use std::sync::Mutex;

impl Brush {
    // Keep the existing circular program untouched. Only the shape entry
    // changes, so every gradient, mesh and noise material can be reused.
    pub(super) fn smooth_program(&self) -> Result<ShaderProgram<BrushInstance>> {
        static PROGRAMS: OnceLock<Mutex<ProgramCache<u64>>> = OnceLock::new();
        let mut cache = PROGRAMS.get_or_init(Default::default).lock().unwrap();
        let key = self.program.id();
        if let Some(program) = cache.get(&key) {
            return Ok(program);
        }
        let source = self.program.with_coverage(concat!(
            include_str!("../corner.wgsl"),
            "\n",
            include_str!("smooth.wgsl")
        ));
        let program = ShaderProgram::new(&source)?;
        cache.insert(key, program.clone());
        Ok(program)
    }

    pub(crate) fn paint_smooth(
        &self,
        window: &mut Window,
        bounds: Bounds<Pixels>,
        radii: Corners<Pixels>,
        border: Option<gpui::Edges<Pixels>>,
        smoothing: f32,
    ) -> Result<()> {
        let mut instance = self.instance(bounds, radii)?;
        // Reuse the border flag in this variant. The sign distinguishes
        // border from fill, leaving the complete 128-byte material intact.
        instance.options[1] = -smoothing;
        if let Some(widths) = border {
            instance.widths = [
                widths.top.into(),
                widths.right.into(),
                widths.bottom.into(),
                widths.left.into(),
            ];
            instance.options[1] = smoothing;
        }
        window.paint_custom_shader(bounds, &self.smooth_program()?, instance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "wgpu")]
    use gpui::{
        ContentMask, DevicePixels, PlatformHeadlessRenderer, Scene, ShaderDraw, point, px, size,
    };
    #[cfg(feature = "wgpu")]
    use xgpui_curve::{
        geom::{self, Point, Rect},
        shape::Squircle,
    };

    #[test]
    fn continuous_brush_reuses_program_and_payload() {
        let a = Brush::solid([1.; 4]).unwrap();
        let b = Brush::linear(
            45.,
            vec![BrushStop::new(0., [0.; 4]), BrushStop::new(1., [1.; 4])],
        )
        .unwrap();
        let program = a.smooth_program().unwrap();
        assert_eq!(program.id(), b.smooth_program().unwrap().id());
        assert_ne!(program.id(), a.program.id());
        assert_eq!(std::mem::size_of::<BrushInstance>(), 128);
    }

    #[test]
    fn corner_entry_preserves_specialized_material_and_noise() -> Result<()> {
        let mut brush = Brush::freeform(vec![
            BrushPoint::new([0., 0.], [1., 0., 0., 1.]),
            BrushPoint::new([1., 0.], [0., 1., 0., 1.]),
            BrushPoint::new([1., 1.], [0., 0., 1., 1.]),
            BrushPoint::new([0., 1.], [1.; 4]),
        ])?;
        let plain = brush.smooth_program()?;
        brush = brush.with_noise(Noise::simplex(0.04, 2, 0.4), BlendMode::Overlay)?;
        let noisy = brush.smooth_program()?;
        assert_ne!(noisy.id(), plain.id());
        assert_eq!(noisy.id(), brush.smooth_program()?.id());
        // A reference to the entry point in a comment must never be parsed
        // as a definition or change which coverage function gets compiled.
        let base = format!("// fn shade( example\n{}", brush.program.base);
        brush.program = BrushProgram::with_color(base.into(), brush.program.color.clone())?;
        brush.smooth_program()?;
        Ok(())
    }

    #[cfg(feature = "wgpu")]
    #[test]
    fn continuous_corner_readback_matches_squircle() -> Result<()> {
        #[cfg_attr(
            not(any(target_os = "macos", target_os = "windows")),
            allow(unused_mut)
        )]
        let mut renderers: Vec<Box<dyn PlatformHeadlessRenderer>> =
            vec![Box::new(gpui_wgpu::WgpuHeadlessRenderer::new()?)];
        #[cfg(target_os = "macos")]
        renderers.push(Box::new(
            gpui_apple::metal_renderer::MetalHeadlessRenderer::new()?,
        ));
        #[cfg(target_os = "windows")]
        if std::env::var("XGPUI_BRUSH_NATIVE").as_deref() == Ok("1") {
            renderers.push(Box::new(gpui_windows::Dx11HeadlessRenderer::new()?));
        }
        let brush = Brush::solid([1.; 4])?;
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(256.), px(224.)));
        let radii = Corners {
            top_left: px(56.),
            top_right: px(0.),
            bottom_left: px(86.),
            bottom_right: px(33.),
        };
        for renderer in renderers.iter_mut() {
            let mut worst = 0.0_f64;
            for scale in [1., 1.25, 1.5, 2., 3.] {
                let width = (256. * scale) as i32;
                let height = (224. * scale) as i32;
                for s in [0., 0.6, 1.] {
                    let mut instance = brush.instance(bounds, radii)?;
                    let program = if s == 0. {
                        brush.program.circular.clone()
                    } else {
                        instance.options[1] = -s;
                        brush.smooth_program()?
                    };
                    let mut scene = Scene::default();
                    let bounds = bounds.scale(scale);
                    let content_mask = ContentMask { bounds };
                    scene.insert_primitive(gpui::Quad {
                        bounds,
                        content_mask,
                        background: gpui::black().into(),
                        ..Default::default()
                    });
                    scene.insert_primitive(gpui::Primitive::Shader(ShaderDraw {
                        bounds,
                        content_mask,
                        order: 0,
                        opacity: 1.,
                        scale_factor: scale,
                        program: program.scene_program(),
                        data: program.pack(&instance)?,
                        glyph_mask: None,
                        path_mask: None,
                    }));
                    scene.finish();
                    let image = renderer.render_scene_to_image(
                        &scene,
                        size(DevicePixels(width), DevicePixels(height)),
                    )?;
                    let reference = Squircle::with_radii(
                        Rect::new(0., 0., width.into(), height.into()),
                        [56., 0., 33., 86.].map(|r| r * scale as f64),
                        s.into(),
                    )?
                    .to_path(0.00001);
                    // For the analytic AA ramp, intensity over black encodes
                    // 0.5 - signed distance in physical pixels. Check every
                    // partial pixel and guard against missing or extra lobes.
                    let mut checked = 0;
                    for (x, y, pixel) in image.enumerate_pixels() {
                        let a = pixel.0[0];
                        if (a == 0 || a == 255) && (x % 13 != 0 || y % 13 != 0) {
                            continue;
                        }
                        let p = Point::new(x as f64 + 0.5, y as f64 + 0.5);
                        let inside = geom::winding(&reference, p) != 0;
                        if (a == 0 && !inside) || (a == 255 && inside) {
                            continue;
                        }
                        let distance = geom::nearest_on_path(&reference, p).unwrap().distance;
                        let signed = if inside { -distance } else { distance };
                        let error = (0.5 - a as f64 / 255. - signed).abs();
                        assert!(
                            error <= 0.25,
                            "at {p:?}, scale {scale}, smoothing {s}, channel {a}, distance {signed}, error {error}"
                        );
                        worst = worst.max(error);
                        checked += 1;
                    }
                    assert!(checked > 60);
                }
            }
            eprintln!("maximum contour error {worst:.4} device px");
        }
        Ok(())
    }
}

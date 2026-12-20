//! End-to-end paint and submission checks using the real Painted surface.
use super::*;

#[derive(Debug, Clone, Copy)]
enum Mode {
    Native,
    Painted,
    Smooth(f32),
    Dashes,
    Custom,
}

struct Grid(Mode);
impl Render for Grid {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut grid = div().size_full().bg(black());
        for i in 0..96 {
            let decorate = |d: xgpui_shader::Painted| {
                d.absolute()
                    .left(px(80. * (i % 12) as f32 + 4.))
                    .top(px(80. * (i / 12) as f32 + 4.))
                    .size(px(72.))
                    .rounded(px(18.))
                    .bg(white())
            };
            grid = match self.0 {
                Mode::Native => grid.child(
                    div()
                        .absolute()
                        .left(px(80. * (i % 12) as f32 + 4.))
                        .top(px(80. * (i / 12) as f32 + 4.))
                        .size(px(72.))
                        .rounded(px(18.))
                        .bg(white()),
                ),
                Mode::Painted => grid.child(decorate(painted())),
                Mode::Smooth(s) => grid.child(decorate(painted()).corner_smoothing(s)),
                Mode::Dashes => grid.child(
                    decorate(painted())
                        .corner_smoothing(0.6)
                        .border_2()
                        .border_dashed()
                        .border_color(black()),
                ),
                Mode::Custom => grid.child(
                    decorate(painted())
                        .corner_smoothing(0.6)
                        .bg_paint(Arc::new(SolidColor::new([1.; 4]).unwrap())),
                ),
            };
        }
        grid
    }
}

struct Timed {
    renderer: Box<dyn PlatformHeadlessRenderer>,
    frames: usize,
}

impl PlatformHeadlessRenderer for Timed {
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.renderer.sprite_atlas()
    }
    fn render_scene(&mut self, scene: &Scene, extent: Size<DevicePixels>) -> Result<()> {
        self.renderer.render_scene(scene, extent)
    }
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        extent: Size<DevicePixels>,
    ) -> Result<image::RgbaImage> {
        // Warm pipeline and resource caches. Drain the GPU with one final
        // synchronous readback, amortized across the recorded submissions.
        self.renderer.render_scene_to_image(scene, extent)?;
        let start = Instant::now();
        for _ in 1..self.frames {
            self.renderer.render_scene(scene, extent)?;
        }
        let image = self.renderer.render_scene_to_image(scene, extent)?;
        let ms = start.elapsed().as_secs_f64() * 1000. / self.frames as f64;
        println!(
            "{ms:.3} ms/frame, {} batches, {} native quads, {} shader instances, {} paths, {} custom draws",
            scene.batches().count(),
            scene.quads.len(),
            scene.shader_draws.len(),
            scene.paths.len(),
            scene.custom_draws.len()
        );
        Ok(image)
    }
}

pub(super) fn run(frames: usize, wgpu: bool, png: Option<&std::path::Path>) -> Result<()> {
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(NoopTextSystem::new()),
        Arc::new(()),
        move || {
            let renderer: Box<dyn PlatformHeadlessRenderer> = if wgpu {
                Box::new(gpui_wgpu::WgpuHeadlessRenderer::new()?)
            } else {
                gpui_platform::current_headless_renderer()?.expect("native renderer")
            };
            Ok(Some(Box::new(Timed { renderer, frames })))
        },
    );
    let mut baseline = None;
    for mode in [
        Mode::Native,
        Mode::Painted,
        Mode::Smooth(0.),
        Mode::Smooth(0.6),
        Mode::Smooth(1.),
        Mode::Dashes,
        Mode::Custom,
    ] {
        let handle = cx.open_window(size(px(960.), px(640.)), |_, cx| cx.new(|_| Grid(mode)))?;
        cx.simulate_window_scale_factor_change(handle.into(), 1.);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx))?;
        print!("{mode:?}   ");
        let shot = cx.capture_screenshot(handle.into())?;
        ensure!(
            shot.get_pixel(40, 40).0[0] > 245 && shot.get_pixel(4, 4).0[0] < 10,
            "unexpected center or corner for {mode:?}"
        );
        match mode {
            Mode::Native => baseline = Some(shot),
            Mode::Painted | Mode::Smooth(0.) => ensure!(
                Some(&shot) == baseline.as_ref(),
                "zero smoothing changed output"
            ),
            Mode::Smooth(s) => {
                ensure!(
                    Some(&shot) != baseline.as_ref(),
                    "smoothing {s} did not change coverage"
                );
                if s == 0.6
                    && let Some(path) = png
                {
                    shot.save(path)?;
                }
            }
            Mode::Dashes => {
                for side in 0..4 {
                    let samples = (23..57).map(|i| match side {
                        0 => (i, 4),
                        1 => (75, i),
                        2 => (i, 75),
                        _ => (4, i),
                    });
                    let dark = samples
                        .filter(|&(x, y)| shot.get_pixel(x, y).0[0] < 50)
                        .count();
                    ensure!(
                        (10..=24).contains(&dark),
                        "dash gaps on side {side}: {dark} dark pixels"
                    );
                }
            }
            Mode::Custom => {}
        }
    }
    Ok(())
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn corner_grid_readbacks() -> Result<()> {
    run(1, false, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xgpui_curve::{
        geom::{self, Rect},
        shape::Squircle,
    };

    struct ShadowView(bool);
    impl Render for ShadowView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut shadow = BoxShadow::new(px(3.), px(2.), white())
                .spread_radius(px(2.))
                .blur_radius(px(3.));
            shadow.inset = self.0;
            div().size_full().bg(black()).child(
                painted()
                    .absolute()
                    .left(px(16.))
                    .top(px(16.))
                    .size(px(96.))
                    .rounded(px(24.))
                    .corner_smoothing(0.6)
                    .shadow(vec![shadow]),
            )
        }
    }

    #[::core::prelude::v1::test]
    fn continuous_box_shadows_follow_blurred_reference() -> Result<()> {
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        for inset in [false, true] {
            let handle = cx.open_window(size(px(128.), px(128.)), |_, cx| {
                cx.new(|_| ShadowView(inset))
            })?;
            cx.simulate_window_scale_factor_change(handle.into(), 1.);
            cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            let image = cx.capture_screenshot(handle.into())?;
            let spread = if inset { -2. } else { 2. };
            let path = Squircle::new(
                Rect::new(19. - spread, 18. - spread, 115. + spread, 114. + spread),
                if inset { 22. } else { 24. },
                0.6,
            )?
            .to_path(0.0001);
            let receiver =
                Squircle::new(Rect::new(16., 16., 112., 112.), 24., 0.6)?.to_path(0.0001);
            // Independent 2x supersampled mask, convolved with a truncated
            // Gaussian (sigma 3px) at corner, shoulder and straight-edge probes.
            for (x, y) in [
                (20, 27),
                (24, 24),
                (28, 21),
                (32, 18),
                (44, 19),
                (64, 19),
                (113, 62),
                (9, 30),
                (46, 46),
            ] {
                let center = geom::Point::new(x as f64 + 0.5, y as f64 + 0.5);
                let mut total = 0.;
                let mut sum = 0.;
                for i in -18..18 {
                    for j in -18..18 {
                        let offset = geom::Vec2::new(i as f64 + 0.5, j as f64 + 0.5) * 0.5;
                        let weight = (-offset.hypot2() / 18.).exp();
                        total += weight;
                        if geom::winding(&path, center + offset) != 0 {
                            sum += weight;
                        }
                    }
                }
                let expected = if inset {
                    let dist = geom::nearest_on_path(&receiver, center).unwrap().distance;
                    let signed = if geom::winding(&receiver, center) == 0 {
                        dist
                    } else {
                        -dist
                    };
                    (1. - sum / total) * (0.5 - signed).clamp(0., 1.)
                } else {
                    sum / total
                };
                let channel = image.get_pixel(x, y).0[0] as f64 / 255.;
                assert!(
                    (channel - expected).abs() < 0.08,
                    "{x},{y} inset={inset}: {channel} vs {expected}"
                );
            }
        }
        Ok(())
    }

    struct BorderView;
    impl Render for BorderView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().bg(black()).child(
                div().w(px(85.)).h(px(96.)).overflow_hidden().child(
                    painted()
                        .size(px(96.))
                        .rounded(px(24.))
                        .rounded_tr(px(0.))
                        .corner_smoothing(1.)
                        .opacity(0.5)
                        .border_1()
                        .border_b_8()
                        .border_color(white())
                        .bg(rgb(0x0000ff)),
                ),
            )
        }
    }

    #[::core::prelude::v1::test]
    fn continuous_surface_preserves_mask_opacity_and_border_widths() -> Result<()> {
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let handle = cx.open_window(size(px(96.), px(96.)), |_, cx| cx.new(|_| BorderView))?;
        cx.simulate_window_scale_factor_change(handle.into(), 1.);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx))?;
        let shot = cx.capture_screenshot(handle.into())?;
        for (x, y, expected) in [
            (0, 0, [0, 0, 0]),
            (48, 0, [128, 128, 192]),
            (48, 1, [0, 0, 128]),
            (48, 87, [0, 0, 128]),
            (48, 88, [128, 128, 192]),
            (87, 48, [0, 0, 0]),
        ] {
            let got = shot.get_pixel(x, y).0;
            assert!(
                got.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
                "{x},{y}: {got:?}"
            );
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
#[::core::prelude::v1::test]
fn continuous_wide_sdr_surface_and_custom_coverage() -> Result<()> {
    let mut cx =
        HeadlessAppContext::with_platform(Arc::new(NoopTextSystem::new()), Arc::new(()), || {
            let mut renderer = gpui_apple::metal_renderer::MetalHeadlessRenderer::new()?;
            assert_eq!(
                renderer
                    .set_color_mode(WindowColorMode::WideGamutSdr)?
                    .effective(),
                WindowColorMode::WideGamutSdr
            );
            Ok(Some(Box::new(renderer)))
        });
    for mode in [Mode::Smooth(0.6), Mode::Custom] {
        let handle = cx.open_window(size(px(80.), px(80.)), |_, cx| cx.new(|_| Grid(mode)))?;
        cx.simulate_window_scale_factor_change(handle.into(), 1.);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx))?;
        let image = cx.capture_screenshot(handle.into())?;
        assert!(image.get_pixel(40, 40).0[0] > 245);
        assert!(image.get_pixel(4, 4).0[0] < 10);
    }
    Ok(())
}

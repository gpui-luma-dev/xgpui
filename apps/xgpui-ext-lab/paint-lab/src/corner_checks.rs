//! End-to-end paint and submission checks using the real Painted surface.
use super::corner_grid::{CASES, COUNT, Grid, Mode};
use super::*;
use std::time::Duration;
use xgpui_media::{LoadStatus, MediaImage, MediaLoader, UploadStatus};

fn load_image(path: &std::path::Path) -> Result<Arc<MediaImage>> {
    let mut job = MediaLoader::default().load(path)?;
    let start = Instant::now();
    loop {
        if let Some(image) = job.try_take() {
            return Ok(Arc::new(image));
        }
        if let LoadStatus::Failed(error) = job.status() {
            anyhow::bail!(error);
        }
        ensure!(
            start.elapsed() < Duration::from_secs(30),
            "decode timed out"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait_for_image(image: &MediaImage, mut draw: impl FnMut() -> Result<()>) -> Result<()> {
    let start = Instant::now();
    loop {
        draw()?;
        match image.upload_status() {
            UploadStatus::Failed(error) => anyhow::bail!(error),
            UploadStatus::Ready => return Ok(()),
            _ => {
                ensure!(
                    start.elapsed() < Duration::from_secs(30),
                    "upload timed out"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

struct Timed {
    renderer: Box<dyn PlatformHeadlessRenderer>,
    frames: usize,
    mode: Mode,
    image: Option<Arc<MediaImage>>,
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
        let batches = scene.batches().count();
        if self.mode == Mode::Border {
            ensure!(
                batches == 2 && scene.shader_draws.len() == COUNT * 2,
                "solid borders and fills should share one shader batch"
            );
        }
        if matches!(self.mode, Mode::Smooth(s) if s > 0.)
            || matches!(self.mode, Mode::Mixed | Mode::Brush)
        {
            ensure!(batches == 2 && scene.quads.len() == 1 && scene.shader_draws.len() == COUNT
                && scene.batches().any(|batch| matches!(batch, PrimitiveBatch::Shaders {range, ..} if range.len() == COUNT)),
                "expected one background and one {COUNT}-instance shader batch for {:?}", self.mode);
        } else if matches!(self.mode, Mode::Native | Mode::Painted | Mode::Smooth(0.)) {
            ensure!(
                batches == 1 && scene.quads.len() == COUNT + 1,
                "native quad batching changed"
            );
        }
        if let Some(image) = &self.image {
            wait_for_image(image, || self.renderer.render_scene(scene, extent))?;
        }
        // Warm pipeline and resource caches. Drain the GPU with one final
        // synchronous readback, amortized across the recorded submissions.
        self.renderer.render_scene_to_image(scene, extent)?;
        let start = Instant::now();
        for _ in 1..self.frames {
            self.renderer.render_scene(scene, extent)?;
        }
        let image = self.renderer.render_scene_to_image(scene, extent)?;
        if let Some(source) = &self.image {
            ensure!(
                source.upload_count() == 1,
                "retained source uploaded more than once"
            );
        }
        let ms = start.elapsed().as_secs_f64() * 1000. / self.frames as f64;
        println!(
            "{ms:.3} ms/frame, {} batches, {} native quads, {} shader instances, {} paths, {} custom draws",
            batches,
            scene.quads.len(),
            scene.shader_draws.len(),
            scene.paths.len(),
            scene.custom_draws.len()
        );
        Ok(image)
    }
}

pub(super) fn run(frames: usize, wgpu: bool, png: Option<&std::path::Path>) -> Result<()> {
    ensure!(frames > 0, "choose at least one frame");
    let mut baseline = None;
    let mut partial = None;
    let mut full = None;
    for &mode in CASES {
        let image = if mode == Mode::Media {
            Some(load_image(
                &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("extensions-web/assets/italy/Italy-sRGB.jpg"),
            )?)
        } else {
            None
        };
        let source = image.clone();
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            move || {
                let renderer: Box<dyn PlatformHeadlessRenderer> = if wgpu {
                    Box::new(gpui_wgpu::WgpuHeadlessRenderer::new()?)
                } else {
                    gpui_platform::current_headless_renderer()?.expect("native renderer")
                };
                Ok(Some(Box::new(Timed {
                    renderer,
                    frames,
                    mode,
                    image: source.clone(),
                })))
            },
        );
        let handle = cx.open_window(size(px(960.), px(640.)), |_, cx| {
            cx.new(|_| Grid {
                mode,
                image: image.map(|v| v as Arc<dyn CustomContent>),
            })
        })?;
        cx.simulate_window_scale_factor_change(handle.into(), 1.);
        let recording = cx.update_window(handle.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
            let start = Instant::now();
            for _ in 0..frames {
                window.refresh();
                window.draw(cx).clear(cx);
            }
            start.elapsed().as_secs_f64() * 1000. / frames as f64
        })?;
        print!("{mode:?}   {recording:.3} ms record, ");
        let shot = cx.capture_screenshot(handle.into())?;
        ensure!(
            shot.get_pixel(4, 4).0[0] < 10,
            "unexpected corner for {mode:?}"
        );
        if !matches!(mode, Mode::Pattern | Mode::Media) {
            ensure!(
                shot.get_pixel(40, 40).0[0] > 245,
                "unexpected center for {mode:?}"
            );
        }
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
                if s == 0.6 {
                    partial = Some(shot);
                } else {
                    full = Some(shot);
                }
            }
            Mode::Mixed => {
                let a = partial.as_ref().unwrap();
                let b = full.as_ref().unwrap();
                ensure!(a != b, "smoothing levels are indistinguishable");
                for (x, y, pixel) in shot.enumerate_pixels() {
                    let reference = if (x / 80) % 2 == 0 { a } else { b };
                    ensure!(
                        pixel == reference.get_pixel(x, y),
                        "mixed smoothing mismatch at {x},{y}"
                    );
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
            Mode::Pattern | Mode::Media => ensure!(
                (24..56).any(|x| shot.get_pixel(x, 40).0[..3].iter().any(|&v| v > 20)),
                "empty {mode:?} output"
            ),
            Mode::Brush | Mode::Gradient => ensure!(
                shot.get_pixel(15, 40).0[1] < shot.get_pixel(65, 40).0[1],
                "missing gradient"
            ),
            Mode::Border => ensure!(shot.get_pixel(40, 4).0[0] < 10, "missing solid border"),
            Mode::BrushDashes => ensure!(
                (23..57).any(|x| shot.get_pixel(x, 4).0[1] < 200),
                "missing brush dashes"
            ),
            Mode::Shadows | Mode::Custom => {}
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

#[cfg(all(test, any(target_os = "macos", target_os = "windows")))]
#[::core::prelude::v1::test]
fn continuous_wide_sdr_surface_and_custom_coverage() -> Result<()> {
    let mut cx =
        HeadlessAppContext::with_platform(Arc::new(NoopTextSystem::new()), Arc::new(()), || {
            #[cfg(target_os = "windows")]
            let mut renderer = gpui_windows::Dx11HeadlessRenderer::new()?;
            #[cfg(target_os = "macos")]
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
        let handle = cx.open_window(size(px(80.), px(80.)), |_, cx| {
            cx.new(|_| Grid { mode, image: None })
        })?;
        cx.simulate_window_scale_factor_change(handle.into(), 1.);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx))?;
        let image = cx.capture_screenshot(handle.into())?;
        assert!(image.get_pixel(40, 40).0[0] > 245);
        assert!(image.get_pixel(4, 4).0[0] < 10);
    }
    Ok(())
}

#[cfg(test)]
mod media {
    use super::*;

    struct Placement {
        source: Arc<MediaImage>,
        bounds: Bounds<Pixels>,
        smoothing: f32,
    }

    impl Render for Placement {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().bg(black()).child(
                painted()
                    .absolute()
                    .left(self.bounds.left())
                    .top(self.bounds.top())
                    .w(self.bounds.size.width)
                    .h(self.bounds.size.height)
                    .rounded(px(24.))
                    .corner_smoothing(self.smoothing)
                    .bg_paint(self.source.clone()),
            )
        }
    }

    #[::core::prelude::v1::test]
    fn one_upload_survives_translation_resize_and_mask_changes() -> Result<()> {
        // A stretched square photo makes cropping and a flipped texture easy to detect.
        let rim = [255u8, 0, 255];
        let colors = [[255u8, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]];
        let path = tempfile::Builder::new().suffix(".png").tempfile()?;
        image::RgbImage::from_fn(32, 32, |x, y| {
            if x < 5 || y < 5 {
                image::Rgb(rim)
            } else {
                image::Rgb(colors[(x / 16 + 2 * (y / 16)) as usize])
            }
        })
        .save(path.path())?;
        let source = load_image(path.path())?;
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let handle = cx.open_window(size(px(200.), px(160.)), |_, cx| {
            cx.new(|_| Placement {
                source: source.clone(),
                bounds: Bounds::default(),
                smoothing: 0.6,
            })
        })?;
        for (left, top, width, height, scale) in [(8, 16, 128, 80, 1.), (64, 24, 80, 112, 1.5)] {
            cx.simulate_window_scale_factor_change(handle.into(), scale);
            let mut shots = Vec::new();
            for smoothing in [0.6, 1., 0.6] {
                handle.update(&mut cx, |view, _, cx| {
                    view.bounds = Bounds::new(
                        point(px(left as f32), px(top as f32)),
                        size(px(width as f32), px(height as f32)),
                    );
                    view.smoothing = smoothing;
                    cx.notify();
                })?;
                cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx))?;
                wait_for_image(&source, || cx.capture_screenshot(handle.into()).map(drop))?;
                let shot = cx.capture_screenshot(handle.into())?;
                let at = |v: u32| (v as f32 * scale) as u32;
                for (x, y, expected) in [
                    (left, top, [0; 3]),
                    (left - 2, top + height / 2, [0; 3]),
                    (left + width + 2, top + height / 2, [0; 3]),
                    (left + width / 10, top + height / 2, rim),
                    (left + width / 2, top + height / 10, rim),
                    (left + width / 4, top + height / 4, colors[0]),
                    (left + width * 3 / 4, top + height / 4, colors[1]),
                    (left + width / 4, top + height * 3 / 4, colors[2]),
                    (left + width * 3 / 4, top + height * 3 / 4, colors[3]),
                ] {
                    let got = shot.get_pixel(at(x), at(y)).0;
                    ensure!(
                        got.iter().zip(expected).all(|(v, c)| v.abs_diff(c) <= 3),
                        "image at {x},{y} scale {scale}: {got:?} vs {expected:?}"
                    );
                }
                shots.push(shot);
            }
            ensure!(shots[0] != shots[1], "stale mask after smoothing changed");
            ensure!(shots[0] == shots[2], "replayed mask changed");
        }
        ensure!(source.upload_count() == 1, "image was uploaded again");
        Ok(())
    }
}

#[cfg(test)]
mod border_regressions {
    use super::*;
    use xgpui_shader::{BackdropBlur, Brush};

    struct Border {
        smoothing: f32,
        blur: bool,
        dashed: bool,
    }

    impl Render for Border {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut card = painted()
                .size(px(96.))
                .rounded(px(12.5))
                .border(px(if self.dashed { 3. } else { 16. }))
                .border_brush(Brush::solid([1.; 4]).unwrap())
                .corner_smoothing(self.smoothing);
            if self.dashed {
                card = card.border_dashed();
            }
            if self.blur {
                card = card.backdrop_blur(BackdropBlur::new(px(4.)).unwrap());
            }
            div().size_full().bg(black()).child(card)
        }
    }

    #[::core::prelude::v1::test]
    fn dashed_brush_crosses_zero_and_backdrop_fallback() -> Result<()> {
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let handle = cx.open_window(size(px(96.), px(96.)), |_, cx| {
            cx.new(|_| Border {
                smoothing: 0.6,
                blur: false,
                dashed: true,
            })
        })?;
        cx.simulate_window_scale_factor_change(handle.into(), 1.);
        let mut shots = Vec::new();
        for (smoothing, blur) in [(0.6, false), (0., false), (0.6, true), (0.6, false)] {
            handle.update(&mut cx, |card, _, cx| {
                card.smoothing = smoothing;
                card.blur = blur;
                cx.notify();
            })?;
            cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx))?;
            let shot = cx.capture_screenshot(handle.into())?;
            let lit = (24..72).filter(|&x| shot.get_pixel(x, 1)[0] > 200).count();
            ensure!(
                (16..=32).contains(&lit),
                "expected both dashes and gaps, got {lit} lit pixels"
            );
            shots.push(shot);
        }
        ensure!(shots[0] != shots[1], "smoothing had no effect");
        ensure!(
            shots[1] == shots[2],
            "blur should select the circular dash contour"
        );
        ensure!(shots[0] == shots[3], "smoothing did not recover");
        Ok(())
    }

    #[::core::prelude::v1::test]
    fn thick_brush_covers_arc_centers() -> Result<()> {
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(NoopTextSystem::new()),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        let handle = cx.open_window(size(px(96.), px(96.)), |_, cx| {
            cx.new(|_| Border {
                smoothing: 0.6,
                blur: false,
                dashed: false,
            })
        })?;
        cx.simulate_window_scale_factor_change(handle.into(), 1.);
        cx.update_window(handle.into(), |_, window, cx| window.draw(cx).clear(cx))?;
        let shot = cx.capture_screenshot(handle.into())?;
        for x in [12, 83] {
            for y in [12, 83] {
                ensure!(shot.get_pixel(x, y)[0] > 250, "hole at {x},{y}");
            }
        }
        ensure!(
            shot.get_pixel(48, 48)[0] == 0,
            "border flooded the interior"
        );
        Ok(())
    }
}

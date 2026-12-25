use super::*;
use std::borrow::Cow;

fn extent() -> Size<DevicePixels> {
    size(DevicePixels(8), DevicePixels(8))
}
fn setup() -> Result<(Dx11HeadlessRenderer, Compositor)> {
    let renderer = Dx11HeadlessRenderer::new()?;
    let compositor = Compositor::new(&renderer.0.devices.as_ref().unwrap().device, extent())?;
    Ok((renderer, compositor))
}
#[derive(Debug)]
struct Patch(crate::custom_draw::Dx11WideSdrOutput);
impl CustomContent for Patch {
    fn prepare(
        &self,
        _backend: &dyn std::any::Any,
        _extent: Size<DevicePixels>,
    ) -> Result<Box<dyn std::any::Any>> {
        Ok(Box::new(self.0.clone()))
    }
}
fn patch(renderer: &Dx11HeadlessRenderer, color: [f32; 4]) -> Result<Patch> {
    ensure!(
        color
            .iter()
            .all(|v| v.is_finite() && (0. ..=1.).contains(v)),
        "invalid test P3 color"
    );
    let d = renderer.0.devices.as_ref().unwrap();
    let context =
        crate::custom_draw::Dx11CustomContext::new(d.device.clone(), d.device_context.clone())?;
    let output = context.create_wide_sdr_output(extent())?;
    let [r, g, b, a] = color;
    context.record_wide_sdr(&output, |deferred, target| {
        unsafe {
            deferred.ClearRenderTargetView(target, &[r * a, g * a, b * a, a]);
        }
        Ok(())
    })?;
    context.submit()?;
    Ok(Patch(output))
}
fn layer(source: &Patch, opacity: f32) -> Layer<'_> {
    Layer::P3 {
        source,
        extent: extent(),
        bounds: [0., 0., 8., 8.],
        opacity,
    }
}
fn scene(color: Rgba, x: f32, width: f32) -> Scene {
    let mut scene = Scene::default();
    let bounds = Bounds::new(
        point(ScaledPixels(x), ScaledPixels(0.)),
        size(ScaledPixels(width), ScaledPixels(8.)),
    );
    scene.insert_primitive(Quad {
        bounds,
        content_mask: ContentMask { bounds },
        background: color.into(),
        ..Default::default()
    });
    scene.finish();
    scene
}
fn read(renderer: &Dx11HeadlessRenderer, target: &Target) -> Result<Vec<[f32; 4]>> {
    let devices = renderer.0.devices.as_ref().unwrap();
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        target.texture.GetDesc(&mut desc);
    }
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    let mut staging = None;
    unsafe {
        devices
            .device
            .CreateTexture2D(&desc, None, Some(&mut staging))?;
    }
    let staging = staging.unwrap();
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        devices.device_context.OMSetRenderTargets(None, None);
        devices
            .device_context
            .CopyResource(&staging, &target.texture);
        devices
            .device_context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
    }
    let mut pixels = Vec::new();
    for y in 0..desc.Height as usize {
        // SAFETY: Map succeeded; copy each Width*8 row before Unmap, respecting RowPitch.
        let row = unsafe {
            std::slice::from_raw_parts(
                (mapped.pData as *const u8).add(y * mapped.RowPitch as usize),
                desc.Width as usize * 8,
            )
        };
        pixels.extend(row.as_chunks::<8>().0.iter().map(|p| {
            std::array::from_fn(|i| reference::half(u16::from_le_bytes([p[2 * i], p[2 * i + 1]])))
        }));
    }
    unsafe {
        devices.device_context.Unmap(&staging, 0);
    }
    Ok(pixels)
}
fn close(actual: [f32; 4], expected: [f32; 4], tolerance: f32) {
    for i in 0..4 {
        assert!(
            (actual[i] - expected[i]).abs() <= tolerance,
            "channel {i}: {actual:?} != {expected:?}"
        );
    }
}
#[::core::prelude::v1::test]
fn p3_conversion_preserves_saturation_and_neutral() -> Result<()> {
    let (mut r, c) = setup()?;
    for color in [
        [1., 0., 0., 1.],
        [0., 1., 0., 1.],
        [0., 0., 1., 1.],
        [1.; 4],
        [0.25, 0.25, 0.25, 1.],
    ] {
        let p = patch(&r, color)?;
        c.render(&mut r.0, &[layer(&p, 1.)])?;
        for pixel in read(&r, &c.target)? {
            close(pixel, reference::p3(color), 0.002);
        }
    }
    Ok(())
}
#[::core::prelude::v1::test]
fn associated_alpha_opacity_and_zero_alpha() -> Result<()> {
    let (mut r, c) = setup()?;
    for alpha in [0., 0.00001, 0.25, 1.] {
        let p = patch(&r, [1., 0., 0., alpha])?;
        c.render(&mut r.0, &[layer(&p, 0.5)])?;
        close(
            read(&r, &c.target)?[0],
            reference::p3([alpha * 0.5, 0., 0., alpha * 0.5]),
            if alpha < 0.001 { 0.0000001 } else { 0.0005 },
        );
    }
    Ok(())
}
#[::core::prelude::v1::test]
fn overlays_and_draw_order_preserve_intermediate_ui_and_clear_scratch() -> Result<()> {
    let (mut r, c) = setup()?;
    let red = patch(&r, [1., 0., 0., 1.])?;
    let blue = patch(&r, [0., 0., 1., 0.5])?;
    let overlay = scene(rgba(0x00ff0080), 0., 4.);
    let tooltip = scene(rgb(0xffffff), 6., 2.);
    for _ in 0..3 {
        c.render(
            &mut r.0,
            &[
                layer(&red, 1.),
                Layer::Ui(&overlay),
                layer(&blue, 1.),
                Layer::Ui(&tooltip),
            ],
        )?;
        let pixels = read(&r, &c.target)?;
        let base = reference::p3([1., 0., 0., 1.]);
        let a = 128. / 255.;
        let ui = [0., a, 0., a];
        close(
            pixels[1],
            reference::over(reference::p3([0., 0., 0.5, 0.5]), reference::over(ui, base)),
            0.005,
        );
        close(
            pixels[5],
            reference::over(reference::p3([0., 0., 0.5, 0.5]), base),
            0.003,
        );
        close(pixels[7], [1.; 4], 0.002);
    }
    c.render(
        &mut r.0,
        &[layer(&blue, 1.), Layer::Ui(&overlay), layer(&red, 1.)],
    )?;
    close(
        read(&r, &c.target)?[1],
        reference::p3([1., 0., 0., 1.]),
        0.002,
    );
    Ok(())
}
#[::core::prelude::v1::test]
fn native_srgb_decode_and_low_alpha_over_light_and_dark() -> Result<()> {
    let (mut r, c) = setup()?;
    let native = scene(rgb(0x808080), 0., 8.);
    c.render(&mut r.0, &[Layer::Ui(&native)])?;
    close(
        read(&r, &c.target)?[0],
        [
            reference::decode(128. / 255.),
            reference::decode(128. / 255.),
            reference::decode(128. / 255.),
            1.,
        ],
        0.002,
    );
    let p = patch(&r, [1., 0., 0., 0.00001])?;
    for gray in [0., 1.] {
        let bg = patch(&r, [gray, gray, gray, 1.])?;
        c.render(&mut r.0, &[layer(&bg, 1.), layer(&p, 1.)])?;
        close(
            read(&r, &c.target)?[0],
            reference::over(
                reference::p3([0.00001, 0., 0., 0.00001]),
                [gray, gray, gray, 1.],
            ),
            0.002,
        );
    }
    Ok(())
}
#[::core::prelude::v1::test]
fn invalid_frame_does_not_clear_previous_output() -> Result<()> {
    let (mut r, c) = setup()?;
    let p = patch(&r, [1.; 4])?;
    c.render(&mut r.0, &[layer(&p, 1.)])?;
    assert!(c.render(&mut r.0, &[layer(&p, f32::NAN)]).is_err());
    close(read(&r, &c.target)?[0], [1.; 4], 0.002);
    assert!(validate_extent(size(DevicePixels(0), DevicePixels(8))).is_err());
    assert!(validate_extent(size(DevicePixels(16384), DevicePixels(16384))).is_err());
    assert!(validate_extent(size(DevicePixels(-1), DevicePixels(8))).is_err());
    let (foreign, _) = setup()?;
    let foreign_patch = patch(&foreign, [1.; 4])?;
    assert!(c.render(&mut r.0, &[layer(&foreign_patch, 1.)]).is_err());
    close(read(&r, &c.target)?[0], [1.; 4], 0.002);
    Ok(())
}
#[::core::prelude::v1::test]
fn cached_subpixel_tiles_use_scalar_alpha_and_restore_legacy_pipeline() -> Result<()> {
    let (mut r, c) = setup()?;
    let extent = size(DevicePixels(4), DevicePixels(4));
    // An asymmetric LCD tile would fringe under dual-source rendering.
    let key = AtlasKey::Glyph(RenderGlyphParams {
        font_id: FontId(0),
        glyph_id: GlyphId(1),
        font_size: px(12.),
        subpixel_variant: point(0, 0),
        scale_factor: 1.,
        is_emoji: false,
        color_glyph: Default::default(),
        subpixel_rendering: true,
        dilation: 0,
    });
    let tile = r
        .sprite_atlas()
        .get_or_insert_with(key, &mut || {
            Ok(Some((extent, Cow::Owned([255u8, 64, 0, 255].repeat(16)))))
        })?
        .unwrap();
    let mut text = Scene::default();
    let bounds = Bounds::new(
        point(ScaledPixels(0.), ScaledPixels(0.)),
        size(ScaledPixels(8.), ScaledPixels(8.)),
    );
    text.insert_primitive(SubpixelSprite {
        order: 0,
        pad: 0,
        bounds,
        content_mask: ContentMask { bounds },
        color: white(),
        tile,
        transformation: TransformationMatrix::default(),
    });
    text.finish();
    let old_fragment = r.0.pipelines.subpixel_sprites.fragment.as_raw();
    let old_blend = r.0.pipelines.subpixel_sprites.blend_state.as_raw();
    c.render(&mut r.0, &[Layer::Ui(&text)])?;
    let pixels = read(&r, &c.target)?;
    let coverage = pixels[3 * 8 + 3][3];
    assert!(
        coverage > 0. && coverage < 1.,
        "scalar text needs associated alpha: {coverage}"
    );
    for p in pixels {
        close(p, [p[3]; 4], 0.004);
    }
    assert_eq!(
        r.0.pipelines.subpixel_sprites.fragment.as_raw(),
        old_fragment
    );
    assert_eq!(
        r.0.pipelines.subpixel_sprites.blend_state.as_raw(),
        old_blend
    );
    for gray in [0., 1.] {
        let bg = patch(&r, [gray, gray, gray, 1.])?;
        c.render(&mut r.0, &[layer(&bg, 1.), Layer::Ui(&text)])?;
        let p = read(&r, &c.target)?[3 * 8 + 3];
        close(
            p,
            [
                coverage + gray * (1. - coverage),
                coverage + gray * (1. - coverage),
                coverage + gray * (1. - coverage),
                1.,
            ],
            0.004,
        );
    }
    // Legacy rendering still uses its original pipeline after the scoped override.
    r.0.render(&text, WindowBackgroundAppearance::Opaque)?;
    r.0.set_color_mode(
        WindowColorMode::WideGamutSdr,
        WindowBackgroundAppearance::Opaque,
    )?;
    let image = r.render_scene_to_image(&text, size(DevicePixels(8), DevicePixels(8)))?;
    let p = image.get_pixel(3, 3).0;
    assert!(p[3] > 0 && p[3] < 255);
    assert_eq!(p[0], p[1]);
    assert_eq!(p[1], p[2]);
    Ok(())
}

#[::core::prelude::v1::test]
fn native_grayscale_tiles_keep_coverage_and_scene_mask() -> Result<()> {
    let (mut r, c) = setup()?;
    let tile_size = size(DevicePixels(4), DevicePixels(4));
    let key = AtlasKey::Glyph(RenderGlyphParams {
        font_id: FontId(0),
        glyph_id: GlyphId(2),
        font_size: px(12.),
        subpixel_variant: point(0, 0),
        scale_factor: 1.,
        is_emoji: false,
        color_glyph: Default::default(),
        subpixel_rendering: false,
        dilation: 0,
    });
    let tile = r
        .sprite_atlas()
        .get_or_insert_with(key, &mut || {
            Ok(Some((tile_size, Cow::Owned(vec![128; 16]))))
        })?
        .unwrap();
    let bounds = Bounds::new(
        point(ScaledPixels(0.), ScaledPixels(0.)),
        size(ScaledPixels(8.), ScaledPixels(8.)),
    );
    let mask = Bounds::new(
        point(ScaledPixels(0.), ScaledPixels(0.)),
        size(ScaledPixels(4.), ScaledPixels(8.)),
    );
    let mut text = Scene::default();
    text.insert_primitive(MonochromeSprite {
        order: 0,
        pad: 0,
        bounds,
        content_mask: ContentMask { bounds: mask },
        color: white(),
        tile,
        transformation: TransformationMatrix::unit(),
    });
    text.finish();
    c.render(&mut r.0, &[Layer::Ui(&text)])?;
    let first = read(&r, &c.target)?;
    let coverage = first[3 * 8 + 2][3];
    assert!(coverage > 0. && coverage < 1.);
    close(first[3 * 8 + 2], [coverage; 4], 0.004);
    close(first[3 * 8 + 6], [0.; 4], 0.00001);
    let bg = patch(&r, [1., 0., 0., 1.])?;
    c.render(&mut r.0, &[layer(&bg, 1.), Layer::Ui(&text)])?;
    let pixels = read(&r, &c.target)?;
    close(
        pixels[3 * 8 + 2],
        reference::over([coverage; 4], reference::p3([1., 0., 0., 1.])),
        0.004,
    );
    close(pixels[3 * 8 + 6], reference::p3([1., 0., 0., 1.]), 0.002);
    Ok(())
}

#[::core::prelude::v1::test]
fn native_run_retains_legacy_blending_and_wide_bounds_clip() -> Result<()> {
    let (mut r, c) = setup()?;
    let mut native = Scene::default();
    let bounds = Bounds::new(
        point(ScaledPixels(0.), ScaledPixels(0.)),
        size(ScaledPixels(8.), ScaledPixels(8.)),
    );
    for color in [rgb(0xff0000), rgba(0x00ff0080)] {
        native.insert_primitive(Quad {
            bounds,
            content_mask: ContentMask { bounds },
            background: color.into(),
            ..Default::default()
        });
    }
    native.finish();
    let blue = patch(&r, [0., 0., 1., 1.])?;
    c.render(
        &mut r.0,
        &[
            Layer::Ui(&native),
            Layer::P3 {
                source: &blue,
                extent: extent(),
                bounds: [4., 2., 8., 4.],
                opacity: 0.5,
            },
        ],
    )?;
    let pixels = read(&r, &c.target)?;
    // The UI run blends encoded sRGB before conversion, as in the legacy renderer.
    let expected = [
        reference::decode(127. / 255.),
        reference::decode(128. / 255.),
        0.,
        1.,
    ];
    close(pixels[1], expected, 0.005);
    close(pixels[3 * 8 + 3], expected, 0.005);
    close(
        pixels[3 * 8 + 5],
        reference::over(reference::p3([0., 0., 0.5, 0.5]), expected),
        0.005,
    );
    close(pixels[7 * 8 + 5], expected, 0.005);
    Ok(())
}

#[derive(Debug, Default)]
struct RecordingPatch {
    cached: std::sync::Mutex<Option<crate::custom_draw::Dx11WideSdrOutput>>,
    allocations: std::sync::atomic::AtomicUsize,
}
impl CustomContent for RecordingPatch {
    fn prepare(
        &self,
        backend: &dyn std::any::Any,
        extent: Size<DevicePixels>,
    ) -> Result<Box<dyn std::any::Any>> {
        let context = backend
            .downcast_ref::<crate::custom_draw::Dx11CustomContext>()
            .unwrap();
        let mut cached = self.cached.lock().unwrap();
        if let Some(output) = cached
            .as_ref()
            .filter(|output| context.can_reuse_wide_sdr(output))
        {
            return Ok(Box::new(output.clone()));
        }
        let output = context.create_wide_sdr_output(extent)?;
        context.record_wide_sdr(&output, |deferred, target| {
            unsafe {
                deferred.ClearRenderTargetView(target, &[0.5, 0., 0., 0.5]);
            }
            Ok(())
        })?;
        self.allocations
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *cached = Some(output.clone());
        Ok(Box::new(output))
    }
}
#[derive(Debug)]
struct LegacyOutput;
impl CustomContent for LegacyOutput {
    fn prepare(
        &self,
        backend: &dyn std::any::Any,
        extent: Size<DevicePixels>,
    ) -> Result<Box<dyn std::any::Any>> {
        let context = backend
            .downcast_ref::<crate::custom_draw::Dx11CustomContext>()
            .unwrap();
        Ok(Box::new(context.create_output(extent)?))
    }
}
#[::core::prelude::v1::test]
fn typed_producer_pending_reuse_and_submitted_cache_hit() -> Result<()> {
    let (mut r, c) = setup()?;
    let producer = RecordingPatch::default();
    for _ in 0..3 {
        c.render(
            &mut r.0,
            &[
                Layer::P3 {
                    source: &producer,
                    extent: extent(),
                    bounds: [0., 0., 8., 8.],
                    opacity: 1.,
                },
                Layer::P3 {
                    source: &producer,
                    extent: extent(),
                    bounds: [0., 0., 8., 8.],
                    opacity: 1.,
                },
            ],
        )?;
        let red = reference::p3([0.5, 0., 0., 0.5]);
        close(read(&r, &c.target)?[0], reference::over(red, red), 0.002);
        assert_eq!(
            producer
                .allocations
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
    }
    Ok(())
}
#[::core::prelude::v1::test]
fn typed_preparation_failure_discards_batch_and_preserves_frame() -> Result<()> {
    let (mut r, c) = setup()?;
    let white = patch(&r, [1.; 4])?;
    c.render(&mut r.0, &[layer(&white, 1.)])?;
    let producer = RecordingPatch::default();
    let rejected = c.render(
        &mut r.0,
        &[
            Layer::P3 {
                source: &producer,
                extent: extent(),
                bounds: [0., 0., 8., 8.],
                opacity: 1.,
            },
            Layer::P3 {
                source: &LegacyOutput,
                extent: extent(),
                bounds: [0., 0., 8., 8.],
                opacity: 1.,
            },
        ],
    );
    assert!(
        rejected
            .unwrap_err()
            .to_string()
            .contains("typed Dx11WideSdrOutput")
    );
    close(read(&r, &c.target)?[0], [1.; 4], 0.002);
    let d = r.0.devices.as_ref().unwrap();
    let context =
        crate::custom_draw::Dx11CustomContext::new(d.device.clone(), d.device_context.clone())?;
    assert!(!context.can_reuse_wide_sdr(producer.cached.lock().unwrap().as_ref().unwrap()));
    c.render(
        &mut r.0,
        &[Layer::P3 {
            source: &producer,
            extent: extent(),
            bounds: [0., 0., 8., 8.],
            opacity: 1.,
        }],
    )?;
    assert_eq!(
        producer
            .allocations
            .load(std::sync::atomic::Ordering::Relaxed),
        2
    );
    close(
        read(&r, &c.target)?[0],
        reference::p3([0.5, 0., 0., 0.5]),
        0.002,
    );
    assert!(
        c.render(
            &mut r.0,
            &[Layer::P3 {
                source: &white,
                extent: size(DevicePixels(4), DevicePixels(4)),
                bounds: [0., 0., 8., 8.],
                opacity: 1.
            }]
        )
        .is_err()
    );
    Ok(())
}

#[::core::prelude::v1::test]
fn default_scene_renderer_rejects_typed_wide_output_before_submission() -> Result<()> {
    let mut r = Dx11HeadlessRenderer::new()?;
    let producer = Arc::new(RecordingPatch::default());
    let bounds = Bounds::new(
        point(ScaledPixels(0.), ScaledPixels(0.)),
        size(ScaledPixels(8.), ScaledPixels(8.)),
    );
    let mut scene = Scene::default();
    scene.insert_primitive(CustomDraw {
        order: 0,
        bounds,
        content_mask: ContentMask { bounds },
        corner_radii: Corners::default(),
        opacity: 1.,
        content: producer.clone(),
        coverage: None,
    });
    scene.finish();
    assert!(
        r.0.render(&scene, WindowBackgroundAppearance::Transparent)
            .is_err()
    );
    let devices = r.0.devices.as_ref().unwrap();
    let context = crate::custom_draw::Dx11CustomContext::new(
        devices.device.clone(),
        devices.device_context.clone(),
    )?;
    assert!(!context.can_reuse_wide_sdr(producer.cached.lock().unwrap().as_ref().unwrap()));
    Ok(())
}

fn scene_wide(
    scene: &mut Scene,
    content: Arc<dyn CustomContent>,
    bounds: Bounds<ScaledPixels>,
    opacity: f32,
) {
    scene.insert_primitive(CustomDraw {
        order: 0,
        bounds,
        content_mask: ContentMask { bounds },
        corner_radii: Corners::default(),
        opacity,
        content,
        coverage: None,
    });
}
fn scene_quad(scene: &mut Scene, color: Rgba, x: f32, width: f32) {
    let bounds = Bounds::new(
        point(ScaledPixels(x), ScaledPixels(0.)),
        size(ScaledPixels(width), ScaledPixels(8.)),
    );
    scene.insert_primitive(Quad {
        bounds,
        content_mask: ContentMask { bounds },
        background: color.into(),
        ..Default::default()
    });
}
#[::core::prelude::v1::test]
fn integrated_scene_preserves_ui_between_wide_surfaces_and_preview() -> Result<()> {
    let mut r = Dx11HeadlessRenderer::new()?;
    r.0.set_color_mode(
        WindowColorMode::WideGamutSdr,
        WindowBackgroundAppearance::Opaque,
    )?;
    let red = Arc::new(patch(&r, [1., 0., 0., 1.])?);
    let blue = Arc::new(patch(&r, [0., 0., 1., 0.5])?);
    let bounds = Bounds::new(
        point(ScaledPixels(0.), ScaledPixels(0.)),
        size(ScaledPixels(8.), ScaledPixels(8.)),
    );
    let mut scene = Scene::default();
    scene_quad(&mut scene, rgb(0), 0., 8.);
    scene_wide(&mut scene, red, bounds, 1.);
    scene_quad(&mut scene, rgba(0x00ff0080), 0., 4.);
    scene_wide(&mut scene, blue, bounds, 1.);
    scene_quad(&mut scene, rgb(0xffffff), 6., 2.);
    scene.finish();
    for _ in 0..3 {
        let image = r.render_scene_to_image(&scene, extent())?;
        let target = &r.0.wide_sdr.as_ref().unwrap().target;
        let pixels = read(&r, target)?;
        let base = reference::p3([1., 0., 0., 1.]);
        let overlay = [0., 128. / 255., 0., 128. / 255.];
        close(
            pixels[1],
            reference::over(
                reference::p3([0., 0., 0.5, 0.5]),
                reference::over(overlay, base),
            ),
            0.005,
        );
        close(
            pixels[5],
            reference::over(reference::p3([0., 0., 0.5, 0.5]), base),
            0.003,
        );
        close(pixels[7], [1.; 4], 0.002);
        assert_eq!(image.get_pixel(7, 0).0, [255; 4]);
    }
    Ok(())
}
#[::core::prelude::v1::test]
fn linear_p3_readback_returns_composed_p3_and_rejects_srgb_windows() -> Result<()> {
    let opaque = WindowBackgroundAppearance::Opaque;
    let transparent = WindowBackgroundAppearance::Transparent;
    let mut r = Dx11HeadlessRenderer::new()?;
    let empty = Scene::default();
    assert!(r.0.render_to_linear_p3(&empty, opaque).is_err());
    r.0.set_color_mode(WindowColorMode::WideGamutSdr, opaque)?;
    // An odd width leaves padding after each row. The second size replaces the target.
    for (width, height) in [(13, 9), (11, 8)] {
        r.0.resize(size(DevicePixels(width), DevicePixels(height)))?;
        for (color, opacity) in [
            ([1., 0., 0., 1.], 1.),
            ([0., 1., 0., 1.], 1.),
            ([0., 0., 1., 1.], 1.),
            ([1.; 4], 1.),
            ([0., 1., 0., 0.5], 1.),
            ([0.25, 0.5, 0.75, 0.5], 0.5),
        ] {
            let mut scene = Scene::default();
            let bounds = Bounds::new(
                point(ScaledPixels(0.), ScaledPixels(0.)),
                size(ScaledPixels(8.), ScaledPixels(8.)),
            );
            scene_wide(&mut scene, Arc::new(patch(&r, color)?), bounds, opacity);
            // sRGB white is also P3 white, so it marks the last column in both spaces.
            scene_quad(&mut scene, rgb(0xffffff), width as f32 - 1., 1.);
            scene.finish();
            let image = r.0.render_to_linear_p3(&scene, transparent)?;
            assert_eq!(image.size, size(DevicePixels(width), DevicePixels(height)));
            assert_eq!(image.pixels.len(), (width * height) as usize);
            let [red, green, blue, a] = color;
            let expected = [red * a, green * a, blue * a, a].map(|v| v * opacity);
            for (i, pixel) in image.pixels.iter().enumerate() {
                let (x, y) = (i as i32 % width, i as i32 / width);
                let expected = match (x < 8 && y < 8, x == width - 1 && y < 8) {
                    (true, _) => expected,
                    (_, true) => [1.; 4],
                    _ => [0.; 4],
                };
                close(pixel.map(reference::half), expected, 0.002);
            }
        }
    }
    r.0.set_color_mode(WindowColorMode::Default, opaque)?;
    assert!(r.0.render_to_linear_p3(&empty, opaque).is_err());
    Ok(())
}
#[::core::prelude::v1::test]
fn integrated_adjacent_wide_and_legacy_custom_draws_keep_types_order_masks_and_opacity()
-> Result<()> {
    #[derive(Debug)]
    struct NativeBackground;
    impl CustomContent for NativeBackground {
        fn prepare(
            &self,
            _: &dyn std::any::Any,
            _: Size<DevicePixels>,
        ) -> Result<Box<dyn std::any::Any>> {
            Ok(Box::new(Background::from(rgba(0x00ff0080))))
        }
    }
    let mut r = Dx11HeadlessRenderer::new()?;
    r.0.set_color_mode(
        WindowColorMode::WideGamutSdr,
        WindowBackgroundAppearance::Opaque,
    )?;
    let bounds = Bounds::new(
        point(ScaledPixels(0.), ScaledPixels(0.)),
        size(ScaledPixels(8.), ScaledPixels(8.)),
    );
    let mut scene = Scene::default();
    scene_quad(&mut scene, rgb(0), 0., 8.);
    scene_wide(
        &mut scene,
        Arc::new(patch(&r, [1., 0., 0., 1.])?),
        bounds,
        1.,
    );
    scene_wide(&mut scene, Arc::new(NativeBackground), bounds, 1.);
    scene_wide(
        &mut scene,
        Arc::new(patch(&r, [0., 0., 1., 1.])?),
        bounds,
        0.5,
    );
    scene.finish();
    // Even consecutive custom records must be split by actual output kind.
    r.render_scene(&scene, extent())?;
    let result = read(&r, &r.0.wide_sdr.as_ref().unwrap().target)?[4 * 8 + 4];
    let green = [0., 128. / 255., 0., 128. / 255.];
    close(
        result,
        reference::over(
            reference::p3([0., 0., 0.5, 0.5]),
            reference::over(green, reference::p3([1., 0., 0., 1.])),
        ),
        0.006,
    );
    // Native clipping and rounded coverage are applied once to wide output.
    let mut masked = Scene::default();
    let mut draw = CustomDraw {
        order: 0,
        bounds,
        content_mask: ContentMask {
            bounds: Bounds::new(bounds.origin, size(ScaledPixels(4.), ScaledPixels(8.))),
        },
        corner_radii: Corners::all(ScaledPixels(3.)),
        opacity: 0.5,
        content: Arc::new(patch(&r, [1., 0., 0., 0.5])?),
        coverage: None,
    };
    masked.insert_primitive(draw.clone());
    masked.finish();
    r.render_scene(&masked, extent())?;
    let pixels = read(&r, &r.0.wide_sdr.as_ref().unwrap().target)?;
    close(
        pixels[4 * 8 + 2],
        reference::p3([0.25, 0., 0., 0.25]),
        0.003,
    );
    close(pixels[4 * 8 + 6], [0.; 4], 0.0001);
    assert!(pixels[0][3] < pixels[4 * 8 + 2][3]);
    // Border coverage uses the same mask path as legacy output.
    draw.coverage = Some(CustomCoverage::Border {
        widths: Edges::all(ScaledPixels(1.)),
        style: BorderStyle::Solid,
    });
    let mut border = Scene::default();
    border.insert_primitive(draw);
    border.finish();
    r.render_scene(&border, extent())?;
    let pixels = read(&r, &r.0.wide_sdr.as_ref().unwrap().target)?;
    close(pixels[4 * 8 + 2], [0.; 4], 0.0001);
    assert!(pixels[4 * 8][3] > 0.);
    Ok(())
}
#[::core::prelude::v1::test]
fn integrated_mode_isolation_resize_and_canonical_readback_ignore_display_white() -> Result<()> {
    let mut a = Dx11HeadlessRenderer::new()?;
    let b = Dx11HeadlessRenderer::new()?;
    assert!(
        a.0.set_color_mode(
            WindowColorMode::WideGamutSdr,
            WindowBackgroundAppearance::Transparent
        )
        .is_err()
    );
    assert_eq!(a.0.color_status().effective(), WindowColorMode::Default);
    a.0.set_color_mode(
        WindowColorMode::WideGamutSdr,
        WindowBackgroundAppearance::Opaque,
    )?;
    assert_eq!(b.0.color_status().effective(), WindowColorMode::Default);
    let pipeline = a.0.wide_sdr.as_ref().unwrap().fragment.as_raw();
    a.0.set_color_mode(
        WindowColorMode::WideGamutSdr,
        WindowBackgroundAppearance::Opaque,
    )?;
    assert_eq!(a.0.wide_sdr.as_ref().unwrap().fragment.as_raw(), pipeline);
    let scene = scene(rgb(0x808080), 0., 8.);
    let image = a.render_scene_to_image(&scene, extent())?;
    a.0.color_display.white_scale = 2.5;
    assert_eq!(a.render_scene_to_image(&scene, extent())?, image);
    let wide = a.0.wide_sdr.as_ref().unwrap();
    let target = Target::new(&a.0.devices.as_ref().unwrap().device, extent())?;
    wide.present(a.0.devices.as_ref().unwrap(), &target.rtv, 2.5)?;
    let p = read(&a, &target)?[3 * 8 + 3];
    close(
        p,
        [
            reference::decode(128. / 255.) * 2.5,
            reference::decode(128. / 255.) * 2.5,
            reference::decode(128. / 255.) * 2.5,
            1.,
        ],
        0.003,
    );
    a.render_scene(&scene, size(DevicePixels(16), DevicePixels(16)))?;
    assert_eq!(
        a.0.wide_sdr.as_ref().unwrap().extent,
        size(DevicePixels(16), DevicePixels(16))
    );
    a.0.set_color_mode(WindowColorMode::Default, WindowBackgroundAppearance::Opaque)?;
    assert!(a.0.wide_sdr.is_none());
    assert_eq!(a.0.color_status().effective(), WindowColorMode::Default);
    Ok(())
}

#[::core::prelude::v1::test]
fn integrated_failed_preparation_preserves_previous_frame_and_abandons_staged_output() -> Result<()>
{
    #[derive(Debug)]
    struct WrongOutput;
    impl CustomContent for WrongOutput {
        fn prepare(
            &self,
            _: &dyn std::any::Any,
            _: Size<DevicePixels>,
        ) -> Result<Box<dyn std::any::Any>> {
            Ok(Box::new(()))
        }
    }
    let mut r = Dx11HeadlessRenderer::new()?;
    r.0.set_color_mode(
        WindowColorMode::WideGamutSdr,
        WindowBackgroundAppearance::Opaque,
    )?;
    let white = scene(rgb(0xffffff), 0., 8.);
    r.render_scene(&white, extent())?;
    let producer = Arc::new(RecordingPatch::default());
    let bounds = Bounds::new(
        point(ScaledPixels(0.), ScaledPixels(0.)),
        size(ScaledPixels(8.), ScaledPixels(8.)),
    );
    let mut rejected = Scene::default();
    scene_wide(&mut rejected, producer.clone(), bounds, 1.);
    scene_wide(&mut rejected, Arc::new(WrongOutput), bounds, 1.);
    rejected.finish();
    assert!(r.render_scene(&rejected, extent()).is_err());
    close(
        read(&r, &r.0.wide_sdr.as_ref().unwrap().target)?[0],
        [1.; 4],
        0.002,
    );
    let devices = r.0.devices.as_ref().unwrap();
    let ctx = crate::custom_draw::Dx11CustomContext::new(
        devices.device.clone(),
        devices.device_context.clone(),
    )?;
    assert!(!ctx.can_reuse_wide_sdr(producer.cached.lock().unwrap().as_ref().unwrap()));
    r.render_scene(&white, extent())?;
    Ok(())
}

// Stands in for a generated path-brush program: it reads native coverage at t0 and
// writes a solid red, in the output space that `ShaderDraw`'s encoding names.
const PATH_MASK_HLSL: &str = r#"
cbuffer Host : register(b0) { float2 viewport; uint premultiplied; uint pad; };
Texture2D<float4> coverage : register(t0);
float4 vertex_main(float4 bounds : LOC0, uint id : SV_VertexID) : SV_Position {
    float2 unit = float2(id == 1 || id == 4 || id == 5, id == 2 || id == 3 || id == 5);
    float2 xy = bounds.xy + unit * bounds.zw;
    return float4(xy / viewport * float2(2, -2) + float2(-1, 1), 0, 1);
}
float4 fragment_main(float4 position : SV_Position) : SV_Target {
    float alpha = coverage.Load(int3(position.xy, 0)).a;
    float3 red = float3(1, 0, 0);
    if (pad != 0) red = float3(1.2249401763, -0.0420569547, -0.0196375546); // P3 -> scRGB
    return float4(premultiplied != 0 ? red * alpha : red, alpha);
}
"#;
fn path_mask_program(encoding: gpui::ShaderOutputEncoding) -> Arc<gpui::SceneShaderProgram> {
    let source = || {
        (
            PATH_MASK_HLSL.to_owned(),
            "vertex_main".to_owned(),
            "fragment_main".to_owned(),
        )
    };
    Arc::new(
        gpui::SceneShaderProgram::new_with_output_encoding(
            String::new(),
            source(),
            source(),
            encoding,
        )
        .with_path_mask(),
    )
}
fn full_bounds() -> Bounds<ScaledPixels> {
    Bounds::new(
        point(ScaledPixels(0.), ScaledPixels(0.)),
        size(ScaledPixels(8.), ScaledPixels(8.)),
    )
}
/// A path-masked shader covering the left half of the viewport.
fn scene_left_half_path(scene: &mut Scene, program: Arc<gpui::SceneShaderProgram>) {
    let mut path = Path::new(point(px(0.), px(0.)));
    path.line_to(point(px(4.), px(0.)));
    path.line_to(point(px(4.), px(8.)));
    path.line_to(point(px(0.), px(8.)));
    let mut path = path.scale(1.);
    path.content_mask = ContentMask {
        bounds: full_bounds(),
    };
    path.color = white().into();
    scene.insert_primitive(gpui::Primitive::Shader(gpui::ShaderDraw {
        order: 0,
        bounds: full_bounds(),
        content_mask: ContentMask {
            bounds: full_bounds(),
        },
        opacity: 1.,
        scale_factor: 1.,
        program,
        glyph_mask: None,
        path_mask: Some(Arc::new(path)),
        data: [[0.; 4]; gpui::SHADER_DATA_SLOTS],
    }));
}
fn wide_renderer() -> Result<Dx11HeadlessRenderer> {
    let mut r = Dx11HeadlessRenderer::new()?;
    r.0.set_color_mode(
        WindowColorMode::WideGamutSdr,
        WindowBackgroundAppearance::Opaque,
    )?;
    Ok(r)
}
fn render_wide(r: &mut Dx11HeadlessRenderer, scene: &Scene) -> Result<Vec<[f32; 4]>> {
    r.render_scene_to_image(scene, extent())?;
    read(r, &r.0.wide_sdr.as_ref().unwrap().target)
}

#[::core::prelude::v1::test]
fn wide_scene_draws_path_masked_shaders_in_order() -> Result<()> {
    for (encoding, color) in [
        (gpui::ShaderOutputEncoding::EncodedSrgb, [1., 0., 0., 1.]),
        (
            gpui::ShaderOutputEncoding::LinearDisplayP3,
            reference::p3([1., 0., 0., 1.]),
        ),
    ] {
        let mut r = wide_renderer()?;
        let mut scene = Scene::default();
        scene_quad(&mut scene, rgb(0), 0., 8.);
        scene_left_half_path(&mut scene, path_mask_program(encoding));
        scene_quad(&mut scene, rgb(0xffffff), 0., 2.);
        scene.finish();
        for _ in 0..2 {
            let pixels = render_wide(&mut r, &scene)?;
            close(pixels[3 * 8 + 1], [1.; 4], 0.003);
            close(pixels[3 * 8 + 3], color, 0.003);
            close(pixels[3 * 8 + 6], [0., 0., 0., 1.], 0.003);
        }
    }
    Ok(())
}

fn capture(program: Arc<gpui::SceneShaderProgram>, opacity: f32) -> Arc<gpui::LayerCapture> {
    Arc::new(gpui::LayerCapture {
        blur_quality: Default::default(),
        blur_radius: ScaledPixels(0.),
        blend_mode: gpui::LayerBlendMode::Normal,
        bounds: full_bounds(),
        clip: None,
        opacity,
        saturation: 0.,
        brightness: 1.,
        contrast: 1.,
        invert: 0.,
        program,
    })
}

#[::core::prelude::v1::test]
fn wide_scene_draws_without_unsupported_effects() -> Result<()> {
    let mut r = wide_renderer()?;
    // Never compiled: wide mode skips the effect before building its pipeline.
    let program = path_mask_program(gpui::ShaderOutputEncoding::EncodedSrgb);
    let viewport = ContentMask {
        bounds: full_bounds(),
    };
    let mut scene = Scene::default();
    scene_quad(&mut scene, rgb(0), 0., 8.);
    let visible = capture(program.clone(), 0.5);
    scene.begin_layer_capture(visible.clone(), viewport);
    scene_quad(&mut scene, rgb(0xff0000), 0., 4.);
    scene.end_layer_capture(visible, viewport);
    // A fully transparent group must stay hidden, including its nested groups.
    let hidden = capture(program.clone(), 0.);
    let nested = capture(program.clone(), 1.);
    scene.begin_layer_capture(hidden.clone(), viewport);
    scene.begin_layer_capture(nested.clone(), viewport);
    scene_quad(&mut scene, rgb(0x00ff00), 0., 8.);
    scene.end_layer_capture(nested, viewport);
    scene.end_layer_capture(hidden, viewport);
    scene.insert_primitive(gpui::Primitive::Backdrop(gpui::BackdropDraw {
        order: 0,
        bounds: full_bounds(),
        content_mask: viewport,
        surface_bounds: full_bounds(),
        clip: viewport,
        corner_radii: Corners::default(),
        radius: 4.,
        opacity: 1.,
        program,
    }));
    scene_quad(&mut scene, rgb(0xffffff), 6., 2.);
    scene.finish();
    let pixels = render_wide(&mut r, &scene)?;
    close(pixels[3 * 8 + 1], [1., 0., 0., 1.], 0.003);
    close(pixels[3 * 8 + 5], [0., 0., 0., 1.], 0.003);
    close(pixels[3 * 8 + 7], [1.; 4], 0.003);
    assert_eq!(r.0.backdrops.as_ref().map_or(0, |e| e.texture_count()), 0);
    Ok(())
}

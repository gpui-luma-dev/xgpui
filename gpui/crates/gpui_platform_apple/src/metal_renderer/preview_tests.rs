use super::*;

#[test]
fn preview_pages_survive_pending_commands_and_rebuild_after_eviction() -> Result<()> {
    use gpui::{
        AtlasTile, FontId, GlyphId, PlatformAtlas as _, PreviewAtlasTile, RenderGlyphParams,
    };
    let mut renderer = MetalHeadlessRenderer::new()?;
    let atlas = renderer.renderer.sprite_atlas().clone();
    let builds = Cell::new(0);
    let insert = |id, color| {
        let params = RenderGlyphParams {
            font_id: FontId(1),
            glyph_id: GlyphId(id),
            font_size: gpui::px(32.),
            scale_factor: 1.,
            subpixel_variant: Default::default(),
            is_emoji: color,
            color_glyph: Default::default(),
            subpixel_rendering: false,
            dilation: 0,
        };
        atlas.preview_glyph(&params, &mut || {
            builds.set(builds.get() + 1);
            let width = if matches!(id, 0 | 256) { 512 } else { 1024 };
            let count = width * 1024;
            let mask = if color {
                [0, 0, 255, 255].repeat(count)
            } else {
                vec![255; count]
            };
            Ok((size(DevicePixels(width as i32), DevicePixels(1024)), mask))
        })
    };
    let resident = |result| match result {
        PreviewAtlasTile::Resident(tile, Some(pin)) => Ok((tile, pin)),
        gpui::PreviewAtlasTile::Deferred(pages) => {
            anyhow::bail!("expected resident page, {} pages blocking", pages.len())
        }
        _ => anyhow::bail!("expected resident preview page"),
    };
    let scene = |mono: AtlasTile, color: AtlasTile| {
        let mut scene = Scene::default();
        let bounds = Bounds::new(
            point(ScaledPixels(0.), ScaledPixels(0.)),
            size(ScaledPixels(8.), ScaledPixels(8.)),
        );
        scene.insert_primitive(gpui::MonochromeSprite {
            order: 0,
            pad: 0,
            tile: mono,
            bounds,
            content_mask: ContentMask { bounds },
            color: gpui::white(),
            transformation: Default::default(),
        });
        let bounds = Bounds::new(point(ScaledPixels(8.), ScaledPixels(0.)), bounds.size);
        scene.insert_primitive(gpui::PolychromeSprite {
            order: 0,
            pad: 0,
            tile: color,
            bounds,
            content_mask: ContentMask { bounds },
            grayscale: false.into(),
            opacity: 1.,
            corner_radii: Default::default(),
        });
        scene.finish();
        scene
    };
    let (mono, mono_pin) = resident(insert(0, false)?)?;
    let (color, color_pin) = resident(insert(1, true)?)?;
    let extent = size(DevicePixels(16), DevicePixels(8));
    let mono_texture =
        objc2::rc::Weak::from_retained(&atlas.metal_texture(mono.texture_id).unwrap());
    let color_texture =
        objc2::rc::Weak::from_retained(&atlas.metal_texture(color.texture_id).unwrap());
    let mut held = Vec::new();
    let before = objc2::rc::autoreleasepool(|_| -> Result<_> {
        let frame = renderer.prepare_validation_frame(&scene(mono, color), extent)?;
        drop((mono_pin, color_pin));
        // Protect every other page as a still-replayable scene would. The first
        // five MiB can become reclaimable only through command completion.
        for (color, base) in [(true, 32), (false, 128)] {
            for id in base..base + 64 {
                match insert(id, color)? {
                    PreviewAtlasTile::Resident(_, Some(pin)) => held.push(pin),
                    PreviewAtlasTile::Deferred(_) => break,
                    _ => anyhow::bail!("unexpected admission for a full page"),
                }
            }
        }
        let counts = atlas.allocation_counts();
        let allocated = counts[0].1 + counts[1].1;
        assert!(allocated <= 56 * 1024 * 1024);
        assert!(allocated + counts[0].1 / counts[0].0 > 56 * 1024 * 1024);
        assert!(matches!(insert(17, true)?, PreviewAtlasTile::Deferred(_)));
        assert!(matches!(
            insert(256, false)?,
            PreviewAtlasTile::RetryAfterGpuRead
        ));
        assert!(mono_texture.load().is_some() && color_texture.load().is_some());
        frame.command.commit();
        frame.command.waitUntilCompleted();
        let image = frame.read_completed_image()?;
        assert_eq!(image.get_pixel(4, 4).0, [255, 255, 255, 255]);
        assert_eq!(image.get_pixel(12, 4).0, [255, 0, 0, 255]);
        Ok(image)
    })?;
    let (extra, pin) = resident(insert(256, false)?)?;
    assert_eq!(extra.texture_id, mono.texture_id);
    drop(pin);
    let (_, replacement) = resident(insert(17, true)?)?;
    assert!(atlas.metal_texture(mono.texture_id).is_none());
    assert!(atlas.metal_texture(color.texture_id).is_none());
    assert!(mono_texture.load().is_none() && color_texture.load().is_none());
    drop((held, replacement));
    let calls = builds.get();
    let (new_mono, _mono_pin) = resident(insert(0, false)?)?;
    let (new_color, _color_pin) = resident(insert(1, true)?)?;
    assert_eq!(builds.get(), calls + 2);
    let frame = renderer.prepare_validation_frame(&scene(new_mono, new_color), extent)?;
    frame.command.commit();
    frame.command.waitUntilCompleted();
    assert_eq!(frame.read_completed_image()?, before);
    Ok(())
}

#[test]
fn retained_shaped_line_repaints_after_its_page_is_reclaimed() -> Result<()> {
    use gpui::{
        AppContext as _, Context, FontTag, FontVariations, IntoElement, PlatformAtlas as _,
        PlatformTextSystem as _, Render, RenderGlyphParams, ShapedLine, Styled as _, TextRun,
        Window, canvas, px,
    };
    use std::cell::RefCell;

    struct View(Option<ShapedLine>);
    impl Render for View {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let line = self.0.clone();
            canvas(
                |_, _, _| (),
                move |_, _, window, cx| {
                    if let Some(line) = line {
                        line.paint(
                            point(px(2.), px(2.)),
                            px(42.),
                            Default::default(),
                            None,
                            window,
                            cx,
                        )
                        .unwrap();
                    }
                },
            )
            .size_full()
        }
    }

    let fonts = Arc::new(crate::AppleTextSystem::new());
    fonts.add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
        "../../../../../extensions/crates/xgpui-parley/tests/fonts/RobotoFlex.ttf"
    ))])?;
    let renderer = MetalHeadlessRenderer::new()?;
    let atlas = renderer.renderer.sprite_atlas().clone();
    let renderer = RefCell::new(Some(renderer));
    let mut app = gpui::HeadlessAppContext::with_platform(fonts, Arc::new(()), move || {
        Ok(Some(Box::new(
            renderer
                .borrow_mut()
                .take()
                .context("expected one preview window")?,
        )))
    });
    let window = app.open_window(size(px(140.), px(55.)), |_, cx| cx.new(|_| View(None)))?;
    let (preview, committed) = app.update_window(window.into(), |_, window, _| {
        let shape = |variations| {
            let mut font = gpui::font("Roboto Flex");
            font.variations = variations;
            window.text_system().shape_line(
                "Hello".into(),
                px(32.),
                &[TextRun {
                    len: 5,
                    font,
                    color: gpui::rgb(0xf44080).into(),
                    ..Default::default()
                }],
                None,
            )
        };
        let author = FontVariations::new([(FontTag::WEIGHT, 376.25)]).unwrap();
        (shape(author.clone().into_preview()), shape(author))
    })?;
    let mut draw = |line: Option<ShapedLine>| -> Result<_> {
        app.update_window(window.into(), |view, window, cx| {
            view.downcast::<View>()
                .unwrap()
                .update(cx, |view, _| view.0 = line);
            window.draw(cx).clear(cx);
            window.render_to_image()
        })?
    };
    let blank = draw(None)?;
    let before = draw(Some(preview.clone()))?;
    assert!(
        atlas.allocation_counts()[0].0 > 0,
        "the preview line allocated no glyphs"
    );
    assert!(
        blank != before,
        "painting the preview line changed no pixels"
    );
    assert_eq!(draw(Some(committed.clone()))?, before);
    assert_eq!(atlas.allocation_counts()[0].0, 2);

    for id in 0..56 {
        let key = RenderGlyphParams {
            font_id: gpui::FontId(0),
            glyph_id: gpui::GlyphId(id),
            font_size: px(32.),
            scale_factor: 1.,
            subpixel_variant: Default::default(),
            is_emoji: true,
            color_glyph: Default::default(),
            subpixel_rendering: false,
            dilation: 0,
        };
        let tile = atlas.preview_glyph(&key, &mut || {
            Ok((
                size(DevicePixels(1024), DevicePixels(1024)),
                vec![255; 4 * 1024 * 1024],
            ))
        })?;
        assert!(matches!(tile, gpui::PreviewAtlasTile::Resident(..)));
        if atlas.allocation_counts()[0].0 == 1 {
            break;
        }
    }
    let counts = atlas.allocation_counts();
    assert_eq!(
        counts[0].0, 1,
        "only the committed font's ordinary page remains"
    );
    assert!(counts[1].1 <= 56 * 1024 * 1024);
    assert!(counts[1].1 + counts[1].1 / counts[1].0 > 56 * 1024 * 1024);
    assert_eq!(draw(Some(preview))?, before);
    assert_eq!(atlas.allocation_counts()[0].0, 2);
    assert_eq!(draw(Some(committed))?, before);
    Ok(())
}

fn image_key(id: usize) -> gpui::AtlasKey {
    gpui::AtlasKey::Image(gpui::RenderImageParams {
        image_id: gpui::ImageId(id),
        frame_index: 0,
    })
}

fn insert_square(
    atlas: &MetalAtlas,
    key: gpui::AtlasKey,
    side: i32,
    bytes_per_pixel: usize,
) -> Result<gpui::AtlasTile> {
    use gpui::PlatformAtlas as _;
    let extent = size(DevicePixels(side), DevicePixels(side));
    let bytes = vec![255; side as usize * side as usize * bytes_per_pixel];
    atlas
        .get_or_insert_with(key, &mut || {
            Ok(Some((extent, std::borrow::Cow::Borrowed(bytes.as_slice()))))
        })?
        .context("atlas tile should be allocated")
}

/// B2 (#583): every Metal submission passes through `render_frame`, which must
/// hold the atlas frame guard until the command buffer completes. A packed
/// tile removed in between keeps its space; reusing it would overwrite pixels
/// the GPU has yet to sample.
#[test]
fn packed_tile_removed_during_a_pending_submission_keeps_its_space() -> Result<()> {
    use gpui::PlatformAtlas as _;
    let mut renderer = MetalHeadlessRenderer::new()?;
    let atlas = renderer.renderer.sprite_atlas().clone();
    let keeper = insert_square(&atlas, image_key(1), 64, 4)?;
    let sampled = insert_square(&atlas, image_key(2), 500, 4)?;
    let neighbour = insert_square(&atlas, image_key(3), 500, 4)?;
    assert_eq!(sampled.texture_id, keeper.texture_id);
    assert_eq!(neighbour.texture_id, keeper.texture_id);

    let mut scene = Scene::default();
    let bounds = Bounds::new(
        point(ScaledPixels(0.), ScaledPixels(0.)),
        size(ScaledPixels(8.), ScaledPixels(8.)),
    );
    scene.insert_primitive(gpui::PolychromeSprite {
        order: 0,
        pad: 0,
        tile: sampled,
        bounds,
        content_mask: ContentMask { bounds },
        grayscale: false.into(),
        opacity: 1.,
        corner_radii: Default::default(),
    });
    scene.finish();
    let frame =
        renderer.prepare_validation_frame(&scene, size(DevicePixels(8), DevicePixels(8)))?;

    atlas.remove(&image_key(2));
    let during = insert_square(&atlas, image_key(4), 500, 4)?;
    assert_ne!(
        during.texture_id, keeper.texture_id,
        "a tile sampled by a pending submission was reused"
    );
    atlas.remove(&image_key(4));

    frame.command.commit();
    frame.command.waitUntilCompleted();
    // Completion handlers may still be running when the wait returns.
    let mut reused = false;
    for _ in 0..200 {
        if insert_square(&atlas, image_key(5), 500, 4)?.texture_id == keeper.texture_id {
            reused = true;
            break;
        }
        atlas.remove(&image_key(5));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        reused,
        "the space never returned after the submission completed"
    );
    Ok(())
}

/// B2 (#583): preview glyph pages live beside the new packed and dedicated
/// pages. They report their bytes, a scale-change sweep forgets preview glyphs
/// as it does ordinary ones, and an open atlas frame doesn't affect them.
#[test]
fn preview_pages_coexist_with_packed_and_dedicated_pages() -> Result<()> {
    use gpui::{
        AtlasKey, FontId, GlyphId, PlatformAtlas as _, PreviewAtlasTile, RenderGlyphParams,
    };
    let renderer = MetalHeadlessRenderer::new()?;
    let atlas = renderer.renderer.sprite_atlas().clone();
    let glyph = |id| RenderGlyphParams {
        font_id: FontId(1),
        glyph_id: GlyphId(id),
        font_size: gpui::px(16.),
        scale_factor: 1.,
        subpixel_variant: Default::default(),
        is_emoji: false,
        color_glyph: Default::default(),
        subpixel_rendering: false,
        dilation: 0,
    };
    let builds = Cell::new(0);
    let preview = |id| {
        atlas.preview_glyph(&glyph(id), &mut || {
            builds.set(builds.get() + 1);
            Ok((size(DevicePixels(16), DevicePixels(16)), vec![255; 256]))
        })
    };
    let PreviewAtlasTile::Resident(preview_tile, Some(_pin)) = preview(1)? else {
        anyhow::bail!("expected a resident preview glyph");
    };
    let ordinary = insert_square(&atlas, AtlasKey::Glyph(glyph(2)), 16, 1)?;
    let image = insert_square(&atlas, image_key(1), 600, 4)?;
    let ids = [
        preview_tile.texture_id,
        ordinary.texture_id,
        image.texture_id,
    ];
    assert!(ids[0] != ids[1] && ids[0] != ids[2] && ids[1] != ids[2]);
    let preview_page = atlas
        .metal_texture(preview_tile.texture_id)
        .context("preview page")?;
    assert_eq!(
        atlas.texture_bytes(preview_tile.texture_id),
        objc2_metal::MTLResource::allocatedSize(&*preview_page)
    );
    let image_page = atlas
        .metal_texture(image.texture_id)
        .context("image page")?;
    assert_eq!((image_page.width(), image_page.height()), (600, 600));
    assert!(atlas.texture_bytes(image.texture_id) >= 600 * 600 * 4);

    let frame = atlas.begin_frame();
    atlas.remove_where(
        &mut |key| matches!(key, AtlasKey::Glyph(params) if params.scale_factor != 2.),
    );
    assert!(atlas.metal_texture(ordinary.texture_id).is_none());
    // The preview page retires whole, so it stays until reclaimed.
    assert!(atlas.metal_texture(preview_tile.texture_id).is_some());
    let calls = builds.get();
    assert!(matches!(preview(1)?, PreviewAtlasTile::Resident(..)));
    assert_eq!(
        builds.get(),
        calls + 1,
        "the sweep must forget preview glyphs"
    );
    atlas.remove(&image_key(1));
    assert!(atlas.metal_texture(image.texture_id).is_none());
    drop(frame);
    Ok(())
}

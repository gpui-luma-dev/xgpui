use super::*;
use crate::test_support::{fonts, shape};
use gpui::{FontId, GlyphId, px};

fn params(font_id: FontId, glyph_id: GlyphId) -> RenderGlyphParams {
    RenderGlyphParams {
        font_id,
        glyph_id,
        font_size: px(24.0),
        scale_factor: 1.0,
        subpixel_variant: point(0, 0),
        is_emoji: false,
        color_glyph: Default::default(),
        subpixel_rendering: false,
        dilation: 0,
    }
}

#[test]
fn cozette_strike_matches_published_bitmap_baseline_and_scale() -> Result<()> {
    use gpui::{PlatformParagraphLayout as _, PlatformTextSystem as _};

    let backend = crate::ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    backend.add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
        "../../tests/fonts/cozette.otb"
    ))])?;
    let id = backend.font_id(&gpui::font("Cozette"))?;
    let text = "Ag ";
    let runs = [gpui::FontRun {
        len: text.len(),
        font_id: id,
    }];
    let line = backend.layout_line(text, px(13.), &runs);
    let paragraph = backend
        .prepare_paragraph(text, px(13.), &runs)?
        .layout(px(100.))?;
    for shaped in [&line.runs[..], paragraph.runs()] {
        let glyphs: Vec<_> = shaped.iter().flat_map(|run| &run.glyphs).collect();
        assert_eq!(glyphs.len(), 3);
        assert!(glyphs.iter().all(|g| !g.is_emoji));
        assert_eq!(glyphs[0].id, backend.glyph_for_char(id, 'A').unwrap());
    }
    // Cozette’s reference BDF gives A a 5×8 box at (1, 0) and g a 5×9 box at (1, -3).
    for (ch, top, rows) in [
        (
            'A',
            -8,
            &[0x70, 0x88, 0x88, 0x88, 0xf8, 0x88, 0x88, 0x88][..],
        ),
        (
            'g',
            -6,
            &[0x78, 0x88, 0x88, 0x88, 0x88, 0x78, 0x08, 0x08, 0x70][..],
        ),
    ] {
        let glyph = backend.glyph_for_char(id, ch).unwrap();
        let ink = backend.typographic_bounds(id, glyph)?;
        let unit = backend.font_metrics(id).units_per_em as f32 / 13.;
        for (actual, expected) in [
            (ink.origin.x, 1.),
            (ink.origin.y, -(top + rows.len() as i32) as f32),
            (ink.size.width, 5.),
            (ink.size.height, rows.len() as f32),
        ] {
            assert!((actual / unit - expected).abs() < 0.001);
        }
        for scale in [1, 2] {
            let request = RenderGlyphParams {
                font_size: px(13.),
                scale_factor: scale as f32,
                ..params(id, glyph)
            };
            let bounds = backend.glyph_raster_bounds(&request)?;
            // The OTB can include transparent cell padding around the BDF ink box.
            assert!(bounds.left().0 <= scale && bounds.right().0 >= 6 * scale);
            assert!(
                bounds.top().0 <= top * scale
                    && bounds.bottom().0 >= (top + rows.len() as i32) * scale
            );
            let (extent, bytes) = backend.rasterize_glyph(&request, bounds)?;
            assert_eq!(extent, bounds.size);
            assert_eq!(bytes.len(), (extent.width.0 * extent.height.0) as usize);
            for (y, row) in bytes.chunks_exact(extent.width.0 as usize).enumerate() {
                for (x, &alpha) in row.iter().enumerate() {
                    let bx = (bounds.left().0 + x as i32).div_euclid(scale) - 1;
                    let by = (bounds.top().0 + y as i32).div_euclid(scale) - top;
                    let ink = (0..5).contains(&bx)
                        && rows
                            .get(by as usize)
                            .is_some_and(|row| row & (0x80 >> bx) != 0);
                    assert_eq!(alpha, if ink { 255 } else { 0 }, "{ch} {scale}x ({x},{y})");
                }
            }
        }
    }
    let space = params(id, backend.glyph_for_char(id, ' ').unwrap());
    let bounds = backend.glyph_raster_bounds(&space)?;
    assert_eq!(bounds, Bounds::default());
    assert!(backend.rasterize_glyph(&space, bounds)?.1.is_empty());

    // A mask selected for a glyph that also has color strikes elsewhere must
    // obey the BGRA contract when GPUI has requested a polychrome sprite.
    let color = RenderGlyphParams {
        is_emoji: true,
        font_size: px(13.),
        color_glyph: gpui::ColorGlyphStyle {
            foreground: [20, 80, 160, 128],
            ..Default::default()
        },
        ..params(id, backend.glyph_for_char(id, 'A').unwrap())
    };
    let bounds = backend.glyph_raster_bounds(&color)?;
    let (_, bgra) = backend.rasterize_glyph(&color, bounds)?;
    assert_eq!(
        bgra.len(),
        (bounds.size.width.0 * bounds.size.height.0 * 4) as usize
    );
    let pixels = bgra.as_chunks::<4>().0;
    assert!(pixels.contains(&[160, 80, 20, 128]));
    assert!(pixels.iter().any(|p| p[3] == 0));
    Ok(())
}

#[test]
fn mixed_bitmap_and_outline_face_keeps_its_outline_between_strikes() -> Result<()> {
    use skrifa::raw::TableProvider;
    use write_fonts::FontBuilder;

    let bitmap = FontRef::new(include_bytes!("../../tests/fonts/cozette.otb"))?;
    let mut builder = FontBuilder::new();
    for tag in [skrifa::Tag::new(b"EBLC"), skrifa::Tag::new(b"EBDT")] {
        builder.add_raw(tag, bitmap.data_for_tag(tag).unwrap().as_bytes());
    }
    let bytes = builder
        .copy_missing_tables(write_fonts::read::FontRef::new(crate::test_support::INTER)?)
        .build();
    let hybrid = FontRef::new(&bytes)?;
    let glyph = bitmap.charmap().map('A').unwrap();
    let request = params(FontId(0), GlyphId(glyph.to_u32()));
    assert!(bitmap_mask::prepare(&hybrid, &[], &request, 13.)?.is_some());
    assert!(bitmap_mask::prepare(&hybrid, &[], &request, 18.)?.is_none());
    let enlarged = bitmap_mask::prepare(&bitmap, &[], &request, 18.)?.unwrap();
    assert_eq!(
        enlarged.bounds.size,
        size(DevicePixels(10), DevicePixels(18))
    );
    assert!(enlarged.coverage.contains(&255));
    Ok(())
}

#[test]
fn masks_match_bounds_baselines_scale_and_subpixel_position() -> Result<()> {
    let layout = shape(&mut fonts(), "Hg ", "IBM Plex Sans", 400.0);
    let mut faces = FaceRegistry::default();
    let line = crate::line_layout(&layout, px(16.0), |run| faces.register(run))?;
    let id = line.runs[0].font_id;
    let face = faces.get(id)?;
    let mut raster = GlyphRasterizer::default();
    let h = params(id, face.glyph_for_char('H').unwrap());
    let bounds = raster.raster_bounds(&faces, &h)?;
    let (extent, bytes) = raster.rasterize_glyph(&faces, &h, bounds)?;
    assert!(bounds.origin.y.0 < 0, "capital extends above baseline");
    assert_eq!(extent, bounds.size);
    assert_eq!(
        bytes.len(),
        extent.width.0 as usize * extent.height.0 as usize
    );
    assert!(bytes.iter().any(|&alpha| alpha > 0));
    assert!(
        bytes.iter().any(|&alpha| alpha > 0 && alpha < 255),
        "antialiased edges"
    );
    assert_eq!(raster.rasterize_glyph(&faces, &h, bounds)?.1, bytes);

    let g = params(id, face.glyph_for_char('g').unwrap());
    let descender = raster.raster_bounds(&faces, &g)?;
    assert!(
        descender.origin.y.0 + descender.size.height.0 > 0,
        "descender below baseline"
    );
    assert_eq!(
        raster.hints.len(),
        1,
        "hinting reused across glyphs and calls"
    );
    assert_eq!(raster.hint_builds, 1);
    let shifted = RenderGlyphParams {
        subpixel_variant: point(1, 0),
        ..h.clone()
    };
    let shifted_bounds = raster.raster_bounds(&faces, &shifted)?;
    assert_ne!(
        raster.rasterize_glyph(&faces, &shifted, shifted_bounds)?.1,
        bytes
    );
    assert_eq!(
        raster.hints.len(),
        1,
        "subpixel shift does not rebuild hinting"
    );
    let scaled = RenderGlyphParams {
        scale_factor: 2.0,
        ..h.clone()
    };
    let larger = raster.raster_bounds(&faces, &scaled)?;
    assert!(larger.size.height > bounds.size.height);
    assert_eq!(raster.hints.len(), 2);
    assert_eq!(raster.hint_builds, 2);
    let space = params(id, face.glyph_for_char(' ').unwrap());
    let empty = raster.raster_bounds(&faces, &space)?;
    assert_eq!(empty, Bounds::default());
    assert!(raster.rasterize_glyph(&faces, &space, empty)?.1.is_empty());
    assert!(
        raster
            .rasterize_glyph(&faces, &h, Bounds::default())
            .is_err()
    );
    Ok(())
}

#[test]
fn variations_and_registry_identity_do_not_reuse_wrong_hints() -> Result<()> {
    let mut fonts = fonts();
    let mut faces = FaceRegistry::default();
    let mut raster = GlyphRasterizer::default();
    let mut masks = Vec::new();
    for weight in [100.0, 900.0] {
        let layout = shape(&mut fonts, "H", "Inter Variable", weight);
        let run = layout.lines().next().unwrap().runs().next().unwrap();
        let id = faces.register(&run)?;
        let params = params(id, faces.get(id)?.glyph_for_char('H').unwrap());
        let bounds = raster.raster_bounds(&faces, &params)?;
        masks.push(raster.rasterize_glyph(&faces, &params, bounds)?);
    }
    assert_ne!(
        masks[0], masks[1],
        "retained variation affects rasterization"
    );
    assert_eq!(raster.hints.len(), 2);
    // A different registry starts at FontId(0), but its blob/index/location differ.
    let layout = shape(&mut fonts, "H", "IBM Plex Sans", 400.0);
    let run = layout.lines().next().unwrap().runs().next().unwrap();
    let mut other = FaceRegistry::default();
    let id = other.register(&run)?;
    assert_eq!(id, FontId(0));
    let p = params(id, other.get(id)?.glyph_for_char('H').unwrap());
    raster.raster_bounds(&other, &p)?;
    assert_eq!(raster.hints.len(), 3);
    for size in 1..=70 {
        raster.raster_bounds(
            &other,
            &RenderGlyphParams {
                font_size: px(size as f32),
                ..p.clone()
            },
        )?;
    }
    assert_eq!(raster.hints.len(), HINT_LIMIT, "hint setup stays bounded");
    Ok(())
}

#[test]
fn rejects_unsupported_modes_and_invalid_requests() -> Result<()> {
    let layout = shape(&mut fonts(), "H", "IBM Plex Sans", 400.0);
    let mut faces = FaceRegistry::default();
    let run = layout.lines().next().unwrap().runs().next().unwrap();
    let id = faces.register(&run)?;
    let p = params(id, faces.get(id)?.glyph_for_char('H').unwrap());
    let mut raster = GlyphRasterizer::default();
    for bad in [
        RenderGlyphParams {
            is_emoji: true,
            ..p.clone()
        },
        RenderGlyphParams {
            subpixel_rendering: true,
            ..p.clone()
        },
        RenderGlyphParams {
            dilation: 1,
            ..p.clone()
        },
        RenderGlyphParams {
            subpixel_variant: point(SUBPIXEL_VARIANTS_X, 0),
            ..p.clone()
        },
        RenderGlyphParams {
            scale_factor: f32::NAN,
            ..p.clone()
        },
        RenderGlyphParams {
            font_size: px(-1.0),
            ..p.clone()
        },
        RenderGlyphParams {
            font_size: px(1e9),
            ..p.clone()
        },
        RenderGlyphParams {
            font_id: FontId(999),
            ..p.clone()
        },
        RenderGlyphParams {
            glyph_id: GlyphId(u32::MAX),
            ..p
        },
    ] {
        assert!(raster.raster_bounds(&faces, &bad).is_err());
    }
    assert!(raster.hints.is_empty());
    Ok(())
}

#[test]
fn bounds_then_raster_reuses_outline_and_interleaving_remains_correct() -> Result<()> {
    let layout = shape(&mut fonts(), "Hg", "IBM Plex Sans", 400.0);
    let mut faces = FaceRegistry::default();
    let run = layout.lines().next().unwrap().runs().next().unwrap();
    let id = faces.register(&run)?;
    let face = faces.get(id)?;
    let h = params(id, face.glyph_for_char('H').unwrap());
    let g = params(id, face.glyph_for_char('g').unwrap());
    let mut raster = GlyphRasterizer::default();
    let h_bounds = raster.raster_bounds(&faces, &h)?;
    assert_eq!(raster.outline_builds, 1);
    assert_eq!(raster.raster_bounds(&faces, &h)?, h_bounds);
    let h_mask = raster.rasterize_glyph(&faces, &h, h_bounds)?;
    assert_eq!(
        raster.outline_builds, 1,
        "bounds and bitmap share one outline"
    );
    assert!(
        raster.prepared.is_none(),
        "raster consumes the staged outline"
    );

    // Bounds calls may be interleaved or cached by GPUI; raster must still work.
    raster.raster_bounds(&faces, &h)?;
    let g_bounds = raster.raster_bounds(&faces, &g)?;
    assert_eq!(raster.rasterize_glyph(&faces, &h, h_bounds)?, h_mask);
    let direct = GlyphRasterizer::default().rasterize_glyph(&faces, &g, g_bounds)?;
    assert_eq!(raster.rasterize_glyph(&faces, &g, g_bounds)?, direct);
    Ok(())
}

#[test]
fn hint_cache_hits_refresh_recency_and_evict_only_the_oldest() -> Result<()> {
    let layout = shape(&mut fonts(), "H", "Inter Variable", 900.0);
    let mut faces = FaceRegistry::default();
    let run = layout.lines().next().unwrap().runs().next().unwrap();
    let id = faces.register(&run)?;
    let face = faces.get(id)?;
    assert!(!face.normalized_coords().is_empty());
    let first = face.coordinate_handle();
    let second = face.coordinate_handle();
    assert!(
        std::sync::Arc::ptr_eq(&first, &second),
        "lookup keys share coordinate storage"
    );
    let base = params(id, face.glyph_for_char('H').unwrap());
    let sized = |size| RenderGlyphParams {
        font_size: px(size as f32),
        ..base.clone()
    };
    let mut raster = GlyphRasterizer::default();
    for size in 1..=HINT_LIMIT {
        raster.raster_bounds(&faces, &sized(size))?;
    }
    assert_eq!(raster.hint_builds, HINT_LIMIT);
    // Refresh the oldest entry, then exceed capacity: size 2 must be evicted.
    raster.raster_bounds(&faces, &sized(1))?;
    assert_eq!(raster.hint_builds, HINT_LIMIT);
    raster.raster_bounds(&faces, &sized(HINT_LIMIT + 1))?;
    raster.raster_bounds(&faces, &sized(1))?;
    assert_eq!(raster.hint_builds, HINT_LIMIT + 1);
    raster.raster_bounds(&faces, &sized(2))?;
    assert_eq!(raster.hint_builds, HINT_LIMIT + 2);
    assert_eq!(raster.hints.len(), HINT_LIMIT);
    let bounds = raster.raster_bounds(&faces, &base)?;
    let actual = raster.rasterize_glyph(&faces, &base, bounds)?;
    let expected = GlyphRasterizer::default().rasterize_glyph(&faces, &base, bounds)?;
    assert_eq!(actual, expected, "eviction and reuse preserve glyph output");
    Ok(())
}

use super::*;
use crate::ParleyTextSystem;
use gpui::{FontRun, PlatformParagraphLayout as _, PlatformTextSystem as _, RenderGlyphParams, px};
use std::sync::Arc;

/// The platform's color emoji font, when present: sbix on macOS, COLR on
/// Windows, CBDT on most Linux distributions.
fn system_emoji_font() -> Option<(Vec<u8>, &'static str)> {
    [
        (
            "/System/Library/Fonts/Apple Color Emoji.ttc",
            "Apple Color Emoji",
        ),
        (r"C:\Windows\Fonts\seguiemj.ttf", "Segoe UI Emoji"),
        (
            "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
            "Noto Color Emoji",
        ),
        (
            "/usr/share/fonts/noto/NotoColorEmoji.ttf",
            "Noto Color Emoji",
        ),
        (
            "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
            "Noto Color Emoji",
        ),
    ]
    .into_iter()
    .find_map(|(path, family)| Some((std::fs::read(path).ok()?, family)))
}

fn colorful(raster: &ColorRaster) -> bool {
    raster.bgra.as_chunks::<4>().0.iter().any(|p| {
        let (b, g, r, a) = (p[0] as i32, p[1] as i32, p[2] as i32, p[3]);
        a > 200 && r.max(g).max(b) - r.min(g).min(b) > 60
    })
}

#[test]
fn system_emoji_font_renders_a_color_glyph_at_its_size() -> Result<()> {
    let Some((bytes, family)) = system_emoji_font() else {
        eprintln!("no system color emoji font; skipping");
        return Ok(());
    };
    let font = FontRef::from_index(&bytes, 0)?;
    let glyph = font.charmap().map('😀').context("emoji glyph")?.to_u32();
    let probe = ColorProbe::new(&bytes, 0).context("color tables")?;
    assert!(probe.has(glyph), "{family} has color data for 😀");
    for ppem in [16.0, 32.0, 64.0] {
        let raster =
            render(&font, &[], glyph, ppem, Default::default())?.context("color raster")?;
        let (w, h) = (raster.width as f32, raster.height as f32);
        assert!(
            w > ppem * 0.6 && w < ppem * 1.6,
            "{family} {ppem}: width {w}"
        );
        assert!(
            h > ppem * 0.6 && h < ppem * 1.6,
            "{family} {ppem}: height {h}"
        );
        assert!(raster.top < 0, "rises above the baseline");
        assert!(
            raster.top + (h as i32) > -(ppem as i32) / 2,
            "reaches near the baseline"
        );
        assert_eq!(
            raster.bgra.len(),
            (raster.width * raster.height * 4) as usize
        );
        assert!(
            colorful(&raster),
            "{family} {ppem}: has color, not just gray"
        );
    }
    Ok(())
}

#[test]
fn line_and_paragraph_paths_flag_and_rasterize_emoji() -> Result<()> {
    let Some((bytes, family)) = system_emoji_font() else {
        eprintln!("no system color emoji font; skipping");
        return Ok(());
    };
    let mut fonts = crate::test_support::fonts();
    fonts
        .collection
        .register_fonts(parley::fontique::Blob::new(Arc::new(bytes)), None);
    let backend = ParleyTextSystem::new(fonts, "IBM Plex Sans")?;
    let mut font = gpui::font("IBM Plex Sans");
    font.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![family.into()]));
    let font_id = backend.font_id(&font)?;
    let text = "a😀";
    let runs = [FontRun {
        len: text.len(),
        font_id,
    }];

    // Plain GPUI text (single-line path): only the emoji glyph is flagged.
    let line = backend.layout_line(text, px(24.0), &runs);
    let glyphs: Vec<_> = line
        .runs
        .iter()
        .flat_map(|run| run.glyphs.iter().map(move |glyph| (run.font_id, glyph)))
        .collect();
    let (emoji_font, emoji) = glyphs
        .iter()
        .find(|(_, glyph)| glyph.index == 1)
        .copied()
        .context("emoji glyph")?;
    assert!(emoji.is_emoji, "{family} glyph is painted as color");
    assert!(
        glyphs
            .iter()
            .all(|(_, glyph)| glyph.index != 0 || !glyph.is_emoji)
    );

    // GPUI's emoji request produces BGRA pixels matching the measured bounds.
    let params = RenderGlyphParams {
        font_id: emoji_font,
        glyph_id: emoji.id,
        font_size: px(24.0),
        scale_factor: 2.0,
        subpixel_variant: Default::default(),
        is_emoji: true,
        color_glyph: Default::default(),
        subpixel_rendering: false,
        dilation: 0,
    };
    let bounds = backend.glyph_raster_bounds(&params)?;
    let (extent, pixels) = backend.rasterize_glyph(&params, bounds)?;
    assert_eq!(extent, bounds.size);
    assert_eq!(
        pixels.len(),
        extent.width.0 as usize * extent.height.0 as usize * 4
    );
    assert!(
        extent.width.0 > 30 && extent.height.0 > 30,
        "48 device px per em"
    );

    // Paragraphs (and typeset()) flag the same glyph.
    let paragraph = backend
        .prepare_paragraph(
            "😀 ok",
            px(24.0),
            &[FontRun {
                len: "😀 ok".len(),
                font_id,
            }],
        )?
        .layout(px(400.0))?;
    let flagged: Vec<_> = paragraph
        .runs()
        .iter()
        .flat_map(|run| &run.glyphs)
        .map(|glyph| (glyph.index, glyph.is_emoji))
        .collect();
    assert!(flagged.contains(&(0, true)), "{flagged:?}");
    assert!(flagged.iter().all(|&(index, emoji)| index == 0 || !emoji));
    Ok(())
}

#[test]
fn registered_emoji_fonts_are_automatic_fallbacks() -> Result<()> {
    let Some((bytes, family)) = system_emoji_font() else {
        eprintln!("no system color emoji font; skipping");
        return Ok(());
    };
    let emoji_flagged = |backend: &ParleyTextSystem| -> Result<bool> {
        // No fallback list: the emoji family is never named.
        let font_id = backend.font_id(&gpui::font("IBM Plex Sans"))?;
        let line = backend.layout_line(
            "a😀",
            px(24.0),
            &[FontRun {
                len: "a😀".len(),
                font_id,
            }],
        );
        Ok(line
            .runs
            .iter()
            .flat_map(|run| &run.glyphs)
            .any(|glyph| glyph.index == 1 && glyph.is_emoji && glyph.id.0 != 0))
    };
    // Registered before construction.
    let mut fonts = crate::test_support::fonts();
    fonts
        .collection
        .register_fonts(parley::fontique::Blob::new(Arc::new(bytes.clone())), None);
    assert!(
        emoji_flagged(&ParleyTextSystem::new(fonts, "IBM Plex Sans")?)?,
        "{family}"
    );
    // Added later through GPUI's add_fonts.
    let backend = ParleyTextSystem::new(crate::test_support::fonts(), "IBM Plex Sans")?;
    assert!(!emoji_flagged(&backend)?, "no emoji font registered yet");
    backend.add_fonts(vec![std::borrow::Cow::Owned(bytes)])?;
    assert!(emoji_flagged(&backend)?, "{family} after add_fonts");
    Ok(())
}

mod real_colr {
    use super::*;

    // At 500 ppem each device pixel spans two of the fixture's 1000 font units.
    fn raster(character: char, style: gpui::ColorGlyphStyle) -> Result<ColorRaster> {
        let font = FontRef::new(crate::test_support::COLR)?;
        let glyph = font.charmap().map(character).context("fixture glyph")?;
        render(&font, &[], glyph.to_u32(), 500.0, style)?.context("empty gradient glyph")
    }

    // Samples are device pixels relative to the glyph origin, y down.
    fn assert_rgb(raster: &ColorRaster, x: i32, y: i32, expected: [u8; 3]) {
        let col = (x - raster.left) as u32;
        let row = (y - raster.top) as u32;
        assert!(
            col < raster.width && row < raster.height,
            "outside raster at ({x}, {y})"
        );
        let [b, g, r, a] = raster.bgra.as_chunks::<4>().0[(row * raster.width + col) as usize];
        assert_eq!(a, 255, "alpha at ({x}, {y})");
        let rgb = [r, g, b];
        // Allow for pixel-center offsets and rounding in the interpolated color.
        assert!(
            rgb.into_iter()
                .zip(expected)
                .all(|(v, e)| v.abs_diff(e) <= 5),
            "at ({x}, {y}): got {rgb:?}, expected {expected:?}"
        );
    }

    #[test]
    fn palette_and_foreground_resolve_independently_in_a_gradient() -> Result<()> {
        // U+F0B00 runs from CPAL orange through foreground at x=500 and back.
        for (palette, edge) in [(0, [255, 165, 0]), (1, [36, 65, 99]), (999, [255, 165, 0])] {
            for [r, g, b] in [[255, 0, 255], [0, 255, 128]] {
                let glyph = raster(
                    '\u{f0b00}',
                    gpui::ColorGlyphStyle {
                        palette,
                        foreground: [r, g, b, 255],
                    },
                )?;
                assert_rgb(&glyph, 50, -300, edge);
                assert_rgb(&glyph, 250, -300, [r, g, b]);
            }
        }
        Ok(())
    }

    #[test]
    fn foreground_alpha_multiplies_the_paint_alpha() -> Result<()> {
        let glyph = raster(
            '\u{f0b07}',
            gpui::ColorGlyphStyle {
                foreground: [255, 0, 0, 128],
                ..Default::default()
            },
        )?;
        // The entire rectangle uses foreground with a 0.3 paint alpha.
        assert!(glyph.bgra.as_chunks::<4>().0.contains(&[0, 0, 255, 38]));
        let transparent = raster(
            '\u{f0b07}',
            gpui::ColorGlyphStyle {
                foreground: [255, 0, 0, 0],
                ..Default::default()
            },
        )?;
        assert_eq!((transparent.width, transparent.height), (0, 0));
        assert!(transparent.bgra.is_empty());
        Ok(())
    }

    #[test]
    fn radial_gradient_follows_radius_and_pads_beyond_outer_circle() -> Result<()> {
        let glyph = raster('\u{f0503}', Default::default())?;
        // Concentric circles at (166, 768), radii 0 and 256. CPAL stops are
        // green, white and red at radii 0, 128 and 256 font units.
        assert_rgb(&glyph, 83, -384, [0, 128, 0]);
        assert_rgb(&glyph, 115, -384, [128, 192, 128]);
        assert_rgb(&glyph, 83, -416, [128, 192, 128]);
        assert_rgb(&glyph, 147, -384, [255, 255, 255]);
        assert_rgb(&glyph, 179, -384, [255, 128, 128]);
        assert_rgb(&glyph, 235, -384, [255, 0, 0]);
        Ok(())
    }

    #[test]
    fn sweep_gradient_follows_counterclockwise_stops_and_pads_both_ends() -> Result<()> {
        let glyph = raster('\u{f0201}', Default::default())?;
        // Center (500, 600), sweep 60..300 degrees. The narrow color line puts
        // linen, blue, red and dark slate gray at 120, 160, 200 and 240 degrees.
        assert_rgb(&glyph, 250, -400, [250, 240, 230]); // 90 degrees, padded
        assert_rgb(&glyph, 173, -364, [125, 120, 243]); // 140 degrees
        assert_rgb(&glyph, 150, -300, [128, 0, 128]); // 180 degrees
        assert_rgb(&glyph, 173, -236, [151, 40, 40]); // 220 degrees
        assert_rgb(&glyph, 250, -200, [47, 79, 79]); // 270 degrees, padded
        Ok(())
    }
}

mod synthetic {
    //! COLR fonts built from Inter's outlines, so every platform exercises the
    //! COLR painter without bundling an emoji font.
    use super::*;
    use write_fonts::{
        FontBuilder,
        tables::{
            colr::{
                BaseGlyph, BaseGlyphList, BaseGlyphPaint, ColorLine, ColorStop as Stop, Colr,
                Extend as LineExtend, Layer, Paint, PaintGlyph, PaintLinearGradient,
            },
            cpal::{ColorRecord, Cpal},
        },
        types::{F2Dot14, FWord, GlyphId16},
    };

    const INTER: &[u8] = crate::test_support::INTER;
    const RED: usize = 0;
    const BLUE: usize = 1;

    fn glyph(c: char) -> GlyphId16 {
        let font = FontRef::new(INTER).unwrap();
        GlyphId16::new(font.charmap().map(c).unwrap().to_u32() as u16)
    }

    fn with_colr(colr: Colr) -> Vec<u8> {
        let palette = Cpal::new(
            2,
            1,
            2,
            Some(vec![
                ColorRecord::new(0, 0, 255, 255), // red (BGRA)
                ColorRecord::new(255, 0, 0, 255), // blue
            ]),
            vec![0],
        );
        FontBuilder::new()
            .add_table(&colr)
            .unwrap()
            .add_table(&palette)
            .unwrap()
            .copy_missing_tables(write_fonts::read::FontRef::new(INTER).unwrap())
            .build()
    }

    /// Fraction of opaque pixels that are mostly red and mostly blue.
    fn red_and_blue(raster: &ColorRaster) -> (usize, usize) {
        raster
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .fold((0, 0), |(red, blue), p| {
                let (b, r, a) = (p[0], p[2], p[3]);
                (
                    red + (a > 200 && r > 200 && b < 60) as usize,
                    blue + (a > 200 && b > 200 && r < 60) as usize,
                )
            })
    }

    #[test]
    fn colr_v0_layers_paint_in_palette_colors() -> Result<()> {
        let (h, o, i) = (glyph('H'), glyph('O'), glyph('I'));
        let bytes = with_colr(Colr::new(
            1,
            Some(vec![BaseGlyph::new(h, 0, 2)]),
            Some(vec![Layer::new(o, RED as u16), Layer::new(i, BLUE as u16)]),
            2,
        ));
        let probe = ColorProbe::new(&bytes, 0).context("COLR detected")?;
        assert!(probe.has(h.to_u32()));
        assert!(
            !probe.has(glyph('A').to_u32()),
            "plain glyphs stay outlines"
        );

        let font = FontRef::new(&bytes)?;
        let raster =
            render(&font, &[], h.to_u32(), 48.0, Default::default())?.context("color raster")?;
        let (red, blue) = red_and_blue(&raster);
        assert!(red > 50, "red O layer: {red}");
        assert!(blue > 20, "blue I layer on top: {blue}");
        assert!(
            raster.top < 0 && raster.top > -48,
            "above the baseline: {}",
            raster.top
        );
        assert!(render(&font, &[], glyph('A').to_u32(), 48.0, Default::default())?.is_none());
        Ok(())
    }

    #[test]
    fn colr_v1_linear_gradient_runs_across_the_glyph() -> Result<()> {
        let o = glyph('O');
        let line = ColorLine::new(
            LineExtend::Pad,
            2,
            vec![
                Stop::new(F2Dot14::from_f32(0.0), RED as u16, F2Dot14::from_f32(1.0)),
                Stop::new(F2Dot14::from_f32(1.0), BLUE as u16, F2Dot14::from_f32(1.0)),
            ],
        );
        let gradient = PaintLinearGradient::new(
            line,
            FWord::new(0),
            FWord::new(0),
            FWord::new(1400),
            FWord::new(0),
            FWord::new(0),
            FWord::new(1400),
        );
        let paint = Paint::Glyph(PaintGlyph::new(Paint::LinearGradient(gradient), o));
        let mut colr = Colr::new(0, None, None, 0);
        colr.base_glyph_list =
            Some(BaseGlyphList::new(1, vec![BaseGlyphPaint::new(o, paint)])).into();
        let bytes = with_colr(colr);
        let font = FontRef::new(&bytes)?;
        assert!(
            ColorProbe::new(&bytes, 0)
                .context("COLR detected")?
                .has(o.to_u32())
        );
        let raster =
            render(&font, &[], o.to_u32(), 64.0, Default::default())?.context("color raster")?;
        // Average red and blue over the opaque pixels of each half of the glyph.
        let width = raster.width as usize;
        let mut sums = [[0u64; 3]; 2];
        for (index, p) in raster.bgra.as_chunks::<4>().0.iter().enumerate() {
            if p[3] > 200 {
                let half = ((index % width) * 2 / width).min(1);
                sums[half][0] += p[2] as u64;
                sums[half][1] += p[0] as u64;
                sums[half][2] += 1;
            }
        }
        let [left, right] = sums;
        assert!(left[2] > 0 && right[2] > 0);
        assert!(
            left[0] * right[2] > right[0] * left[2],
            "redder on the left"
        );
        assert!(
            right[1] * left[2] > left[1] * right[2],
            "bluer on the right"
        );
        Ok(())
    }
}

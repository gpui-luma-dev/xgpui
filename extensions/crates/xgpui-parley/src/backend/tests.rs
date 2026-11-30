use super::*;
use crate::test_support::{INTER, PLEX, fonts};
use gpui::{TextRun, TextSystem, WindowTextSystem, font};

#[test]
fn bitmap_atlas_reuses_coverage_across_text_colors() -> Result<()> {
    use gpui::{TestAppContext, TestDispatcher, VisualTestContext, div, prelude::*, rgb};
    use std::sync::atomic::Ordering;

    let backend = Arc::new(ParleyTextSystem::new(fonts(), "IBM Plex Sans")?);
    backend.add_fonts(vec![Cow::Borrowed(include_bytes!(
        "../../tests/fonts/cozette.otb"
    ))])?;
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, backend.clone());
    cx.update(|cx| crate::typeset::install(backend.clone(), cx));
    let viewport = gpui::size(px(150.), px(100.));
    let window = cx.open_window(viewport, |_, _| gpui::Empty);
    let mut visual = VisualTestContext::from_window(window.into(), &cx);
    let initial = backend.raster_calls.load(Ordering::Relaxed);
    for color in [0xffbf00, 0x00ccff] {
        visual.draw(Default::default(), viewport, |_, _| {
            div()
                .font_family("Cozette")
                .text_size(px(13.))
                .text_color(rgb(color))
                .child(crate::typeset("A"))
        });
        assert_eq!(backend.raster_calls.load(Ordering::Relaxed) - initial, 1);
    }
    Ok(())
}

#[test]
fn color_glyph_atlas_reuses_matching_palette_and_run_foreground() -> Result<()> {
    use gpui::{
        StyledText, TestAppContext, TestDispatcher, VisualTestContext, div, prelude::*, rgb,
    };
    use std::sync::atomic::Ordering;

    let text = "\u{f0b00}";
    for path in ["flat", "provider", "typeset"] {
        let backend = Arc::new(ParleyTextSystem::new(fonts(), "IBM Plex Sans")?);
        backend.add_fonts(vec![Cow::Borrowed(crate::test_support::COLR)])?;
        let mut cx =
            TestAppContext::build_with_text_system(TestDispatcher::new(0), None, backend.clone());
        if path == "provider" {
            cx.update(|cx| crate::install_text_layout(backend.clone(), cx));
        } else if path == "typeset" {
            cx.update(|cx| crate::typeset::install(backend.clone(), cx));
        }
        let viewport = gpui::size(px(160.), px(100.));
        let window = cx.open_window(viewport, |_, _| gpui::Empty);
        let mut visual = VisualTestContext::from_window(window.into(), &cx);
        let initial_calls = backend.raster_calls.load(Ordering::Relaxed);
        for (palette, foreground, expected_calls) in [
            (0, 0xff0000, 1),
            (1, 0xff0000, 2),
            (1, 0x00ff00, 3),
            (0, 0xff0000, 3),
        ] {
            visual.draw(Default::default(), viewport, |_, _| {
                let runs = vec![TextRun {
                    len: text.len(),
                    font: font("COLRv1 Static Test Glyphs"),
                    color: rgb(foreground).into(),
                    ..Default::default()
                }];
                let glyph = if path == "typeset" {
                    crate::typeset(text).with_runs(runs).into_any_element()
                } else {
                    StyledText::new(text).with_runs(runs).into_any_element()
                };
                div()
                    .font_palette(palette)
                    .text_size(px(48.))
                    .child(div().child(glyph))
            });
            assert_eq!(
                backend.raster_calls.load(Ordering::Relaxed) - initial_calls,
                expected_calls,
                "{path}: palette {palette}, foreground {foreground:06x}"
            );
        }
    }
    Ok(())
}

#[test]
fn gpui_reuses_layouts_and_invalidates_after_font_loading() -> Result<()> {
    let backend = Arc::new(ParleyTextSystem::new(fonts(), "IBM Plex Sans")?);
    let text = Arc::new(TextSystem::new(backend.clone()));
    let window = WindowTextSystem::new(text.clone());
    let runs = [TextRun {
        len: 5,
        font: font("IBM Plex Sans"),
        ..Default::default()
    }];
    let first = window.layout_line("hello", px(16.0), &runs, None);
    let calls = backend.state.lock().unwrap().shape_calls;
    let again = window.layout_line("hello", px(16.0), &runs, None);
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!(backend.state.lock().unwrap().shape_calls, calls);
    // A bad batch must not partially mutate the collection or generation.
    let generation = backend.state.lock().unwrap().generation;
    assert!(
        text.add_fonts(vec![Cow::Borrowed(PLEX), Cow::Borrowed(b"invalid")])
            .is_err()
    );
    assert_eq!(backend.state.lock().unwrap().generation, generation);
    text.add_fonts(vec![Cow::Borrowed(PLEX)])?;
    let after = window.layout_line("hello", px(16.0), &runs, None);
    assert!(!Arc::ptr_eq(&first, &after));
    assert!(backend.state.lock().unwrap().shape_calls > calls);
    // Already-shaped output retains valid font IDs across registration.
    let p = gpui::RenderGlyphParams {
        font_id: first.runs[0].font_id,
        glyph_id: first.runs[0].glyphs[0].id,
        font_size: px(16.0),
        scale_factor: 1.0,
        subpixel_variant: gpui::point(0, 0),
        is_emoji: false,
        color_glyph: Default::default(),
        subpixel_rendering: false,
        dilation: 0,
    };
    let bounds = backend.glyph_raster_bounds(&p)?;
    let (extent, bytes) = backend.rasterize_glyph(&p, bounds)?;
    assert_eq!(
        bytes.len(),
        extent.width.0 as usize * extent.height.0 as usize
    );
    assert_eq!(extent, bounds.size);
    Ok(())
}

#[test]
fn descriptor_features_do_not_alias_resolved_face_identity() -> Result<()> {
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    let normal = font("IBM Plex Sans");
    let mut plain = normal.clone();
    plain.features = gpui::FontFeatures(Arc::new(vec![("liga".into(), 0)]));
    let on = backend.font_id(&normal)?;
    let off = backend.font_id(&plain)?;
    assert_eq!(backend.font_id(&normal)?, on);
    assert_ne!(on, off);
    let enabled = backend.try_layout_line(
        "office",
        px(16.0),
        &[FontRun {
            len: 6,
            font_id: on,
        }],
    )?;
    let disabled = backend.try_layout_line(
        "office",
        px(16.0),
        &[FontRun {
            len: 6,
            font_id: off,
        }],
    )?;
    assert!(
        enabled.runs.iter().map(|r| r.glyphs.len()).sum::<usize>()
            < disabled.runs.iter().map(|r| r.glyphs.len()).sum::<usize>()
    );
    assert_eq!(enabled.runs[0].font_id, disabled.runs[0].font_id);
    assert_eq!(
        backend.font_id(&font(".SystemUIFont"))?,
        backend.font_id(&font(".SystemUIFont"))?
    );
    assert!(backend.font_id(&font("not installed")).is_err());
    // Right-to-left single lines lay out (in visual order) instead of erroring.
    assert!(backend.try_layout_line("שלום", px(16.0), &[]).is_ok());
    assert!(
        backend
            .try_layout_line(
                "é",
                px(16.0),
                &[FontRun {
                    len: 1,
                    font_id: on
                }]
            )
            .is_err()
    );
    assert_eq!(backend.try_layout_line("", px(16.0), &[])?.len, 0);
    Ok(())
}

#[test]
fn descriptor_fallbacks_keep_actual_raster_faces() -> Result<()> {
    use skrifa::MetadataProvider;
    let primary = skrifa::FontRef::new(INTER)?;
    let fallback = skrifa::FontRef::new(PLEX)?;
    let ch = (0x00c0..0x0250)
        .filter_map(char::from_u32)
        .find(|&ch| primary.charmap().map(ch).is_none() && fallback.charmap().map(ch).is_some())
        .unwrap();
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    let mut descriptor = font("Inter Variable");
    descriptor.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![
        "IBM Plex Sans".into(),
    ]));
    let id = backend.font_id(&descriptor)?;
    let text = format!("H{ch}");
    let line = backend.try_layout_line(
        &text,
        px(16.0),
        &[FontRun {
            len: text.len(),
            font_id: id,
        }],
    )?;
    assert_eq!(line.runs.len(), 2);
    assert_ne!(line.runs[0].font_id, line.runs[1].font_id);
    for run in &line.runs {
        let p = RenderGlyphParams {
            font_id: run.font_id,
            glyph_id: run.glyphs[0].id,
            font_size: px(16.0),
            scale_factor: 1.0,
            subpixel_variant: gpui::point(0, 0),
            is_emoji: false,
            color_glyph: Default::default(),
            subpixel_rendering: false,
            dilation: 0,
        };
        let bounds = backend.glyph_raster_bounds(&p)?;
        assert!(!backend.rasterize_glyph(&p, bounds)?.1.is_empty());
    }
    Ok(())
}

#[test]
fn missing_glyph_sink_can_reenter_without_deadlock() -> Result<()> {
    struct Sink {
        backend: std::sync::Weak<ParleyTextSystem>,
        reports: Mutex<Vec<gpui::MissingGlyph>>,
    }
    impl gpui::MissingGlyphSink for Sink {
        fn report(&self, missing: Vec<gpui::MissingGlyph>) {
            self.backend.upgrade().unwrap().all_font_names();
            self.reports.lock().unwrap().extend(missing);
        }
    }
    let backend = Arc::new(ParleyTextSystem::new(fonts(), "IBM Plex Sans")?);
    let sink = Arc::new(Sink {
        backend: Arc::downgrade(&backend),
        reports: Mutex::new(Vec::new()),
    });
    backend.set_missing_glyph_sink(Some(sink.clone()));
    backend.try_layout_line("\u{10ffff}", px(16.0), &[])?;
    assert_eq!(sink.reports.lock().unwrap()[0].grapheme(), "\u{10ffff}");
    Ok(())
}

#[test]
fn rejected_layouts_keep_source_indices_and_stable_cached_face() -> Result<()> {
    let backend = Arc::new(ParleyTextSystem::new(fonts(), "IBM Plex Sans")?);
    let reports = Arc::new(Mutex::new(0));
    let weak = Arc::downgrade(&backend);
    let count = reports.clone();
    backend.set_layout_error_handler(Arc::new(move |_| {
        weak.upgrade().unwrap().all_font_names(); // Callback must be reentrant.
        *count.lock().unwrap() += 1;
    }));
    let descriptor = font("IBM Plex Sans");
    let id = backend.font_id(&descriptor)?;
    let valid = backend.try_layout_line(
        "hello",
        px(16.0),
        &[FontRun {
            len: 5,
            font_id: id,
        }],
    )?;
    let window = WindowTextSystem::new(Arc::new(TextSystem::new(backend.clone())));
    // A line separator is still rejected on the flat-line path; the multi-byte
    // Hebrew keeps the source-index check meaningful.
    let source = "a\u{2028}שלום";
    let runs = [TextRun {
        len: source.len(),
        font: descriptor.clone(),
        ..Default::default()
    }];
    let first = window.layout_line(source, px(16.0), &runs, None);
    let again = window.layout_line(source, px(16.0), &runs, None);
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!(*reports.lock().unwrap(), 1);
    assert_eq!(first.len, source.len());
    assert_eq!(
        first.runs[0]
            .glyphs
            .iter()
            .map(|g| g.index)
            .collect::<Vec<_>>(),
        source.char_indices().map(|(i, _)| i).collect::<Vec<_>>()
    );
    assert!(first.runs[0].glyphs.iter().all(|g| g.id == GlyphId(0)));
    let face = first.runs[0].font_id;
    let params = RenderGlyphParams {
        font_id: face,
        glyph_id: GlyphId(0),
        font_size: px(16.0),
        scale_factor: 1.0,
        subpixel_variant: point(0, 0),
        is_emoji: false,
        color_glyph: Default::default(),
        subpixel_rendering: false,
        dilation: 0,
    };
    let bounds = backend.glyph_raster_bounds(&params)?;
    assert!(!backend.rasterize_glyph(&params, bounds)?.1.is_empty());
    backend.add_fonts(vec![Cow::Borrowed(INTER)])?;
    for source in ["שלום", "a\nb", "é"] {
        // Invalid byte range must also avoid panicking in the infallible hook.
        let rejected = backend.layout_line(
            source,
            px(24.0),
            &[FontRun {
                len: 1,
                font_id: id,
            }],
        );
        assert_eq!(rejected.runs[0].font_id, face);
        assert_eq!(rejected.len, source.len());
    }
    let old_metrics = backend
        .faces
        .read()
        .unwrap()
        .get(valid.runs[0].font_id)?
        .metrics()?;
    assert_eq!(
        old_metrics.units_per_em,
        backend.font_metrics(id).units_per_em
    );
    assert!(f32::from(backend.layout_line("x", px(f32::NAN), &[]).width).is_finite());
    Ok(())
}

#[test]
fn unsupported_synthesis_does_not_replace_requested_or_resolved_ids() -> Result<()> {
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    backend.set_layout_error_handler(Arc::new(|_| {}));
    let mut descriptor = font("Inter Variable");
    descriptor.weight = gpui::FontWeight::BLACK;
    descriptor.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![
        "IBM Plex Sans".into(),
    ]));
    let id = backend.font_id(&descriptor)?;
    let runs = [FontRun {
        len: 1,
        font_id: id,
    }];
    let before = backend.try_layout_line("H", px(24.0), &runs)?;
    // Inter lacks U+0149; our regular-only Plex fixture requires faux bold.
    let rejected_runs = [FontRun {
        len: "Hŉ".len(),
        font_id: id,
    }];
    assert!(
        backend
            .try_layout_line("Hŉ", px(24.0), &rejected_runs)
            .is_err()
    );
    let rejected = backend.layout_line("Hŉ", px(24.0), &rejected_runs);
    assert!(rejected.runs[0].glyphs.iter().all(|g| g.id == GlyphId(0)));
    assert_eq!(backend.font_id(&descriptor)?, id);
    let after = backend.try_layout_line("H", px(24.0), &runs)?;
    assert_eq!(before.runs[0].font_id, after.runs[0].font_id);
    assert_eq!(before.width, after.width);
    Ok(())
}

#[test]
fn metrics_and_rasterization_do_not_wait_for_shaping_state() -> Result<()> {
    let backend = Arc::new(ParleyTextSystem::new(fonts(), "IBM Plex Sans")?);
    let id = backend.font_id(&font("IBM Plex Sans"))?;
    let glyph = backend.glyph_for_char(id, 'H').unwrap();
    let state = backend.state.lock().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let worker = {
        let backend = backend.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<()> {
                assert!(backend.font_metrics(id).units_per_em > 0);
                assert_eq!(backend.glyph_for_char(id, 'H'), Some(glyph));
                assert!(backend.advance(id, glyph)?.width > 0.);
                backend.typographic_bounds(id, glyph)?;
                let params = RenderGlyphParams {
                    font_id: id,
                    glyph_id: glyph,
                    font_size: px(24.),
                    scale_factor: 1.,
                    subpixel_variant: point(0, 0),
                    is_emoji: false,
                    color_glyph: Default::default(),
                    subpixel_rendering: false,
                    dilation: 0,
                };
                let bounds = backend.glyph_raster_bounds(&params)?;
                assert!(!backend.rasterize_glyph(&params, bounds)?.1.is_empty());
                Ok(())
            })();
            send.send(result).unwrap();
        })
    };
    let result = receive.recv_timeout(std::time::Duration::from_secs(2));
    // Release before checking the result so a regression cannot strand the worker.
    drop(state);
    worker.join().unwrap();
    result.context("metrics/rasterization blocked on shaping state")??;
    Ok(())
}

#[test]
fn descriptor_index_reuses_ids_and_invalidates_only_after_successful_font_loading() -> Result<()> {
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    let descriptor = font("IBM Plex Sans");
    let old = backend.font_id(&descriptor)?;
    let calls = backend.state.lock().unwrap().shape_calls;
    assert_eq!(backend.font_id(&descriptor)?, old);
    assert_eq!(backend.state.lock().unwrap().shape_calls, calls);

    assert!(backend.add_fonts(vec![Cow::Borrowed(b"invalid")]).is_err());
    assert_eq!(backend.font_id(&descriptor)?, old);
    assert_eq!(backend.state.lock().unwrap().shape_calls, calls);

    backend.add_fonts(vec![Cow::Borrowed(PLEX)])?;
    assert!(backend.state.lock().unwrap().descriptors.is_empty());
    let new = backend.font_id(&descriptor)?;
    assert_eq!(
        backend.state.lock().unwrap().shape_calls,
        calls + 1,
        "font registration must re-resolve the descriptor, even if its face is unchanged"
    );
    let calls = backend.state.lock().unwrap().shape_calls;
    assert_eq!(backend.font_id(&descriptor)?, new);
    assert_eq!(backend.state.lock().unwrap().shape_calls, calls);
    assert_eq!(backend.state.lock().unwrap().descriptors.len(), 1);

    // Retained layouts may still ask to shape with the original descriptor ID.
    let line = backend.try_layout_line(
        "H",
        px(16.),
        &[FontRun {
            len: 1,
            font_id: old,
        }],
    )?;
    assert!(!line.runs.is_empty());
    assert_eq!(
        backend.font_metrics(old).units_per_em,
        backend.font_metrics(new).units_per_em
    );
    Ok(())
}

#[test]
fn unrelated_font_registration_does_not_accumulate_descriptor_aliases() -> Result<()> {
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    let normal = font("IBM Plex Sans");
    let mut no_ligatures = normal.clone();
    no_ligatures.features = gpui::FontFeatures(Arc::new(vec![("liga".into(), 0)]));
    let normal_id = backend.font_id(&normal)?;
    let feature_id = backend.font_id(&no_ligatures)?;
    assert_ne!(normal_id, feature_id);
    let bindings = backend.state.lock().unwrap().bindings.len();
    let next_face = FontId(feature_id.0 + 1);
    assert!(backend.faces.read().unwrap().get(next_face).is_err());
    for _ in 0..10 {
        // Changes the collection generation without replacing either Plex face.
        backend.add_fonts(vec![Cow::Borrowed(INTER)])?;
        assert_eq!(backend.font_id(&normal)?, normal_id);
        assert_eq!(backend.font_id(&no_ligatures)?, feature_id);
        let state = backend.state.lock().unwrap();
        assert_eq!(state.bindings.len(), bindings);
        assert_eq!(state.aliases[&normal].len(), 1);
        assert_eq!(state.aliases[&no_ligatures].len(), 1);
        drop(state);
        assert!(backend.faces.read().unwrap().get(next_face).is_err());
    }
    // An old requested ID still carries its features after all invalidations.
    let on = backend.try_layout_line(
        "office",
        px(16.),
        &[FontRun {
            len: 6,
            font_id: normal_id,
        }],
    )?;
    let off = backend.try_layout_line(
        "office",
        px(16.),
        &[FontRun {
            len: 6,
            font_id: feature_id,
        }],
    )?;
    assert!(
        on.runs.iter().map(|r| r.glyphs.len()).sum::<usize>()
            < off.runs.iter().map(|r| r.glyphs.len()).sum::<usize>()
    );
    Ok(())
}

#[test]
fn duplicate_font_batches_do_not_retain_more_collection_entries() -> Result<()> {
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    let descriptor = font("IBM Plex Sans");
    let id = backend.font_id(&descriptor)?;
    let font_runs = [FontRun {
        len: 6,
        font_id: id,
    }];
    let paragraph = backend.prepare_paragraph("office", px(24.), &font_runs)?;
    let old_layout = paragraph.layout(px(150.))?;
    let glyph = backend.glyph_for_char(id, 'H').unwrap();
    let params = RenderGlyphParams {
        font_id: id,
        glyph_id: glyph,
        font_size: px(24.),
        scale_factor: 1.,
        subpixel_variant: point(0, 0),
        is_emoji: false,
        color_glyph: Default::default(),
        subpixel_rendering: false,
        dilation: 0,
    };
    let bounds = backend.glyph_raster_bounds(&params)?;
    let original_mask = backend.rasterize_glyph(&params, bounds)?;
    let counts = || {
        let mut state = backend.state.lock().unwrap();
        ["IBM Plex Sans", "Inter Variable"].map(|name| {
            state
                .fonts
                .collection
                .family_by_name(name)
                .unwrap()
                .fonts()
                .len()
        })
    };
    let original_counts = counts();
    for _ in 0..10 {
        backend.add_fonts(vec![
            Cow::Borrowed(PLEX),
            Cow::Borrowed(INTER),
            Cow::Borrowed(PLEX),
        ])?;
        assert_eq!(
            counts(),
            original_counts,
            "identical font blobs must not accumulate"
        );
        assert_eq!(backend.font_id(&descriptor)?, id);
    }
    assert!(
        backend
            .add_fonts(vec![Cow::Borrowed(PLEX), Cow::Borrowed(b"invalid")])
            .is_err()
    );
    assert_eq!(counts(), original_counts);
    assert_eq!(backend.rasterize_glyph(&params, bounds)?, original_mask);
    assert_eq!(old_layout.source(), "office");
    assert_eq!(
        paragraph.layout(px(150.))?.parley_layout().height(),
        old_layout.parley_layout().height()
    );
    assert_eq!(
        paragraph.layout(px(90.))?.resolved_faces(),
        old_layout.resolved_faces()
    );
    Ok(())
}

#[test]
fn new_font_data_is_registered_and_only_identical_copies_are_skipped() -> Result<()> {
    let mut context = FontContext::new();
    context
        .collection
        .register_fonts(parley::fontique::Blob::new(Arc::new(PLEX.to_vec())), None);
    let backend = ParleyTextSystem::new(context, "IBM Plex Sans")?;
    assert!(backend.font_id(&font("Inter Variable")).is_err());
    backend.add_fonts(vec![Cow::Borrowed(INTER), Cow::Owned(INTER.to_vec())])?;
    let id = backend.font_id(&font("Inter Variable"))?;
    assert!(backend.glyph_for_char(id, 'H').is_some());
    {
        let mut state = backend.state.lock().unwrap();
        assert_eq!(
            state
                .fonts
                .collection
                .family_by_name("Inter Variable")
                .unwrap()
                .fonts()
                .len(),
            1
        );
    }
    // A distinct valid blob may use the same family, weight and face index.
    // Never deduplicate solely by those attributes: its outlines could differ.
    let mut distinct = INTER.to_vec();
    distinct.extend_from_slice(&[0; 4]);
    backend.add_fonts(vec![Cow::Owned(distinct)])?;
    let mut state = backend.state.lock().unwrap();
    assert_eq!(
        state
            .fonts
            .collection
            .family_by_name("Inter Variable")
            .unwrap()
            .fonts()
            .len(),
        2
    );
    drop(state);
    assert!(backend.font_metrics(id).units_per_em > 0);
    Ok(())
}

#[test]
fn rejected_synthesis_does_not_publish_partial_faces() -> Result<()> {
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    let mut descriptor = font("Inter Variable");
    descriptor.weight = gpui::FontWeight::BLACK;
    descriptor.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![
        "IBM Plex Sans".into(),
    ]));
    let id = backend.font_id(&descriptor)?;
    let count_faces = || {
        let faces = backend.faces.read().unwrap();
        (0..)
            .take_while(|&index| faces.get(FontId(index)).is_ok())
            .count()
    };
    let before = count_faces();
    for size in [24., 48., 72.] {
        let runs = [FontRun {
            len: "Hŉ".len(),
            font_id: id,
        }];
        assert!(backend.try_layout_line("Hŉ", px(size), &runs).is_err());
        assert_eq!(count_faces(), before, "rejected line published faces");
        assert!(backend.prepare_paragraph("Hŉ", px(size), &runs).is_err());
        assert_eq!(count_faces(), before, "rejected paragraph published faces");
    }
    Ok(())
}

#[test]
fn overflowing_line_geometry_is_rejected_and_fallback_stays_finite() -> Result<()> {
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    backend.set_layout_error_handler(Arc::new(|_| {}));
    let result = backend.try_layout_line("HHHHHH", px(f32::MAX), &[]);
    assert!(result.is_err(), "unexpected geometry: {result:?}");
    let rejected = backend.layout_line("HHHHHH", px(f32::MAX), &[]);
    assert!(f32::from(rejected.width).is_finite());
    assert!(f32::from(rejected.ascent).is_finite());
    assert!(f32::from(rejected.descent).is_finite());
    assert!(
        rejected
            .runs
            .iter()
            .flat_map(|r| &r.glyphs)
            .all(|g| f32::from(g.position.x).is_finite() && f32::from(g.position.y).is_finite())
    );
    assert!(backend.try_layout_line("normal", px(16.), &[]).is_ok());
    Ok(())
}

#[test]
fn feature_introspection_uses_resolved_fixture_and_retains_numeric_controls() -> Result<()> {
    let backend = Arc::new(ParleyTextSystem::new(fonts(), "IBM Plex Sans")?);
    let text = TextSystem::new(backend.clone());
    let mut descriptor = font("Inter Variable");
    descriptor.features = gpui::FontFeatures(Arc::new(vec![("cv02".into(), 2)]));
    let id = backend.font_id(&descriptor)?;
    let gpui::FontQuery::Supported(features) = text.opentype_features(id)? else {
        panic!("Parley fixture queries must be supported")
    };
    assert!(
        features
            .iter()
            .any(|f| f.tag.to_string() == "cv02" && f.substitution)
    );
    assert!(
        features
            .iter()
            .any(|f| f.tag.to_string() == "kern" && f.positioning)
    );
    assert!(features.windows(2).all(|f| f[0].tag < f[1].tag));
    assert_eq!(
        backend.state.lock().unwrap().bindings[&id]
            .features
            .tag_value_list(),
        &[("cv02".into(), 2)]
    );
    let layout = backend.try_layout_line(
        "a",
        px(16.0),
        &[FontRun {
            len: 1,
            font_id: id,
        }],
    )?;
    assert!(!layout.runs[0].glyphs.is_empty());
    assert!(text.opentype_features(FontId(usize::MAX)).is_err());
    Ok(())
}

pub(super) fn axes(settings: &[(&str, f32)]) -> gpui::FontVariations {
    gpui::FontVariations::new(
        settings
            .iter()
            .map(|(tag, value)| (tag.parse().unwrap(), *value)),
    )
    .unwrap()
}

#[test]
fn preview_controllers_share_a_budget_while_author_fonts_and_borrowed_wrappers_survive()
-> Result<()> {
    let backend = Arc::new(ParleyTextSystem::new(fonts(), "IBM Plex Sans")?);
    let system = Arc::new(TextSystem::new(backend.clone()));
    let mut author = font("Roboto Flex");
    author.variations = axes(&[("wght", 300.125)]);
    let author_id = system.resolve_font(&author);
    let author_face = Arc::downgrade(&backend.face(author_id)?);
    let height = system.ascent(author_id, px(24.));
    drop(system.line_wrapper(author.clone(), px(24.)));
    let baseline = system.cache_counts();
    let gpui::FontQuery::Supported(available) = backend.font_axes(author_id)? else {
        anyhow::bail!("fixture must expose variable axes")
    };
    let weight = available
        .into_iter()
        .find(|axis| axis.tag == gpui::FontTag::WEIGHT)
        .unwrap();
    let mut left = crate::VariationPreview::new(author.clone(), [(weight.clone(), 1.)], 128)?;
    let mut right = crate::VariationPreview::new(author.clone(), [(weight, 1.)], 128)?;
    let first = left.font(&author.variations)?;
    let first_id = system.resolve_font(&first);
    let held = system.line_wrapper(first.clone(), px(24.));
    for weight in 301..390 {
        let controller = if weight % 2 == 0 {
            &mut left
        } else {
            &mut right
        };
        let descriptor = controller.font(&axes(&[("wght", weight as f32)]))?;
        system.ascent(system.resolve_font(&descriptor), px(24.));
        let a = system.line_wrapper(descriptor.clone(), px(24.));
        let b = system.line_wrapper(descriptor, px(24.));
        drop((a, b));
    }
    drop(held);
    let counts = system.cache_counts();
    assert_eq!(counts.descriptors, baseline.descriptors + 32);
    assert_eq!(counts.metrics, baseline.metrics + 32);
    assert_eq!(counts.wrapper_keys, baseline.wrapper_keys + 32);
    assert_eq!(counts.pooled_wrappers, baseline.pooled_wrappers + 32);
    assert_eq!(system.get_font_for_id(first_id), Some(first.clone()));
    assert_eq!(system.resolve_font(&first), first_id);
    assert_eq!(system.resolve_font(&author), author_id);
    assert!(author_face.upgrade().is_some());
    assert_eq!(system.ascent(author_id, px(24.)), height);
    Ok(())
}

#[test]
fn retained_preview_line_rasterizes_after_its_face_is_reclaimed() -> Result<()> {
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    let base = font("Roboto Flex");
    let gpui::FontQuery::Supported(available) = backend.font_axes(backend.font_id(&base)?)? else {
        anyhow::bail!("fixture must expose variable axes")
    };
    let weight = available
        .into_iter()
        .find(|axis| axis.tag == gpui::FontTag::WEIGHT)
        .unwrap();
    let mut preview = crate::VariationPreview::new(base, [(weight, 1.0)], 128)?;
    let first = preview.font(&axes(&[("wght", 300.0)]))?;
    let requested = backend.font_id(&first)?;
    let retained = backend.try_layout_line(
        "H",
        px(32.),
        &[FontRun {
            len: 1,
            font_id: requested,
        }],
    )?;
    let run = &retained.runs[0];
    let original = Arc::downgrade(&backend.face(run.font_id)?);
    let render = |id| -> Result<_> {
        let params = RenderGlyphParams {
            font_id: id,
            glyph_id: run.glyphs[0].id,
            font_size: retained.font_size,
            scale_factor: 1.,
            subpixel_variant: point(0, 0),
            is_emoji: false,
            color_glyph: Default::default(),
            subpixel_rendering: false,
            dilation: 0,
        };
        let bounds = backend.glyph_raster_bounds(&params)?;
        Ok((bounds, backend.rasterize_glyph(&params, bounds)?))
    };
    let pixels = render(run.font_id)?;
    assert!(!pixels.1.1.is_empty());
    for weight in 301..390 {
        let descriptor = preview.font(&axes(&[("wght", weight as f32)]))?;
        assert_ne!(backend.font_id(&descriptor)?, requested);
    }
    assert!(
        original.upgrade().is_none(),
        "old preview face is still resident"
    );
    assert_eq!(render(run.font_id)?, pixels);
    assert_eq!(render(requested)?, pixels);
    assert_eq!(backend.font_id(&first)?, requested);
    Ok(())
}

#[test]
fn static_axes_keep_precise_instances_metrics_and_rasterization_consistent() -> Result<()> {
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    assert!(backend.font_capabilities().static_variations);
    let mut descriptor = font("Roboto Flex");
    let plain = backend.font_id(&descriptor)?;
    let gpui::FontQuery::Supported(available) = backend.font_axes(plain)? else {
        panic!("axes unsupported")
    };
    assert!(
        available
            .iter()
            .any(|axis| axis.tag.to_string() == "slnt" && axis.min_value < 0.0)
    );
    descriptor.weight = gpui::FontWeight::BOLD;
    descriptor.variations = axes(&[
        ("wght", 300.25),
        ("wdth", 75.0),
        ("slnt", -10.0),
        ("opsz", 14.0),
    ]);
    let narrow = backend.font_id(&descriptor)?;
    let canonical = descriptor.clone();
    descriptor.variations = axes(&[
        ("opsz", 14.0),
        ("slnt", -10.0),
        ("wdth", 75.0),
        ("wght", 300.25),
    ]);
    assert_eq!(backend.font_id(&descriptor)?, narrow);
    let face = backend.face(narrow)?;
    // Explicit wght wins over FontWeight::BOLD; slant remains negative.
    let font = skrifa::FontRef::from_index(face.data().data.data(), face.data().index)?;
    use skrifa::MetadataProvider;
    let expected = font.axes().location([
        ("wght", 300.25),
        ("wdth", 75.0),
        ("slnt", -10.0),
        ("opsz", 14.0),
    ]);
    let coords = expected.coords();
    assert_eq!(
        face.normalized_coords(),
        &coords[..face.normalized_coords().len()]
    );
    let h = backend.glyph_for_char(narrow, 'H').unwrap();
    let render = |id| -> Result<_> {
        let params = RenderGlyphParams {
            font_id: id,
            glyph_id: h,
            font_size: px(32.0),
            scale_factor: 1.0,
            subpixel_variant: point(0, 0),
            is_emoji: false,
            color_glyph: Default::default(),
            subpixel_rendering: false,
            dilation: 0,
        };
        let bounds = backend.glyph_raster_bounds(&params)?;
        Ok((bounds, backend.rasterize_glyph(&params, bounds)?.1))
    };
    let before = render(narrow)?;
    descriptor.variations = axes(&[
        ("wght", 900.0),
        ("wdth", 150.0),
        ("slnt", 0.0),
        ("opsz", 14.0),
    ]);
    let wide = backend.font_id(&descriptor)?;
    assert_ne!(wide, narrow);
    assert_ne!(
        backend.advance(narrow, h)?.width,
        backend.advance(wide, h)?.width
    );
    assert_ne!(before, render(wide)?);
    assert_eq!(
        before,
        render(narrow)?,
        "another instance cannot change retained raster output"
    );
    let line = backend.try_layout_line(
        "H",
        px(32.0),
        &[FontRun {
            len: 1,
            font_id: narrow,
        }],
    )?;
    let advance = backend.advance(line.runs[0].font_id, h)?.width * 32.0
        / backend.font_metrics(line.runs[0].font_id).units_per_em as f32;
    assert!((f32::from(line.width) - advance).abs() < 0.02);
    assert_eq!(backend.font_id(&canonical)?, narrow);
    descriptor.variations = axes(&[("wght", 5000.0)]);
    let clamped = backend.font_id(&descriptor)?;
    descriptor.variations = axes(&[("wght", 1000.0)]);
    let maximum = backend.font_id(&descriptor)?;
    assert_eq!(
        backend.face(clamped)?.normalized_coords(),
        backend.face(maximum)?.normalized_coords()
    );
    assert!(backend.font_axes(FontId(usize::MAX)).is_err());
    Ok(())
}

#[test]
fn unsupported_primary_axes_are_preserved_for_variable_fallback() -> Result<()> {
    let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
    let mut descriptor = font("IBM Plex Sans");
    descriptor.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec!["Roboto Flex".into()]));
    descriptor.variations = axes(&[("wght", 800.0), ("slnt", -10.0)]);
    let id = backend.font_id(&descriptor)?;
    // Find a fixture character only the fallback can render.
    let primary = backend.face(id)?;
    let flex = backend.font_id(&font("Roboto Flex"))?;
    let fallback = backend.face(flex)?;
    let ch = (0x20..0x3000)
        .filter_map(char::from_u32)
        .find(|&ch| primary.glyph_for_char(ch).is_none() && fallback.glyph_for_char(ch).is_some())
        .context("missing fallback-only fixture character")?;
    let text = ch.to_string();
    let line = backend.try_layout_line(
        &text,
        px(24.0),
        &[FontRun {
            len: text.len(),
            font_id: id,
        }],
    )?;
    let resolved = backend.face(line.runs[0].font_id)?;
    assert!(
        !resolved.normalized_coords().is_empty(),
        "fallback must receive author axes"
    );
    assert_ne!(resolved.data().data.id(), primary.data().data.id());
    Ok(())
}

#[test]
#[ignore = "CPU baseline diagnostic; run explicitly with --nocapture"]
fn multi_axis_sweep_baseline() -> Result<()> {
    preview_frames::each_case(|case| {
        PreviewWorkload {
            text: case.text,
            size: px(case.size),
            scale: case.scale,
            subpixel: case.subpixel,
        }
        .sweep(case.specimen, case.quantized)
    })
}

#[path = "../../tests/support/preview_frames.rs"]
mod preview_frames;

#[test]
#[ignore = "headless GPUI frame and cache diagnostic; run explicitly with --nocapture"]
fn preview_frame_cache_matrix() -> Result<()> {
    preview_frames::each_case(|case| {
        let backend = Arc::new(ParleyTextSystem::new(fonts(), "IBM Plex Sans")?);
        let app = gpui::HeadlessAppContext::new(backend.clone());
        case.measure(
            app,
            || {
                let descriptors = backend.state.lock().unwrap().descriptors.len();
                let faces = backend.faces.read().unwrap().faces_count_for_tests();
                let (live, ids, sources) = backend.preview_faces.lock().unwrap().counts();
                assert!((1..=64).contains(&live));
                (descriptors, faces, live, ids, sources)
            },
            |counts| *counts,
        )
    })
}

struct PreviewWorkload {
    text: &'static str,
    size: Pixels,
    scale: f32,
    subpixel: bool,
}

impl PreviewWorkload {
    fn sweep(&self, specimen: &str, quantized: bool) -> Result<()> {
        use std::time::Instant;
        let backend = ParleyTextSystem::new(fonts(), "IBM Plex Sans")?;
        let base = font("Roboto Flex");
        let id = backend.font_id(&base)?;
        let gpui::FontQuery::Supported(available) = backend.font_axes(id)? else {
            anyhow::bail!("Roboto Flex must expose the sweep axes")
        };
        let policies = available.into_iter().filter_map(|axis| {
            let interval = match axis.tag.to_string().as_str() {
                "wght" => 400.0,
                "wdth" => 50.0,
                "slnt" => 5.0,
                _ => return None,
            };
            Some((axis, interval))
        });
        let mut preview = crate::VariationPreview::new(base.clone(), policies, 64)?;
        let mut glyph_keys = HashSet::new();
        let mut generated_mask_bytes = 0u64;
        let mut previous = None;
        for cycle in 1..=3 {
            let mut samples = Vec::with_capacity(256);
            for w in 0..8 {
                for d in 0..8 {
                    for s in 0..4 {
                        let start = Instant::now();
                        let author = axes(&[
                            ("wght", 100.0 + w as f32 * 800.0 / 7.0),
                            ("wdth", 50.0 + d as f32 * 100.0 / 7.0),
                            ("slnt", -10.0 + s as f32 * 10.0 / 3.0),
                        ]);
                        let descriptor = if quantized {
                            preview.font(&author)?
                        } else {
                            Font {
                                variations: author,
                                ..base.clone()
                            }
                        };
                        let id = backend.font_id(&descriptor)?;
                        generated_mask_bytes +=
                            self.shape_and_rasterize(&backend, id, &mut glyph_keys)?;
                        samples.push(start.elapsed());
                    }
                }
            }
            let descriptors = backend.state.lock().unwrap().descriptors.len();
            let faces = backend.faces.read().unwrap().faces_count_for_tests();
            let (preview_faces, preview_ids, preview_sources) =
                backend.preview_faces.lock().unwrap().counts();
            let keys = glyph_keys.len();
            let snapshot = (
                descriptors,
                faces,
                preview_faces,
                preview_ids,
                preview_sources,
                keys,
                generated_mask_bytes,
            );
            if let Some(previous) = previous {
                assert_eq!(
                    snapshot, previous,
                    "identical sweeps must plateau after warmup"
                );
            }
            previous = Some(snapshot);
            samples.sort_unstable();
            // Nearest-rank percentiles of one preview update, measured on the calling thread.
            let percentile_us = |percent: usize| {
                samples[(samples.len() * percent).div_ceil(100) - 1].as_secs_f64() * 1e6
            };
            println!(
                "preview specimen={specimen} size={} scale={} subpixel={} quantized={quantized} cycle={cycle} updates={} ordinary_descriptors={descriptors} ordinary_faces={faces} preview_faces={preview_faces} preview_ids={preview_ids} preview_sources={preview_sources} raster_keys={keys} generated_mask_bytes={generated_mask_bytes} cpu_p50_us={:.2} cpu_p95_us={:.2} cpu_p99_us={:.2}",
                f32::from(self.size),
                self.scale,
                self.subpixel,
                samples.len(),
                percentile_us(50),
                percentile_us(95),
                percentile_us(99)
            );
        }
        Ok(())
    }

    fn shape_and_rasterize(
        &self,
        backend: &ParleyTextSystem,
        font_id: FontId,
        keys: &mut HashSet<RenderGlyphParams>,
    ) -> Result<u64> {
        let run = FontRun {
            len: self.text.len(),
            font_id,
        };
        let line = backend.try_layout_line(self.text, self.size, &[run])?;
        let mut bytes = 0;
        // Exercise every horizontal placement when enabled, including the integer origin.
        // Grayscale coverage stays the same mode in both workloads.
        let variants = if self.subpixel {
            gpui::SUBPIXEL_VARIANTS_X
        } else {
            1
        };
        for run in line.runs {
            for glyph in run.glyphs {
                for variant in 0..variants {
                    let params = RenderGlyphParams {
                        font_id: run.font_id,
                        glyph_id: glyph.id,
                        font_size: self.size,
                        scale_factor: self.scale,
                        subpixel_variant: point(variant, 0),
                        is_emoji: glyph.is_emoji,
                        color_glyph: Default::default(),
                        subpixel_rendering: false,
                        dilation: 0,
                    };
                    if keys.insert(params.clone()) {
                        let bounds = backend.glyph_raster_bounds(&params)?;
                        if bounds.size.width.0 > 0 && bounds.size.height.0 > 0 {
                            bytes += backend.rasterize_glyph(&params, bounds)?.1.len() as u64;
                        }
                    }
                }
            }
        }
        Ok(bytes)
    }
}

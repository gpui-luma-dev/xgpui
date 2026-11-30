//! Shared repository fixture for the Parley and native Metal frame diagnostics.

use anyhow::Result;
use gpui::{
    AppContext, Context, Font, FontVariations, HeadlessAppContext, IndentAdjustment, IntoElement,
    LineFragment, Render, Styled, TextRun, Window, canvas, font, point, px, size,
};
use std::{fmt::Debug, time::Instant};

#[derive(Clone, Copy)]
pub struct Case {
    pub specimen: &'static str,
    pub text: &'static str,
    pub size: f32,
    pub scale: f32,
    pub subpixel: bool,
    pub quantized: bool,
}

pub fn each_case(mut run: impl FnMut(Case) -> Result<()>) -> Result<()> {
    let specimens = [
        ("latin", "Hamburgefonts 012345"),
        (
            "paragraph",
            concat!(
                "Sphinx of black quartz, judge my vow! Pack my box with five dozen liquor jugs. ",
                "À Noël, François goûte un café crème. Ελληνικά: Αλφάβητο. ",
                "Кириллица: Съешь ещё этих мягких французских булок. 0123456789",
            ),
        ),
    ];
    for (specimen, text) in specimens {
        for size in [14.0, 28.0, 48.0] {
            for scale in [1.0, 2.0] {
                for subpixel in [false, true] {
                    for quantized in [false, true] {
                        run(Case {
                            specimen,
                            text,
                            size,
                            scale,
                            subpixel,
                            quantized,
                        })?;
                    }
                }
            }
        }
    }
    Ok(())
}

impl Case {
    // Precompute the fixture outside the draw timer. The standalone Parley sweep
    // separately measures the cost of calling VariationPreview on these inputs.
    fn descriptors(self) -> Result<Vec<Font>> {
        let mut descriptors = Vec::with_capacity(256);
        for w in 0..8 {
            for d in 0..8 {
                for s in 0..4 {
                    let axes = [
                        ("wght", 100.0 + w as f32 * 800.0 / 7.0, 100.0, 1000.0, 400.0),
                        ("wdth", 50.0 + d as f32 * 100.0 / 7.0, 25.0, 151.0, 50.0),
                        ("slnt", -10.0 + s as f32 * 10.0 / 3.0, -10.0, 0.0, 5.0),
                    ];
                    let mut descriptor = font("Roboto Flex");
                    descriptor.variations = FontVariations::new(axes.into_iter().map(
                        |(tag, value, min, max, step)| {
                            let value = if self.quantized {
                                (min + ((value - min) / step).round() * step).clamp(min, max)
                            } else {
                                value
                            };
                            (tag.parse().expect("four-byte fixture tag"), value)
                        },
                    ))?
                    .into_preview();
                    descriptors.push(descriptor);
                }
            }
        }
        Ok(descriptors)
    }

    pub fn measure<T: Debug, S: Debug + Eq>(
        self,
        mut app: HeadlessAppContext,
        mut backend_counts: impl FnMut() -> T,
        stable_counts: impl Fn(&T) -> S,
    ) -> Result<()> {
        let descriptors = self.descriptors()?;
        let handle = app.open_window(size(px(800.), px(200.)), |window, cx| {
            window.set_scale_factor(self.scale);
            cx.new(|_| PreviewRow {
                case: self,
                font: None,
            })
        })?;
        let baseline = app.update(|cx| cx.text_system().cache_counts());
        let mut previous = None;
        for cycle in 1..=3 {
            let mut samples = Vec::with_capacity(descriptors.len());
            for descriptor in &descriptors {
                let elapsed = app.update_window(handle.into(), |view, window, cx| {
                    view.downcast::<PreviewRow>().unwrap().update(cx, |row, _| {
                        row.font = Some(descriptor.clone());
                    });
                    let start = Instant::now();
                    window.draw(cx).clear(cx);
                    start.elapsed()
                })?;
                samples.push(elapsed);
            }
            // Read the app's own text system, which is also used by its window.
            let core = app.update(|cx| cx.text_system().cache_counts());
            assert!(core.metrics > 0 && core.raster_bounds > 0 && core.pooled_wrappers > 0);
            assert!(core.descriptors <= baseline.descriptors + 32);
            assert!(core.metrics <= baseline.metrics + 32);
            assert!(core.wrapper_keys <= baseline.wrapper_keys + 32);
            assert!(core.pooled_wrappers <= baseline.pooled_wrappers + 32);
            assert!(core.raster_bounds <= baseline.raster_bounds + 12_288);
            let backend = backend_counts();
            samples.sort_unstable();
            let micros = |percent: usize| {
                samples[(samples.len() * percent).div_ceil(100) - 1].as_secs_f64() * 1e6
            };
            println!(
                "preview_frame specimen={} size={} scale={} subpixel={} quantized={} cycle={cycle} draws={} core={core:?} backend={backend:?} draw_p50_us={:.2} draw_p95_us={:.2} draw_p99_us={:.2}",
                self.specimen,
                self.size,
                self.scale,
                self.subpixel,
                self.quantized,
                samples.len(),
                micros(50),
                micros(95),
                micros(99)
            );
            let counts = (core, stable_counts(&backend));
            if let Some(prior) = &previous {
                assert_eq!(&counts, prior, "repeating a sweep grew the caches");
            }
            previous = Some(counts);
        }
        Ok(())
    }
}

struct PreviewRow {
    case: Case,
    font: Option<Font>,
}

impl Render for PreviewRow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let case = self.case;
        let descriptor = self.font.clone();
        canvas(
            move |_, window, cx| {
                let descriptor = descriptor?;
                let system = cx.text_system();
                let id = system.resolve_font(&descriptor);
                let size = px(case.size);
                let ascent = system.ascent(id, size);
                let line = window.text_system().layout_line(
                    case.text,
                    size,
                    &[TextRun {
                        len: case.text.len(),
                        font: descriptor.clone(),
                        ..Default::default()
                    }],
                    None,
                );
                // Exercise the editor's pooled wrapper as well as the glyph-preview line.
                let mut wrapper = system.line_wrapper(descriptor, size);
                let fragments = [LineFragment::Text { text: case.text }];
                std::hint::black_box(
                    wrapper
                        .wrap_line(&fragments, px(480.), IndentAdjustment::NoIndent)
                        .count(),
                );
                Some((line, ascent))
            },
            move |_, line, window, _| {
                let Some((line, ascent)) = line else { return };
                let variants = if case.subpixel {
                    gpui::SUBPIXEL_VARIANTS_X
                } else {
                    1
                };
                for run in &line.runs {
                    for glyph in &run.glyphs {
                        // Pin each origin to the desired device-pixel phase. Real text
                        // normally visits just one placement per glyph in a frame.
                        let x = (f32::from(glyph.position.x) * case.scale).round();
                        for variant in 0..variants {
                            let phase = f32::from(variant) / f32::from(gpui::SUBPIXEL_VARIANTS_X);
                            let origin =
                                point(px((x + phase) / case.scale), ascent + glyph.position.y);
                            window
                                .paint_glyph(
                                    origin,
                                    run.font_id,
                                    glyph.id,
                                    px(case.size),
                                    gpui::black(),
                                )
                                .expect("preview glyph must paint");
                        }
                    }
                }
            },
        )
        .size_full()
    }
}

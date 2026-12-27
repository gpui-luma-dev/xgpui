//! Native and Parley comparison through the same GPUI application/rendering path.
use xgpui_ext_lab::{LabApp, LabWindowTitle};
mod alignment;
mod axes;
mod bidi;
mod bitmap_strikes;
mod color_glyphs;
mod composition;
#[cfg(test)]
mod editing_tests;
mod inline_badges;
mod inline_chips;
mod inline_icons;
#[cfg(test)]
mod layout_cost;
mod l10n;
#[cfg(test)]
mod l10n_tests;
mod overflow_wrap;
mod paragraph;
#[cfg(test)]
mod rtl_checks;
mod run_styles;
mod samples;
#[cfg(test)]
mod scrolling_table;
mod timings;
mod workload;
// Reuse GPUI's example editor; do not maintain a second editing implementation.
#[allow(dead_code)]
#[path = "../../../../gpui/crates/gpui/examples/input.rs"]
mod input;
use anyhow::{Result, ensure};
use clap::{Parser, ValueEnum};
use gpui::{prelude::*, *};
use std::{borrow::Cow, process::Command, sync::Arc, time::Instant};
use xgpui_parley::ParleyTextSystem;

#[derive(Clone, Copy, Debug, PartialEq, ValueEnum)]
enum Backend {
    Both,
    Native,
    Parley,
}
#[derive(Clone, Copy, Debug, PartialEq, ValueEnum)]
enum Workload {
    Compare,
    Scroll,
    Paragraph,
    /// Compare logical paragraph alignments in both writing directions.
    Alignment,
    /// Language and font size overrides within a paragraph.
    RunStyles,
    /// Breaking an unbreakable word with `overflow-wrap`.
    OverflowWrap,
    /// Passive inline SVGs in flowing text.
    InlineIcons,
    /// Source text displayed as a passive inline badge.
    InlineBadges,
    /// Interactive text badges with pointer and keyboard activation.
    InlineChips,
    /// Compare CPAL palettes and styled COLR foregrounds.
    ColorGlyphs,
    /// Native and enlarged monochrome embedded bitmaps.
    BitmapStrikes,
    /// Right-to-left labels, styled runs and GPUI paragraphs; same code on both backends.
    Bidi,
    /// Localization QA: one screen in several locales, checked after layout (#355).
    L10n,
    /// Two text fields: a click ends an unfinished composition (#621).
    Composition,
}
#[derive(Parser)]
struct Options {
    #[arg(long, value_enum, default_value_t = Backend::Both)]
    backend: Backend,
    #[arg(long, value_enum, default_value_t = Workload::Compare)]
    workload: Workload,
    #[arg(long, default_value_t = 5000)]
    lines: usize,
    /// Start a deterministic scroll/size/weight run; zero leaves manual controls.
    #[arg(long, default_value_t = 0)]
    scroll_frames: usize,
    /// Quit when the scripted run finishes. Both backends run sequentially.
    #[arg(long)]
    exit_after_scroll: bool,
    /// Run CPU diagnostics without opening windows; both backends run sequentially.
    #[arg(long)]
    timings_only: bool,
    #[arg(long, default_value_t = 31)]
    iterations: usize,
    /// Raster diagnostics only; live windows use their actual display scale.
    #[arg(long, default_value_t = 1.0)]
    raster_scale: f32,
}

struct Lab {
    name: String,
    samples: Vec<samples::Sample>,
    timings: Vec<timings::Timing>,
    setup_ms: f64,
    inspection: String,
    live_axes: Option<Entity<axes::AxisLab>>,
    input: Entity<input::TextInput>,
    scroll: Option<Entity<workload::ScrollLab>>,
    paragraph: Option<Entity<paragraph::ParagraphLab>>,
    workload: Workload,
    bidi: Option<Entity<bidi::BidiLab>>,
    l10n: Option<Entity<l10n::L10nLab>>,
    composition: Option<Entity<composition::CompositionLab>>,
}
impl Render for Lab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.workload == Workload::BitmapStrikes {
            return bitmap_strikes::demo(window.scale_factor());
        }
        if self.workload == Workload::ColorGlyphs {
            return color_glyphs::demo(window, cx);
        }
        if self.workload == Workload::InlineChips {
            return inline_chips::demo(window, cx);
        }
        if self.workload == Workload::InlineBadges {
            return inline_badges::demo();
        }
        if self.workload == Workload::InlineIcons {
            return inline_icons::demo();
        }
        if self.workload == Workload::OverflowWrap {
            return overflow_wrap::demo();
        }
        if self.workload == Workload::RunStyles {
            return run_styles::demo();
        }
        if self.workload == Workload::Alignment {
            return alignment::demo();
        }
        if let Some(bidi) = &self.bidi {
            return div().id("bidi-lab-root").size_full().child(bidi.clone());
        }
        if let Some(l10n) = &self.l10n {
            return div().id("l10n-lab-root").size_full().child(l10n.clone());
        }
        if let Some(composition) = &self.composition {
            return div()
                .id("composition-lab-root")
                .size_full()
                .child(composition.clone());
        }
        if let Some(paragraph) = &self.paragraph {
            return div()
                .id("paragraph-lab-root")
                .size_full()
                .child(paragraph.clone());
        }
        if let Some(scroll) = &self.scroll {
            return div()
                .id("scroll-lab-root")
                .size_full()
                .child(scroll.clone());
        }
        let mut root = div()
            .id("text-lab")
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(0x111827))
            .text_color(rgb(0xeff4fc))
            .font_family("IBM Plex Sans")
            .text_size(px(13.0))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(24.0))
                    .child(format!("{} text", self.name)),
            )
            .children(self.live_axes.iter().cloned())
            .child(format!(
                "Setup {:.2} ms | CPU timings in us, 28px",
                self.setup_ms
            ))
            .child(self.inspection.clone())
            .child("Cold (first per sample) / warm median. Shared state across rows.")
            .child("Warm layout = GPUI cache hit; raster = direct mask rebuild.")
            .child("Raster diagnostic scale is printed in the terminal. No GPU timing.")
            .child(div().flex_none().flex().flex_col().gap_1()
                .child("Edit: click/drag, Shift+arrows, select all, copy/paste; try IME composition.")
                .child(self.input.clone()));
        for (sample, t) in self.samples.iter().zip(&self.timings) {
            root = root.child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(0x1f2937))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(sample.label.clone())
                    .child(
                        div()
                            .text_size(px(28.0))
                            .whitespace_nowrap()
                            .child(StyledText::new(sample.text.clone()).with_runs(sample.runs())),
                    )
                    .child(format!(
                        "Layout {:.1} / {:.2} us | Raster {:.1} / {:.1} us",
                        t.layout_first, t.layout_warm, t.raster_first, t.raster_warm
                    ))
                    .child(format!(
                        "Width {:.2}px | {} resolved face(s) | {} unique glyphs",
                        t.width, t.faces, t.glyphs
                    )),
            );
        }
        root
    }
}

fn main() -> Result<()> {
    let mut options = Options::parse();
    if matches!(
        options.workload,
        Workload::Paragraph
            | Workload::Alignment
            | Workload::RunStyles
            | Workload::OverflowWrap
            | Workload::InlineIcons
            | Workload::InlineBadges
            | Workload::InlineChips
            | Workload::ColorGlyphs
            | Workload::BitmapStrikes
    ) {
        ensure!(
            options.backend != Backend::Native,
            "this view drives Parley's extension APIs (typeset, explicit options); use --backend parley, or --workload bidi for GPUI paragraphs on native"
        );
        options.backend = Backend::Parley; // Both defaults to the available paragraph provider.
    }
    ensure!(
        (1..=1000).contains(&options.iterations),
        "iterations must be 1..=1000"
    );
    ensure!(
        options.raster_scale.is_finite()
            && options.raster_scale > 0.0
            && options.raster_scale <= 4.0,
        "raster scale must be in (0,4]"
    );
    ensure!(
        (100..=100_000).contains(&options.lines),
        "lines must be 100..=100000"
    );
    ensure!(
        options.scroll_frames == 0 || (4..=100_000).contains(&options.scroll_frames),
        "scroll frames must be zero or 4..=100000"
    );
    ensure!(
        !options.exit_after_scroll
            || (options.workload == Workload::Scroll
                && options.scroll_frames > 0
                && !options.timings_only),
        "exit-after-scroll needs --workload scroll --scroll-frames N and a window"
    );
    if options.backend == Backend::Both {
        return launch_pair(&options);
    }
    let start = Instant::now();
    let platform = gpui_platform::current_platform(options.timings_only);
    // The paragraph lab calls the Parley extension directly, so keep its typed handle.
    let mut parley_backend = None;
    let backend: Arc<dyn PlatformTextSystem> = match options.backend {
        Backend::Native => platform.text_system(),
        Backend::Parley => {
            let mut fonts = parley::FontContext::new();
            for data in [samples::INTER, samples::PLEX, samples::FLEX] {
                fonts
                    .collection
                    .register_fonts(parley::fontique::Blob::new(Arc::new(data.to_vec())), None);
            }
            // Color emoji come from the platform's emoji font when it is installed;
            // xgpui-parley adds registered emoji families as automatic fallbacks.
            if let Some(emoji) = system_emoji_font() {
                fonts
                    .collection
                    .register_fonts(parley::fontique::Blob::new(Arc::new(emoji)), None);
            }
            if matches!(
                options.workload,
                Workload::Paragraph
                    | Workload::Alignment
                    | Workload::RunStyles
                    | Workload::OverflowWrap
                    | Workload::InlineIcons
                    | Workload::InlineBadges
                    | Workload::InlineChips
                    | Workload::Bidi
                    | Workload::L10n
            ) {
                for data in paragraph::FONTS {
                    fonts
                        .collection
                        .register_fonts(parley::fontique::Blob::new(Arc::new(data.to_vec())), None);
                }
            }
            let demo_font = match options.workload {
                Workload::ColorGlyphs => Some(color_glyphs::FONT),
                Workload::BitmapStrikes => Some(bitmap_strikes::FONT),
                _ => None,
            };
            if let Some(font) = demo_font {
                fonts.collection.register_fonts(
                    parley::fontique::Blob::new(Arc::new(font.to_vec())),
                    None,
                );
            }
            let parley = Arc::new(ParleyTextSystem::new(fonts, "IBM Plex Sans")?);
            parley_backend = Some(parley.clone());
            parley
        }
        Backend::Both => unreachable!(),
    };
    let app = Application::with_platform_and_text_system(platform, backend.clone());
    if options.backend == Backend::Native {
        app.text_system().add_fonts(vec![
            Cow::Borrowed(samples::INTER),
            Cow::Borrowed(samples::PLEX),
            Cow::Borrowed(samples::FLEX),
        ])?;
        if matches!(options.workload, Workload::Bidi | Workload::L10n) {
            app.text_system().add_fonts(
                paragraph::FONTS
                    .iter()
                    .map(|data| Cow::Borrowed(*data))
                    .collect(),
            )?;
        }
    }
    let setup_ms = start.elapsed().as_secs_f64() * 1000.0;
    let paragraph_timings = if options.workload == Workload::Paragraph {
        println!(
            "Parley paragraphs: {} / {} | release={} | setup={setup_ms:.2}ms",
            std::env::consts::OS,
            std::env::consts::ARCH,
            !cfg!(debug_assertions)
        );
        let parley = parley_backend
            .clone()
            .ok_or_else(|| anyhow::anyhow!("paragraph mode requires the Parley backend"))?;
        Some((paragraph::measure(app.text_system(), options.iterations)?, parley))
    } else {
        None
    };
    let mut samples = samples::samples()?;
    let capabilities = backend.font_capabilities();
    if capabilities.static_variations {
        samples.extend(samples::axis_samples()?);
    }
    let inspection = if capabilities.axis_introspection || capabilities.feature_introspection {
        let id = backend.font_id(&font("Roboto Flex"))?;
        let axes = match backend.font_axes(id)? {
            FontQuery::Supported(axes) => axes
                .into_iter()
                .map(|axis| {
                    format!(
                        "{} [{}, {}] default {}",
                        axis.tag, axis.min_value, axis.max_value, axis.default_value
                    )
                })
                .collect::<Vec<_>>()
                .join("; "),
            FontQuery::Unsupported => "unsupported".into(),
        };
        let features = match backend.opentype_features(id)? {
            FontQuery::Supported(features) => features
                .into_iter()
                .map(|feature| feature.tag.to_string())
                .collect::<Vec<_>>()
                .join(", "),
            FontQuery::Unsupported => "unsupported".into(),
        };
        format!(
            "Roboto Flex axes: {axes} | GSUB/GPOS tags (applicability varies): {features} | Explicit axis editing: {}",
            if capabilities.static_variations {
                "supported"
            } else {
                "unavailable; static samples disabled"
            }
        )
    } else {
        "Font inspection and explicit axes unavailable on this backend; static axis samples disabled.".into()
    };
    let live_axes = if options.workload == Workload::Compare && !options.timings_only {
        axes::Controls::for_backend(&*backend)?
    } else {
        None
    };
    println!("{inspection}");
    let name = format!("{:?}", options.backend);
    let lines = if options.workload == Workload::Scroll {
        workload::corpus(options.lines)
    } else {
        Vec::new()
    };
    if options.workload == Workload::Scroll && options.timings_only {
        println!(
            "{name}: {} / {} | release={} | setup={setup_ms:.2}ms",
            std::env::consts::OS,
            std::env::consts::ARCH,
            !cfg!(debug_assertions)
        );
        print!(
            "{}",
            workload::measure(app.text_system(), &lines, &samples[2].font)?
        );
        return Ok(());
    }
    let timings = if options.workload == Workload::Compare {
        timings::measure(
            app.text_system(),
            &*backend,
            &samples,
            options.iterations,
            options.raster_scale,
        )?
    } else {
        Vec::new()
    };
    let mut report = format!(
        "\n{name}: {} / {} | release={} | setup={setup_ms:.2}ms\n28px @ {}x, {} warm iterations (median). First per row, shared backend state.\nLayout: GPUI cache hits. Raster: direct CPU rebuild, no atlas cache. Not frame/GPU timings.\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        !cfg!(debug_assertions),
        options.raster_scale,
        options.iterations
    );
    for (sample, t) in samples.iter().zip(&timings) {
        report.push_str(&format!("{:44} layout {:8.1}/{:6.2}us raster {:8.1}/{:8.1}us width {:7.2}px faces {} glyphs {}\n",
            sample.label, t.layout_first, t.layout_warm, t.raster_first, t.raster_warm, t.width, t.faces, t.glyphs));
    }
    if options.workload == Workload::Compare {
        print!("{report}");
    } else if options.workload == Workload::Scroll {
        println!(
            "{name} scroll: {} lines, release={}, setup={setup_ms:.2}ms; UI profiling, no corpus pre-shaping",
            lines.len(),
            !cfg!(debug_assertions)
        );
    }
    if options.timings_only {
        return Ok(());
    }
    app.run(move |cx| {
        let standalone_demo = matches!(
            options.workload,
            Workload::Alignment
                | Workload::RunStyles
                | Workload::OverflowWrap
                | Workload::InlineIcons
                | Workload::InlineBadges
                | Workload::InlineChips
                | Workload::ColorGlyphs
                | Workload::BitmapStrikes
        );
        if options.workload == Workload::OverflowWrap {
            // Plain div text reaches Parley only through the layout provider.
            xgpui_parley::install_text_layout(
                parley_backend.clone().expect("overflow-wrap uses Parley"),
                cx,
            );
        } else if standalone_demo {
            xgpui_parley::typeset::install(
                parley_backend.clone().expect("paragraph demos use Parley"),
                cx,
            );
        }
        input::bind_keys(cx);
        if options.workload == Workload::Composition {
            xgpui_ext_lab::bind_focus_keys(cx);
        }
        // Wayland does not expose a primary display; use an available output.
        let display = cx
            .primary_display()
            .or_else(|| cx.displays().into_iter().next())
            .expect("no display available")
            .bounds();
        // The localization grid fits two panels side by side.
        let wide = options.workload == Workload::L10n;
        let width =
            (display.size.width / 2.0 - px(24.0)).min(if wide { px(660.0) } else { px(640.0) });
        let height = px(1200.0);
        let x = display.origin.x
            + px(16.0)
            + if options.backend == Backend::Parley {
                width + px(16.0)
            } else {
                px(0.0)
            };
        cx.open_lab_window(
            WindowOptions {
                inactive_frame_interval: if options.workload == Workload::Scroll {
                    None
                } else {
                    WindowOptions::default().inactive_frame_interval
                },
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(x, display.origin.y + px(45.0)),
                    size(width, height),
                ))),
                ..Default::default()
            },
            |window, cx| {
                if options.workload == Workload::InlineIcons {
                    window.set_lab_title("Text Lab - Inline icons");
                } else if options.workload == Workload::InlineBadges {
                    window.set_lab_title("Text Lab - Inline badges");
                } else if options.workload == Workload::InlineChips {
                    window.set_lab_title("Text Lab - Inline chips");
                } else if options.workload == Workload::ColorGlyphs {
                    window.set_lab_title("Text Lab - Color glyphs");
                } else if options.workload == Workload::BitmapStrikes {
                    window.set_lab_title("Text Lab - Bitmap strikes");
                } else if options.workload == Workload::Composition {
                    window.set_lab_title("Text Lab - Composition");
                } else {
                    window.set_lab_title(&format!("Text Lab - {name}"));
                }
                let input = cx.new(|cx| input::TextInput::new("office café e\u{301} Ångström", cx));
                let paragraph = paragraph_timings
                    .map(|(timings, parley)| {
                        cx.new(|cx| paragraph::ParagraphLab::new(timings, parley, cx))
                    });
                if let Some(paragraph) = &paragraph {
                    window.focus(&paragraph.focus_handle(cx), cx);
                }
                let bidi = (options.workload == Workload::Bidi).then(|| {
                    cx.new(|cx| bidi::BidiLab::new(name.clone(), parley_backend.clone(), cx))
                });
                if let Some(bidi) = &bidi {
                    window.focus(&bidi.focus_handle(cx), cx);
                }
                let l10n = (options.workload == Workload::L10n).then(|| {
                    cx.new(|cx| l10n::L10nLab::new(name.clone(), parley_backend.clone(), cx))
                });
                let composition = (options.workload == Workload::Composition)
                    .then(|| cx.new(|cx| composition::CompositionLab::new(window, cx)));
                let scroll = if options.workload == Workload::Scroll {
                    Some(cx.new(|_| {
                        workload::ScrollLab::new(
                            name.clone(),
                            lines,
                            samples[2].font.clone(),
                            options.scroll_frames,
                            options.exit_after_scroll,
                        )
                    }))
                } else {
                    if !standalone_demo
                        && paragraph.is_none()
                        && bidi.is_none()
                        && l10n.is_none()
                        && composition.is_none()
                    {
                        window.focus(&input.focus_handle(cx), cx);
                    }
                    None
                };
                let live_axes = live_axes
                    .map(|controls| cx.new(|cx| axes::AxisLab::new(name.clone(), controls, cx)));
                cx.new(|_| Lab {
                    input,
                    scroll,
                    paragraph,
                    workload: options.workload,
                    bidi,
                    l10n,
                    composition,
                    name,
                    samples,
                    timings,
                    setup_ms,
                    inspection,
                    live_axes,
                })
            },
        )
        .expect("open text lab window");
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
    Ok(())
}

fn launch_pair(options: &Options) -> Result<()> {
    let executable = std::env::current_exe()?;
    let command = |backend: &str| {
        let mut cmd = Command::new(&executable);
        cmd.args([
            "--backend",
            backend,
            "--iterations",
            &options.iterations.to_string(),
            "--raster-scale",
            &options.raster_scale.to_string(),
            "--workload",
            match options.workload {
                Workload::Compare => "compare",
                Workload::Scroll => "scroll",
                Workload::Paragraph => "paragraph",
                Workload::Alignment => "alignment",
                Workload::RunStyles => "run-styles",
                Workload::OverflowWrap => "overflow-wrap",
                Workload::InlineIcons => "inline-icons",
                Workload::InlineBadges => "inline-badges",
                Workload::InlineChips => "inline-chips",
                Workload::ColorGlyphs => "color-glyphs",
                Workload::BitmapStrikes => "bitmap-strikes",
                Workload::Bidi => "bidi",
                Workload::L10n => "l10n",
                Workload::Composition => "composition",
            },
            "--lines",
            &options.lines.to_string(),
            "--scroll-frames",
            &options.scroll_frames.to_string(),
        ]);
        if options.exit_after_scroll {
            cmd.arg("--exit-after-scroll");
        }
        if options.timings_only {
            cmd.arg("--timings-only");
        }
        cmd
    };
    if options.timings_only || options.exit_after_scroll {
        for backend in ["native", "parley"] {
            ensure!(
                command(backend).status()?.success(),
                "{backend} diagnostics failed"
            );
        }
    } else {
        let mut native = command("native").spawn()?;
        let mut parley = match command("parley").spawn() {
            Ok(child) => child,
            Err(error) => {
                native.kill().ok();
                native.wait().ok();
                return Err(error.into());
            }
        };
        let first = native.wait()?;
        if !first.success() {
            parley.kill().ok();
        }
        let second = parley.wait()?;
        ensure!(first.success() && second.success(), "text lab child failed");
    }
    Ok(())
}

/// The platform color emoji font, if installed: sbix on macOS, COLR on Windows,
/// CBDT on most Linux distributions.
fn system_emoji_font() -> Option<Vec<u8>> {
    [
        "/System/Library/Fonts/Apple Color Emoji.ttc",
        r"C:\Windows\Fonts\seguiemj.ttf",
        "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
        "/usr/share/fonts/noto/NotoColorEmoji.ttf",
        "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
    ]
    .into_iter()
    .find_map(|path| std::fs::read(path).ok())
}

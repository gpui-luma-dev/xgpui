//! Regression checks for flat and paragraph RTL layout in the bidi lab.
use super::{bidi, paragraph, samples};
use gpui::{
    FontRun, ParagraphPosition, PlatformTextSystem, StyledText, TestAppContext, TestDispatcher,
    TextAffinity, VisualTestContext, div, point, prelude::*, px, size,
};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};
use xgpui_parley::ParleyTextSystem;

const FAMILY: &str = "Noto Sans Hebrew";

fn parley() -> Arc<ParleyTextSystem> {
    let mut fonts = parley::FontContext::new();
    for data in std::iter::once(samples::PLEX).chain(paragraph::FONTS) {
        fonts
            .collection
            .register_fonts(parley::fontique::Blob::new(Arc::new(data.to_vec())), None);
    }
    Arc::new(ParleyTextSystem::new(fonts, "IBM Plex Sans").unwrap())
}

#[cfg(target_os = "macos")]
fn native() -> Arc<dyn PlatformTextSystem> {
    let backend: Arc<dyn PlatformTextSystem> = Arc::new(gpui_apple::AppleTextSystem::new());
    backend
        .add_fonts(
            std::iter::once(samples::PLEX)
                .chain(paragraph::FONTS)
                .map(std::borrow::Cow::Borrowed)
                .collect(),
        )
        .unwrap();
    backend
}

#[test]
fn reverse_drag_copies_resized_mixed_size_label() {
    struct Demo;
    impl gpui::Render for Demo {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            super::run_styles::demo()
        }
    }
    let engine = parley();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, engine.clone());
    cx.update(|cx| xgpui_parley::typeset::install(engine, cx));
    let (_, visual) = cx.add_window_view(|_, _| Demo);
    visual.simulate_resize(size(px(580.), px(900.)));
    let wide = visual.debug_bounds("departure-text").unwrap();
    visual.simulate_resize(size(px(240.), px(900.)));
    let narrow = visual.debug_bounds("departure-text").unwrap();
    assert!(narrow.size.height > wide.size.height);
    let from = narrow.bottom_right() - point(px(1.), px(2.));
    let to = narrow.origin + point(px(0.1), px(2.));
    let left = gpui::MouseButton::Left;
    visual.simulate_mouse_down(from, left, Default::default());
    visual.simulate_mouse_move(to, left, Default::default());
    visual.simulate_mouse_up(to, left, Default::default());
    visual.simulate_keystrokes("secondary-c");
    let copied = visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(
        copied.as_deref(),
        Some("Platform 12 departs in 8 minutes.\nCheck the departure board for updates.")
    );
}

#[test]
fn bitmap_demo_selects_the_enlarged_text() {
    struct Demo;
    impl gpui::Render for Demo {
        fn render(
            &mut self,
            window: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            super::bitmap_strikes::demo(window.scale_factor())
        }
    }
    let engine = parley();
    engine
        .add_fonts(vec![std::borrow::Cow::Borrowed(
            super::bitmap_strikes::FONT,
        )])
        .unwrap();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, engine.clone());
    cx.update(|cx| xgpui_parley::typeset::install(engine, cx));
    let (_, visual) = cx.add_window_view(|_, _| Demo);
    visual.simulate_resize(size(px(640.), px(700.)));
    let bounds = visual.debug_bounds("enlarged-bitmap").unwrap();
    let start = bounds.origin + point(px(0.1), px(2.));
    let end = bounds.bottom_right() - point(px(1.), px(2.));
    let left = gpui::MouseButton::Left;
    visual.simulate_mouse_down(start, left, Default::default());
    visual.simulate_mouse_move(end, left, Default::default());
    visual.simulate_mouse_up(end, left, Default::default());
    visual.simulate_keystrokes("secondary-c");
    let copied = visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("Agjpq 0123"));
}

#[test]
fn color_glyph_demo_switches_palettes_and_returns_to_default() {
    struct Demo;
    impl gpui::Render for Demo {
        fn render(
            &mut self,
            window: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            super::color_glyphs::demo(window, cx)
        }
    }
    let engine = parley();
    engine
        .add_fonts(vec![std::borrow::Cow::Borrowed(super::color_glyphs::FONT)])
        .unwrap();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, engine.clone());
    cx.update(|cx| xgpui_parley::typeset::install(engine, cx));
    let (_, visual) = cx.add_window_view(|_, _| Demo);
    visual.simulate_resize(size(px(640.), px(700.)));
    assert!(visual.debug_bounds("selected-palette-0").is_some());
    for (label, selected) in [
        ("Cool", "selected-palette-1"),
        ("Warm", "selected-palette-2"),
        ("Default", "selected-palette-0"),
    ] {
        let button = visual.debug_bounds(label).unwrap();
        visual.simulate_click(button.center(), Default::default());
        assert!(visual.debug_bounds(selected).is_some(), "{label}");
    }
}

#[test]
fn inline_chip_demo_tabs_activates_and_preserves_the_count_on_drag() {
    struct Demo;
    impl gpui::Render for Demo {
        fn render(
            &mut self,
            window: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            super::inline_chips::demo(window, cx)
        }
    }
    let engine = parley();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, engine.clone());
    cx.update(|cx| xgpui_parley::typeset::install(engine, cx));
    let (_, visual) = cx.add_window_view(|_, _| Demo);
    visual.simulate_resize(size(px(640.), px(700.)));
    let chip = visual.debug_bounds("public-beta").unwrap();
    assert!(visual.debug_bounds("chip-activations-0").is_some());
    visual.simulate_keystrokes("tab");
    let keystroke = visual
        .update(|_, cx| gpui::Keystroke::parse_with_os("space", cx.platform_info().os).unwrap());
    visual.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    visual.simulate_event(gpui::KeyUpEvent { keystroke });
    assert!(visual.debug_bounds("chip-activations-1").is_some());
    let left = gpui::MouseButton::Left;
    let from = point(chip.left() + px(1.), chip.center().y);
    let to = point(chip.right() - px(1.), chip.center().y);
    visual.simulate_mouse_down(to, left, Default::default());
    visual.simulate_mouse_move(from, left, Default::default());
    visual.simulate_mouse_up(from, left, Default::default());
    visual.simulate_keystrokes("secondary-c");
    let copied = visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("Public Beta"));
    assert!(visual.debug_bounds("chip-activations-1").is_some());
}

#[test]
fn inline_badge_demo_copies_the_same_text_in_both_columns() {
    struct Demo;
    impl gpui::Render for Demo {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            super::inline_badges::demo()
        }
    }
    let engine = parley();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, engine.clone());
    cx.update(|cx| xgpui_parley::typeset::install(engine, cx));
    let (_, visual) = cx.add_window_view(|_, _| Demo);
    visual.simulate_resize(size(px(640.), px(700.)));
    let wide = visual.debug_bounds("wide-badge").unwrap();
    let narrow = visual.debug_bounds("wrapped-badge").unwrap();
    assert!(narrow.size.height > wide.size.height);
    for bounds in [wide, narrow] {
        visual
            .update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new())));
        let end = bounds.bottom_right() - point(px(1.), px(2.));
        let start = bounds.origin + point(px(0.1), px(2.));
        let left = gpui::MouseButton::Left;
        visual.simulate_mouse_down(end, left, Default::default());
        visual.simulate_mouse_move(start, left, Default::default());
        visual.simulate_mouse_up(start, left, Default::default());
        visual.simulate_keystrokes("secondary-c");
        let copied = visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(
            copied.as_deref(),
            Some("Release דוח Public Beta is available.")
        );
    }
}

#[test]
fn alignment_demo_reflows_both_columns_on_resize() {
    struct Demo;
    impl gpui::Render for Demo {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            super::alignment::demo()
        }
    }
    let engine = parley();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, engine.clone());
    cx.update(|cx| xgpui_parley::typeset::install(engine, cx));
    let (_, visual) = cx.add_window_view(|_, _| Demo);
    let mut heights = Vec::new();
    for width in [580., 330.] {
        visual.simulate_resize(size(px(width), px(1600.)));
        for (left, right) in [
            ("Start-English", "Start-Hebrew"),
            ("Center-English", "Center-Hebrew"),
            ("End-English", "End-Hebrew"),
            ("Justify-English", "Justify-Hebrew"),
        ] {
            let english = visual.debug_bounds(left).unwrap();
            let hebrew = visual.debug_bounds(right).unwrap();
            assert_eq!(english.size, hebrew.size);
            assert!(english.right() < hebrew.left() && hebrew.right() <= px(width));
        }
        heights.push(visual.debug_bounds("Justify-English").unwrap().size.height);
    }
    assert!(
        heights[1] > heights[0],
        "narrower samples should wrap: {heights:?}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn native_flat_hebrew_label_hit_testing() {
    let text = "\u{05e9}\u{05dc}\u{05d5}\u{05dd}";
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, native());
    let window = cx.add_empty_window();
    let styled = StyledText::new(text);
    let layout = styled.layout().clone();
    let element = Mutex::new(Some(styled));
    window.draw(point(px(0.), px(0.)), size(px(300.), px(50.)), |_, _| {
        div()
            .font_family(FAMILY)
            .text_size(px(20.))
            .child(element.lock().unwrap().take().unwrap())
    });
    let start = layout.position_for_index(0).unwrap();
    let end = layout.position_for_index(text.len()).unwrap();
    assert!(start.x > end.x);
    let line = layout.line_layout_for_index(0).unwrap();
    let origin = layout.bounds().origin;
    assert_eq!(
        line.unwrapped_layout
            .closest_index_for_x(start.x - origin.x),
        0
    );
    assert_eq!(
        line.unwrapped_layout.closest_index_for_x(end.x - origin.x),
        text.len()
    );
    assert_eq!(
        layout.index_for_position(point(start.x - px(1.), start.y)),
        Ok(0)
    );
}

/// Verify that flat and paragraph rows follow the original text order.
fn wrap_order_checks(backend: Arc<dyn PlatformTextSystem>) {
    let text = bidi::WRAPPED;
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, backend);
    let window = cx.add_empty_window();
    let styled = StyledText::new(text);
    let layout = styled.layout().clone();
    let element = Mutex::new(Some(styled));
    window.draw(point(px(0.), px(0.)), size(px(600.), px(600.)), |_, _| {
        div()
            .w(bidi::WRAP_WIDTH)
            .font_family(FAMILY)
            .text_size(px(15.))
            .child(element.lock().unwrap().take().unwrap())
    });

    // Plain text: byte offsets of the soft-wrap boundaries, in line order.
    let lines = layout.line_layouts();
    assert_eq!(lines.len(), 1, "one hard line");
    let line = &lines[0];
    let boundaries: Vec<usize> = line.soft_wrap_offsets().collect();
    assert!(
        boundaries.len() >= 2,
        "the sample must wrap to at least three lines: {boundaries:?}"
    );
    assert!(
        boundaries.windows(2).all(|pair| pair[0] < pair[1]),
        "plain rows follow logical order: {boundaries:?}"
    );
    for (row, index) in std::iter::once(0)
        .chain(boundaries.iter().copied())
        .enumerate()
    {
        let caret = layout.position_for_index(index).unwrap();
        assert_eq!(
            (caret.y - layout.bounds().origin.y) / layout.line_height(),
            row as f32
        );
    }
    let wrapped = layout.wrapped_text();
    assert_eq!(wrapped.lines().count(), boundaries.len() + 1, "{wrapped:?}");
    assert_eq!(wrapped.replace('\n', ""), text);
    assert!(wrapped.starts_with(text.split(' ').next().unwrap()));

    // Paragraph API: logical order, first character at the top right.
    window.update(|window, _| {
        let system = window.text_system();
        let runs = [FontRun {
            len: text.len(),
            font_id: system.resolve_font(&gpui::font(FAMILY)),
        }];
        let paragraph = system
            .layout_paragraph(text.into(), px(15.), &runs, bidi::WRAP_WIDTH)
            .unwrap();
        let caret = |byte_index| {
            paragraph
                .caret_bounds(ParagraphPosition {
                    byte_index,
                    affinity: TextAffinity::Downstream,
                })
                .unwrap()
                .origin
        };
        let first = caret(0);
        assert_eq!(first.y, px(0.), "paragraph starts on the first line");
        assert!(
            first.x > bidi::WRAP_WIDTH / 2.,
            "and at the right edge: {first:?}"
        );
        let words: Vec<_> = std::iter::once(0)
            .chain(text.match_indices(' ').map(|(ix, _)| ix + 1))
            .map(|ix| caret(ix).y)
            .collect();
        assert!(
            words.windows(2).all(|pair| pair[0] <= pair[1]),
            "paragraph lines follow logical order: {words:?}"
        );
        assert!(words.last().unwrap() > &px(0.), "paragraph wraps");
    });
}

#[test]
fn plain_text_wraps_rtl_in_logical_order_parley() {
    wrap_order_checks(parley());
}

#[cfg(target_os = "macos")]
#[test]
fn plain_text_wraps_rtl_in_logical_order_native() {
    wrap_order_checks(native());
}

/// Draws `text` as plain GPUI text in the section 5 width and returns its layout.
fn plain_layout(visual: &mut VisualTestContext, text: &'static str) -> gpui::TextLayout {
    let element = StyledText::new(text);
    let layout = element.layout().clone();
    let element = Mutex::new(Some(element));
    visual.draw(point(px(0.), px(0.)), size(px(600.), px(600.)), |_, _| {
        div().flex().items_start().child(
            div()
                .w(bidi::WRAP_WIDTH)
                .font_family(FAMILY)
                .text_size(px(15.))
                .child(element.lock().unwrap().take().unwrap()),
        )
    });
    layout
}

/// With the Parley engine laying out plain text, the first words start the
/// first line at the right edge and lines follow logical order.
#[test]
fn install_text_layout_wraps_plain_rtl_in_logical_order() {
    let text = bidi::WRAPPED;
    let parley = parley();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, parley.clone());
    cx.update(|cx| xgpui_parley::install_text_layout(parley, cx));
    let visual = cx.add_empty_window();
    let layout = plain_layout(visual, text);
    let bounds = layout.bounds();
    assert!(layout.line_layouts().is_empty(), "laid out by the provider");
    let first = layout.position_for_index(0).unwrap();
    assert_eq!(first.y, bounds.top(), "first words on the first line");
    assert!(first.x > bounds.center().x, "at the right edge: {first:?}");
    let tops: Vec<_> = std::iter::once(0)
        .chain(text.match_indices(' ').map(|(ix, _)| ix + 1))
        .map(|ix| layout.position_for_index(ix).unwrap().y)
        .collect();
    assert!(tops.windows(2).all(|pair| pair[0] <= pair[1]), "{tops:?}");
    assert!(tops.last().unwrap() > &bounds.top(), "wraps");
    let first_word = text.split(' ').next().unwrap();
    assert!(layout.wrapped_text().starts_with(first_word));
}

/// How `typeset()` covers one public `StyledText` method or text style field.
enum Coverage {
    /// `typeset()` supports it; the text says how.
    Typeset(&'static str),
    /// A known gap: apps that need it use plain GPUI text or the paragraph API.
    Gap(&'static str),
}
use Coverage::{Gap, Typeset};

const STYLED_TEXT: &[(&str, Coverage)] = &[
    ("new", Typeset("typeset(text)")),
    (
        "layout",
        Gap("no index/pixel mapping; use the paragraph API for hit testing and carets"),
    ),
    (
        "with_default_highlights",
        Typeset("with_runs, built from the style and highlights"),
    ),
    ("with_highlights", Typeset("with_highlights")),
    (
        "with_font_family_overrides",
        Gap("not supported; use with_runs with per-run fonts"),
    ),
    ("with_runs", Typeset("with_runs")),
];

const TEXT_STYLE: &[(&str, Coverage)] = &[
    ("color", Typeset("inherited")),
    (
        "font_palette",
        Typeset("inherited when painting color glyphs"),
    ),
    ("font_family", Typeset("inherited, resolved per run")),
    (
        "font_features",
        Typeset("inherited, part of the resolved font"),
    ),
    (
        "font_variations",
        Typeset("inherited, part of the resolved font"),
    ),
    (
        "font_fallbacks",
        Typeset("inherited, part of the resolved font"),
    ),
    ("font_size", Typeset("inherited")),
    ("line_height", Typeset("inherited")),
    ("font_weight", Typeset("inherited")),
    ("font_style", Typeset("inherited")),
    ("background_color", Typeset("inherited")),
    ("underline", Typeset("inherited")),
    ("strikethrough", Typeset("inherited")),
    ("white_space", Typeset("inherited")),
    ("overflow_wrap", Typeset("inherited")),
    ("text_overflow", Typeset("inherited")),
    (
        "text_align",
        Typeset("inherited, left/right read as start/end"),
    ),
    ("line_clamp", Typeset("inherited")),
];

const HIGHLIGHT_STYLE: &[(&str, Coverage)] = &[
    ("color", Typeset("with_highlights")),
    ("font_weight", Typeset("with_highlights")),
    ("font_style", Typeset("with_highlights")),
    ("background_color", Typeset("with_highlights")),
    ("underline", Typeset("with_highlights")),
    ("strikethrough", Typeset("with_highlights")),
    ("fade_out", Typeset("with_highlights")),
];

/// Lines inside the brace block that starts at `header`, at depth 1.
fn block_lines<'a>(source: &'a str, header: &str) -> Vec<&'a str> {
    let start = source
        .find(header)
        .unwrap_or_else(|| panic!("`{header}` not found; update rtl_checks"));
    let mut depth = 0i32;
    let mut lines = Vec::new();
    for line in source[start..].lines() {
        if depth == 1 {
            lines.push(line);
        }
        depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
        if depth <= 0 && !lines.is_empty() {
            break;
        }
    }
    lines
}

fn public_names(source: &str, header: &str, prefix: &str) -> BTreeSet<String> {
    block_lines(source, header)
        .into_iter()
        .filter_map(|line| line.trim_start().strip_prefix(prefix))
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect()
        })
        .collect()
}

fn check_table(what: &str, found: BTreeSet<String>, table: &[(&str, Coverage)]) -> Vec<String> {
    let listed: BTreeSet<String> = table.iter().map(|(name, _)| name.to_string()).collect();
    let mut problems = Vec::new();
    for name in found.difference(&listed) {
        problems.push(format!("{what}: new `{name}`; does typeset() need it?"));
    }
    for name in listed.difference(&found) {
        problems.push(format!("{what}: `{name}` is gone; update the table"));
    }
    problems
}

/// Upstream changes to `StyledText`'s builder methods or to the text style
/// types fail this test, so `typeset()` can't fall behind unnoticed. Known gaps
/// are listed with `Gap` and printed.
#[test]
fn typeset_covers_styled_text_api() {
    let text = include_str!("../../../../gpui/crates/gpui/src/elements/text.rs");
    let style = include_str!("../../../../gpui/crates/gpui/src/style.rs");
    let mut problems = Vec::new();
    problems.extend(check_table(
        "StyledText",
        public_names(text, "impl StyledText {", "pub fn "),
        STYLED_TEXT,
    ));
    problems.extend(check_table(
        "TextStyle",
        public_names(style, "pub struct TextStyle {", "pub "),
        TEXT_STYLE,
    ));
    problems.extend(check_table(
        "HighlightStyle",
        public_names(style, "pub struct HighlightStyle {", "pub "),
        HIGHLIGHT_STYLE,
    ));
    for (table, entries) in [
        ("StyledText", STYLED_TEXT),
        ("TextStyle", TEXT_STYLE),
        ("HighlightStyle", HIGHLIGHT_STYLE),
    ] {
        for (name, coverage) in entries {
            match coverage {
                Typeset(how) => println!("typeset() covers {table}::{name}: {how}"),
                Gap(why) => println!("known typeset() gap: {table}::{name}: {why}"),
            }
        }
    }
    assert!(
        problems.is_empty(),
        "StyledText/text style API changed; revisit gpui-luma-dev/xgpui#332:\n{}",
        problems.join("\n")
    );
}

type SectionSizes = Box<dyn Fn(&str) -> gpui::Size<gpui::Pixels>>;

/// Draws the bidi lab, after `adjust`, and returns section 5's frame sizes and
/// the window for further drawing.
fn wrapped_section(
    backend: Arc<dyn PlatformTextSystem>,
    parley: Option<Arc<ParleyTextSystem>>,
    adjust: impl FnOnce(&mut bidi::BidiLab),
) -> (SectionSizes, VisualTestContext) {
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, backend);
    let window = cx.open_window(size(px(900.), px(2400.)), |_, cx| {
        let mut lab = bidi::BidiLab::new("test".into(), parley, cx);
        adjust(&mut lab);
        lab
    });
    let lab = window.root(&mut cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), &cx);
    visual.draw(point(px(0.), px(0.)), size(px(900.), px(2400.)), |_, _| {
        div().size_full().child(lab.clone())
    });
    let sizes: Vec<_> = ["wrap", "clamp"]
        .into_iter()
        .flat_map(|id| ["plain", "typeset"].map(move |kind| format!("rtl-{id}-{kind}")))
        .map(|selector| {
            let bounds = visual
                .debug_bounds(selector.clone().leak())
                .unwrap_or_else(|| panic!("{selector} not drawn"));
            (selector, bounds.size)
        })
        .collect();
    let size = move |selector: &str| sizes.iter().find(|(name, _)| name == selector).unwrap().1;
    (Box::new(size), visual)
}

#[test]
fn bidi_page_wrapped_section_parley() {
    // Default: plain text on the Parley engine, so both columns match.
    let parley = parley();
    let (size, _) = wrapped_section(parley.clone(), Some(parley.clone()), |_| {});
    for id in ["wrap", "clamp"] {
        assert_eq!(
            size(&format!("rtl-{id}-plain")),
            size(&format!("rtl-{id}-typeset")),
            "{id}"
        );
        assert_eq!(size(&format!("rtl-{id}-plain")).width, bidi::WRAP_WIDTH);
    }
    assert!(size("rtl-wrap-typeset").height > size("rtl-clamp-typeset").height);

    // Switched to GPUI lines: plain text is back on flat lines.
    let (size, mut visual) = wrapped_section(parley.clone(), Some(parley), |lab| {
        lab.set_plain_on_parley(false)
    });
    for kind in ["plain", "typeset"] {
        let wrap = size(&format!("rtl-wrap-{kind}"));
        let clamp = size(&format!("rtl-clamp-{kind}"));
        assert_eq!(wrap.width, bidi::WRAP_WIDTH, "{kind}");
        assert!(clamp.height < wrap.height, "{kind}: clamp is shorter");
    }
    let layout = plain_layout(&mut visual, bidi::WRAPPED);
    assert!(!layout.line_layouts().is_empty(), "flat lines");
}

#[cfg(target_os = "macos")]
#[test]
fn bidi_page_wrapped_section_native() {
    // Without a Parley engine, typeset() renders as plain GPUI text.
    let (size, _) = wrapped_section(native(), None, |_| {});
    for id in ["wrap", "clamp"] {
        assert_eq!(
            size(&format!("rtl-{id}-plain")),
            size(&format!("rtl-{id}-typeset")),
            "{id}"
        );
    }
}

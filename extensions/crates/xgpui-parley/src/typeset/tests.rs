use super::*;
use crate::test_support::fonts;
use crate::{TextPosition, VisualDirection};
use gpui::{
    InteractiveElement as _, ParentElement as _, PlatformParagraphLayout as _,
    PlatformTextSystem as _, Styled as _, TestAppContext, TestDispatcher, VisualTestContext, div,
};

const LINE_HEIGHT: Pixels = px(20.0);
const FOX: &str = "The quick brown fox jumps over the lazy dog";

fn backend() -> Arc<ParleyTextSystem> {
    let mut fonts = fonts();
    for bytes in [
        include_bytes!("../../tests/fonts/NotoSansArabic.ttf").as_slice(),
        include_bytes!("../../tests/fonts/NotoSansHebrew.ttf").as_slice(),
    ] {
        fonts
            .collection
            .register_fonts(parley::fontique::Blob::new(Arc::new(bytes.to_vec())), None);
    }
    Arc::new(ParleyTextSystem::new(fonts, "IBM Plex Sans").unwrap())
}

fn font() -> gpui::Font {
    let mut font = gpui::font("IBM Plex Sans");
    font.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![
        "Noto Sans Hebrew".into(),
        "Noto Sans Arabic".into(),
    ]));
    font
}

struct Fixture {
    engine: TypesetEngine,
    font: FontId,
}

impl Fixture {
    fn new() -> Self {
        let parley = backend();
        let font = parley.font_id(&font()).unwrap();
        Self {
            engine: TypesetEngine::new(parley),
            font,
        }
    }

    fn spec(&self, text: &str) -> TypesetSpec {
        TypesetSpec {
            icons: Arc::default(),
            badges: Arc::default(),
            spans: Arc::default(),
            text: text.to_owned().into(),
            fonts: Arc::new([FontRun {
                len: text.len(),
                font_id: self.font,
            }]),
            font_size: px(16.0),
            line_height: LINE_HEIGHT,
            options: ParagraphOptions {
                line_height: Some(LINE_HEIGHT),
                ..Default::default()
            },
            wrap: true,
            overflow: None,
            line_clamp: None,
            align: ParagraphAlignment::Start,
        }
    }

    fn fit(&self, spec: &TypesetSpec, width: AvailableSpace) -> Fitted {
        self.engine
            .fit(
                spec,
                size(None, None),
                size(width, AvailableSpace::MaxContent),
            )
            .unwrap()
    }

    fn shape_calls(&self) -> usize {
        self.engine.parley.shape_calls()
    }
}

fn nowrap(mut spec: TypesetSpec, overflow: Option<OverflowKey>) -> TypesetSpec {
    spec.wrap = false;
    spec.overflow = overflow;
    spec
}

#[test]
fn plain_text_direction_resolves_and_reuses_cached_layouts() {
    use BaseDir::{Ltr, Rtl};
    use TextLayoutDirection::{Auto, AutoOr, Fixed};

    let fixture = Fixture::new();
    let width = px(240.);
    let policies = [Auto, AutoOr(Ltr), AutoOr(Rtl), Fixed(Ltr), Fixed(Rtl), Auto];
    for (text, expected) in [
        ("שמור", [true, true, true, false, true, true]),
        ("42 קבצים", [true, true, true, false, true, true]),
        ("Luma הגדרות", [false, false, false, false, true, false]),
        ("", [false, false, true, false, true, false]),
        ("42", [false, false, true, false, true, false]),
        ("—", [false, false, true, false, true, false]),
        ("Save…", [false, false, false, false, true, false]),
        (
            "\u{2066}Luma\u{2069}42",
            [false, false, true, false, true, false],
        ),
        ("42\u{2028}שמור", [true, true, true, false, true, true]),
    ] {
        let mut spec = fixture.spec(text);
        let mut original = None;
        for (policy, rtl) in policies.into_iter().zip(expected) {
            spec.options.direction = text_layout::resolve_direction(policy, text);
            let fitted = fixture.fit(&spec, AvailableSpace::Definite(width));
            assert_eq!(fitted.shaped.shape.is_rtl(), rtl, "{text:?}, {policy:?}");
            let layout = fixture
                .engine
                .layout(&fitted.shaped, Some(width), fitted.align)
                .unwrap();
            if !text.is_empty() {
                let (offset, advance) = line_extents(&layout)[0];
                let edge = if rtl {
                    offset + advance - f32::from(width)
                } else {
                    offset
                };
                assert!(edge.abs() < 0.5, "{text:?}, {policy:?}: {edge}");
            }
            if policy == Auto {
                if let Some(original) = &original {
                    assert!(Arc::ptr_eq(original, &layout));
                } else {
                    original = Some(layout);
                }
            }
        }
    }
}

fn ellipsis() -> SharedString {
    "…".into()
}

#[test]
fn wrapped_text_reports_min_and_max_content_like_taffys_parley_example() {
    let fixture = Fixture::new();
    let spec = fixture.spec("alpha beta gamma delta");
    let (min, max) = fixture
        .engine
        .shape(
            &spec,
            &spec.text,
            spec.fonts.clone(),
            spec.spans.clone(),
            InlineGeometry {
                icons: spec.icons.clone(),
                badges: spec.badges.clone(),
            },
        )
        .unwrap()
        .shape
        .content_widths();
    assert!(min < max);

    let narrow = fixture.fit(&spec, AvailableSpace::MinContent);
    assert_eq!(narrow.size.width, min.ceil());
    assert_eq!(narrow.size.height, LINE_HEIGHT * 4.0, "one word per line");

    let wide = fixture.fit(&spec, AvailableSpace::MaxContent);
    assert_eq!(wide.size.width, max.ceil());
    assert_eq!(wide.size.height, LINE_HEIGHT);

    // Definite space is clamped between the content widths.
    let roomy = fixture.fit(&spec, AvailableSpace::Definite(max + px(200.0)));
    assert_eq!(roomy.size.width, max.ceil());
    let tight = fixture.fit(&spec, AvailableSpace::Definite(px(1.0)));
    assert_eq!(tight.size.width, min.ceil());
    let between = (min + max) / 2.0;
    let middle = fixture.fit(&spec, AvailableSpace::Definite(between));
    assert_eq!(middle.size.width, between.ceil());
    assert!(middle.size.height > LINE_HEIGHT);
}

#[test]
fn unwrapped_text_keeps_one_line_per_hard_break() {
    let fixture = Fixture::new();
    // Two runs: run lengths follow the normalized text.
    let style = gpui::TextStyle::default();
    let (text, runs, _) = hard_breaks(
        &"one\ntwo\r\nthree".into(),
        vec![
            style.to_run("one\n".len()),
            style.to_run("two\r\nthree".len()),
        ],
    );
    assert_eq!(text.as_ref(), "one\u{2028}two\u{2028}three");
    assert_eq!(
        runs.iter().map(|run| run.len).collect::<Vec<_>>(),
        ["one\u{2028}".len(), "two\u{2028}three".len()]
    );
    let fitted = fixture.fit(
        &nowrap(fixture.spec(&text), None),
        AvailableSpace::Definite(px(10.0)),
    );
    assert_eq!(fitted.size.height, LINE_HEIGHT * 3.0);
    // Without truncation an unbroken line keeps its natural width and may overflow.
    assert!(fitted.size.width > px(10.0));
}

#[test]
fn end_start_and_middle_truncation_fit_and_keep_their_sides() {
    let fixture = Fixture::new();
    let limit = px(140.0);
    let cases = [
        (OverflowKey::End(ellipsis()), true, false),
        (OverflowKey::Start(ellipsis()), false, true),
        (OverflowKey::Middle(ellipsis()), true, true),
    ];
    for (overflow, keeps_start, keeps_end) in cases {
        let spec = nowrap(fixture.spec(FOX), Some(overflow.clone()));
        let fitted = fixture.fit(&spec, AvailableSpace::Definite(limit));
        let shown = fitted.shaped.shape.source();
        assert_eq!(fitted.size.width, limit, "{overflow:?}");
        assert!(fitted.shaped.shape.content_widths().1 <= limit, "{shown}");
        assert!(shown.contains('…'), "{shown}");
        assert!(shown.len() < FOX.len());
        assert_eq!(shown.starts_with("The"), keeps_start, "{shown}");
        assert_eq!(shown.ends_with("dog"), keeps_end, "{shown}");
        assert!(
            !shown.contains(" …") && !shown.contains("… "),
            "trim at the cut: {shown}"
        );
    }
    // Text that fits is never truncated, and its width is its natural width.
    let spec = nowrap(fixture.spec("short"), Some(OverflowKey::End(ellipsis())));
    let fitted = fixture.fit(&spec, AvailableSpace::Definite(limit));
    assert_eq!(fitted.shaped.shape.source(), "short");
    assert!(fitted.size.width < limit);
}

#[test]
fn truncation_uses_real_shaping_for_joined_scripts() {
    let fixture = Fixture::new();
    let text = "مرحبا بالعالم هذا نص عربي طويل جدا يحتاج إلى اقتطاع";
    let spec = nowrap(fixture.spec(text), Some(OverflowKey::End(ellipsis())));
    let fitted = fixture.fit(&spec, AvailableSpace::Definite(px(120.0)));
    assert!(fitted.shaped.shape.content_widths().1 <= px(120.0));
    assert!(fitted.shaped.shape.source().ends_with('…'));
    assert!(fitted.shaped.shape.is_rtl());
}

#[test]
fn rtl_truncation_shows_the_ellipsis_on_the_left_and_aligns_to_the_right() {
    let fixture = Fixture::new();
    let mut spec = nowrap(
        fixture.spec("שלום עולם זה טקסט ארוך מאוד שצריך לקצר"),
        Some(OverflowKey::End(ellipsis())),
    );
    spec.options.direction = TextDirection::RightToLeft;
    let fitted = fixture.fit(&spec, AvailableSpace::Definite(px(120.0)));
    let layout = fixture
        .engine
        .layout(&fitted.shaped, None, fitted.align)
        .unwrap();
    let source = layout.source();
    let ellipsis_index = source.len() - "…".len();
    let glyphs: Vec<_> = layout.runs().iter().flat_map(|run| &run.glyphs).collect();
    let ellipsis_x = glyphs
        .iter()
        .filter(|glyph| glyph.index == ellipsis_index)
        .map(|glyph| glyph.position.x)
        .fold(px(f32::MAX), Pixels::min);
    let others_x = glyphs
        .iter()
        .filter(|glyph| glyph.index != ellipsis_index)
        .map(|glyph| glyph.position.x)
        .fold(px(f32::MAX), Pixels::min);
    assert!(ellipsis_x < others_x, "logical end is the visual left");
    // Start alignment places an unbroken RTL line at the right edge.
    assert_eq!(ParagraphAlignment::Start.offset(px(30.0), true), px(30.0));
    assert_eq!(ParagraphAlignment::Start.offset(px(30.0), false), px(0.0));
    assert_eq!(ParagraphAlignment::End.offset(px(30.0), true), px(0.0));
    assert_eq!(ParagraphAlignment::Center.offset(px(30.0), true), px(15.0));
}

#[test]
fn line_clamp_limits_height_and_truncates_the_last_line() {
    let fixture = Fixture::new();
    let width = AvailableSpace::Definite(px(120.0));
    let mut spec = fixture.spec(&format!("{FOX}. {FOX}."));
    spec.line_clamp = Some(2);
    let clipped = fixture.fit(&spec, width);
    assert_eq!(clipped.size.height, LINE_HEIGHT * 2.0);
    assert_eq!(
        clipped.shaped.shape.source(),
        spec.text.as_ref(),
        "no affix without overflow"
    );

    spec.overflow = Some(OverflowKey::End(ellipsis()));
    let truncated = fixture.fit(&spec, width);
    assert_eq!(truncated.size.height, LINE_HEIGHT * 2.0);
    let shown = truncated.shaped.shape.source();
    assert!(shown.ends_with('…'), "{shown}");
    let lines = fixture
        .engine
        .layout(
            &truncated.shaped,
            Some(truncated.size.width),
            truncated.align,
        )
        .unwrap()
        .line_count();
    assert!(lines <= 2, "{shown}");
}

#[test]
fn badges_wrap_as_a_unit_share_the_baseline_and_truncate_whole() {
    let fixture = Fixture::new();
    for (text, label) in [
        ("Read Public Beta today", "Public Beta"),
        ("קראו גרסת בטא היום", "גרסת בטא"),
        ("Read גרסת Beta today", "גרסת Beta"),
    ] {
        let start = text.find(label).unwrap();
        let badge = InlineBadge::new(start..start + label.len(), gpui::rgb(0x264466));
        let (display, map) = badge::BadgeMap::expand(&text.into(), &[badge], &mut []);
        let mut spec = fixture.spec(&display);
        spec.badges = map.normalized_ranges(&Breaks::default());
        let range = spec.badges[0].clone();
        let wide = fixture.fit(&spec, AvailableSpace::MaxContent);
        let wide = prepare(&fixture.engine, &wide, wide.size.width).unwrap();
        let metrics = wide
            .layout
            .parley_layout()
            .lines()
            .next()
            .unwrap()
            .metrics()
            .baseline;
        let glyphs = wide.layout.runs().iter().flat_map(|run| &run.glyphs);
        assert!(
            glyphs
                .filter(|g| range.contains(&g.index))
                .any(|g| (f32::from(g.position.y) - metrics).abs() < 0.01)
        );
        let label_width = fixture
            .fit(&fixture.spec(label), AvailableSpace::MaxContent)
            .size
            .width;
        let badge_bounds = range_rects(&wide.layout, badge_content(&range))
            .into_iter()
            .reduce(|a, b| a.union(&b))
            .unwrap();
        assert!(
            badge_bounds.size.width > label_width,
            "{text}: {badge_bounds:?}"
        );
        for width in [label_width + px(22.), label_width / 2.] {
            let fit = fixture.fit(&spec, AvailableSpace::Definite(width));
            let prepared = prepare(&fixture.engine, &fit, width).unwrap();
            let lines: Vec<_> = prepared
                .layout
                .parley_layout()
                .lines()
                .map(|l| l.text_range())
                .collect();
            assert!(lines.len() > 1);
            assert!(
                lines.iter().any(|l| l.start <= badge_content(&range).start
                    && l.end >= badge_content(&range).end),
                "{text}: {range:?} in {lines:?}"
            );
        }
        for overflow in [
            OverflowKey::End(ellipsis()),
            OverflowKey::Start(ellipsis()),
            OverflowKey::Middle(ellipsis()),
        ] {
            let cut = nowrap(spec.clone(), Some(overflow));
            let fit = fixture.fit(&cut, AvailableSpace::Definite(label_width));
            let shown = fit.shaped.shape.source();
            assert!(
                !shown.contains(['\u{2068}', '\u{2069}', '\u{00a0}']),
                "partial badge: {shown:?}"
            );
        }
    }
}

#[test]
fn badge_endpoints_validate_and_padding_maps_to_original_boundaries() {
    let text = "éא\r\nBeta";
    let badge = |range| InlineBadge::new(range, gpui::rgb(0x264466));
    for invalid in [
        vec![badge(0..0)],
        vec![badge(1..4)],
        vec![badge(0..5)],
        vec![badge(4..6)],
        vec![badge(0..4), badge(2..4)],
        vec![badge(6..20)],
    ] {
        assert!(typeset(text).with_inline_badges(invalid).is_err());
    }
    let badges = [badge(0..2), badge(2..4), badge(6..10)];
    let mut runs = vec![
        TextStyle::default().to_run(2),
        TextStyle::default().to_run(8),
    ];
    let (shown, map) = badge::BadgeMap::expand(&text.into(), &badges, &mut runs);
    assert_eq!(runs[0].len, map.normalized_ranges(&Breaks::default())[0].len());
    assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), shown.len());
    let (_, _, mut breaks) = hard_breaks(&shown, runs);
    breaks.badges = map;
    for index in [0, 2, 4, 6, 7, 8, 9, 10] {
        assert_eq!(breaks.to_source(breaks.to_normalized(index)), index);
    }
}

#[test]
fn adjacent_badges_have_independent_wrap_and_hit_boundaries() {
    let text = "Betaחדש";
    let first = "Beta".len();
    let badges = [
        InlineBadge::new(0..first, gpui::rgb(0x264466)),
        InlineBadge::new(first..text.len(), gpui::rgb(0x882266)),
    ];
    let (shown, map) = badge::BadgeMap::expand(&text.into(), &badges, &mut []);
    let fixture = Fixture::new();
    let mut spec = fixture.spec(&shown);
    spec.badges = map.normalized_ranges(&Breaks::default());
    let width = px(55.);
    let fit = fixture.fit(&spec, AvailableSpace::Definite(width));
    let layout = prepare(&fixture.engine, &fit, width).unwrap().layout;
    assert_eq!(layout.line_count(), 2, "{:?}", fit.size);
    for (i, (badge, range)) in badges.iter().zip(spec.badges.iter()).enumerate() {
        let rect = range_rects(&layout, badge_content(range))
            .into_iter()
            .reduce(|a, b| a.union(&b))
            .unwrap();
        assert_eq!(rect.size.height, LINE_HEIGHT, "{range:?} {rect:?}");
        let hit = |x| {
            map.to_source(
                layout
                    .hit_test(point(x, rect.center().y))
                    .unwrap()
                    .byte_index,
            )
        };
        let left = hit(rect.left() + px(1.));
        let right = hit(rect.right() - px(1.));
        let ends = if i == 0 { (left, right) } else { (right, left) };
        assert_eq!(ends, (badge.range.start, badge.range.end));
    }
}

#[test]
fn chip_click_and_keys_activate_but_selection_drags_never_do() {
    use gpui::{Context, KeyDownEvent, KeyUpEvent, Keystroke, MouseButton, Render};
    use std::cell::Cell;
    gpui::actions!(chip_tests, [OpenRelease]);
    const TEXT: &str = "Release דוח Public Beta is available.\r\nNext row";
    struct Label(Rc<Cell<usize>>);
    impl Render for Label {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let start = TEXT.find("Public Beta").unwrap();
            let chip = InlineBadge::new(start..start + "Public Beta".len(), gpui::rgb(0x365984))
                .with_action("release-chip", OpenRelease);
            let count = self.0.clone();
            div()
                .flex()
                .flex_col()
                .items_start()
                .p_4()
                .on_action(move |_: &OpenRelease, _, _| count.set(count.get() + 1))
                .child(
                    div()
                        .w(px(130.))
                        .font(font())
                        .text_size(px(16.))
                        .line_height(LINE_HEIGHT)
                        .debug_selector(|| "chip-text".into())
                        .child(
                            typeset(TEXT)
                                .with_inline_badges([chip])
                                .unwrap()
                                .selectable("release"),
                        ),
                )
        }
    }
    let (mut cx, _) = provider_app();
    let count = Rc::new(Cell::new(0));
    let (_, visual) = cx.add_window_view(|_, _| Label(count.clone()));
    let chip = visual.debug_bounds("release-chip").unwrap();
    let label = visual.debug_bounds("chip-text").unwrap();
    let start = point(chip.left() + px(1.), chip.center().y);
    let end = label.bottom_right() - point(px(1.), px(2.));
    let left = MouseButton::Left;
    visual.simulate_mouse_down(start, left, Default::default());
    visual.simulate_mouse_move(end, left, Default::default());
    visual.simulate_mouse_up(end, left, Default::default());
    visual.simulate_keystrokes("secondary-c");
    let copy = visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(
        copy.as_deref(),
        Some("Public Beta is available.\r\nNext row")
    );
    // End over the chip, then exercise leaving and returning to the press point.
    for release in [chip.center(), start] {
        visual.simulate_mouse_down(start, left, Default::default());
        visual.simulate_mouse_move(end, left, Default::default());
        visual.simulate_mouse_move(release, left, Default::default());
        visual.simulate_mouse_up(release, left, Default::default());
    }
    assert_eq!(count.get(), 0, "a drag must never dispatch the chip action");
    visual.simulate_click(chip.center(), Default::default());
    assert_eq!(count.get(), 1);
    visual.update(|window, cx| {
        window.blur(cx);
        window.focus_next(cx);
    });
    for (key, expected) in [("enter", 2), ("space", 3)] {
        let keystroke =
            visual.update(|_, cx| Keystroke::parse_with_os(key, cx.platform_info().os).unwrap());
        visual.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        visual.simulate_event(KeyUpEvent { keystroke });
        assert_eq!(count.get(), expected, "{key}");
    }
}

#[test]
fn chip_targets_follow_visible_badges_and_do_not_require_selection() {
    use gpui::{Context, Render};
    use std::cell::Cell;
    gpui::actions!(visible_chip_tests, [ChooseChip]);
    let chip = |range, id| InlineBadge::new(range, gpui::rgb(0x365984)).with_action(id, ChooseChip);
    assert!(
        typeset("one two")
            .with_inline_badges([chip(0..3, "same"), chip(4..7, "same")])
            .is_err()
    );
    struct Label(Rc<Cell<usize>>);
    impl Render for Label {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let chip = |range, id: &'static str| {
                InlineBadge::new(range, gpui::rgb(0x365984)).with_action(id, ChooseChip)
            };
            let count = self.0.clone();
            div()
                .flex()
                .flex_col()
                .items_start()
                .font(font())
                .text_size(px(16.))
                .line_height(LINE_HEIGHT)
                .on_action(move |_: &ChooseChip, _, _| count.set(count.get() + 1))
                .child(
                    div().w(px(100.)).line_clamp(1).child(
                        typeset("One\r\nTwo")
                            .with_id("clamped")
                            .with_inline_badges([
                                chip(0..3, "visible-chip"),
                                chip(5..8, "clamped-chip"),
                            ])
                            .unwrap(),
                    ),
                )
                .child(
                    div().w(px(60.)).truncate().child(
                        typeset("Prefix then Large Badge")
                            .with_inline_badges([chip(12..23, "truncated-chip")])
                            .unwrap(),
                    ),
                )
        }
    }
    let (mut cx, _) = provider_app();
    let count = Rc::new(Cell::new(0));
    let (_, visual) = cx.add_window_view(|_, _| Label(count.clone()));
    assert!(visual.debug_bounds("clamped-chip").is_none());
    assert!(visual.debug_bounds("truncated-chip").is_none());
    let visible = visual.debug_bounds("visible-chip").unwrap();
    visual.simulate_click(visible.center(), Default::default());
    assert_eq!(count.get(), 1);
}

#[test]
fn reverse_drag_across_a_wrapped_mixed_direction_badge_copies_the_source_once() {
    use gpui::{Context, MouseButton, Render};
    const TEXT: &str = "Report דוח Public Beta is available.\r\nNext row";
    struct Label;
    impl Render for Label {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let start = TEXT.find("Public Beta").unwrap();
            let badge = InlineBadge::new(start..start + "Public Beta".len(), gpui::rgb(0x264466));
            div().flex().flex_col().items_start().p_4().child(
                div()
                    .w(px(120.))
                    .font(font())
                    .text_size(px(16.))
                    .line_height(LINE_HEIGHT)
                    .debug_selector(|| "badge-label".into())
                    .child(
                        typeset(TEXT)
                            .with_inline_badges([badge])
                            .unwrap()
                            .selectable("report"),
                    ),
            )
        }
    }
    let (mut cx, _) = provider_app();
    let (_, visual) = cx.add_window_view(|_, _| Label);
    let bounds = visual.debug_bounds("badge-label").unwrap();
    assert!(bounds.size.height >= LINE_HEIGHT * 3.);
    let first = bounds.origin + point(px(0.1), px(3.));
    let end = bounds.bottom_right() - point(px(1.), px(2.));
    let start = TEXT.find("Public Beta").unwrap();
    let badge = InlineBadge::new(start..start + "Public Beta".len(), gpui::rgb(0x264466));
    let (display, map) = badge::BadgeMap::expand(&TEXT.into(), &[badge], &mut []);
    let (display, _, breaks) =
        hard_breaks(&display, vec![TextStyle::default().to_run(display.len())]);
    let fixture = Fixture::new();
    let mut spec = fixture.spec(&display);
    spec.badges = map.normalized_ranges(&breaks);
    let fit = fixture.fit(&spec, AvailableSpace::Definite(bounds.size.width));
    let layout = prepare(&fixture.engine, &fit, bounds.size.width)
        .unwrap()
        .layout;
    let caret = |byte| {
        let index = breaks.to_normalized(map.to_display(byte));
        let rect = layout
            .caret_bounds(ParagraphPosition {
                byte_index: index,
                affinity: TextAffinity::Downstream,
            })
            .unwrap();
        bounds.origin + point(rect.left() + px(0.1), rect.center().y)
    };
    for (from, to, expected) in [
        (end, first, TEXT),
        (caret(start + 6), caret(start + 1), "ublic"),
    ] {
        visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
        visual.simulate_keystrokes("secondary-c");
        let copy = visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copy.as_deref(), Some(expected));
    }
}

#[test]
fn inline_boxes_align_wrap_and_hit_the_source_boundary() {
    let fixture = Fixture::new();
    for text in ["One two three", "אחת שתיים שלוש"] {
        let anchor = text.find(' ').unwrap() + 1;
        let mut spec = fixture.spec(text);
        spec.icons = Arc::new([IconBox {
            index: anchor,
            slot: 0,
            size: size(px(32.), px(36.)),
            baseline: px(27.),
        }]);
        let layout_at = |width| {
            let fitted = fixture.fit(&spec, AvailableSpace::Definite(width));
            let layout = prepare(&fixture.engine, &fitted, width).unwrap().layout;
            assert_eq!(fitted.size.height, px(layout.parley_layout().height()));
            layout
        };
        let wide = layout_at(px(280.));
        let narrow = layout_at(px(53.));
        assert_eq!(wide.line_count(), 1);
        assert!(narrow.line_count() > 1);
        for layout in [&wide, &narrow] {
            assert_eq!(layout.icons.len(), 1);
            let icon = &layout.icons[0];
            let line = layout
                .parley_layout()
                .lines()
                .find(|l| {
                    l.items()
                        .any(|item| matches!(item, parley::PositionedLayoutItem::InlineBox(_)))
                })
                .unwrap();
            assert_eq!(icon.bounds.size, size(px(32.), px(36.)));
            assert!((f32::from(icon.bounds.top()) + 27. - line.metrics().baseline).abs() < 0.01);
            for x in [icon.bounds.left() + px(1.), icon.bounds.right() - px(1.)] {
                assert_eq!(
                    layout
                        .hit_test(point(x, icon.bounds.center().y))
                        .unwrap()
                        .byte_index,
                    anchor
                );
            }
        }
        assert!(narrow.icons[0].bounds.top() > wide.icons[0].bounds.top());
    }
}

/// Parley shapes a placeholder per icon; no position that comes back may show it.
#[test]
fn icons_sharing_a_boundary_are_not_caret_stops_or_source_bytes() {
    let fixture = Fixture::new();
    let text = "ab cd";
    let mut spec = fixture.spec(text);
    let icon = |slot, index| IconBox {
        index,
        slot,
        size: size(px(12.), px(12.)),
        baseline: px(12.),
    };
    spec.icons = Arc::new([icon(0, 0), icon(1, 3), icon(2, 3), icon(3, text.len())]);
    let fit = fixture.fit(&spec, AvailableSpace::MaxContent);
    let layout = prepare(&fixture.engine, &fit, fit.size.width)
        .unwrap()
        .layout;
    assert_eq!(layout.source(), text);
    assert_eq!(layout.icons.len(), 4);

    for (direction, mut at, expected) in [
        (VisualDirection::Right, 0, [1, 2, 3, 4, 5]),
        (VisualDirection::Left, 5, [4, 3, 2, 1, 0]),
    ] {
        for next in expected {
            let from = TextPosition {
                byte_index: at,
                affinity: gpui::TextAffinity::Downstream,
            };
            at = layout.move_visual(from, direction).unwrap().byte_index;
            assert_eq!(at, next, "{direction:?}");
        }
    }
    for icon in &layout.icons {
        let hit = layout.hit_test(icon.bounds.center()).unwrap();
        assert_eq!(hit.byte_index, icon.index);
    }
    // A caret leaning upstream stays before the icons at its position.
    let caret = |affinity| {
        let position = TextPosition {
            byte_index: 3,
            affinity,
        };
        layout.caret_bounds(position).unwrap().left()
    };
    assert!(caret(gpui::TextAffinity::Upstream) < caret(gpui::TextAffinity::Downstream));
}

#[test]
fn icons_can_fill_an_empty_label_or_trigger_truncation_on_their_own() {
    let fixture = Fixture::new();
    let mut spec = fixture.spec("");
    let icon = IconBox {
        index: 0,
        slot: 0,
        size: size(px(48.), px(30.)),
        baseline: px(30.),
    };
    spec.icons = Arc::new([icon.clone()]);
    let fit = fixture.fit(&spec, AvailableSpace::MaxContent);
    assert!(
        fit.size.width >= px(48.) && fit.size.height >= px(30.),
        "{:?}",
        fit.size
    );
    let layout = prepare(&fixture.engine, &fit, fit.size.width)
        .unwrap()
        .layout;
    assert_eq!(
        layout
            .hit_test(layout.icons[0].bounds.center())
            .unwrap()
            .byte_index,
        0
    );

    let mut spec = nowrap(fixture.spec("abc"), Some(OverflowKey::End(ellipsis())));
    spec.icons = Arc::new([IconBox { index: 2, ..icon }]);
    let fit = fixture.fit(&spec, AvailableSpace::Definite(px(40.)));
    assert!(fit.shaped.shape.source().ends_with('…'));
    let layout = prepare(&fixture.engine, &fit, px(40.)).unwrap().layout;
    assert!(layout.icons.is_empty());
}

#[test]
fn icon_only_labels_paint_the_current_svg_with_cached_geometry() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (mut cx, parley) = provider_app();
    let errors = Arc::new(AtomicUsize::new(0));
    parley.set_layout_error_handler(Arc::new({
        let errors = errors.clone();
        move |_| {
            errors.fetch_add(1, Ordering::Relaxed);
        }
    }));
    let visual = cx.add_empty_window();
    let draw = |visual: &mut VisualTestContext, svg: &[u8]| {
        let icon = InlineIcon::new(0, size(px(20.), px(20.)), svg);
        visual.draw(
            point(px(0.), px(0.)),
            size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
            |_, _| {
                typeset("")
                    .with_runs(vec![])
                    .with_inline_icons([icon])
                    .unwrap()
            },
        );
    };
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><circle cx="4" cy="4" r="3"/></svg>"#;
    draw(visual, svg);
    assert_eq!(errors.load(Ordering::Relaxed), 0);
    let shaped = parley.shape_calls();
    draw(visual, b"invalid SVG");
    assert_eq!(
        errors.load(Ordering::Relaxed),
        1,
        "paint read the new artwork"
    );
    assert_eq!(parley.shape_calls(), shaped, "same geometry");
}

#[test]
fn clamping_at_an_icon_only_line_keeps_the_preceding_text_selectable() {
    let fixture = Fixture::new();
    let mut spec = fixture.spec("ab cd ef");
    spec.icons = Arc::new([IconBox {
        index: 3,
        slot: 0,
        size: size(px(39.), px(25.)),
        baseline: px(20.),
    }]);
    spec.line_clamp = Some(2);
    let width = px(40.);
    let fit = fixture.fit(&spec, AvailableSpace::Definite(width));
    let prepared = prepare(&fixture.engine, &fit, width).unwrap();
    assert!(prepared.clamp_height.is_some());
    assert_eq!(prepared.visible_end(), 3);
    let icon = &prepared.layout.icons[0];
    let beside = point(icon.bounds.right() + px(0.5), icon.bounds.center().y);
    assert_eq!(prepared.layout.hit_test(beside).unwrap().byte_index, 3);
}

#[test]
fn dragging_from_and_across_an_inline_icon_copies_logical_text_only() {
    use gpui::{Context, MouseButton, Render};
    const TEXT: &str = "Report אבגד and totals\r\nNext row 75";
    let anchor = TEXT.find('ב').unwrap();
    let width = px(135.);
    let icon_size = size(px(22.), px(24.));
    struct Label(InlineIcon, Pixels);
    impl Render for Label {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().flex_col().items_start().p_4().child(
                div()
                    .w(self.1)
                    .font(font())
                    .text_size(px(16.))
                    .line_height(LINE_HEIGHT)
                    .debug_selector(|| "icon-label".into())
                    .child(
                        typeset(TEXT)
                            .with_inline_icons([self.0.clone()])
                            .unwrap()
                            .selectable("report"),
                    ),
            )
        }
    }
    let svg = &br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="5" cy="5" r="4"/></svg>"#[..];
    let icon = InlineIcon::new(anchor, icon_size, svg);
    let fixture = Fixture::new();
    let (normalized, _, breaks) =
        hard_breaks(&TEXT.into(), vec![TextStyle::default().to_run(TEXT.len())]);
    let mut spec = fixture.spec(&normalized);
    spec.icons = inline_icon::normalize(std::slice::from_ref(&icon), &breaks);
    let fit = fixture.fit(&spec, AvailableSpace::Definite(width));
    let positioned = prepare(&fixture.engine, &fit, width).unwrap().layout;
    let parley = backend();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, parley.clone());
    cx.update(|cx| install(parley, cx));
    let (_, visual) = cx.add_window_view(|_, _| Label(icon, width));
    let bounds = visual.debug_bounds("icon-label").unwrap();
    let inside = bounds.origin + positioned.icons[0].bounds.center();
    let end = bounds.bottom_right() - point(px(1.), px(2.));
    let first = bounds.origin + point(px(0.1), px(4.));
    for (from, to, expected) in [(inside, end, &TEXT[anchor..]), (end, first, TEXT)] {
        visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(to, MouseButton::Left, Default::default());
        visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
        visual.simulate_keystrokes("secondary-c");
        let copied = visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some(expected));
    }
}

#[test]
fn inline_icons_follow_retained_text_and_validate_source_geometry() {
    let fixture = Fixture::new();
    let mut spec = nowrap(fixture.spec(FOX), Some(OverflowKey::Middle(ellipsis())));
    let icon = |slot, index| IconBox {
        slot,
        index,
        size: size(px(10.), px(12.)),
        baseline: px(12.),
    };
    spec.icons = Arc::new([
        icon(0, 0),
        icon(1, FOX.find("jumps").unwrap()),
        icon(2, FOX.len()),
    ]);
    let fit = fixture.fit(&spec, AvailableSpace::Definite(px(125.)));
    let layout = prepare(&fixture.engine, &fit, px(125.)).unwrap().layout;
    let slots: Vec<_> = layout.icons.iter().map(|i| i.slot).collect();
    assert_eq!(slots, [0, 2]);
    assert!(layout.source().contains('…'));
    let new = |index| InlineIcon::new(index, size(px(10.), px(12.)), &b"svg"[..]);
    for icons in [
        vec![new(1)],
        vec![new(3)],
        vec![new(7)],
        vec![new(2), new(0)],
        vec![new(0).with_baseline(px(13.))],
    ] {
        assert!(typeset("é\r\nx").with_inline_icons(icons).is_err());
    }
    let text: SharedString = "é\r\nx".into();
    let (_, _, breaks) = hard_breaks(&text, vec![TextStyle::default().to_run(text.len())]);
    let icons = inline_icon::normalize(&[new(4)], &breaks);
    assert_eq!(icons[0].index, "é\u{2028}".len());
}

#[test]
fn language_and_size_overrides_shape_and_cache_independently() {
    let fixture = Fixture::new();
    let digits = "۴۵۶۷";
    let text = format!("{digits} / {digits}");
    let split = text.rfind(digits).unwrap();
    let fa = TextLanguage::parse("fa").unwrap();
    let ur = TextLanguage::parse("ur").unwrap();
    let mut spec = fixture.spec(&text);
    spec.options.language = Some(fa);
    let fit = |spec: &TypesetSpec| fixture.fit(spec, AvailableSpace::MaxContent).shaped;
    let original = fit(&spec);
    let span = ParagraphSpan {
        range: split..text.len(),
        language: Some(ur),
        font_size: None,
    };
    spec.spans = Arc::new([span.clone()]);
    let localized = fit(&spec);
    let ids = |shape: &Shaped, range: Range<usize>| {
        let layout = shape.shape.layout(px(500.)).unwrap();
        let mut glyphs: Vec<_> = layout
            .runs()
            .iter()
            .flat_map(|r| &r.glyphs)
            .filter(|g| range.contains(&g.index))
            .map(|g| (g.index, g.id))
            .collect();
        glyphs.sort_by_key(|g| g.0);
        glyphs.into_iter().map(|g| g.1).collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&localized, 0..digits.len()),
        ids(&original, 0..digits.len())
    );
    assert_ne!(
        ids(&localized, split..text.len()),
        ids(&original, split..text.len())
    );
    spec.spans = Arc::new([ParagraphSpan {
        font_size: Some(px(32.)),
        ..span.clone()
    }]);
    let enlarged = fit(&spec);
    assert!(!Arc::ptr_eq(&localized.shape, &enlarged.shape));
    assert!(enlarged.shape.content_widths().1 > localized.shape.content_widths().1);
    let layout = enlarged.shape.layout(px(500.)).unwrap();
    for (index, run) in layout.runs().iter().enumerate() {
        for glyph in &run.glyphs {
            assert_eq!(
                layout.font_size_for_run(index),
                if glyph.index >= split {
                    px(32.)
                } else {
                    px(16.)
                }
            );
        }
    }
    let calls = fixture.shape_calls();
    assert!(Arc::ptr_eq(&enlarged.shape, &fit(&spec).shape));
    spec.spans = Arc::new([span]);
    assert!(Arc::ptr_eq(&localized.shape, &fit(&spec).shape));
    assert_eq!(fixture.shape_calls(), calls);
}

#[test]
fn spans_follow_crlf_truncation_and_visible_line_heights() {
    let fixture = Fixture::new();
    let text: SharedString = "first\r\nMMMMMMMMMMMMMM".into();
    let (normalized, _, breaks) = hard_breaks(&text, vec![TextStyle::default().to_run(text.len())]);
    let mut spec = nowrap(
        fixture.spec(&normalized),
        Some(OverflowKey::End(ellipsis())),
    );
    let source_span = ParagraphSpan {
        range: text.find('M').unwrap()..text.len(),
        language: None,
        font_size: Some(px(32.)),
    };
    spec.spans = normalized_spans(&[source_span], &breaks, None, spec.font_size);
    let fit = fixture.fit(&spec, AvailableSpace::Definite(px(120.)));
    let shown = fit.shaped.shape.source();
    assert!(
        shown.starts_with("first\u{2028}M") && shown.ends_with('…'),
        "{shown}"
    );
    let layout = prepare(&fixture.engine, &fit, px(120.)).unwrap().layout;
    let ellipsis_index = shown.find('…').unwrap();
    let index = layout
        .runs()
        .iter()
        .position(|r| r.glyphs.iter().any(|g| g.index == ellipsis_index))
        .unwrap();
    assert_eq!(layout.font_size_for_run(index), px(32.));
    assert_eq!(fit.size.height, px(layout.parley_layout().height()));
    assert!(fit.size.height >= LINE_HEIGHT * 3.);
    spec.line_clamp = Some(1);
    assert_eq!(
        fixture
            .fit(&spec, AvailableSpace::Definite(px(120.)))
            .size
            .height,
        LINE_HEIGHT
    );
}

#[test]
fn span_ranges_and_sizes_are_validated_before_layout() {
    let span = |range, font_size| ParagraphSpan {
        range,
        font_size,
        language: None,
    };
    for spans in [
        vec![span(1..2, None)],
        vec![span(0..4, None)],
        vec![span(0..0, None)],
        vec![span(0..2, None), span(0..3, None)],
        vec![span(0..2, Some(px(0.)))],
        vec![span(0..2, Some(px(f32::INFINITY)))],
    ] {
        assert!(typeset("é!").with_spans(spans).is_err());
    }
    let explicit = span(0..2, Some(px(16.)));
    assert!(normalized_spans(&[explicit], &Breaks::default(), None, px(16.)).is_empty());
}

#[test]
fn direction_and_language_reach_shaping() {
    let fixture = Fixture::new();
    let mut spec = fixture.spec("abc אבג");
    assert!(
        !fixture
            .fit(&spec, AvailableSpace::MaxContent)
            .shaped
            .shape
            .is_rtl()
    );
    spec.options.direction = TextDirection::RightToLeft;
    assert!(
        fixture
            .fit(&spec, AvailableSpace::MaxContent)
            .shaped
            .shape
            .is_rtl()
    );

    let digits = |language: &str| {
        let mut spec = fixture.spec("۴۵۶۷");
        spec.options.language = Some(TextLanguage::parse(language).unwrap());
        let fitted = fixture.fit(&spec, AvailableSpace::MaxContent);
        let layout = fixture
            .engine
            .layout(&fitted.shaped, None, fitted.align)
            .unwrap();
        layout
            .runs()
            .iter()
            .flat_map(|run| run.glyphs.iter().map(|glyph| glyph.id))
            .collect::<Vec<_>>()
    };
    assert_ne!(digits("fa"), digits("ur"));
}

#[test]
fn repeated_fits_and_layouts_reuse_cached_shaping() {
    let fixture = Fixture::new();
    let spec = nowrap(fixture.spec(FOX), Some(OverflowKey::End(ellipsis())));
    let first = fixture.fit(&spec, AvailableSpace::Definite(px(140.0)));
    let calls = fixture.shape_calls();
    let again = fixture.fit(&spec, AvailableSpace::Definite(px(140.0)));
    assert!(Arc::ptr_eq(&first.shaped.shape, &again.shaped.shape));
    let a = fixture
        .engine
        .layout(&first.shaped, None, first.align)
        .unwrap();
    let b = fixture
        .engine
        .layout(&again.shaped, None, again.align)
        .unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    // A different width reuses the full shape and only shapes new candidates.
    fixture.fit(&spec, AvailableSpace::Definite(px(200.0)));
    assert_eq!(
        fixture
            .fit(&spec, AvailableSpace::Definite(px(140.0)))
            .size
            .width,
        px(140.0)
    );
    assert!(fixture.shape_calls() >= calls);
    let after = fixture.shape_calls();
    fixture.fit(&spec, AvailableSpace::Definite(px(200.0)));
    assert_eq!(fixture.shape_calls(), after, "cached fit");
}

#[test]
fn lru_drops_the_older_half_when_full() {
    let mut lru = Lru::new(4);
    for key in 0..4 {
        lru.insert(key, key);
    }
    assert_eq!(lru.get(&0), Some(0)); // Refresh the oldest entry.
    lru.insert(4, 4);
    assert_eq!(lru.get(&0), Some(0));
    assert_eq!(lru.get(&4), Some(4));
    assert!(lru.entries.len() < 5);
}

fn draw_cells(visual: &mut VisualTestContext) {
    visual.draw(
        point(px(0.0), px(0.0)),
        size(
            AvailableSpace::Definite(px(400.0)),
            AvailableSpace::MinContent,
        ),
        |_, _| {
            let cell = |selector: &'static str, width: Pixels| {
                div()
                    .debug_selector(move || selector.into())
                    .w(width)
                    .font_family("IBM Plex Sans")
                    .text_size(px(16.0))
                    .line_height(LINE_HEIGHT)
            };
            div()
                .flex()
                .items_start()
                .child(
                    cell("cell", px(140.0))
                        .truncate()
                        .child(typeset(FOX).with_id("fox")),
                )
                .child(cell("rtl", px(200.0)).child(typeset("abc").rtl()))
                .child(cell("wrap", px(120.0)).child(typeset(FOX)))
        },
    );
}

#[test]
fn element_inherits_text_style_truncates_wraps_and_reuses_caches() {
    let parley = backend();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, parley.clone());
    cx.update(|cx| install(parley.clone(), cx));
    let visual = cx.add_empty_window();
    draw_cells(visual);
    assert_eq!(
        visual.debug_bounds("cell").unwrap().size,
        size(px(140.0), LINE_HEIGHT),
        "truncated to the cell width on one line"
    );
    assert_eq!(visual.debug_bounds("rtl").unwrap().size.height, LINE_HEIGHT);
    let wrapped = visual.debug_bounds("wrap").unwrap();
    assert!(
        wrapped.size.height >= LINE_HEIGHT * 3.0,
        "wraps within its width"
    );
    // Drawing the same frame again hits the caches and does not reshape.
    let calls = parley.shape_calls();
    draw_cells(visual);
    assert_eq!(parley.shape_calls(), calls);
}

#[test]
fn unbroken_rtl_text_is_placed_at_the_right_edge() {
    let fixture = Fixture::new();
    let width = px(200.0);
    let mut spec = nowrap(fixture.spec("abc"), None);
    spec.options.direction = TextDirection::RightToLeft;
    let fitted = fixture.fit(&spec, AvailableSpace::Definite(width));
    let layout = fixture
        .engine
        .layout(&fitted.shaped, None, fitted.align)
        .unwrap();
    assert!(fitted.shaped.shape.is_rtl());
    // The layout itself starts at the left; the element adds the start offset.
    let first_x = layout.runs()[0].glyphs[0].position.x;
    assert!(first_x < px(1.0));
    let free = width - layout.content_width();
    assert_eq!(ParagraphAlignment::Start.offset(free, true), free);
    assert!(free > px(150.0));
}

#[test]
fn without_an_engine_the_element_renders_as_gpui_text() {
    let mut cx = TestAppContext::build_with_text_system(
        TestDispatcher::new(0),
        None,
        backend() as Arc<dyn gpui::PlatformTextSystem>,
    );
    let visual = cx.add_empty_window();
    visual.draw(
        point(px(0.0), px(0.0)),
        size(
            AvailableSpace::Definite(px(300.0)),
            AvailableSpace::MinContent,
        ),
        |_, _| {
            div()
                .debug_selector(|| "plain".into())
                .font_family("IBM Plex Sans")
                .text_size(px(16.0))
                .child(typeset("plain text"))
        },
    );
    let plain = visual.debug_bounds("plain").unwrap();
    assert!(plain.size.width > px(0.0) && plain.size.height > px(0.0));
}

#[test]
fn truncation_keeps_the_full_texts_auto_direction() {
    let fixture = Fixture::new();
    let width = AvailableSpace::Definite(px(150.0));
    // Left-to-right text whose start cut leaves Arabic first (the lab's mixed row),
    // and right-to-left text whose start cut leaves Latin first.
    for (text, rtl) in [
        ("office אבג 123 مرحبا — mixed cell label", false),
        ("שלום עולם and then a long Latin tail", true),
    ] {
        for overflow in [
            OverflowKey::Start(ellipsis()),
            OverflowKey::Middle(ellipsis()),
        ] {
            let spec = nowrap(fixture.spec(text), Some(overflow.clone()));
            let full = fixture.fit(&spec, AvailableSpace::MaxContent);
            assert_eq!(full.shaped.shape.is_rtl(), rtl, "{text}");
            let fitted = fixture.fit(&spec, width);
            let shown = fitted.shaped.shape.source();
            assert!(shown.contains('…'), "{shown}");
            assert_eq!(fitted.shaped.shape.is_rtl(), rtl, "{overflow:?}: {shown}");
        }
    }
    // An explicit direction is never replaced.
    let mut spec = nowrap(
        fixture.spec("office אבג 123 مرحبا — mixed cell label"),
        Some(OverflowKey::Start(ellipsis())),
    );
    spec.options.direction = TextDirection::RightToLeft;
    assert!(fixture.fit(&spec, width).shaped.shape.is_rtl());
}

#[test]
fn ltr_isolates_keep_values_with_units_together_in_rtl_text() {
    let fixture = Fixture::new();
    // Visual x of the first glyph for `target` in a single-line RTL layout.
    let x_of = |text: &str, target: char| {
        let mut spec = nowrap(fixture.spec(text), None);
        spec.options.direction = TextDirection::RightToLeft;
        let fitted = fixture.fit(&spec, AvailableSpace::MaxContent);
        let layout = fixture
            .engine
            .layout(&fitted.shaped, None, fitted.align)
            .unwrap();
        let index = text.find(target).unwrap();
        let glyphs: Vec<_> = layout.runs().iter().flat_map(|run| &run.glyphs).collect();
        assert!(
            glyphs.iter().all(|glyph| glyph.id.0 != 0),
            "no missing glyphs in {text:?}"
        );
        glyphs
            .iter()
            .find(|glyph| glyph.index == index)
            .unwrap()
            .position
            .x
    };
    // Unisolated, the bidi algorithm splits "536.6 us" around the space: "us 536.6".
    let plain = "ראשון 536.6 us";
    assert!(x_of(plain, 'u') < x_of(plain, '5'));
    // A left-to-right isolate (U+2066…U+2069) keeps the value in reading order.
    let isolated = "ראשון \u{2066}536.6 us\u{2069}";
    assert!(x_of(isolated, '5') < x_of(isolated, 'u'));
}

/// Inter is variable, so bold is a real instance (synthetic bold is unsupported).
fn inter(fixture: &Fixture, weight: gpui::FontWeight) -> FontId {
    let mut font = gpui::font("Inter Variable");
    font.weight = weight;
    fixture.engine.parley.font_id(&font).unwrap()
}

fn bold_font(fixture: &Fixture) -> FontId {
    inter(fixture, gpui::FontWeight::BOLD)
}

fn two_runs(fixture: &Fixture, text: &str, split: usize) -> TypesetSpec {
    let mut spec = fixture.spec(text);
    spec.fonts = Arc::new([
        FontRun {
            len: split,
            font_id: inter(fixture, gpui::FontWeight::NORMAL),
        },
        FontRun {
            len: text.len() - split,
            font_id: bold_font(fixture),
        },
    ]);
    spec
}

#[test]
fn styled_runs_shape_with_their_own_fonts_and_cache_separately() {
    let fixture = Fixture::new();
    let text = "regular then bold text";
    let mut plain = fixture.spec(text);
    plain.fonts = Arc::new([FontRun {
        len: text.len(),
        font_id: inter(&fixture, gpui::FontWeight::NORMAL),
    }]);
    let plain = fixture.fit(&nowrap(plain, None), AvailableSpace::MaxContent);
    let styled = fixture.fit(
        &nowrap(two_runs(&fixture, text, "regular ".len()), None),
        AvailableSpace::MaxContent,
    );
    assert!(!Arc::ptr_eq(&plain.shaped.shape, &styled.shaped.shape));
    assert!(
        styled.size.width > plain.size.width,
        "bold glyphs are wider"
    );
    let layout = fixture
        .engine
        .layout(&styled.shaped, None, styled.align)
        .unwrap();
    let fonts: Vec<_> = layout.runs().iter().map(|run| run.font_id).collect();
    assert!(fonts.len() >= 2 && fonts.windows(2).any(|pair| pair[0] != pair[1]));
}

#[test]
fn truncation_maps_shown_text_back_to_styled_runs() {
    let fixture = Fixture::new();
    let split = "The quick ".len();
    let bold = bold_font(&fixture);
    for overflow in [
        OverflowKey::End(ellipsis()),
        OverflowKey::Start(ellipsis()),
        OverflowKey::Middle(ellipsis()),
    ] {
        let spec = nowrap(two_runs(&fixture, FOX, split), Some(overflow.clone()));
        let fitted = fixture.fit(&spec, AvailableSpace::Definite(px(140.0)));
        let shown = fitted.shaped.shape.source().to_owned();
        let pieces = &fitted.pieces;
        // Pieces cover the shown text without gaps.
        let mut end = 0;
        for piece in pieces.iter() {
            assert_eq!(piece.shown.start, end, "{overflow:?}");
            end = piece.shown.end;
        }
        assert_eq!(end, shown.len());
        // Copied pieces reproduce the source bytes they claim.
        for piece in pieces.iter().filter(|piece| piece.copied) {
            assert_eq!(
                &shown[piece.shown.clone()],
                &FOX[piece.source..piece.source + piece.shown.len()]
            );
        }
        // Fonts follow the source runs: the affix takes its neighbor's font.
        let fonts = mapped_fonts(&spec.fonts, pieces);
        assert_eq!(fonts.iter().map(|run| run.len).sum::<usize>(), shown.len());
        let affix = shown.find('…').unwrap();
        let affix_font = font_at(&fonts, affix);
        assert_eq!(
            affix_font,
            font_at(&spec.fonts, source_index(pieces, affix))
        );
        // Every shown character keeps the font of the source character it maps to.
        for (index, _) in shown.char_indices() {
            assert_eq!(
                font_at(&fonts, index),
                font_at(&spec.fonts, source_index(pieces, index)),
                "{overflow:?}: {shown} at {index}"
            );
        }
        // Start and middle cuts keep the bold tail ("…lazy dog").
        if !matches!(overflow, OverflowKey::End(_)) {
            assert_eq!(font_at(&fonts, shown.len() - 1), bold, "{shown}");
        }
        // The bold source range maps to exactly the shown bytes in the bold font,
        // apart from an affix inside it.
        let bold_shown: usize = shown_ranges(pieces, split..FOX.len())
            .iter()
            .map(|range| range.len())
            .sum();
        let bold_bytes: usize = fonts
            .iter()
            .filter(|run| run.font_id == bold)
            .map(|run| run.len)
            .sum();
        assert_eq!(bold_shown, bold_bytes, "{overflow:?}: {shown}");
    }
}

#[test]
fn highlights_merge_over_the_inherited_style() {
    let base = gpui::TextStyle {
        color: gpui::black(),
        ..Default::default()
    };
    let red = gpui::red();
    let highlights = [
        (
            4..9,
            HighlightStyle {
                font_weight: Some(gpui::FontWeight::BOLD),
                ..Default::default()
            },
        ),
        (
            10..15,
            HighlightStyle {
                color: Some(red),
                underline: Some(UnderlineStyle {
                    thickness: px(1.0),
                    ..Default::default()
                }),
                background_color: Some(gpui::yellow()),
                ..Default::default()
            },
        ),
    ];
    let runs = typeset("The quick brown fox")
        .with_highlights(highlights)
        .source_runs(&base);
    let lens: Vec<_> = runs.iter().map(|run| run.len).collect();
    assert_eq!(lens, [4, 5, 1, 5, 4]);
    assert_eq!(runs[1].font.weight, gpui::FontWeight::BOLD);
    assert_eq!(runs[0].font.weight, base.font_weight);
    assert_eq!(runs[3].color, base.color.blend(red));
    assert!(runs[3].underline.is_some() && runs[3].background_color.is_some());
    assert!(runs[2].underline.is_none());
    // Explicit runs replace the inherited style.
    let explicit = vec![
        base.to_run(3),
        base.clone()
            .highlight(HighlightStyle {
                color: Some(red),
                ..Default::default()
            })
            .to_run(16),
    ];
    assert_eq!(
        typeset("The quick brown fox")
            .with_runs(explicit.clone())
            .source_runs(&base),
        explicit
    );
}

const HEBREW: &[u8] = include_bytes!("../../tests/fonts/NotoSansHebrew.ttf");
const SHALOM: &str = "שלום עולם";

fn has_missing_glyphs(layout: &ParagraphLayout) -> bool {
    layout
        .runs()
        .iter()
        .flat_map(|run| &run.glyphs)
        .any(|glyph| glyph.id.0 == 0)
}

/// A backend without the Hebrew fallback its text style names.
fn backend_without_hebrew() -> Arc<ParleyTextSystem> {
    Arc::new(ParleyTextSystem::new(fonts(), "IBM Plex Sans").unwrap())
}

#[test]
fn adding_a_fallback_font_reshapes_cached_text() {
    let parley = backend_without_hebrew();
    let font_id = parley.font_id(&font()).unwrap();
    let fixture = Fixture {
        engine: TypesetEngine::new(parley.clone()),
        font: font_id,
    };
    let spec = nowrap(fixture.spec(SHALOM), None);
    let layout_of = |fitted: &Fitted| {
        fixture
            .engine
            .layout(&fitted.shaped, None, fitted.align)
            .unwrap()
    };
    let before = fixture.fit(&spec, AvailableSpace::MaxContent);
    assert!(
        has_missing_glyphs(&layout_of(&before)),
        "no Hebrew font yet"
    );

    parley.add_fonts(vec![HEBREW.into()]).unwrap();
    // The descriptor keeps its FontId, so only the font generation can tell.
    assert_eq!(parley.font_id(&font()).unwrap(), font_id);
    let after = fixture.fit(&spec, AvailableSpace::MaxContent);
    assert!(!Arc::ptr_eq(&before.shaped.shape, &after.shaped.shape));
    assert!(!has_missing_glyphs(&layout_of(&after)), "fallback applies");

    // The new results are cached again until the next font change.
    let calls = fixture.shape_calls();
    fixture.fit(&spec, AvailableSpace::MaxContent);
    assert_eq!(fixture.shape_calls(), calls);
}

#[test]
fn element_redrawn_after_font_loading_uses_the_new_fallback() {
    let parley = backend_without_hebrew();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, parley.clone());
    cx.update(|cx| install(parley.clone(), cx));
    let visual = cx.add_empty_window();
    let draw = |visual: &mut VisualTestContext| {
        visual.draw(
            point(px(0.0), px(0.0)),
            size(
                AvailableSpace::Definite(px(400.0)),
                AvailableSpace::MinContent,
            ),
            |_, _| {
                div().flex().items_start().child(
                    div()
                        .debug_selector(|| "hebrew".into())
                        .font(font())
                        .text_size(px(16.0))
                        .line_height(LINE_HEIGHT)
                        .whitespace_nowrap()
                        .child(typeset(SHALOM)),
                )
            },
        );
        visual.debug_bounds("hebrew").unwrap().size.width
    };
    let missing = draw(visual);
    let calls = parley.shape_calls();
    visual.update(|_, cx| cx.text_system().add_fonts(vec![HEBREW.into()]).unwrap());
    let loaded = draw(visual);
    assert!(parley.shape_calls() > calls, "redraw reshapes");
    assert_ne!(missing, loaded, "Hebrew glyphs replace .notdef boxes");
}

#[test]
fn a_crlf_split_by_a_style_boundary_is_one_hard_break() {
    let style = gpui::TextStyle::default();
    let bold = style.clone().highlight(HighlightStyle {
        font_weight: Some(gpui::FontWeight::BOLD),
        ..Default::default()
    });
    // Boundaries between `\r` and `\n`, and a run holding only `\n`.
    for lens in [[4, 4].as_slice(), &[3, 1, 1, 3], &[3, 2, 3]] {
        let runs = lens
            .iter()
            .enumerate()
            .map(|(i, len)| if i % 2 == 0 { &style } else { &bold }.to_run(*len))
            .collect();
        let (text, runs, _) = hard_breaks(&"one\r\ntwo".into(), runs);
        assert_eq!(text.as_ref(), "one\u{2028}two", "{lens:?}");
        assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), text.len());
        assert!(runs.iter().all(|run| run.len > 0), "{lens:?}");
    }
    // The break takes the style of the run holding `\r`.
    let (_, runs, _) = hard_breaks(
        &"one\r\ntwo".into(),
        vec![style.to_run(3), bold.to_run(1), style.to_run(4)],
    );
    let lens: Vec<_> = runs.iter().map(|run| run.len).collect();
    assert_eq!(lens, [3, LINE_SEPARATOR.len_utf8(), 3]);
    assert_eq!(runs[1].font.weight, gpui::FontWeight::BOLD);

    // A highlight never changes paragraph structure.
    let fixture = Fixture::new();
    let plain = typeset("one\r\ntwo").source_runs(&style);
    let highlighted = typeset("one\r\ntwo")
        .with_highlights([(3..4, HighlightStyle::default())])
        .source_runs(&style);
    for runs in [plain, highlighted] {
        let (text, _, _) = hard_breaks(&"one\r\ntwo".into(), runs);
        let fitted = fixture.fit(
            &nowrap(fixture.spec(&text), None),
            AvailableSpace::MaxContent,
        );
        assert_eq!(fitted.size.height, LINE_HEIGHT * 2.0);
    }
}

const THREE_LINES: &str = "one\u{2028}two\u{2028}three";

#[test]
fn unwrapped_text_honors_the_line_clamp() {
    let fixture = Fixture::new();
    let width = AvailableSpace::Definite(px(200.0));
    let mut spec = nowrap(fixture.spec(THREE_LINES), None);
    spec.line_clamp = Some(1);
    let clipped = fixture.fit(&spec, width);
    assert_eq!(clipped.size.height, LINE_HEIGHT, "one allowed line");
    assert_eq!(clipped.shaped.shape.source(), THREE_LINES, "no affix");
    // Paint masks to the allowed lines, not to the element's height.
    let layout = fixture
        .engine
        .layout(&clipped.shaped, None, clipped.align)
        .unwrap();
    assert_eq!(layout.line_count(), 3);
    assert_eq!(clamp_height(&layout, 1), Some(LINE_HEIGHT));
    assert_eq!(clamp_height(&layout, 2), Some(LINE_HEIGHT * 2.0));
    assert_eq!(clamp_height(&layout, 3), None, "nothing hidden");

    // With an overflow affix, hidden lines are dropped and the last kept line
    // ends in the affix, as for wrapped text.
    spec.overflow = Some(OverflowKey::End(ellipsis()));
    spec.line_clamp = Some(2);
    let truncated = fixture.fit(&spec, width);
    assert_eq!(truncated.shaped.shape.source(), "one\u{2028}two…");
    assert_eq!(truncated.size.height, LINE_HEIGHT * 2.0);
    for overflow in [
        OverflowKey::Start(ellipsis()),
        OverflowKey::Middle(ellipsis()),
    ] {
        spec.overflow = Some(overflow);
        let fitted = fixture.fit(&spec, width);
        assert_eq!(fitted.shaped.shape.source(), "one\u{2028}two…");
    }
}

/// Inline start and advance of each laid-out line.
fn line_extents(layout: &ParagraphLayout) -> Vec<(f32, f32)> {
    layout
        .parley_layout()
        .lines()
        .map(|line| (line.metrics().offset, line.metrics().advance))
        .collect()
}

#[test]
fn justify_expands_soft_lines_and_preserves_hard_and_final_lines() {
    let fixture = Fixture::new();
    let width = px(137.);
    for text in [
        "one two three four five six seven eight nine\u{2028}ten",
        "אחת שתיים שלוש ארבע חמש שש שבע שמונה תשע\u{2028}עשר",
    ] {
        let spec = fixture.spec(text);
        let shaped = fixture.fit(&spec, AvailableSpace::Definite(width)).shaped;
        let shape_calls = fixture.shape_calls();
        let start = shaped.shape.layout(width).unwrap();
        let justified = fixture
            .engine
            .layout(&shaped, Some(width), ParagraphAlignment::Justify)
            .unwrap();
        let glyphs = |layout: &ParagraphLayout, range: Range<usize>| {
            layout
                .runs()
                .iter()
                .flat_map(|run| &run.glyphs)
                .filter(|glyph| range.contains(&glyph.index))
                .map(|glyph| (glyph.index, glyph.position.x))
                .collect::<Vec<_>>()
        };
        let lines: Vec<_> = start
            .parley_layout()
            .lines()
            .map(|line| line.text_range())
            .collect();
        assert!(lines.len() >= 3);
        assert_eq!(
            lines,
            justified
                .parley_layout()
                .lines()
                .map(|line| line.text_range())
                .collect::<Vec<_>>()
        );
        let first = lines[0].clone();
        let visible = first.start..first.start + text[first].trim_end().len();
        let natural = glyphs(&start, visible.clone());
        let spread = glyphs(&justified, visible);
        let span = |g: &[(usize, Pixels)]| g.last().unwrap().1 - g.first().unwrap().1;
        assert!(
            span(&spread) > span(&natural) + px(1.),
            "{text}: {natural:?} -> {spread:?}"
        );
        let space = text.find(' ').unwrap();
        let space_bounds = |layout: &ParagraphLayout| {
            let at = |byte_index, affinity| ParagraphPosition {
                byte_index,
                affinity,
            };
            layout
                .selection_bounds(
                    at(space, TextAffinity::Downstream),
                    at(space + 1, TextAffinity::Upstream),
                )
                .unwrap()[0]
        };
        let expanded = space_bounds(&justified);
        assert!(expanded.size.width > space_bounds(&start).size.width);
        let hit = justified.hit_test(expanded.center()).unwrap().byte_index;
        assert!(hit == space || hit == space + 1);
        for range in &lines[lines.len() - 2..] {
            assert_eq!(
                glyphs(&justified, range.clone()),
                glyphs(&start, range.clone())
            );
        }
        let unbounded = |alignment| shaped.shape.layout_with_alignment(None, alignment).unwrap();
        assert_eq!(
            glyphs(&unbounded(ParagraphAlignment::Justify), 0..text.len()),
            glyphs(&unbounded(ParagraphAlignment::Start), 0..text.len())
        );
        let again = fixture
            .engine
            .layout(&shaped, Some(width), ParagraphAlignment::Justify)
            .unwrap();
        assert!(Arc::ptr_eq(&again, &justified));
        assert_eq!(fixture.shape_calls(), shape_calls);
    }
}

#[test]
fn typeset_alignment_overrides_inherited_alignment_without_reshaping() {
    let parley = backend();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, parley.clone());
    cx.update(|cx| install(parley, cx));
    let visual = cx.add_empty_window();
    let draw = |visual: &mut VisualTestContext, alignment: Option<ParagraphAlignment>| {
        visual.draw(gpui::Point::default(), size(px(150.), px(100.)), |_, _| {
            let mut label = typeset(FOX);
            if let Some(alignment) = alignment {
                label = label.alignment(alignment);
            }
            div().font(font()).text_center().child(label)
        });
    };
    draw(visual, None);
    let shape_count = visual.update(|_, cx| {
        let engine = cx.global::<TypesetEngine>();
        assert!(!engine.caches().layouts.entries.is_empty());
        assert!(
            engine
                .caches()
                .layouts
                .entries
                .keys()
                .all(|(_, _, a)| *a == ParagraphAlignment::Center)
        );
        engine.parley.shape_calls()
    });
    draw(visual, Some(ParagraphAlignment::Justify));
    visual.update(|_, cx| {
        let engine = cx.global::<TypesetEngine>();
        assert!(
            engine
                .caches()
                .layouts
                .entries
                .keys()
                .any(|(_, _, a)| *a == ParagraphAlignment::Justify)
        );
        assert_eq!(engine.parley.shape_calls(), shape_count);
    });
}

#[test]
fn unwrapped_lines_align_individually() {
    let fixture = Fixture::new();
    let layout_for = |text: &str, align, direction| {
        let mut spec = nowrap(fixture.spec(text), None);
        spec.align = align;
        spec.options.direction = direction;
        let fitted = fixture.fit(&spec, AvailableSpace::MaxContent);
        fixture
            .engine
            .layout(&fitted.shaped, None, fitted.align)
            .unwrap()
    };
    let close = |a: f32, b: f32| (a - b).abs() < 0.5;

    let centered = layout_for(
        "long heading\u{2028}x",
        ParagraphAlignment::Center,
        TextDirection::Auto,
    );
    let width = f32::from(centered.content_width());
    let lines = line_extents(&centered);
    for (offset, advance) in &lines {
        assert!(close(offset + advance / 2.0, width / 2.0), "{lines:?}");
    }
    assert!(lines[1].0 > lines[0].0 + 10.0, "short line is inset");

    let rtl = layout_for(
        "שלום עולם ארוך\u{2028}אב",
        ParagraphAlignment::Start,
        TextDirection::RightToLeft,
    );
    let width = f32::from(rtl.content_width());
    let lines = line_extents(&rtl);
    for (offset, advance) in &lines {
        assert!(close(offset + advance, width), "right edge: {lines:?}");
    }

    let ltr_end = layout_for("long heading\u{2028}x", ParagraphAlignment::End, TextDirection::Auto);
    let width = f32::from(ltr_end.content_width());
    for (offset, advance) in line_extents(&ltr_end) {
        assert!(close(offset + advance, width));
    }
    // Start-aligned left-to-right lines share the left edge.
    let ltr = layout_for(
        "long heading\u{2028}x",
        ParagraphAlignment::Start,
        TextDirection::Auto,
    );
    assert!(
        line_extents(&ltr)
            .iter()
            .all(|(offset, _)| close(*offset, 0.0))
    );
}

#[test]
fn unwrapped_truncation_cuts_each_hard_line_on_its_own() {
    let fixture = Fixture::new();
    let limit = px(140.0);
    let source = "short\u{2028}very long second line that overflows";
    let cases = [
        (OverflowKey::End(ellipsis()), "short\u{2028}very", None),
        (
            OverflowKey::Start(ellipsis()),
            "short\u{2028}…",
            Some("overflows"),
        ),
        (
            OverflowKey::Middle(ellipsis()),
            "short\u{2028}very",
            Some("flows"),
        ),
    ];
    for (overflow, prefix, suffix) in cases {
        let spec = nowrap(fixture.spec(source), Some(overflow.clone()));
        let fitted = fixture.fit(&spec, AvailableSpace::Definite(limit));
        let shown = fitted.shaped.shape.source();
        assert!(shown.starts_with(prefix), "{overflow:?}: {shown}");
        if let Some(suffix) = suffix {
            assert!(shown.ends_with(suffix), "{overflow:?}: {shown}");
        }
        assert_eq!(shown.matches('…').count(), 1, "only the long line: {shown}");
        assert_eq!(fitted.size, size(limit, LINE_HEIGHT * 2.0));
        let layout = fixture
            .engine
            .layout(&fitted.shaped, None, fitted.align)
            .unwrap();
        assert_eq!(layout.line_count(), 2);
        assert!(layout.content_width() <= limit, "{shown}");
        // Pieces cover the shown text and copy the bytes they claim.
        let mut end = 0;
        for piece in fitted.pieces.iter() {
            assert_eq!(piece.shown.start, end);
            end = piece.shown.end;
            if piece.copied {
                assert_eq!(
                    &shown[piece.shown.clone()],
                    &source[piece.source..piece.source + piece.shown.len()]
                );
            }
        }
        assert_eq!(end, shown.len());
    }
    // Every line too long: each keeps its own start.
    let spec = nowrap(
        fixture.spec(&format!("{FOX}\u{2028}{FOX}")),
        Some(OverflowKey::End(ellipsis())),
    );
    let shown = fixture.fit(&spec, AvailableSpace::Definite(limit));
    let shown = shown.shaped.shape.source();
    let lines: Vec<_> = shown.split('\u{2028}').collect();
    assert_eq!(lines.len(), 2, "{shown}");
    assert!(
        lines
            .iter()
            .all(|line| line.starts_with("The") && line.ends_with('…'))
    );
}

fn draw_styled(visual: &mut VisualTestContext) {
    visual.draw(
        point(px(0.0), px(0.0)),
        size(
            AvailableSpace::Definite(px(600.0)),
            AvailableSpace::MinContent,
        ),
        |_, _| {
            let bold = HighlightStyle {
                font_weight: Some(gpui::FontWeight::BOLD),
                ..Default::default()
            };
            let decorated = HighlightStyle {
                color: Some(gpui::red()),
                background_color: Some(gpui::yellow()),
                underline: Some(UnderlineStyle {
                    thickness: px(1.0),
                    ..Default::default()
                }),
                strikethrough: Some(gpui::StrikethroughStyle {
                    thickness: px(1.0),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let cell = |selector: &'static str| {
                div()
                    .debug_selector(move || selector.into())
                    .font_family("Inter Variable")
                    .text_size(px(16.0))
                    .line_height(LINE_HEIGHT)
                    .whitespace_nowrap()
            };
            div()
                .flex()
                .flex_col()
                .items_start()
                .child(cell("plain").child(typeset(FOX)))
                .child(cell("bold").child(typeset(FOX).with_highlights([(4..15, bold)])))
                .child(
                    cell("decorated")
                        .w(px(140.0))
                        .truncate()
                        .child(typeset(FOX).with_highlights([(4..9, bold), (10..15, decorated)])),
                )
        },
    );
}

#[test]
fn element_shapes_and_paints_highlighted_runs() {
    let parley = backend();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, parley.clone());
    cx.update(|cx| install(parley.clone(), cx));
    let visual = cx.add_empty_window();
    draw_styled(visual);
    let plain = visual.debug_bounds("plain").unwrap().size;
    let bold = visual.debug_bounds("bold").unwrap().size;
    assert!(bold.width > plain.width, "bold highlight reaches shaping");
    assert_eq!(bold.height, plain.height);
    assert_eq!(
        visual.debug_bounds("decorated").unwrap().size,
        size(px(140.0), LINE_HEIGHT),
        "decorated, truncated cell paints without errors"
    );
    // Without an engine the same highlights render through StyledText.
    let mut cx = TestAppContext::build_with_text_system(
        TestDispatcher::new(0),
        None,
        backend() as Arc<dyn gpui::PlatformTextSystem>,
    );
    let visual = cx.add_empty_window();
    draw_styled(visual);
    let fallback = visual.debug_bounds("bold").unwrap().size;
    assert!(fallback.width > visual.debug_bounds("plain").unwrap().size.width);
}

// ---- install_text_layout: plain GPUI text laid out by this engine ----

const WRAPPED_HEBREW: &str = "אחת שתיים שלוש ארבע חמש שש שבע שמונה";

#[test]
fn drag_and_copy_read_only_text_in_logical_order() {
    use gpui::{Context, Modifiers, MouseButton, Render};
    const MIXED: &str = "Report אבג مرحبا 42\r\nNext row דוח 75";
    struct Labels;
    impl Render for Labels {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .font(font())
                .text_size(px(16.))
                .line_height(LINE_HEIGHT)
                .child(
                    div()
                        .w(px(100.))
                        .debug_selector(|| "wrapped".into())
                        .child(typeset(MIXED).selectable("report")),
                )
                .child(
                    div()
                        .w(px(88.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .debug_selector(|| "cut".into())
                        .child(typeset(FOX).selectable("summary")),
                )
                .child(
                    div()
                        .w(px(180.))
                        .line_clamp(2)
                        .debug_selector(|| "clamp".into())
                        .child(typeset("one\r\nשתיים\r\nHIDDEN").selectable("two-lines")),
                )
        }
    }
    let parley = backend();
    let mut cx =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, parley.clone());
    cx.update(|cx| install(parley, cx));
    let (_, visual) = cx.add_window_view(|_, _| Labels);
    let wrapped = visual.debug_bounds("wrapped").unwrap();
    assert!(wrapped.size.height > LINE_HEIGHT * 2.);
    let start = wrapped.origin + point(px(0.1), px(3.));
    let after = point(start.x, wrapped.bottom() + px(1.));
    let left = MouseButton::Left;
    let mods = Modifiers::default();
    visual.simulate_mouse_down(start, left, mods);
    visual.simulate_mouse_move(after, left, mods);
    visual.simulate_mouse_up(after, left, mods);
    visual.simulate_keystrokes("secondary-c");
    let clipboard = |visual: &mut VisualTestContext| {
        visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
    };
    assert_eq!(clipboard(visual).as_deref(), Some(MIXED));

    // Start inside a RTL run on the first line and drag onto the final line.
    let fixture = Fixture::new();
    let (normalized, _, breaks) = hard_breaks(
        &MIXED.into(),
        vec![TextStyle::default().to_run(MIXED.len())],
    );
    let fit = fixture.fit(
        &fixture.spec(&normalized),
        AvailableSpace::Definite(wrapped.size.width),
    );
    let layout = prepare(&fixture.engine, &fit, wrapped.size.width)
        .unwrap()
        .layout;
    let start_byte = MIXED.find('ב').unwrap();
    let end_byte = MIXED.find("75").unwrap() + 1;
    let caret = |index| {
        let caret = layout
            .caret_bounds(ParagraphPosition {
                byte_index: breaks.to_normalized(index),
                affinity: TextAffinity::Downstream,
            })
            .unwrap();
        wrapped.origin + point(caret.origin.x, caret.center().y)
    };
    visual.simulate_mouse_down(caret(start_byte), left, mods);
    visual.simulate_mouse_move(caret(end_byte), left, mods);
    visual.simulate_mouse_up(caret(end_byte), left, mods);
    visual.simulate_keystrokes("secondary-c");
    assert_eq!(
        clipboard(visual).as_deref(),
        Some(&MIXED[start_byte..end_byte])
    );

    // Drag backwards across a middle cut. Only the kept prefix and suffix copy.
    let cut = visual.debug_bounds("cut").unwrap();
    let end = point(cut.right() - px(0.1), cut.center().y);
    visual.simulate_mouse_down(end, left, mods);
    visual.simulate_mouse_up(cut.origin, left, mods);
    visual.simulate_keystrokes("secondary-c");
    let kept = clipboard(visual).unwrap();
    assert!(kept.starts_with('T') && kept.ends_with('g'), "{kept:?}");
    assert!(kept.len() < FOX.len() && !kept.contains('…'), "{kept:?}");
    assert!(
        (1..kept.len())
            .any(|split| FOX.starts_with(&kept[..split]) && FOX.ends_with(&kept[split..]))
    );

    let clamp = visual.debug_bounds("clamp").unwrap();
    visual.simulate_mouse_down(clamp.origin + point(px(0.1), px(3.)), left, mods);
    visual.simulate_mouse_up(
        clamp.bottom_right() + point(px(0.), LINE_HEIGHT),
        left,
        mods,
    );
    visual.simulate_keystrokes("secondary-c");
    let copied = clipboard(visual).unwrap();
    assert_eq!(copied, "one\r\nשתיים");
}

#[test]
fn reverse_drag_copies_provider_text_and_paints_visible_fragments() {
    use gpui::{Context, MouseButton, Render, StyledText, TextLayout};

    const WRAPPED: &str = "Report אבגד مرحبا and totals\r\nNext row דוח 75 EUR";
    const CUT: &str =
        "Report אבגד hidden middle price 40 EUR\r\nTotal مرحبا hidden middle price 32 EUR";
    struct Labels(Rc<RefCell<Vec<TextLayout>>>);
    impl Render for Labels {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let wrapped = StyledText::new(WRAPPED);
            let cut = StyledText::new(CUT);
            self.0
                .replace(vec![wrapped.layout().clone(), cut.layout().clone()]);
            div()
                .p_4()
                .flex()
                .flex_col()
                .items_start()
                .font(font())
                .text_size(px(16.))
                .line_height(LINE_HEIGHT)
                .child(div().w(px(145.)).child(selectable_text("report", wrapped)))
                .child(
                    div()
                        .w(px(110.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis_middle()
                        .child(selectable_text("total", cut)),
                )
        }
    }
    let (mut cx, _) = provider_app();
    let layouts = Rc::new(RefCell::new(Vec::new()));
    let (_, visual) = cx.add_window_view(|_, _| Labels(layouts.clone()));
    let wrapped = layouts.borrow()[0].clone();
    let cut = layouts.borrow()[1].clone();
    let drag_copy = |visual: &mut VisualTestContext, from, to| {
        let left = MouseButton::Left;
        visual.simulate_mouse_down(from, left, Default::default());
        visual.simulate_mouse_move(to, left, Default::default());
        visual.simulate_mouse_up(to, left, Default::default());
        visual.simulate_keystrokes("secondary-c");
        visual
            .update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
            .unwrap()
    };
    let start = WRAPPED.find('ב').unwrap();
    let end = WRAPPED.find("75").unwrap() + 1;
    let at = |index| wrapped.position_for_index(index).unwrap() + point(px(0.), LINE_HEIGHT / 2.);
    assert!(at(end).y - at(start).y >= LINE_HEIGHT * 2.);
    assert_eq!(drag_copy(visual, at(end), at(start)), WRAPPED[start..end]);
    let selection = wrapped.selection_for_range(start..end).unwrap();
    assert!(selection.bounds.len() >= 3);
    for rect in &selection.bounds {
        assert!(wrapped.bounds().contains(&rect.center()));
    }
    visual.update(|window, _| {
        let quads = window.painted_quads();
        for rect in &selection.bounds {
            let bounds = rect.scale(window.scale_factor());
            assert!(
                quads.iter().any(|quad| {
                    [
                        (quad.bounds.left(), bounds.left()),
                        (quad.bounds.right(), bounds.right()),
                        (quad.bounds.top(), bounds.top()),
                        (quad.bounds.bottom(), bounds.bottom()),
                    ]
                    .iter()
                    .all(|(a, b)| (a.0 - b.0).abs() <= 0.51)
                }),
                "missing highlight {rect:?}"
            );
        }
    });
    let split = wrapped.selection_for_range(1..start).unwrap();
    assert!(
        split
            .bounds
            .windows(2)
            .any(|pair| pair[0].top() == pair[1].top()
                && (pair[0].right() < pair[1].left() || pair[1].right() < pair[0].left()))
    );
    assert!(wrapped.selection_for_range(start + 1..end).is_none());
    assert_eq!(
        wrapped.selection_for_range(start..start),
        Some(Default::default())
    );

    let mut expected = Vec::new();
    for (line, shown) in CUT.split("\r\n").zip(cut.wrapped_text().lines()) {
        let (prefix, suffix) = shown.split_once('…').expect("each row has a middle cut");
        assert!(line.starts_with(prefix) && line.ends_with(suffix));
        assert!(!prefix.is_empty() && !suffix.is_empty());
        expected.push(format!("{prefix}{suffix}"));
    }
    assert_eq!(expected.len(), 2);
    let bounds = cut.bounds();
    let from = point(bounds.right() - px(0.1), bounds.bottom() - LINE_HEIGHT / 2.);
    let to = bounds.origin + point(px(0.1), LINE_HEIGHT / 2.);
    assert_eq!(drag_copy(visual, from, to), expected.join("\r\n"));
    let hidden = CUT.find("hidden").unwrap();
    assert_eq!(
        cut.selection_for_range(hidden..hidden + 6),
        Some(Default::default())
    );
}

/// A test app with this backend and `install_text_layout`, plus a drawing
/// helper returning each plain text element's `TextLayout`.
fn provider_app() -> (TestAppContext, Arc<ParleyTextSystem>) {
    let parley = backend();
    let cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, parley.clone());
    cx.update(|cx| install_text_layout(parley.clone(), cx));
    (cx, parley)
}

/// Draws `text` as plain GPUI text in a `width`-wide box styled by `style`,
/// at (10, 20), and returns its layout.
fn draw_plain(
    visual: &mut VisualTestContext,
    text: &'static str,
    width: Pixels,
    style: impl FnOnce(gpui::Div) -> gpui::Div,
) -> gpui::TextLayout {
    let element = gpui::StyledText::new(text);
    let layout = element.layout().clone();
    visual.draw(
        point(px(10.0), px(20.0)),
        size(
            AvailableSpace::Definite(px(600.0)),
            AvailableSpace::MinContent,
        ),
        |_, _| {
            div().flex().items_start().child(
                style(
                    div()
                        .w(width)
                        .font(font())
                        .text_size(px(16.0))
                        .line_height(LINE_HEIGHT),
                )
                .child(element),
            )
        },
    );
    layout
}

#[test]
fn provider_selection_excludes_clamped_lines_and_their_separator() {
    let (mut cx, _) = provider_app();
    let visual = cx.add_empty_window();
    let text = "one\r\nשתיים\r\nHIDDEN";
    let layout = draw_plain(visual, text, px(180.), |div| div.line_clamp(2));
    let selection = layout.selection_for_range(0..text.len()).unwrap();
    let copied: String = selection
        .source_ranges
        .iter()
        .map(|r| &text[r.clone()])
        .collect();
    assert_eq!(copied, "one\r\nשתיים");
    let hidden = text.find("HIDDEN").unwrap();
    assert_eq!(
        layout.selection_for_range(hidden..text.len()),
        Some(Default::default())
    );
}

#[test]
fn plain_text_provider_applies_direction_changes_in_the_same_window() {
    let (mut cx, _) = provider_app();
    let window = cx.add_empty_window();
    for (policy, expected) in [
        (TextLayoutDirection::Auto, [false, false]),
        (TextLayoutDirection::AutoOr(BaseDir::Rtl), [true, false]),
        (TextLayoutDirection::Fixed(BaseDir::Rtl), [true, true]),
        (TextLayoutDirection::Auto, [false, false]),
    ] {
        window.update(|_, cx| set_text_layout_direction(policy, cx));
        for (text, rtl) in ["42", "Luma הגדרות"].into_iter().zip(expected) {
            let layout = draw_plain(window, text, px(280.), |div| div.text_left());
            let start = layout.position_for_index(0).unwrap();
            assert_eq!(
                start.x > layout.bounds().center().x,
                rtl,
                "{policy:?}: {text}"
            );
        }
    }
}

#[test]
fn plain_text_wraps_right_to_left_in_logical_order() {
    let (mut cx, _) = provider_app();
    let visual = cx.add_empty_window();
    let layout = draw_plain(visual, WRAPPED_HEBREW, px(120.0), |div| div);
    let bounds = layout.bounds();
    assert!(bounds.size.height >= LINE_HEIGHT * 3.0, "wraps");
    assert!(layout.line_layouts().is_empty(), "no flat lines");

    // The first word starts the first line, at the right edge.
    let first = layout.position_for_index(0).unwrap();
    assert_eq!(first.y, bounds.top());
    assert!(first.x > bounds.center().x, "{first:?} in {bounds:?}");
    // Word starts go down the lines in logical order.
    let tops: Vec<_> = std::iter::once(0)
        .chain(WRAPPED_HEBREW.match_indices(' ').map(|(ix, _)| ix + 1))
        .map(|ix| layout.position_for_index(ix).unwrap().y)
        .collect();
    assert!(tops.windows(2).all(|pair| pair[0] <= pair[1]), "{tops:?}");
    assert!(tops.last().unwrap() > &bounds.top());

    // A hit just inside the top-right corner is the first character.
    let hit = layout.index_for_position(point(bounds.right() - px(2.0), bounds.top() + px(5.0)));
    assert_eq!(hit, Ok(0));
    assert_eq!(
        layout.index_for_position(point(bounds.right() + px(50.0), bounds.top())),
        Err(0),
        "outside the element"
    );

    let wrapped = layout.wrapped_text();
    assert!(wrapped.starts_with("אחת"), "{wrapped:?}");
    assert_eq!(
        wrapped.lines().count(),
        tops.iter().collect::<std::collections::BTreeSet<_>>().len()
    );
    assert_eq!(
        wrapped
            .replace('\n', " ")
            .split_whitespace()
            .collect::<Vec<_>>(),
        WRAPPED_HEBREW.split_whitespace().collect::<Vec<_>>()
    );
}

#[test]
fn plain_text_matches_typeset_sizes() {
    let (mut cx, _) = provider_app();
    let visual = cx.add_empty_window();
    visual.draw(
        point(px(0.0), px(0.0)),
        size(
            AvailableSpace::Definite(px(900.0)),
            AvailableSpace::MinContent,
        ),
        |_, _| {
            let cell = |selector: &'static str, width: Pixels| {
                div()
                    .debug_selector(move || selector.into())
                    .w(width)
                    .font(font())
                    .text_size(px(16.0))
                    .line_height(LINE_HEIGHT)
            };
            let pair = |name: &'static str, style: fn(gpui::Div) -> gpui::Div| {
                [
                    style(cell(name, px(140.0))).child(WRAPPED_HEBREW),
                    style(cell(name.strip_prefix("plain-").unwrap_or(name), px(140.0)))
                        .child(typeset(WRAPPED_HEBREW)),
                ]
            };
            div()
                .flex()
                .items_start()
                .children(pair("plain-wrap", |div| div))
                .children(pair("plain-clamp", |div| div.line_clamp(2).text_ellipsis()))
                .children(pair("plain-truncate", |div| div.truncate()))
        },
    );
    for name in ["wrap", "clamp", "truncate"] {
        let plain = format!("plain-{name}").leak();
        assert_eq!(
            visual.debug_bounds(plain).unwrap().size,
            visual.debug_bounds(name).unwrap().size,
            "{name}"
        );
    }
}

#[test]
fn hard_breaks_map_back_to_source_indices() {
    let (mut cx, _) = provider_app();
    let visual = cx.add_empty_window();
    for (text, second_line) in [("ab\ncd", 3), ("ab\r\ncd", 4)] {
        let layout = draw_plain(visual, text, px(300.0), |div| div);
        let bounds = layout.bounds();
        assert_eq!(bounds.size.height, LINE_HEIGHT * 2.0, "{text:?}");
        let start = layout.position_for_index(second_line).unwrap();
        assert_eq!(start.y, bounds.top() + LINE_HEIGHT, "{text:?}");
        assert_eq!(
            layout.index_for_position(start + point(px(1.0), px(5.0))),
            Ok(second_line),
            "{text:?}"
        );
        assert_eq!(layout.wrapped_text(), "ab\ncd");
    }
}

#[test]
fn truncated_plain_text_maps_hits_to_the_full_text() {
    let (mut cx, _) = provider_app();
    let visual = cx.add_empty_window();
    let layout = draw_plain(visual, FOX, px(140.0), |div| div.truncate());
    let bounds = layout.bounds();
    assert_eq!(bounds.size.height, LINE_HEIGHT);
    assert_eq!(layout.text(), FOX, "full text");
    assert_eq!(
        layout.index_for_position(point(bounds.left() + px(1.0), bounds.top() + px(5.0))),
        Ok(0)
    );
    assert!(
        layout.position_for_index(FOX.len() - 1).is_none(),
        "hidden by truncation"
    );
    assert!(
        layout.wrapped_text().ends_with('…'),
        "{:?}",
        layout.wrapped_text()
    );
}

#[test]
fn overflow_wrap_breaks_an_unbreakable_word_only_when_asked() {
    use gpui::OverflowWrap;

    let fixture = Fixture::new();
    let word = "Aktualisierungsbenachrichtigungen";
    let mut spec = fixture.spec(word);
    let (_, word_width) = fixture
        .engine
        .shape(
            &spec,
            &spec.text,
            spec.fonts.clone(),
            spec.spans.clone(),
            InlineGeometry {
                icons: spec.icons.clone(),
                badges: spec.badges.clone(),
            },
        )
        .unwrap()
        .shape
        .content_widths();
    // About 90% of the word, like the 199 px box holding the 222 px word.
    let width = px((f32::from(word_width) * 0.9).floor());

    let lines = |fixture: &Fixture, spec: &TypesetSpec| {
        let fitted = fixture.fit(spec, AvailableSpace::Definite(width));
        let layout = fixture
            .engine
            .layout(&fitted.shaped, Some(width), fitted.align)
            .unwrap();
        line_extents(&layout)
    };

    let normal = lines(&fixture, &spec);
    assert_eq!(normal.len(), 1, "a word never breaks by default");
    assert!(normal[0].1 > f32::from(width), "and overflows its box");

    for wrap in [OverflowWrap::Anywhere, OverflowWrap::BreakWord] {
        spec.options.overflow_wrap = wrap;
        let broken = lines(&fixture, &spec);
        assert!(broken.len() > 1, "{wrap:?} breaks the word");
        for (_, advance) in broken {
            assert!(advance <= f32::from(width) + 0.5, "{wrap:?}: {advance}");
        }
    }
}

#[test]
fn overflow_wrap_differs_in_min_content_only() {
    use gpui::OverflowWrap;

    let fixture = Fixture::new();
    let mut spec = fixture.spec("Aktualisierungsbenachrichtigungen");
    let min = |fixture: &Fixture, spec: &TypesetSpec| {
        fixture.fit(spec, AvailableSpace::MinContent).size.width
    };
    let normal = min(&fixture, &spec);
    spec.options.overflow_wrap = OverflowWrap::BreakWord;
    let break_word = min(&fixture, &spec);
    spec.options.overflow_wrap = OverflowWrap::Anywhere;
    let anywhere = min(&fixture, &spec);
    assert_eq!(
        break_word, normal,
        "break-word keeps the word's min-content"
    );
    assert!(anywhere < normal, "anywhere shrinks min-content");
}

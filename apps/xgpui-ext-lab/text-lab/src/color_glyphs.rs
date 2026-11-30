use gpui::{App, Div, Stateful, Window, div, prelude::*, px, rgb};
use xgpui_parley::typeset;

pub(super) const FONT: &[u8] = include_bytes!(
    "../../../../extensions/crates/xgpui-parley/tests/fonts/test_glyphs-glyf_colr_1.ttf"
);
const SAMPLE: &str = "\u{f0e01}\u{f0b00}\u{f0b06}";

pub(super) fn demo(window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let palette = window.use_state(cx, |_, _| 0u16);
    let selected = *palette.read(cx);
    let mut controls = div().flex().gap_2();
    for (index, label) in [(0, "Default"), (1, "Cool"), (2, "Warm")] {
        let palette = palette.clone();
        controls = controls.child(
            div()
                .id(label)
                .debug_selector(move || label.to_string())
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgb(if index == selected {
                    0x315b89
                } else {
                    0x283347
                }))
                .cursor_pointer()
                .child(label)
                .on_click(move |_, _, cx| {
                    palette.update(cx, |value, cx| {
                        *value = index;
                        cx.notify();
                    })
                }),
        );
    }
    let glyphs = |color| {
        div()
            .font_family("COLRv1 Static Test Glyphs")
            .font_palette(selected)
            .text_color(rgb(color))
            .text_size(px(68.))
    };
    div()
        .id("color-glyphs")
        .debug_selector(move || format!("selected-palette-{selected}"))
        .size_full()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .bg(rgb(0x111827))
        .font_family("IBM Plex Sans")
        .text_color(rgb(0xeff4fc))
        .child(div().text_size(px(24.)).child("Color glyph palettes"))
        .child(controls)
        .child("Switch palettes to recolor the rings and the gradient edges. The gradient center and solid square use each row’s text color.")
        .child("Plain text · mint foreground")
        .child(glyphs(0x68edbb).child(SAMPLE))
        .child("typeset() · pink foreground")
        .child(glyphs(0xfc87c4).child(typeset(SAMPLE)))
}

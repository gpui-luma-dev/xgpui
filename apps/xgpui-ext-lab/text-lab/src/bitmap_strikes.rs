use gpui::{Div, Stateful, div, prelude::*, px, rgb};
use xgpui_parley::typeset;

pub(super) const FONT: &[u8] =
    include_bytes!("../../../../extensions/crates/xgpui-parley/tests/fonts/cozette.otb");

pub(super) fn demo(scale_factor: f32) -> Stateful<Div> {
    let sample = |ppem, color| {
        div()
            .font_family("Cozette")
            .text_color(rgb(color))
            .text_size(px(ppem / scale_factor))
    };
    div()
        .id("bitmap-strikes")
        .size_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .bg(rgb(0x111827))
        .text_color(rgb(0xeff4fc))
        .font_family("IBM Plex Sans")
        .child(div().text_size(px(24.)).child("Cozette bitmap strikes"))
        .child("13 device pixels per em · native strike")
        .child(sample(13., 0xffffff).child("Sphinx of black quartz, judge my vow."))
        .child("18 device pixels per em · fractional enlargement")
        .child(sample(18., 0xffce85).child("Sphinx of black quartz, judge my vow."))
        .child("39 device pixels per em · drag to select and copy")
        .child(
            sample(39., 0x73e4bd)
                .debug_selector(|| "enlarged-bitmap".into())
                .child(typeset("Agjpq 0123").selectable("bitmap-sample")),
        )
}

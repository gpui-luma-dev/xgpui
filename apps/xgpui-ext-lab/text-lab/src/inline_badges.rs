use gpui::{Div, Stateful, div, prelude::*, px, rgb};
use xgpui_parley::{InlineBadge, typeset};

const SAMPLE: &str = "Release דוח Public Beta is available.";

pub(super) fn demo() -> Stateful<Div> {
    let sample = |id: &'static str| {
        let start = SAMPLE.find("Public Beta").unwrap();
        let label = typeset(SAMPLE)
            .with_inline_badges([InlineBadge::new(
                start..start + "Public Beta".len(),
                rgb(0x365984),
            )])
            .unwrap()
            .selectable(id);
        div().debug_selector(move || id.into()).child(label)
    };
    let card = || div().p_3().bg(rgb(0x1f2937)).text_size(px(20.));
    div()
        .id("inline-badges")
        .size_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .bg(rgb(0x111827))
        .text_color(rgb(0xeff4fc))
        .font_family("IBM Plex Sans")
        .child(div().text_size(px(24.)).child("Passive inline badges"))
        .child("Drag backward across the narrow paragraph and copy. The badge contributes the words “Public Beta” once.")
        .child(card().child(sample("wide-badge")))
        .child(div().text_size(px(14.)).child("Narrow column"))
        .child(card().w(px(175.)).child(sample("wrapped-badge")))
}

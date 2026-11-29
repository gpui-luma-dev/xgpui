use gpui::{Div, Stateful, div, prelude::*, px, rgb, size};
use xgpui_parley::{InlineIcon, typeset};

const REFRESH: &[u8] =
    include_bytes!("../../../../gpui/crates/gpui/examples/image/arrow_circle.svg");
pub(super) const SAMPLE: &str = "Changes saved. Sync again when the connection returns.";

pub(super) fn demo() -> Stateful<Div> {
    let anchor = SAMPLE.find("Sync").unwrap();
    let sample = |id, baseline| {
        let icon = InlineIcon::new(anchor, size(px(24.), px(24.)), REFRESH);
        let icon = match baseline {
            Some(height) => icon.with_baseline(height),
            None => icon,
        };
        typeset(SAMPLE)
            .with_inline_icons([icon])
            .unwrap()
            .selectable(id)
    };
    let card = || div().p_3().bg(rgb(0x1f2937)).text_size(px(20.));
    let instructions = "Drag from the refresh icon to the end of the sentence and copy. \
                        The copied text begins with “Sync”.";
    div()
        .id("inline-icons")
        .size_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .bg(rgb(0x111827))
        .text_color(rgb(0xeff4fc))
        .font_family("IBM Plex Sans")
        .child(div().text_size(px(24.)).child("Passive inline icons"))
        .child(instructions)
        .child(
            div()
                .text_size(px(14.))
                .child("Bottom edge on the baseline"),
        )
        .child(card().child(sample("baseline-icon", None)))
        .child(
            div()
                .text_size(px(14.))
                .child("Narrow column · baseline 18 px from the top"),
        )
        .child(
            card()
                .w(px(190.))
                .child(sample("wrapped-icon", Some(px(18.)))),
        )
}

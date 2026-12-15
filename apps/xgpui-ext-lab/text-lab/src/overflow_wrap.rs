use gpui::{Div, OverflowWrap, Stateful, Styled as _, div, prelude::*, px, rgb};

const WORD: &str = "Aktualisierungsbenachrichtigungen";

/// A 199 px label column beside a value, as on the Localization QA page.
fn row(id: &'static str, wrap: OverflowWrap) -> Div {
    let label = div()
        .id(id)
        .debug_selector(move || id.into())
        .w(px(199.))
        .flex_none()
        .bg(rgb(0x1f2937))
        .child(WORD);
    let label = match wrap {
        OverflowWrap::Normal => label.overflow_wrap_normal(),
        OverflowWrap::Anywhere => label.overflow_wrap_anywhere(),
        OverflowWrap::BreakWord => label.overflow_wrap_break_word(),
    };
    div()
        .flex()
        .gap_2()
        .child(label)
        .child(div().bg(rgb(0x365984)).child("value"))
}

pub(super) fn demo() -> Stateful<Div> {
    div()
        .id("overflow-wrap")
        .size_full()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .bg(rgb(0x111827))
        .text_color(rgb(0xeff4fc))
        .text_size(px(20.))
        .font_family("IBM Plex Sans")
        .child(div().text_size(px(24.)).child("Overflow wrap"))
        .child("Each label is 199 px wide. Run with --backend parley: normal runs into the value beside it; anywhere and break-word break the word inside the box. Native text always breaks mid-word and ignores the property.")
        .child("normal (default)")
        .child(row("overflow-normal", OverflowWrap::Normal))
        .child("anywhere")
        .child(row("overflow-anywhere", OverflowWrap::Anywhere))
        .child("break-word")
        .child(row("overflow-break-word", OverflowWrap::BreakWord))
}

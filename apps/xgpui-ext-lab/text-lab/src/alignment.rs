use gpui::{Div, FontFallbacks, Stateful, div, font, prelude::*, px, rgb};
use xgpui_parley::{ParagraphAlignment, typeset};

pub(super) fn demo() -> Stateful<Div> {
    let mut sample_font = font("IBM Plex Sans");
    sample_font.fallbacks = Some(FontFallbacks::from_fonts(vec!["Noto Sans Hebrew".into()]));
    let english = "The first train leaves the station just after sunrise.\nPlatform four.";
    let hebrew = "הרכבת הראשונה יוצאת מהתחנה קצת אחרי הזריחה.\nרציף ארבע.";
    let hint = "Resize the window to compare line breaks. Justify expands soft-wrapped lines and keeps the last line of each paragraph at its start edge.";
    let mut page = div()
        .id("paragraph-alignment")
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .bg(rgb(0x111827))
        .text_color(rgb(0xeff4fc))
        .font(sample_font)
        .child(div().text_size(px(24.)).child("Paragraph alignment"))
        .child(hint);
    for (label, alignment) in [
        ("Start", ParagraphAlignment::Start),
        ("Center", ParagraphAlignment::Center),
        ("End", ParagraphAlignment::End),
        ("Justify", ParagraphAlignment::Justify),
    ] {
        let mut row = div().flex().gap_3();
        for (text, direction) in [(english, "English"), (hebrew, "Hebrew")] {
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .p_2()
                    .bg(rgb(0x1f2937))
                    .debug_selector(move || format!("{label}-{direction}"))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(0x9ca3af))
                            .child(direction),
                    )
                    .child(typeset(text).alignment(alignment)),
            );
        }
        page = page.child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .child(label)
                .child(row),
        );
    }
    page
}

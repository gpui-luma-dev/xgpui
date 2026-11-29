use gpui::{Div, FontFallbacks, Stateful, div, font, prelude::*, px, rgb};
use xgpui_parley::{ParagraphSpan, TextLanguage, typeset};

pub(super) fn demo() -> Stateful<Div> {
    let mut family = font("IBM Plex Sans");
    family.fallbacks = Some(FontFallbacks::from_fonts(vec!["Noto Sans Arabic".into()]));
    let digits = "۴۵۶۷";
    let sample = "Persian  ۴۵۶۷     Urdu  ۴۵۶۷";
    let urdu = sample.rfind(digits).unwrap();
    let locales = typeset(sample)
        .language(TextLanguage::parse("fa").unwrap())
        .with_spans([ParagraphSpan {
            range: urdu..urdu + digits.len(),
            language: Some(TextLanguage::parse("ur").unwrap()),
            font_size: None,
        }])
        .unwrap();

    let mixed = "Platform 12 departs in 8 minutes.\nCheck the departure board for updates.";
    let platform = mixed.find("12").unwrap();
    let time = mixed.find("8 minutes").unwrap();
    let departures = typeset(mixed)
        .with_spans([
            ParagraphSpan {
                range: platform..platform + 2,
                font_size: Some(px(40.)),
                language: None,
            },
            ParagraphSpan {
                range: time..time + "8 minutes".len(),
                font_size: Some(px(27.)),
                language: None,
            },
        ])
        .unwrap();
    div()
        .id("run-styles").size_full().overflow_y_scroll().p_4()
        .flex().flex_col().gap_3().font(family).bg(rgb(0x111827)).text_color(rgb(0xeff4fc))
        .child(div().text_size(px(24.)).child("Language and font size within a paragraph"))
        .child("Both groups contain the same four digits. The first inherits Persian and the second uses Urdu.")
        .child(div().p_3().bg(rgb(0x1f2937)).text_size(px(26.)).child(locales.selectable("digits")))
        .child("Resize the window or drag across the departure time to inspect wrapping and selection across sizes.")
        .child(div().p_3().bg(rgb(0x1f2937)).text_size(px(16.)).child(
            div().debug_selector(|| "departure-text".into()).child(departures.selectable("departures"))
        ))
}

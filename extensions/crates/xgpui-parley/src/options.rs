//! Paragraph shaping options and reflow alignment for the Parley extension.
use anyhow::{Context, Result};

/// Optional shaping overrides for a nonempty UTF-8 byte range in the original
/// text. Each omitted property inherits its paragraph value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ParagraphSpan {
    /// Half-open UTF-8 byte range in the original text.
    pub range: std::ops::Range<usize>,
    /// Optional content language for this range.
    pub language: Option<TextLanguage>,
    /// Optional finite, positive logical size in pixels.
    pub font_size: Option<gpui::Pixels>,
}

pub(crate) fn validate_spans(text: &str, spans: &[ParagraphSpan]) -> Result<()> {
    let mut end = 0;
    for span in spans {
        anyhow::ensure!(
            span.range.start >= end
                && !span.range.is_empty()
                && text.get(span.range.clone()).is_some(),
            "paragraph spans must be ordered, nonoverlapping UTF-8 ranges within the text"
        );
        if let Some(size) = span.font_size {
            anyhow::ensure!(
                f32::from(size).is_finite() && size > gpui::px(0.),
                "invalid span font size"
            );
        }
        end = span.range.end;
    }
    Ok(())
}

/// Horizontal alignment applied when a shaped paragraph is laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ParagraphAlignment {
    /// Align to the start edge in the paragraph's base direction.
    #[default]
    Start,
    /// Center each line.
    Center,
    /// Align to the end edge in the paragraph's base direction.
    End,
    /// Distribute spare width on soft-wrapped lines. Final lines and lines
    /// ending in a hard break use logical start. Unbounded text uses start.
    Justify,
}

impl ParagraphAlignment {
    pub(crate) fn parley(self) -> parley::Alignment {
        match self {
            Self::Start => parley::Alignment::Start,
            Self::Center => parley::Alignment::Center,
            Self::End => parley::Alignment::End,
            Self::Justify => parley::Alignment::Justify,
        }
    }
}

/// Paragraph-wide options that affect shaping and line breaking.
///
/// Construct with `..Default::default()`; the defaults reproduce
/// [`crate::ParleyTextSystem::prepare_paragraph`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ParagraphOptions {
    /// Base direction; [`TextDirection::Auto`] infers it from the text.
    pub direction: TextDirection,
    /// Content language for shaping and line breaking; `None` leaves it unspecified.
    pub language: Option<TextLanguage>,
    /// Absolute line height; `None` uses the font's own line metrics.
    pub line_height: Option<gpui::Pixels>,
    /// Whether a word wider than the line breaks inside; `Normal` never does.
    pub overflow_wrap: gpui::OverflowWrap,
}

/// Base direction of a paragraph; GPUI's type, re-exported here.
pub use gpui::TextDirection;

/// Parley's value for `overflow_wrap`, or `None` for its default (`Normal`).
pub(crate) fn parley_overflow_wrap(wrap: gpui::OverflowWrap) -> Option<parley::OverflowWrap> {
    match wrap {
        gpui::OverflowWrap::Normal => None,
        gpui::OverflowWrap::Anywhere => Some(parley::OverflowWrap::Anywhere),
        gpui::OverflowWrap::BreakWord => Some(parley::OverflowWrap::BreakWord),
    }
}

pub(crate) fn base_direction(direction: TextDirection) -> parley::BaseDirection {
    match direction {
        TextDirection::Auto => parley::BaseDirection::Auto,
        TextDirection::LeftToRight => parley::BaseDirection::Ltr,
        TextDirection::RightToLeft => parley::BaseDirection::Rtl,
    }
}

/// A content language parsed from a BCP 47 tag.
///
/// Parley keeps the normalized `language[-Script][-REGION]` prefix
/// (`EN-latn-us` becomes `en-Latn-US`); later subtags are validated and discarded.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextLanguage(parley::Language);

impl TextLanguage {
    /// Parse a BCP 47 tag; `-` and `_` are accepted as separators.
    pub fn parse(tag: &str) -> Result<Self> {
        parley::Language::parse(tag)
            .map(Self)
            .with_context(|| format!("invalid language tag {tag:?}"))
    }

    /// The normalized `language[-Script][-REGION]` tag.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub(crate) fn parley(self) -> parley::Language {
        self.0
    }
}

impl std::str::FromStr for TextLanguage {
    type Err = anyhow::Error;

    fn from_str(tag: &str) -> Result<Self> {
        Self::parse(tag)
    }
}

impl std::fmt::Display for TextLanguage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::fmt::Debug for TextLanguage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TextLanguage({:?})", self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_tags_normalize_through_parley() {
        for (input, expected) in [
            ("ar", "ar"),
            ("ur-pk", "ur-PK"),
            ("EN-latn-us", "en-Latn-US"),
            ("sr_cyrl", "sr-Cyrl"),
            ("en-US-u-ca-gregory", "en-US"),
        ] {
            let language = TextLanguage::parse(input).unwrap();
            assert_eq!(language.as_str(), expected, "{input}");
            assert_eq!(language.to_string(), expected);
        }
        assert_eq!(
            TextLanguage::parse("EN-us").unwrap(),
            "en_US".parse().unwrap()
        );
        // Validation follows Parley's parser, which rejects these.
        for input in ["", "english", "zh-yue"] {
            assert!(TextLanguage::parse(input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn defaults_are_automatic_and_unspecified() {
        let options = ParagraphOptions::default();
        assert_eq!(options.direction, TextDirection::Auto);
        assert_eq!(options.language, None);
        assert_eq!(options.line_height, None);
    }
}

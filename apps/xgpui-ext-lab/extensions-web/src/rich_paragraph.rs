use gpui::{prelude::*, *};

#[path = "../../text-lab/src/alignment.rs"]
mod alignment;
#[path = "../../text-lab/src/bitmap_strikes.rs"]
mod bitmap_strikes;
#[path = "../../text-lab/src/color_glyphs.rs"]
mod color_glyphs;
#[path = "../../text-lab/src/inline_badges.rs"]
mod inline_badges;
#[path = "../../text-lab/src/inline_chips.rs"]
mod inline_chips;
#[path = "../../text-lab/src/inline_icons.rs"]
mod inline_icons;
#[path = "../../text-lab/src/run_styles.rs"]
mod run_styles;

#[derive(Clone, Copy)]
pub(super) enum RichParagraph {
    Alignment,
    RunStyles,
    InlineIcons,
    InlineBadges,
    InlineChips,
    ColorGlyphs,
    BitmapStrikes,
}

impl RichParagraph {
    pub(super) fn from_name(name: &str) -> Option<Self> {
        match name {
            "alignment" => Some(Self::Alignment),
            "run-styles" => Some(Self::RunStyles),
            "inline-icons" => Some(Self::InlineIcons),
            "inline-badges" => Some(Self::InlineBadges),
            "inline-chips" => Some(Self::InlineChips),
            "color-glyphs" => Some(Self::ColorGlyphs),
            "bitmap-strikes" => Some(Self::BitmapStrikes),
            _ => None,
        }
    }

    pub(super) fn fixture(self) -> Option<&'static [u8]> {
        match self {
            Self::ColorGlyphs => Some(color_glyphs::FONT),
            Self::BitmapStrikes => Some(bitmap_strikes::FONT),
            _ => None,
        }
    }
}

impl Render for RichParagraph {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match self {
            Self::Alignment => alignment::demo(),
            Self::RunStyles => run_styles::demo(),
            Self::InlineIcons => inline_icons::demo(),
            Self::InlineBadges => inline_badges::demo(),
            Self::InlineChips => inline_chips::demo(window, cx),
            Self::ColorGlyphs => color_glyphs::demo(window, cx),
            Self::BitmapStrikes => bitmap_strikes::demo(window.scale_factor()),
        }
    }
}

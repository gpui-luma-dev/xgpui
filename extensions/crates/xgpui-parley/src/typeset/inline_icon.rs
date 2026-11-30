use super::{Breaks, Piece};
use anyhow::{Result, ensure};
use gpui::{Bounds, Pixels, SharedString, Size, px};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    sync::Arc,
};

/// A passive monochrome SVG inserted before a byte boundary in the original text.
/// It inherits the adjacent text color and contributes no clipboard characters.
#[derive(Clone, Debug)]
pub struct InlineIcon {
    index: usize,
    size: Size<Pixels>,
    baseline: Pixels,
    pub(super) svg: Arc<[u8]>,
    pub(super) atlas_key: SharedString,
}

impl InlineIcon {
    /// Create a box whose bottom edge sits on the text baseline.
    pub fn new(index: usize, size: Size<Pixels>, svg: impl Into<Arc<[u8]>>) -> Self {
        let svg = svg.into();
        let mut hasher = DefaultHasher::new();
        svg.hash(&mut hasher);
        let atlas_key = format!("__binary_svg__{}", hasher.finish()).into();
        Self {
            index,
            size,
            baseline: size.height,
            svg,
            atlas_key,
        }
    }

    /// Set the distance from the box's top edge to the text baseline.
    pub fn with_baseline(mut self, baseline: Pixels) -> Self {
        self.baseline = baseline;
        self
    }
}

pub(super) fn validate(text: &str, icons: &[InlineIcon]) -> Result<()> {
    let mut previous = 0;
    for icon in icons {
        ensure!(
            previous <= icon.index && text.is_char_boundary(icon.index),
            "inline icons require ordered UTF-8 boundaries"
        );
        ensure!(
            !(text[..icon.index].ends_with('\r') && text[icon.index..].starts_with('\n')),
            "inline icon splits a CRLF"
        );
        ensure!(
            [icon.size.width, icon.size.height]
                .into_iter()
                .all(|v| f32::from(v).is_finite() && v > px(0.)),
            "invalid inline icon size"
        );
        ensure!(
            (px(0.)..=icon.size.height).contains(&icon.baseline),
            "invalid inline icon baseline"
        );
        previous = icon.index;
    }
    Ok(())
}

/// Only geometry enters the shaping cache. The slot selects artwork at paint time.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct IconBox {
    pub index: usize,
    pub slot: usize,
    pub size: Size<Pixels>,
    pub baseline: Pixels,
}

#[derive(Clone, Debug)]
pub(crate) struct PlacedIcon {
    pub index: usize,
    pub slot: usize,
    pub bounds: Bounds<Pixels>,
    /// Full vertical hit area on a line that has no text cursor positions.
    pub box_only_line: Option<std::ops::Range<Pixels>>,
}

pub(super) fn normalize(icons: &[InlineIcon], breaks: &Breaks) -> Arc<[IconBox]> {
    icons
        .iter()
        .enumerate()
        .map(|(slot, icon)| IconBox {
            index: breaks.to_normalized(icon.index),
            slot,
            size: icon.size,
            baseline: icon.baseline,
        })
        .collect()
}

/// An icon belongs to the following source character, or the preceding one at
/// end of text. A synthetic ellipsis never inherits an icon.
pub(super) fn retained(icons: &Arc<[IconBox]>, pieces: &[Piece], len: usize) -> Arc<[IconBox]> {
    if icons.is_empty() {
        return icons.clone();
    }
    icons
        .iter()
        .filter_map(|icon| {
            let owner = icon.index.min(len.saturating_sub(1));
            let piece = pieces
                .iter()
                .find(|p| p.copied && (p.source..p.source + p.shown.len()).contains(&owner))?;
            Some(IconBox {
                index: piece.shown.start + (icon.index - piece.source),
                ..icon.clone()
            })
        })
        .collect()
}

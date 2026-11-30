use super::{Breaks, Piece, Shaped, TextRun};
use anyhow::{Result, ensure};
use gpui::{Action, ElementId, Hsla, SharedString};
use std::{ops::Range, sync::Arc};

/// A badge showing a nonempty, single-line range of the original text.
#[derive(Clone, Debug)]
pub struct InlineBadge {
    pub(super) range: Range<usize>,
    pub(super) background: Hsla,
    pub(super) chip: Option<super::chip::ChipAction>,
}

impl InlineBadge {
    /// Use the surrounding text styles and baseline and paint a rounded background.
    pub fn new(range: Range<usize>, background: impl Into<Hsla>) -> Self {
        Self {
            range,
            background: background.into(),
            chip: None,
        }
    }

    /// Turn this badge into a focusable chip that dispatches a GPUI action on
    /// click, Enter or Space. Give each chip a stable ID unique within its
    /// paragraph. Use `Typeset::selectable` to also allow drag selection.
    pub fn with_action(mut self, id: impl Into<ElementId>, action: impl Action + Sync) -> Self {
        self.chip = Some(super::chip::ChipAction::new(id.into(), action));
        self
    }
}

pub(super) fn validate(text: &str, badges: &[InlineBadge]) -> Result<()> {
    let mut previous = 0;
    let mut chip_ids = std::collections::HashSet::new();
    for badge in badges {
        if let Some(chip) = &badge.chip {
            ensure!(chip_ids.insert(&chip.id), "inline chips require unique IDs");
        }
        let range = &badge.range;
        ensure!(
            previous <= range.start && !range.is_empty(),
            "badge ranges must be ordered, nonempty, and disjoint"
        );
        let label = text
            .get(range.clone())
            .ok_or_else(|| anyhow::anyhow!("invalid badge UTF-8 range"))?;
        ensure!(
            !label.contains([
                '\r', '\n', '\u{2028}', '\u{2029}', '\u{0085}', '\u{000b}', '\u{000c}'
            ]),
            "a badge must fit on one logical line"
        );
        previous = range.end;
    }
    Ok(())
}

// A break opportunity outside each badge, bidi isolation, and one space of
// padding in the adjacent text's font. These bytes exist only during layout.
const OPEN: &str = "\u{200b}\u{2068}\u{00a0}";
const CLOSE: &str = "\u{00a0}\u{2069}\u{200b}";

/// Leave each outer break opportunity available when two badges are adjacent.
pub(crate) fn badge_content(range: &Range<usize>) -> Range<usize> {
    let boundary = '\u{200b}'.len_utf8();
    range.start + boundary..range.end - boundary
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct BadgeMap(Arc<[Range<usize>]>);

impl BadgeMap {
    pub(super) fn expand(
        text: &SharedString,
        badges: &[InlineBadge],
        runs: &mut [TextRun],
    ) -> (SharedString, Self) {
        if badges.is_empty() {
            return (text.clone(), Self::default());
        }
        let mut shown =
            String::with_capacity(text.len() + badges.len() * (OPEN.len() + CLOSE.len()));
        let mut cursor = 0;
        let mut ranges = Vec::with_capacity(badges.len());
        for badge in badges {
            shown.push_str(&text[cursor..badge.range.start]);
            let start = shown.len();
            shown.push_str(OPEN);
            shown.push_str(&text[badge.range.clone()]);
            shown.push_str(CLOSE);
            ranges.push(start..shown.len());
            cursor = badge.range.end;
        }
        shown.push_str(&text[cursor..]);
        let map = Self(ranges.into());
        let mut source = 0;
        let mut displayed = 0;
        for run in runs {
            source += run.len;
            let end = map.to_display(source);
            run.len = end - displayed;
            displayed = end;
        }
        (shown.into(), map)
    }

    pub(super) fn normalized_ranges(&self, breaks: &Breaks) -> Arc<[Range<usize>]> {
        self.0
            .iter()
            .map(|r| breaks.to_normalized(r.start)..breaks.to_normalized(r.end))
            .collect()
    }

    /// At a shared boundary the closing padding belongs to the preceding run
    /// and the opening padding to the following one.
    pub(super) fn to_display(&self, source: usize) -> usize {
        let mut shown = source;
        for range in self.0.iter() {
            if shown <= range.start {
                break;
            }
            shown += OPEN.len();
            if shown < range.end - CLOSE.len() {
                break;
            }
            shown += CLOSE.len();
        }
        shown
    }

    pub(super) fn to_source(&self, shown: usize) -> usize {
        let mut padding = 0;
        for range in self.0.iter() {
            if shown <= range.start {
                break;
            }
            padding += (shown - range.start).min(OPEN.len());
            padding += shown
                .saturating_sub(range.end - CLOSE.len())
                .min(CLOSE.len());
        }
        shown - padding
    }
}

/// Only complete badges on copied pieces survive truncation.
pub(super) fn retained(ranges: &Arc<[Range<usize>]>, pieces: &[Piece]) -> Arc<[Range<usize>]> {
    if ranges.is_empty() {
        return ranges.clone();
    }
    ranges
        .iter()
        .filter_map(|r| retained_range(pieces, r))
        .collect()
}

pub(super) fn retained_range(pieces: &[Piece], range: &Range<usize>) -> Option<Range<usize>> {
    let piece = pieces
        .iter()
        .find(|p| p.copied && p.source <= range.start && range.end <= p.source + p.shown.len())?;
    let start = piece.shown.start + (range.start - piece.source);
    Some(start..start + range.len())
}

/// Expose the whole badge as one legal truncation unit.
pub(super) fn clusters(shape: &Shaped) -> Vec<(Range<usize>, f32)> {
    let clusters = shape.shape.logical_clusters();
    if shape.key.inline.badges.is_empty() {
        return clusters;
    }
    let mut grouped = Vec::new();
    let mut clusters = clusters.into_iter().peekable();
    for badge in shape.key.inline.badges.iter() {
        while clusters.peek().is_some_and(|(r, _)| r.start < badge.start) {
            grouped.push(clusters.next().unwrap());
        }
        let mut advance = 0.;
        while clusters.peek().is_some_and(|(r, _)| r.start < badge.end) {
            advance += clusters.next().unwrap().1;
        }
        grouped.push((badge.clone(), advance));
    }
    grouped.extend(clusters);
    grouped
}

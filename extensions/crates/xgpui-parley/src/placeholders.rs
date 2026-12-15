//! The object replacement characters Parley needs for inline boxes.
//!
//! Parley lays out an inline box in place of a U+FFFC in its text. Callers' text has none, so one is
//! inserted for each icon before shaping, and every position that crosses into or out of Parley is
//! translated here. Outside this crate's layout internals, positions always refer to the caller's text.
use crate::typeset::IconBox;
use std::{borrow::Cow, ops::Range, sync::Arc};

const PLACEHOLDER: char = '\u{FFFC}';
const WIDTH: usize = PLACEHOLDER.len_utf8();

#[derive(Clone, Debug, Default)]
pub(crate) struct Placeholders {
    /// The source position each placeholder was inserted before, in order.
    before: Arc<[usize]>,
    source_len: usize,
}

impl Placeholders {
    /// `icons` must be ordered by position; icons at one position keep their order.
    pub fn new<'a>(source: &'a str, icons: &[IconBox]) -> (Cow<'a, str>, Self) {
        let placeholders = Self {
            before: icons.iter().map(|icon| icon.index).collect(),
            source_len: source.len(),
        };
        if icons.is_empty() {
            return (Cow::Borrowed(source), placeholders);
        }
        let mut shaped = String::with_capacity(source.len() + icons.len() * WIDTH);
        let mut copied = 0;
        for &index in placeholders.before.iter() {
            shaped.push_str(&source[copied..index]);
            shaped.push(PLACEHOLDER);
            copied = index;
        }
        shaped.push_str(&source[copied..]);
        (Cow::Owned(shaped), placeholders)
    }

    /// The shaped position of the `slot`th placeholder.
    pub fn position(&self, slot: usize) -> usize {
        self.before[slot] + slot * WIDTH
    }

    /// The shaped position of `source`, ahead of any placeholders inserted there.
    pub fn leading(&self, source: usize) -> usize {
        source + self.before.partition_point(|&at| at < source) * WIDTH
    }

    /// The shaped position of `source`, past any placeholders inserted there.
    pub fn trailing(&self, source: usize) -> usize {
        source + self.before.partition_point(|&at| at <= source) * WIDTH
    }

    /// A style range in shaped positions. A placeholder takes the style of the text after it, and
    /// one at the end of the text the style of the text before it.
    pub fn range(&self, source: Range<usize>) -> Range<usize> {
        let end = if source.end == self.source_len {
            self.trailing(source.end)
        } else {
            self.leading(source.end)
        };
        self.leading(source.start)..end
    }

    /// The source position of a shaped position.
    pub fn source(&self, shaped: usize) -> usize {
        let passed = (0..self.before.len())
            .take_while(|&slot| self.position(slot) < shaped)
            .count();
        shaped - passed * WIDTH
    }

    /// The source range of a shaped range; empty when it covers placeholders alone.
    pub fn source_range(&self, shaped: Range<usize>) -> Range<usize> {
        self.source(shaped.start)..self.source(shaped.end)
    }
}

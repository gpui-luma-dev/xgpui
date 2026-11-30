//! Optional paragraph interop. Layout providers retain their own interaction data.
use crate::{Bounds, FontRun, Hsla, Pixels, Point, Result, ShapedRun, SharedString, Size, Window};
use std::sync::Arc;

/// What a text backend's paragraph layout supports, so callers need not infer
/// support from `layout_paragraph` errors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ParagraphSupport {
    /// `layout_paragraph` returns an error.
    #[default]
    Unsupported,
    /// Wrapping, hit testing, carets, visual movement and selection. Lines wrap
    /// in logical order and sit flush with the base direction's start edge (right
    /// for right to left; `Auto` uses the first strong character). Within a line,
    /// glyphs keep the backend's line shaping, so mixed-direction ordering is only
    /// as good as that shaping. The name reflects the missing paragraph-level
    /// bidirectional layout, not left alignment.
    LeftToRight,
    /// Everything in `LeftToRight`, plus full bidirectional paragraph layout:
    /// reordering per the Unicode Bidirectional Algorithm on every line.
    Full,
}

impl ParagraphSupport {
    /// `layout_paragraph` can succeed on this backend.
    pub fn supports_layout(self) -> bool {
        self >= Self::LeftToRight
    }

    /// Mixed-direction and right-to-left paragraphs are laid out in visual order.
    pub fn supports_bidi(self) -> bool {
        self >= Self::Full
    }
}

/// Side of a logical boundary at a wrap or bidirectional transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAffinity {
    /// Position associated with the preceding logical cluster.
    Upstream,
    /// Position associated with the following logical cluster.
    Downstream,
}

/// Paragraph-relative UTF-8 position; providers validate and snap cluster edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParagraphPosition {
    /// Logical byte offset in the original source.
    pub byte_index: usize,
    /// Visual side of this logical boundary.
    pub affinity: TextAffinity,
}

/// Physical horizontal movement, independent of logical text direction.
#[derive(Clone, Copy, Debug)]
pub enum VisualDirection {
    /// Move left in visual order.
    Left,
    /// Move right in visual order.
    Right,
}

/// Immutable shaping result. Reflow must not mutate previously published layouts.
pub trait PlatformParagraphShape: Send + Sync {
    /// Break at a positive finite logical width, with automatic direction/start alignment.
    fn layout(&self, width: Pixels) -> Result<Arc<dyn PlatformParagraphLayout>>;

    /// `(min, max)` content widths: the narrowest width with every soft break
    /// taken, and the widest line with only hard breaks. These are the
    /// min-content and max-content sizes flex layout uses. Backends that report
    /// paragraph support must override this; the default returns an error.
    fn content_widths(&self) -> Result<(Pixels, Pixels)> {
        anyhow::bail!("paragraph content widths are unsupported by this text backend")
    }
}

/// Immutable paragraph paint and interaction data, all in paragraph-local pixels.
///
/// Glyph positions include their line baseline, measured from the paragraph top.
/// Glyph indices remain logical UTF-8 offsets even when paint order is visual.
pub trait PlatformParagraphLayout: Send + Sync {
    /// Original unmodified source.
    fn source(&self) -> &str;
    /// Default logical font size.
    fn font_size(&self) -> Pixels;
    /// Logical glyph size for a visual run in `runs()`, indexed in paint order.
    fn font_size_for_run(&self, _run_index: usize) -> Pixels {
        self.font_size()
    }
    /// Paragraph layout size, including its allocated wrapping width.
    fn size(&self) -> Size<Pixels>;
    /// Resolved faces/glyphs in visual paint order; never requested descriptor IDs.
    fn runs(&self) -> &[ShapedRun];
    /// Find a logical boundary at a local point.
    fn hit_test(&self, point: Point<Pixels>) -> Result<ParagraphPosition>;
    /// A one-pixel caret; invalid positions return an error.
    fn caret_bounds(&self, position: ParagraphPosition) -> Result<Bounds<Pixels>>;
    /// Move to a neighboring visual cluster boundary.
    fn move_visual(
        &self,
        position: ParagraphPosition,
        direction: VisualDirection,
    ) -> Result<ParagraphPosition>;
    /// Possibly discontiguous selection rectangles.
    fn selection_bounds(
        &self,
        anchor: ParagraphPosition,
        focus: ParagraphPosition,
    ) -> Result<Vec<Bounds<Pixels>>>;
}

/// Paint visual glyph runs through the normal bounds cache and sprite atlas.
///
/// Call during element paint. `color_for_index` resolves color by logical source
/// index (not a forward-only style iterator). Backgrounds, selection and decoration
/// geometry are caller-owned. No font resolution or text shaping occurs here.
///
/// As GPUI's own lines do, the glyphs share one paint layer (one draw-order
/// entry for the paragraph box instead of one per glyph), and glyphs that can't
/// reach the current content mask are skipped.
pub fn paint_paragraph(
    layout: &dyn PlatformParagraphLayout,
    origin: Point<Pixels>,
    color_for_index: impl Fn(usize) -> Hsla,
    window: &mut Window,
) -> Result<()> {
    let mask = window.content_mask().bounds;
    window.paint_layer(Bounds::new(origin, layout.size()), |window| {
        let text_system = window.text_system().clone();
        for (index, run) in layout.runs().iter().enumerate() {
            let font_size = layout.font_size_for_run(index);
            // How far any glyph of this font can reach from its origin.
            let bounds = text_system.bounding_box(run.font_id, font_size);
            let reach = [bounds.left(), bounds.right(), bounds.top(), bounds.bottom()]
                .into_iter()
                .map(|edge| edge.abs())
                .fold(Pixels::ZERO, Pixels::max);
            for glyph in &run.glyphs {
                let position = origin + glyph.position;
                let cover = Bounds::new(
                    position - crate::point(reach, reach),
                    crate::size(reach * 2., reach * 2.),
                );
                if !cover.intersects(&mask) {
                    continue;
                }
                if glyph.is_emoji {
                    window.paint_emoji_with_color(
                        position,
                        run.font_id,
                        glyph.id,
                        font_size,
                        color_for_index(glyph.index),
                    )?;
                } else {
                    window.paint_glyph(
                        position,
                        run.font_id,
                        glyph.id,
                        font_size,
                        color_for_index(glyph.index),
                    )?;
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    })
}

/// Base direction of a paragraph: the order of its lines' runs and its start edge.
///
/// An explicit direction sets the Unicode Bidirectional Algorithm's paragraph
/// level; mixed-direction runs inside the paragraph are still reordered.
/// Backends that report [`ParagraphSupport::Full`] honor it fully; at
/// [`ParagraphSupport::LeftToRight`] it sets each line's start edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextDirection {
    /// Use the first strong directional character, or left-to-right if there is none.
    #[default]
    Auto,
    /// Left-to-right base direction.
    LeftToRight,
    /// Right-to-left base direction.
    RightToLeft,
}

/// Paragraph-wide options that affect shaping and line breaking. The defaults
/// reproduce [`crate::WindowTextSystem::layout_paragraph`]: automatic direction and
/// no language. Every option is part of the paragraph cache key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ParagraphShapeOptions {
    /// Base direction; [`TextDirection::Auto`] infers it from the text.
    pub direction: TextDirection,
    /// BCP 47 content language for the whole paragraph, such as `"ar"` or
    /// `"sr-Cyrl"`, for language-specific shaping and line breaking. Backends may
    /// ignore it, and may reject a tag they cannot parse.
    pub language: Option<SharedString>,
}

impl ParagraphShapeOptions {
    /// Set the base direction.
    pub fn with_direction(mut self, direction: TextDirection) -> Self {
        self.direction = direction;
        self
    }

    /// Set the content language from a BCP 47 tag.
    pub fn with_language(mut self, language: impl Into<SharedString>) -> Self {
        self.language = Some(language.into());
        self
    }
}

// FontRun is intentionally the same descriptor identity boundary as flat lines.
/// Borrowed shaping request for one logical paragraph. Alignment is start.
#[non_exhaustive]
pub struct ParagraphRequest<'a> {
    /// Original paragraph UTF-8 source.
    pub text: &'a str,
    /// Shared logical font size.
    pub font_size: Pixels,
    /// Ordered runs covering source bytes, or empty for the backend default.
    pub runs: &'a [FontRun],
    /// Direction, language and any later paragraph-wide options.
    pub options: &'a ParagraphShapeOptions,
}

impl<'a> ParagraphRequest<'a> {
    /// A request with the given shaping options.
    pub fn new(
        text: &'a str,
        font_size: Pixels,
        runs: &'a [FontRun],
        options: &'a ParagraphShapeOptions,
    ) -> Self {
        Self {
            text,
            font_size,
            runs,
            options,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ParagraphSupport;
    use crate::{NoopTextSystem, TextSystem};
    use std::sync::Arc;

    #[test]
    fn paragraph_support_levels_and_backend_default() {
        assert!(!ParagraphSupport::Unsupported.supports_layout());
        assert!(ParagraphSupport::LeftToRight.supports_layout());
        assert!(!ParagraphSupport::LeftToRight.supports_bidi());
        assert!(ParagraphSupport::Full.supports_layout());
        assert!(ParagraphSupport::Full.supports_bidi());
        assert_eq!(ParagraphSupport::default(), ParagraphSupport::Unsupported);

        // Backends without their own engine get the left-to-right fallback.
        let text_system = TextSystem::new(Arc::new(NoopTextSystem::new()));
        assert_eq!(
            text_system.paragraph_support(),
            ParagraphSupport::LeftToRight
        );
    }
}

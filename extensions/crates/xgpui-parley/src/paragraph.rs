//! Parley paragraph shaping, visual glyph conversion and interaction geometry.
use crate::ParagraphAlignment;
use crate::placeholders::Placeholders;
use anyhow::{Result, ensure};
use gpui::{Bounds, FontId, GlyphId, Pixels, Point, ShapedGlyph, ShapedRun, point, px, size};
pub use gpui::{ParagraphPosition as TextPosition, VisualDirection};
use parley::{
    AlignmentOptions, BoundingBox, Layout,
    editing::{Cursor, Selection},
    layout::Affinity,
};
use std::{ops::Range, sync::Arc};

/// Immutable shaped data. Caller retains it across width changes; no cache here.
pub struct ParagraphShape {
    source: Arc<str>,
    layout: Layout<()>,
    faces: Arc<[FontId]>,
    icons: Arc<[crate::typeset::IconBox]>,
    /// Translates between `source` and the text Parley shaped.
    placeholders: Placeholders,
    face_runs: Arc<[(Range<usize>, FontId)]>,
    font_size: Pixels,
}

/// One immutable reflow, used for every geometry query in this text revision.
pub struct ParagraphLayout {
    source: Arc<str>,
    layout: Layout<()>,
    faces: Arc<[FontId]>,
    placeholders: Placeholders,
    font_size: Pixels,
    width: Pixels,
    pub(crate) icons: Vec<crate::typeset::PlacedIcon>,
    runs: Vec<ShapedRun>,
    /// Sizes through the last run with an override. Uniform layouts allocate nothing.
    run_sizes: Vec<Pixels>,
}

impl ParagraphShape {
    pub(crate) fn new(
        source: Arc<str>,
        layout: Layout<()>,
        faces: Vec<FontId>,
        face_runs: Vec<(Range<usize>, FontId)>,
        font_size: Pixels,
        icons: Arc<[crate::typeset::IconBox]>,
        placeholders: Placeholders,
    ) -> Self {
        Self {
            source,
            layout,
            faces: faces.into(),
            face_runs: face_runs.into(),
            icons,
            placeholders,
            font_size,
        }
    }

    /// Clone Parley's layout and rebreak, without rebuilding/shaping the text.
    /// Clone allocation costs are intentionally not hidden behind another cache.
    /// Width must be finite and nonnegative. Zero preserves content with a zero
    /// available width; unbreakable glyphs may overflow, as at other narrow widths.
    pub fn layout(&self, width: Pixels) -> Result<ParagraphLayout> {
        self.layout_with_alignment(Some(width), ParagraphAlignment::Start)
    }

    /// Narrowest width (every soft break taken) and widest single-line width.
    /// These are the min-content and max-content sizes used by flex layout.
    pub fn content_widths(&self) -> (Pixels, Pixels) {
        let widths = self.layout.calculate_content_widths();
        (px(widths.min), px(widths.max))
    }

    /// Whether the resolved base direction is right-to-left.
    pub fn is_rtl(&self) -> bool {
        self.layout.is_rtl()
    }

    /// Original unmodified source.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Clusters in logical order with their advances, from the unbroken layout.
    pub(crate) fn logical_clusters(&self) -> Vec<(Range<usize>, f32)> {
        let mut clusters: Vec<_> = self
            .layout
            .lines()
            .flat_map(|line| {
                line.runs()
                    .flat_map(|run| {
                        run.clusters()
                            .map(|cluster| {
                                let source = self.placeholders.source_range(cluster.text_range());
                                (source, cluster.advance())
                            })
                            // An icon is not a cluster of the text.
                            .filter(|(range, _)| !range.is_empty())
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        clusters.sort_by_key(|(range, _)| range.start);
        clusters
    }

    /// Reflow this shape at a finite, nonnegative width with explicit alignment.
    /// With `None`, only hard breaks apply and each line aligns within the
    /// widest line. Justification uses logical start on hard breaks and on the
    /// final line. The returned layout owns the resulting glyph and hit geometry.
    pub fn layout_with_alignment(
        &self,
        break_width: Option<Pixels>,
        alignment: ParagraphAlignment,
    ) -> Result<ParagraphLayout> {
        if let Some(width) = break_width {
            ensure!(
                f32::from(width).is_finite() && width >= px(0.0),
                "invalid paragraph width"
            );
        }
        let mut layout = self.layout.clone();
        layout.set_alignment(alignment.parley(), AlignmentOptions::default());
        layout.break_all_lines(break_width.map(f32::from));
        let width = break_width.unwrap_or(px(layout.width()));
        crate::validate_layout_geometry(&layout)?;
        let mut icons = Vec::new();
        let mut runs = Vec::new();
        let mut run_sizes = Vec::new();
        for line in layout
            .lines()
            .filter(|_| !self.source.is_empty() || !self.icons.is_empty())
        {
            // A style boundary can split one font run into several positioned
            // glyph runs. Consume their source indices once in visual order.
            let mut indices = line.runs().flat_map(|run| {
                run.visual_clusters().flat_map(|cluster| {
                    let index = self.placeholders.source(cluster.text_range().start);
                    cluster.glyphs().map(move |_| index)
                })
            });
            for item in line.items() {
                let item = match item {
                    parley::PositionedLayoutItem::GlyphRun(item) => item,
                    parley::PositionedLayoutItem::InlineBox(placed) => {
                        let icon = &self.icons[placed.id as usize];
                        let text = self.placeholders.source_range(line.text_range());
                        let box_only_line = text.is_empty().then(|| {
                            let metrics = line.metrics();
                            px(metrics.block_min_coord)..px(metrics.block_max_coord)
                        });
                        icons.push(crate::typeset::PlacedIcon {
                            slot: icon.slot,
                            index: icon.index,
                            bounds: Bounds::new(point(px(placed.x), px(placed.y)), icon.size),
                            box_only_line,
                        });
                        continue;
                    }
                };
                let range = item.run().text_range();
                let binding = self
                    .face_runs
                    .partition_point(|(original, _)| original.start <= range.start);
                let font_id = binding
                    .checked_sub(1)
                    .and_then(|index| self.face_runs.get(index))
                    .filter(|(original, _)| original.end >= range.end)
                    .map(|(_, id)| *id)
                    .ok_or_else(|| anyhow::anyhow!("unregistered paragraph run"))?;
                let run = item.run();
                // Emoji are glyphs the resolved face has color data for, as in native
                // backends; Unicode emoji presentation alone does not imply color.
                let color =
                    crate::raster::color::ColorProbe::new(run.font().data.data(), run.font().index);
                let glyph_count = item.glyphs().count();
                let mut glyphs = Vec::with_capacity(glyph_count);
                for (glyph, index) in item.positioned_glyphs().zip(indices.by_ref()) {
                    let is_emoji = color.as_ref().is_some_and(|color| color.has(glyph.id));
                    ensure!(
                        glyph.x.is_finite() && glyph.y.is_finite(),
                        "nonfinite glyph position"
                    );
                    glyphs.push(ShapedGlyph {
                        id: GlyphId(glyph.id),
                        position: point(px(glyph.x), px(glyph.y)),
                        index,
                        is_emoji,
                    });
                }
                ensure!(
                    glyphs.len() == glyph_count,
                    "missing paragraph glyph indices"
                );
                if px(run.font_size()) != self.font_size {
                    run_sizes.resize(runs.len(), self.font_size);
                    run_sizes.push(px(run.font_size()));
                }
                runs.push(ShapedRun { font_id, glyphs });
            }
            ensure!(
                indices.next().is_none(),
                "unconsumed paragraph glyph indices"
            );
        }
        Ok(ParagraphLayout {
            source: self.source.clone(),
            layout,
            faces: self.faces.clone(),
            placeholders: self.placeholders.clone(),
            font_size: self.font_size,
            width,
            runs,
            icons,
            run_sizes,
        })
    }
}

impl ParagraphLayout {
    /// Read-only inspection for the prototype, not an export into GPUI core. With inline icons,
    /// Parley's text ranges count a U+FFFC for each icon and so do not index `source`.
    pub fn parley_layout(&self) -> &Layout<()> {
        &self.layout
    }
    /// Widest line, excluding trailing whitespace.
    pub fn content_width(&self) -> Pixels {
        px(self.layout.width())
    }
    /// Number of laid-out lines.
    pub fn line_count(&self) -> usize {
        self.layout.len()
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    /// Actual instances retained in the backend's existing metrics/raster registry.
    pub fn resolved_faces(&self) -> &[FontId] {
        &self.faces
    }

    pub(crate) fn line_source_range(&self, line: &parley::layout::Line<'_, ()>) -> Range<usize> {
        self.placeholders.source_range(line.text_range())
    }

    fn cursor(&self, position: TextPosition) -> Result<Cursor> {
        ensure!(
            self.source.is_char_boundary(position.byte_index),
            "invalid UTF-8 position"
        );
        // Where icons sit at the position, a caret leaning upstream stays before them.
        let index = match position.affinity {
            gpui::TextAffinity::Upstream => self.placeholders.leading(position.byte_index),
            gpui::TextAffinity::Downstream => self.placeholders.trailing(position.byte_index),
        };
        // Parley snaps a valid scalar boundary inside a cluster to its start.
        Ok(Cursor::from_byte_index(
            &self.layout,
            index,
            to_parley(position.affinity),
        ))
    }

    /// A Parley cursor as a position in the source.
    fn position(&self, cursor: Cursor) -> TextPosition {
        TextPosition {
            byte_index: self.placeholders.source(cursor.index()),
            affinity: match cursor.affinity() {
                Affinity::Upstream => gpui::TextAffinity::Upstream,
                Affinity::Downstream => gpui::TextAffinity::Downstream,
            },
        }
    }

    pub fn hit_test(&self, point: Point<Pixels>) -> Result<TextPosition> {
        ensure!(
            f32::from(point.x).is_finite() && f32::from(point.y).is_finite(),
            "invalid hit point"
        );
        if let Some(icon) = self.icons.iter().find(|icon| {
            icon.bounds.contains(&point)
                || icon
                    .box_only_line
                    .as_ref()
                    .is_some_and(|band| band.contains(&point.y))
        }) {
            return Ok(TextPosition {
                byte_index: icon.index,
                affinity: gpui::TextAffinity::Downstream,
            });
        }
        Ok(self.position(Cursor::from_point(
            &self.layout,
            point.x.into(),
            point.y.into(),
        )))
    }

    /// One logical pixel wide; caller applies element origin and scrolling.
    pub fn caret_bounds(&self, position: TextPosition) -> Result<Bounds<Pixels>> {
        Ok(bounds(self.cursor(position)?.geometry(&self.layout, 1.0)))
    }

    pub fn move_visual(
        &self,
        from: TextPosition,
        direction: VisualDirection,
    ) -> Result<TextPosition> {
        let mut cursor = self.cursor(from)?;
        loop {
            let next = match direction {
                VisualDirection::Left => cursor.previous_visual(&self.layout),
                VisualDirection::Right => cursor.next_visual(&self.layout),
            };
            // Icons are not caret stops: step past one that left the caret where it was.
            if next.index() == cursor.index()
                || self.placeholders.source(next.index()) != from.byte_index
            {
                return Ok(self.position(next));
            }
            cursor = next;
        }
    }

    pub fn selection_bounds(
        &self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<Vec<Bounds<Pixels>>> {
        let selection = Selection::new(self.cursor(anchor)?, self.cursor(focus)?);
        Ok(selection
            .geometry(&self.layout)
            .into_iter()
            .map(|(rect, _line)| bounds(rect))
            .collect())
    }
}

fn bounds(rect: BoundingBox) -> Bounds<Pixels> {
    Bounds::new(
        point(px(rect.x0 as f32), px(rect.y0 as f32)),
        size(px(rect.width() as f32), px(rect.height() as f32)),
    )
}

fn to_parley(affinity: gpui::TextAffinity) -> Affinity {
    match affinity {
        gpui::TextAffinity::Upstream => Affinity::Upstream,
        gpui::TextAffinity::Downstream => Affinity::Downstream,
    }
}

impl gpui::PlatformParagraphShape for ParagraphShape {
    fn layout(&self, width: Pixels) -> Result<Arc<dyn gpui::PlatformParagraphLayout>> {
        Ok(Arc::new(self.layout(width)?))
    }
    fn content_widths(&self) -> Result<(Pixels, Pixels)> {
        Ok(self.content_widths())
    }
}
impl gpui::PlatformParagraphLayout for ParagraphLayout {
    fn source(&self) -> &str {
        self.source()
    }
    fn font_size(&self) -> Pixels {
        self.font_size
    }

    fn font_size_for_run(&self, run_index: usize) -> Pixels {
        self.run_sizes
            .get(run_index)
            .copied()
            .unwrap_or(self.font_size)
    }
    fn size(&self) -> gpui::Size<Pixels> {
        size(self.width, px(self.layout.height()))
    }
    fn runs(&self) -> &[ShapedRun] {
        &self.runs
    }
    fn hit_test(&self, point: Point<Pixels>) -> Result<TextPosition> {
        self.hit_test(point)
    }
    fn caret_bounds(&self, position: TextPosition) -> Result<Bounds<Pixels>> {
        self.caret_bounds(position)
    }
    fn move_visual(
        &self,
        position: TextPosition,
        direction: VisualDirection,
    ) -> Result<TextPosition> {
        self.move_visual(position, direction)
    }
    fn selection_bounds(
        &self,
        anchor: TextPosition,
        focus: TextPosition,
    ) -> Result<Vec<Bounds<Pixels>>> {
        self.selection_bounds(anchor, focus)
    }
}

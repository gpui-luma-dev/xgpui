use anyhow::{Context, Result, ensure};
use gpui::{Bounds, FontId, FontMetrics, GlyphId, Size, point, size};
use parley::{FontData, Run};
use skrifa::{
    FontRef, MetadataProvider,
    instance::{LocationRef, NormalizedCoord, Size as FontSize},
    metrics::BoundingBox,
};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

#[derive(Clone, Default, Hash, PartialEq, Eq)]
struct FaceKey {
    blob: u64,
    index: u32,
    coords: Vec<NormalizedCoord>,
}

/// Registry of resolved font instances. IDs are stable for this registry's
/// lifetime and must not be shared with another registry or reused after reset.
/// Retain one registry per text backend, not per line or frame.
#[derive(Default)]
pub struct FaceRegistry {
    ids: HashMap<FaceKey, FontId>,
    // Reuse query coordinates; registering an existing run must not allocate a key.
    query: FaceKey,
    faces: Vec<Arc<RegisteredFace>>,
}

impl FaceRegistry {
    #[cfg(test)]
    pub(crate) fn faces_count_for_tests(&self) -> usize {
        self.faces.len()
    }

    /// Retain the actual resolved face and its normalized variation location.
    /// Faux bold/italic are rejected until metrics and rasterization can apply
    /// identical synthesis. Variable-font weight/slant coordinates are supported.
    pub fn register(&mut self, run: &Run<'_, ()>) -> Result<FontId> {
        check_synthesis(run)?;
        self.insert(
            run.font(),
            run.normalized_coords()
                .iter()
                .map(|coord| NormalizedCoord::from_bits(coord.to_bits())),
        )
    }

    fn insert(
        &mut self,
        font: &FontData,
        coords: impl IntoIterator<Item = NormalizedCoord>,
    ) -> Result<FontId> {
        self.query.set(font, coords);
        if let Some(id) = self.ids.get(&self.query) {
            return Ok(*id);
        }
        let key = &self.query;
        key.validate(font)?;
        let id = FontId(self.faces.len());
        self.faces.push(Arc::new(RegisteredFace {
            font: font.clone(),
            coords: key.coords.clone().into(),
        }));
        self.ids.insert(key.clone(), id);
        Ok(id)
    }

    /// Look up the immutable face instance retained under a GPUI font ID.
    pub fn get(&self, id: FontId) -> Result<&RegisteredFace> {
        self.faces
            .get(id.0)
            .map(Arc::as_ref)
            .context("unknown registered font ID")
    }

    pub(crate) fn shared(&self, id: FontId) -> Result<Arc<RegisteredFace>> {
        self.faces
            .get(id.0)
            .cloned()
            .context("unknown registered font ID")
    }

    // Requested styles need distinct IDs even when they resolve to the same
    // face: their features/fallbacks may differ. Resolved runs keep canonical IDs.
    pub(crate) fn alias(&mut self, id: FontId) -> Result<FontId> {
        let face = self.shared(id)?;
        let id = FontId(self.faces.len());
        self.faces.push(face);
        Ok(id)
    }
}

fn check_synthesis(run: &Run<'_, ()>) -> Result<()> {
    let synthesis = run.synthesis();
    ensure!(
        !synthesis.embolden() && synthesis.skew().is_none(),
        "synthetic bold/italic is not supported yet"
    );
    Ok(())
}

impl FaceKey {
    fn set(&mut self, font: &FontData, coords: impl IntoIterator<Item = NormalizedCoord>) {
        self.blob = font.data.id();
        self.index = font.index;
        self.coords.clear();
        self.coords.extend(coords);
        while self.coords.last() == Some(&NormalizedCoord::default()) {
            self.coords.pop();
        }
    }

    fn validate(&self, font: &FontData) -> Result<()> {
        let parsed = FontRef::from_index(font.data.data(), font.index)?;
        ensure!(
            self.coords.len() <= parsed.axes().len(),
            "too many variation coordinates: {} for {} axes",
            self.coords.len(),
            parsed.axes().len()
        );
        let metrics = parsed.metrics(FontSize::unscaled(), LocationRef::new(&self.coords));
        ensure!(
            metrics.units_per_em > 0 && metrics.glyph_count > 0,
            "invalid font metrics"
        );
        Ok(())
    }
}

const PREVIEW_BIT: usize = 1 << (usize::BITS - 1);
pub(crate) fn is_preview_id(id: FontId) -> bool {
    id.0 & PREVIEW_BIT != 0
}

/// Preview IDs address immutable recipes. Aliases and canonical IDs share a
/// recipe and therefore occupy only one slot in the resident face cache.
#[derive(Default)]
pub(crate) struct PreviewFaces {
    sources: HashMap<(u64, u32), FontData>,
    canonical: HashMap<FaceKey, FontId>,
    recipes: Vec<PreviewRecipe>,
    slots: Vec<usize>,
    query: FaceKey,
    live: HashMap<usize, Arc<RegisteredFace>>,
    order: VecDeque<usize>,
}

struct PreviewRecipe {
    source: (u64, u32),
    coords: Arc<[NormalizedCoord]>,
}

impl PreviewFaces {
    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize, usize) {
        (self.live.len(), self.slots.len(), self.sources.len())
    }
    pub(crate) fn register(&mut self, run: &Run<'_, ()>) -> Result<FontId> {
        check_synthesis(run)?;
        let font = run.font();
        self.query.set(
            font,
            run.normalized_coords()
                .iter()
                .map(|coord| NormalizedCoord::from_bits(coord.to_bits())),
        );
        if let Some(&id) = self.canonical.get(&self.query) {
            return Ok(id);
        }
        self.query.validate(font)?;
        let source = (font.data.id(), font.index);
        self.sources.entry(source).or_insert_with(|| font.clone());
        let recipe = self.recipes.len();
        self.recipes.push(PreviewRecipe {
            source,
            coords: self.query.coords.clone().into(),
        });
        let id = self.slot(recipe);
        self.canonical.insert(self.query.clone(), id);
        self.shared(id)?;
        Ok(id)
    }

    fn slot(&mut self, recipe: usize) -> FontId {
        let id = FontId(PREVIEW_BIT | self.slots.len());
        self.slots.push(recipe);
        id
    }

    fn recipe(&self, id: FontId) -> Result<usize> {
        self.slots
            .get(id.0 ^ PREVIEW_BIT)
            .copied()
            .context("unknown preview font ID")
    }

    pub(crate) fn alias(&mut self, id: FontId) -> Result<FontId> {
        Ok(self.slot(self.recipe(id)?))
    }

    pub(crate) fn shared(&mut self, id: FontId) -> Result<Arc<RegisteredFace>> {
        let recipe = self.recipe(id)?;
        if let Some(face) = self.live.get(&recipe) {
            return Ok(face.clone());
        }
        let identity = &self.recipes[recipe];
        let face = Arc::new(RegisteredFace {
            font: self.sources[&identity.source].clone(),
            coords: identity.coords.clone(),
        });
        if self.order.len() == 64 {
            self.live.remove(&self.order.pop_front().unwrap());
        }
        self.order.push_back(recipe);
        self.live.insert(recipe, face.clone());
        Ok(face)
    }
}

/// Font bytes, collection index and variation location used by shaping.
/// Rasterization uses this instance rather than resolving a family again.
#[derive(Clone)]
pub struct RegisteredFace {
    font: FontData,
    coords: Arc<[NormalizedCoord]>,
}

impl RegisteredFace {
    /// Shared font bytes and collection index; cloning the handle does not copy bytes.
    pub fn data(&self) -> &FontData {
        &self.font
    }

    /// Normalized coordinates with trailing zero axes omitted. Non-default
    /// values preserve Parley's fixed-point bits; omitted axes remain at default.
    pub fn normalized_coords(&self) -> &[NormalizedCoord] {
        &self.coords
    }

    pub(crate) fn coordinate_handle(&self) -> Arc<[NormalizedCoord]> {
        self.coords.clone()
    }

    fn font(&self) -> Result<FontRef<'_>> {
        Ok(FontRef::from_index(self.font.data.data(), self.font.index)?)
    }

    /// Real font metrics in unscaled, y-up font units. Missing optional heights
    /// are measured from H/x where possible; unavailable decorations/heights use zero.
    /// The global bounding box follows GPUI's head-table contract, not a per-instance
    /// union of all variable glyph outlines.
    pub fn metrics(&self) -> Result<FontMetrics> {
        let font = self.font()?;
        let location = LocationRef::new(&self.coords);
        let metrics = font.metrics(FontSize::unscaled(), location);
        let glyphs = font.glyph_metrics(FontSize::unscaled(), location);
        let height = |ch| {
            font.charmap()
                .map(ch)
                .and_then(|id| glyphs.bounds(id))
                .map(|b| b.y_max)
        };
        let underline = metrics.underline.unwrap_or_default();
        Ok(FontMetrics {
            units_per_em: metrics.units_per_em.into(),
            ascent: metrics.ascent,
            descent: metrics.descent,
            line_gap: metrics.leading,
            underline_position: underline.offset,
            underline_thickness: underline.thickness,
            cap_height: metrics.cap_height.or_else(|| height('H')).unwrap_or(0.0),
            x_height: metrics.x_height.or_else(|| height('x')).unwrap_or(0.0),
            bounding_box: bounds(metrics.bounds.context("missing font bounding box")?),
        })
    }

    /// Nominal character mapping on this exact face; shaping may choose another glyph.
    pub fn glyph_for_char(&self, ch: char) -> Option<GlyphId> {
        let id = self.font().ok()?.charmap().map(ch)?;
        (id.to_u32() != 0).then_some(GlyphId(id.to_u32()))
    }

    /// Horizontal advance in unscaled font units at the retained variation location.
    pub fn advance(&self, glyph: GlyphId) -> Result<Size<f32>> {
        let font = self.font()?;
        let metrics = font.glyph_metrics(FontSize::unscaled(), LocationRef::new(&self.coords));
        let width = metrics
            .advance_width(skrifa::GlyphId::new(glyph.0))
            .context("missing glyph advance")?;
        Ok(size(width, 0.0))
    }

    /// Glyph bounds in unscaled, y-up font units at the retained variation location.
    pub fn typographic_bounds(&self, glyph: GlyphId) -> Result<Bounds<f32>> {
        let font = self.font()?;
        let metrics = font.glyph_metrics(FontSize::unscaled(), LocationRef::new(&self.coords));
        let glyph = skrifa::GlyphId::new(glyph.0);
        let outline = metrics.bounds(glyph);
        if let Some(b) = outline
            && b.x_max > b.x_min
            && b.y_max > b.y_min
        {
            return Ok(bounds(b));
        }
        if let Some(b) = crate::raster::bitmap_ink_bounds(&font, glyph)? {
            return Ok(b);
        }
        Ok(bounds(outline.context("missing glyph bounds")?))
    }
}

fn bounds(b: BoundingBox) -> Bounds<f32> {
    Bounds {
        origin: point(b.x_min, b.y_min),
        size: size(b.x_max - b.x_min, b.y_max - b.y_min),
    }
}

#[cfg(test)]
mod tests;

use crate::placeholders::Placeholders;
use crate::{FaceRegistry, GlyphRasterizer, line_layout};
use anyhow::{Context, Result, ensure};
use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LineLayout, Pixels,
    PlatformTextSystem, RenderGlyphParams, ShapedGlyph, ShapedRun, Size, TextRenderingMode, point,
    px,
};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontFamilyName, Layout, LayoutContext,
    StyleProperty,
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    ops::Range,
    sync::{Arc, Mutex, RwLock},
};

/// Flat-LTR backend with an opt-in paragraph path. Select fonts before constructing GPUI;
/// GPUI owns the font-metric, line-layout, wrapping and final raster caches.
pub struct ParleyTextSystem {
    state: Mutex<State>,
    faces: RwLock<FaceRegistry>,
    preview_faces: Mutex<crate::registry::PreviewFaces>,
    raster: Mutex<GlyphRasterizer>,
    #[cfg(test)]
    raster_calls: std::sync::atomic::AtomicUsize,
    rejected: RejectedFace,
}

// Permanent .notdef instance; never aliases a requested descriptor.
struct RejectedFace {
    id: FontId,
    metrics: FontMetrics,
    advance: f32,
}

/// Called on an uncached rejected layout, outside the backend lock. No source
/// text is included in the diagnostic. Install before constructing GPUI caches.
pub type LayoutErrorHandler = Arc<dyn Fn(&anyhow::Error) + Send + Sync>;

struct State {
    fonts: FontContext,
    layout: LayoutContext<()>,
    default_family: String,
    /// Registered color emoji families, appended as last-resort fallbacks.
    emoji_families: Vec<String>,
    // Identity bindings, not a second layout/raster cache. Old bindings remain
    // valid for in-flight layouts after GPUI invalidates its font generation.
    bindings: HashMap<FontId, Font>,
    // Reuse historical aliases when a descriptor resolves to the same face.
    aliases: HashMap<Font, HashMap<FontId, FontId>>,
    // Only current-generation descriptors; old ID bindings above remain valid.
    descriptors: HashMap<Font, FontId>,
    generation: u64,
    missing_sink: Option<Arc<dyn gpui::MissingGlyphSink>>,
    layout_error_handler: LayoutErrorHandler,
    #[cfg(test)]
    shape_calls: usize,
}

impl ParleyTextSystem {
    /// Use an existing Parley font context and an explicit application default.
    /// `.SystemUIFont` maps to this family; native system-family discovery is not
    /// implied. FontContext system discovery requires the `system-fonts` feature.
    pub fn new(mut fonts: FontContext, default_family: impl Into<String>) -> Result<Self> {
        let default_family = default_family.into();
        ensure!(
            fonts.collection.family_by_name(&default_family).is_some(),
            "default family is unavailable"
        );
        let mut state = State {
            fonts,
            default_family,
            emoji_families: Vec::new(),
            layout: LayoutContext::new(),
            bindings: HashMap::new(),
            aliases: HashMap::new(),
            descriptors: HashMap::new(),
            generation: 0,
            missing_sink: None,
            layout_error_handler: Arc::new(|error| eprintln!("Parley layout rejected: {error:#}")),
            #[cfg(test)]
            shape_calls: 0,
        };
        state.refresh_emoji_families();
        // Resolve once, in the same registry as every shaped/rasterized face.
        // Construction fails if the explicit default cannot provide real metrics.
        let layout = state.shape(" ", px(16.0), &[])?;
        let run = layout
            .lines()
            .next()
            .context("missing default line")?
            .runs()
            .next()
            .context("missing default face")?;
        let mut faces = FaceRegistry::default();
        let id = faces.register(&run)?;
        let face = faces.get(id)?;
        let metrics = face.metrics()?;
        let advance = face.advance(GlyphId(0))?.width;
        ensure!(
            advance.is_finite() && advance > 0.0,
            "invalid default .notdef advance"
        );
        let rejected = RejectedFace {
            id,
            metrics,
            advance,
        };
        Ok(Self {
            state: Mutex::new(state),
            faces: RwLock::new(faces),
            preview_faces: Mutex::default(),
            raster: Mutex::new(GlyphRasterizer::default()),
            #[cfg(test)]
            raster_calls: std::sync::atomic::AtomicUsize::new(0),
            rejected,
        })
    }

    // Clone the immutable face handle under a short read lock; font parsing and
    // raster work must never retain the registry lock or acquire shaping state.
    fn face(&self, id: FontId) -> Result<Arc<crate::RegisteredFace>> {
        if crate::registry::is_preview_id(id) {
            return self.preview_faces.lock().unwrap().shared(id);
        }
        self.faces.read().unwrap().shared(id)
    }

    fn register(&self, run: &parley::Run<'_, ()>, preview: bool) -> Result<FontId> {
        if preview {
            self.preview_faces.lock().unwrap().register(run)
        } else {
            self.faces.write().unwrap().register(run)
        }
    }

    /// Replace the rejection diagnostic (default: stderr). Rejections remain
    /// fallible through `try_layout_line`; only GPUI's infallible hook substitutes.
    pub fn set_layout_error_handler(&self, handler: LayoutErrorHandler) {
        self.state.lock().unwrap().layout_error_handler = handler;
    }

    /// Number of Parley layout builds, for cache tests.
    #[cfg(test)]
    pub(crate) fn shape_calls(&self) -> usize {
        self.state.lock().unwrap().shape_calls
    }

    /// Font collection generation; it changes whenever `add_fonts` succeeds, so
    /// shapes cached under an older generation may use stale fallback faces.
    pub(crate) fn font_generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }

    /// Report a rejection through the installed handler, outside the state lock.
    pub(crate) fn report_layout_error(&self, error: &anyhow::Error) {
        let handler = self.state.lock().unwrap().layout_error_handler.clone();
        handler(error);
    }

    fn rejected_line(&self, text: &str, size: Pixels) -> LineLayout {
        let size = if f32::from(size).is_finite() && size > px(0.0) {
            size
        } else {
            px(16.0)
        };
        let count = text.chars().count();
        let mut size = size;
        let mut scale = f32::from(size) / self.rejected.metrics.units_per_em as f32;
        let max_units = (self.rejected.advance * count as f32)
            .max(self.rejected.metrics.ascent.abs())
            .max(self.rejected.metrics.descent.abs());
        if !(max_units * scale).is_finite() {
            size = px(16.0);
            scale = f32::from(size) / self.rejected.metrics.units_per_em as f32;
        }
        let advance = px(self.rejected.advance * scale);
        let glyphs = text
            .char_indices()
            .enumerate()
            .map(|(offset, (index, _))| ShapedGlyph {
                id: GlyphId(0),
                position: point(advance * offset as f32, px(0.0)),
                index,
                is_emoji: false,
            })
            .collect();
        LineLayout {
            font_size: size,
            width: advance * count as f32,
            ascent: px(self.rejected.metrics.ascent * scale),
            descent: px(self.rejected.metrics.descent.abs() * scale),
            runs: vec![ShapedRun {
                font_id: self.rejected.id,
                glyphs,
            }],
            len: text.len(),
        }
    }

    /// Fallible equivalent of the infallible GPUI layout hook. Validate unsupported
    /// input here before using the backend through GPUI (synthetic styles,
    /// paragraph breaks and invalid style ranges return errors). Right-to-left
    /// text is laid out in visual order with logical cluster indices.
    pub fn try_layout_line(
        &self,
        text: &str,
        size: Pixels,
        runs: &[FontRun],
    ) -> Result<LineLayout> {
        let mut state = self.state.lock().unwrap();
        let styles = state.styles(text, runs)?;
        let layout = state.shape(text, size, &styles)?;
        let result = line_layout(&layout, size, |run| {
            self.register(run, preview_run(&styles, run.text_range()))
        })?;
        let sink = state.missing_sink.clone();
        let mut missing = Vec::new();
        if sink.is_some() && !text.is_empty() {
            use skrifa::MetadataProvider;
            for line in layout.lines() {
                for run in line.runs() {
                    let font =
                        skrifa::FontRef::from_index(run.font().data.data(), run.font().index)?;
                    let class = if font
                        .metrics(
                            skrifa::instance::Size::unscaled(),
                            skrifa::instance::LocationRef::default(),
                        )
                        .is_monospace
                    {
                        gpui::FallbackFontClass::Monospace
                    } else {
                        gpui::FallbackFontClass::Proportional
                    };
                    for cluster in run.visual_clusters() {
                        if cluster.glyphs().any(|glyph| glyph.id == 0) {
                            missing.push(gpui::MissingGlyph::new(
                                text[cluster.text_range()].to_owned().into(),
                                class,
                            ));
                        }
                    }
                }
            }
        }
        drop(state); // Never call an external sink while holding backend state.
        if let Some(sink) = sink
            && !missing.is_empty()
        {
            sink.report(missing);
        }
        Ok(result)
    }
    /// Extension-only prototype, automatic base direction, one logical paragraph.
    /// U+2028 is a hard line break; document/paragraph separators are rejected.
    /// Reuses backend contexts/face registry. GPUI owns paragraph caching through
    /// the optional PlatformTextSystem hook; this method itself adds no cache.
    pub fn prepare_paragraph(
        &self,
        text: &str,
        size: Pixels,
        runs: &[FontRun],
    ) -> Result<crate::ParagraphShape> {
        self.prepare_paragraph_with_options(text, size, runs, Default::default())
    }

    /// Like [`Self::prepare_paragraph`], with an explicit base direction and
    /// content language. The language applies to the whole paragraph and selects
    /// language-specific shaping and line breaking where fonts support it.
    pub fn prepare_paragraph_with_options(
        &self,
        text: &str,
        size: Pixels,
        runs: &[FontRun],
        options: crate::ParagraphOptions,
    ) -> Result<crate::ParagraphShape> {
        self.prepare_paragraph_with_spans(text, size, runs, options, &[])
    }

    /// Shape a paragraph with optional size and language overrides on ordered,
    /// nonoverlapping source ranges. Font descriptors and paint styling are independent.
    pub fn prepare_paragraph_with_spans(
        &self,
        text: &str,
        size: Pixels,
        runs: &[FontRun],
        options: crate::ParagraphOptions,
        spans: &[crate::ParagraphSpan],
    ) -> Result<crate::ParagraphShape> {
        self.prepare_with_boxes(text, size, runs, options, spans, &Default::default())
    }

    pub(crate) fn prepare_with_boxes(
        &self,
        text: &str,
        size: Pixels,
        runs: &[FontRun],
        options: crate::ParagraphOptions,
        spans: &[crate::ParagraphSpan],
        inline: &crate::typeset::InlineGeometry,
    ) -> Result<crate::ParagraphShape> {
        crate::options::validate_spans(text, spans)?;
        ensure!(
            !text.contains(['\n', '\r', '\u{2029}']),
            "expected one logical paragraph"
        );
        let mut state = self.state.lock().unwrap();
        let styles = state.styles(text, runs)?;
        let (mut layout, placeholders) =
            state.build(text, size, &styles, options, spans, inline)?;
        layout.set_alignment(Alignment::Start, AlignmentOptions::default());
        layout.break_all_lines(None);
        crate::validate_layout_geometry(&layout)?;
        let mut faces = Vec::new();
        let mut seen_faces = HashSet::new();
        let mut face_runs = Vec::new();
        for line in layout.lines() {
            for run in line.runs() {
                let source = placeholders.source_range(run.text_range());
                let id = self.register(&run, preview_run(&styles, source))?;
                face_runs.push((run.text_range(), id));
                if seen_faces.insert(id) {
                    faces.push(id);
                }
            }
        }
        face_runs.sort_by_key(|(range, _)| range.start);
        Ok(crate::ParagraphShape::new(
            Arc::from(text),
            layout,
            faces,
            face_runs,
            size,
            inline.icons.clone(),
            placeholders,
        ))
    }
}

// Parley may coalesce adjacent styles. A run shared with document text
// keeps its ordinary lifetime.
fn preview_run(styles: &[(Font, Range<usize>)], range: Range<usize>) -> bool {
    let start = styles.partition_point(|(_, style)| style.end <= range.start);
    let mut intersecting = styles[start..]
        .iter()
        .take_while(|(_, style)| style.start < range.end)
        .filter(|(_, style)| !style.is_empty())
        .peekable();
    intersecting.peek().is_some() && intersecting.all(|(font, _)| font.variations.is_preview())
}

/// The primary family, explicit fallbacks, then any emoji families not listed.
fn family_list<'a>(
    primary: &'a str,
    fallbacks: &'a [String],
    emoji: &'a [String],
) -> Vec<FontFamilyName<'a>> {
    let mut families = Vec::with_capacity(1 + fallbacks.len() + emoji.len());
    families.push(FontFamilyName::named(primary));
    families.extend(fallbacks.iter().map(|name| FontFamilyName::named(name)));
    for name in emoji {
        let listed = name == primary || fallbacks.contains(name);
        if !listed {
            families.push(FontFamilyName::named(name));
        }
    }
    families
}

impl State {
    /// Parley's script fallback does not reach color emoji fonts, so registered
    /// emoji families (named "…Emoji…" and carrying COLR or color bitmaps) are
    /// appended to every family list. Other color fonts never become fallbacks.
    fn refresh_emoji_families(&mut self) {
        let names: Vec<String> = self
            .fonts
            .collection
            .family_names()
            .filter(|name| name.to_lowercase().contains("emoji"))
            .map(str::to_owned)
            .collect();
        let mut emoji: Vec<String> = names
            .into_iter()
            .filter(|name| {
                self.fonts
                    .collection
                    .family_by_name(name)
                    .is_some_and(|family| {
                        family.fonts().iter().any(|font| {
                            font.load(None).is_some_and(|blob| {
                                crate::raster::color::ColorProbe::new(blob.data(), font.index())
                                    .is_some()
                            })
                        })
                    })
            })
            .collect();
        emoji.sort();
        self.emoji_families = emoji;
    }

    fn styles(&self, text: &str, runs: &[FontRun]) -> Result<Vec<(Font, Range<usize>)>> {
        let mut start: usize = 0;
        let mut styles = Vec::with_capacity(runs.len());
        for run in runs {
            let end = start.checked_add(run.len).context("font run overflow")?;
            ensure!(
                end <= text.len() && text.is_char_boundary(start) && text.is_char_boundary(end),
                "invalid font run range"
            );
            let font = self
                .bindings
                .get(&run.font_id)
                .context("unknown requested font ID")?;
            styles.push((font.clone(), start..end));
            start = end;
        }
        ensure!(
            runs.is_empty() || start == text.len(),
            "font runs must cover the line"
        );
        Ok(styles)
    }

    fn build(
        &mut self,
        text: &str,
        size: Pixels,
        styles: &[(Font, Range<usize>)],
        options: crate::ParagraphOptions,
        spans: &[crate::ParagraphSpan],
        inline: &crate::typeset::InlineGeometry,
    ) -> Result<(Layout<()>, Placeholders)> {
        ensure!(
            f32::from(size).is_finite() && size > px(0.0),
            "invalid font size"
        );
        #[cfg(test)]
        {
            self.shape_calls += 1;
        }
        let (shaped, placeholders) = Placeholders::new(text, &inline.icons);
        let mut builder = self
            .layout
            .ranged_builder(&mut self.fonts, &shaped, 1.0, true);
        builder.set_base_direction(crate::options::base_direction(options.direction));
        if let Some(language) = options.language {
            builder.push_default(StyleProperty::Locale(Some(language.parley())));
        }
        if let Some(overflow_wrap) = crate::options::parley_overflow_wrap(options.overflow_wrap) {
            builder.push_default(StyleProperty::OverflowWrap(overflow_wrap));
        }
        if let Some(line_height) = options.line_height {
            ensure!(
                f32::from(line_height).is_finite() && line_height > px(0.0),
                "invalid line height"
            );
            builder.push_default(StyleProperty::LineHeight(parley::LineHeight::Absolute(
                f32::from(line_height),
            )));
        }
        builder.push_default(StyleProperty::FontFamily(FontFamily::List(Cow::Owned(
            family_list(&self.default_family, &[], &self.emoji_families),
        ))));
        builder.push_default(StyleProperty::FontSize(f32::from(size)));
        for span in spans {
            if let Some(language) = span.language {
                builder.push(
                    StyleProperty::Locale(Some(language.parley())),
                    placeholders.range(span.range.clone()),
                );
            }
            if let Some(font_size) = span.font_size {
                builder.push(
                    StyleProperty::FontSize(f32::from(font_size)),
                    placeholders.range(span.range.clone()),
                );
                if let Some(height) = options.line_height {
                    builder.push(
                        StyleProperty::LineHeight(parley::LineHeight::FontSizeRelative(
                            f32::from(height) / f32::from(size),
                        )),
                        placeholders.range(span.range.clone()),
                    );
                }
            }
        }
        for (font, range) in styles {
            let range = placeholders.range(range.clone());
            let primary = if font.family.as_ref() == ".SystemUIFont" {
                &self.default_family
            } else {
                font.family.as_ref()
            };
            let fallbacks = font
                .fallbacks
                .as_ref()
                .map(|f| f.fallback_list())
                .unwrap_or(&[]);
            let family = FontFamily::List(Cow::Owned(family_list(
                primary,
                fallbacks,
                &self.emoji_families,
            )));
            builder.push(StyleProperty::FontFamily(family), range.clone());
            builder.push(
                StyleProperty::FontWeight(parley::FontWeight::new(font.weight.0)),
                range.clone(),
            );
            let style = match font.style {
                gpui::FontStyle::Normal => parley::FontStyle::Normal,
                gpui::FontStyle::Italic => parley::FontStyle::Italic,
                gpui::FontStyle::Oblique => parley::FontStyle::Oblique(None),
            };
            builder.push(StyleProperty::FontStyle(style), range.clone());
            let variations = font
                .variations
                .settings()
                .iter()
                .map(|(tag, value)| {
                    Ok(parley::FontVariation::new(
                        parley::setting::Tag::parse(&tag.to_string())
                            .context("invalid axis tag")?,
                        *value,
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            builder.push(
                StyleProperty::FontVariations(parley::FontVariations::List(Cow::Owned(variations))),
                range.clone(),
            );
            let features = font
                .features
                .tag_value_list()
                .iter()
                .map(|(tag, value)| {
                    Ok(parley::FontFeature::new(
                        parley::setting::Tag::parse(tag).context("invalid feature tag")?,
                        (*value).try_into()?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            builder.push(
                StyleProperty::FontFeatures(parley::FontFeatures::List(Cow::Owned(features))),
                range.clone(),
            );
        }
        for badge in inline.badges.iter() {
            builder.push(
                StyleProperty::TextWrapMode(parley::TextWrapMode::NoWrap),
                placeholders.range(crate::typeset::badge_content(badge)),
            );
        }
        for (id, icon) in inline.icons.iter().enumerate() {
            builder.push_inline_box(parley::InlineBox {
                id: id as u64,
                index: placeholders.position(id),
                width: f32::from(icon.size.width),
                height: f32::from(icon.size.height),
                baseline: Some(f32::from(icon.baseline)),
                vertical_align: Default::default(),
            });
        }
        let layout = builder.build(&shaped);
        Ok((layout, placeholders))
    }

    fn shape(
        &mut self,
        text: &str,
        size: Pixels,
        styles: &[(Font, Range<usize>)],
    ) -> Result<Layout<()>> {
        ensure!(
            !text.contains(['\n', '\r', '\u{2028}', '\u{2029}']),
            "expected a single logical line"
        );
        let (mut layout, _) = self.build(
            text,
            size,
            styles,
            crate::ParagraphOptions::default(),
            &[],
            &Default::default(),
        )?;
        layout.set_alignment(Alignment::Start, AlignmentOptions::default());
        layout.break_all_lines(None);
        Ok(layout)
    }
}

impl PlatformTextSystem for ParleyTextSystem {
    fn is_preview_font(&self, id: FontId) -> bool {
        crate::registry::is_preview_id(id)
    }
    fn preview_descriptor(&self, id: FontId) -> Option<Font> {
        self.state.lock().unwrap().bindings.get(&id).cloned()
    }

    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        // Validate the entire batch before changing the collection or generation.
        let mut validation =
            parley::fontique::Collection::new(parley::fontique::CollectionOptions {
                shared: false,
                system_fonts: false,
            });
        let blobs = fonts
            .into_iter()
            .map(|bytes| {
                let blob = parley::fontique::Blob::new(Arc::new(bytes.into_owned()));
                let registered = validation.register_fonts(blob.clone(), None);
                ensure!(!registered.is_empty(), "invalid or unnamed font data");
                let families = registered
                    .into_iter()
                    .map(|(id, fonts)| {
                        let name = validation
                            .family_name(id)
                            .context("missing validated family")?
                            .to_owned();
                        let indices = fonts.iter().map(|font| font.index()).collect::<Vec<_>>();
                        Ok((name, indices))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok((blob, families))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut state = self.state.lock().unwrap();
        for (blob, families) in blobs {
            // Fontique appends even identical memory fonts. Check every face of
            // the blob against its target family, including collection indices.
            // Do not keep a separate index that would itself retain font bytes.
            let duplicate = families.iter().all(|(name, indices)| {
                state.fonts.collection.family_by_name(name).is_some_and(|family| {
                    indices.iter().all(|index| family.fonts().iter().any(|font| {
                        font.index() == *index && matches!(font.source().kind(),
                            parley::fontique::SourceKind::Memory(data) if data.data() == blob.data())
                    }))
                })
            });
            if !duplicate {
                state.fonts.collection.register_fonts(blob, None);
            }
        }
        state.refresh_emoji_families();
        state.generation += 1;
        state.descriptors.clear();
        Ok(())
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn gpui::MissingGlyphSink>>) {
        self.state.lock().unwrap().missing_sink = sink;
    }

    fn all_font_names(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap()
            .fonts
            .collection
            .family_names()
            .map(str::to_owned)
            .collect()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        let mut state = self.state.lock().unwrap();
        if let Some(&id) = state.descriptors.get(descriptor) {
            return Ok(id);
        }
        let family = if descriptor.family.as_ref() == ".SystemUIFont" {
            state.default_family.clone()
        } else {
            descriptor.family.to_string()
        };
        ensure!(
            state.fonts.collection.family_by_name(&family).is_some(),
            "font family is unavailable: {family}"
        );
        let layout = state.shape(" ", px(16.0), &[(descriptor.clone(), 0..1)])?;
        let line = layout
            .lines()
            .next()
            .context("font probe produced no line")?;
        let run = line.runs().next().context("font probe produced no face")?;
        let preview = descriptor.variations.is_preview();
        let resolved = self.register(&run, preview)?;
        let id = if let Some(&id) = state
            .aliases
            .get(descriptor)
            .and_then(|ids| ids.get(&resolved))
        {
            id
        } else {
            let id = if preview {
                self.preview_faces.lock().unwrap().alias(resolved)?
            } else {
                self.faces.write().unwrap().alias(resolved)?
            };
            state.bindings.insert(id, descriptor.clone());
            state
                .aliases
                .entry(descriptor.clone())
                .or_default()
                .insert(resolved, id);
            id
        };
        if !preview {
            state.descriptors.insert(descriptor.clone(), id);
        }
        Ok(id)
    }

    fn font_capabilities(&self) -> gpui::FontCapabilities {
        gpui::FontCapabilities {
            feature_introspection: true,
            axis_introspection: true,
            static_variations: true,
        }
    }

    fn font_table(
        &self,
        id: FontId,
        tag: gpui::FontTag,
    ) -> Result<gpui::FontQuery<Option<Vec<u8>>>> {
        let face = self.face(id)?;
        let data = face.data();
        let font = skrifa::FontRef::from_index(data.data.data(), data.index)?;
        let tag = skrifa::Tag::new(tag.as_bytes());
        let table = if font
            .table_directory()
            .table_records()
            .iter()
            .any(|record| record.tag() == tag)
        {
            Some(
                font.table_data(tag)
                    .context("unreadable font table")?
                    .as_bytes()
                    .to_vec(),
            )
        } else {
            None
        };
        Ok(gpui::FontQuery::Supported(table))
    }

    fn font_metrics(&self, id: FontId) -> FontMetrics {
        self.face(id)
            .and_then(|face| face.metrics())
            .expect("invalid Parley font metrics")
    }
    fn typographic_bounds(&self, id: FontId, glyph: GlyphId) -> Result<Bounds<f32>> {
        self.face(id)?.typographic_bounds(glyph)
    }
    fn advance(&self, id: FontId, glyph: GlyphId) -> Result<Size<f32>> {
        self.face(id)?.advance(glyph)
    }
    fn glyph_for_char(&self, id: FontId, ch: char) -> Option<GlyphId> {
        self.face(id).ok()?.glyph_for_char(ch)
    }
    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        let face = self.face(params.font_id)?;
        self.raster
            .lock()
            .unwrap()
            .raster_bounds_for_face(&face, params)
    }
    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        let face = self.face(params.font_id)?;
        #[cfg(test)]
        self.raster_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.raster
            .lock()
            .unwrap()
            .rasterize_face(&face, params, bounds)
    }
    fn layout_line(&self, text: &str, size: Pixels, runs: &[FontRun]) -> LineLayout {
        match self.try_layout_line(text, size, runs) {
            Ok(line) => line,
            Err(error) => {
                let handler = self.state.lock().unwrap().layout_error_handler.clone();
                handler(&error);
                self.rejected_line(text, size)
            }
        }
    }
    fn paragraph_support(&self) -> gpui::ParagraphSupport {
        gpui::ParagraphSupport::Full
    }
    fn shape_paragraph(
        &self,
        request: gpui::ParagraphRequest<'_>,
    ) -> Result<Arc<dyn gpui::PlatformParagraphShape>> {
        // Line height has no GPUI equivalent; it stays on the extension API.
        let options = crate::ParagraphOptions {
            direction: request.options.direction,
            language: request
                .options
                .language
                .as_deref()
                .map(crate::TextLanguage::parse)
                .transpose()?,
            line_height: None,
            overflow_wrap: gpui::OverflowWrap::Normal,
        };
        Ok(Arc::new(self.prepare_paragraph_with_options(
            request.text,
            request.font_size,
            request.runs,
            options,
        )?))
    }
    fn recommended_rendering_mode(&self, _: FontId, _: Pixels) -> TextRenderingMode {
        TextRenderingMode::Grayscale
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "backend/rtl_tests.rs"]
mod rtl_tests;

#[cfg(test)]
#[path = "paragraph/tests.rs"]
mod paragraph_tests;

// todo("windows"): remove
#![cfg_attr(windows, allow(dead_code))]

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    AtlasTextureId, AtlasTile, Background, Bounds, ContentMask, Corners, Edges, HitboxId, Hsla,
    NativeViewId, Pixels, Point, Radians, ScaledPixels, Size, bounds_tree::BoundsTree, point,
};
use std::{
    fmt::Debug,
    iter::Peekable,
    ops::{Add, Range, Sub},
    slice,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

fn next_command_identity() -> u64 {
    static NEXT_COMMAND: AtomicU64 = AtomicU64::new(1);
    NEXT_COMMAND.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
pub(crate) struct SpriteAnimation {
    transformation: crate::TimedTransformation,
    center: Point<Pixels>,
    scale_factor: f32,
    pose: crate::Transformation,
    base_color: Hsla,
    sprite_indices: smallvec::SmallVec<[usize; 1]>,
    revision: u64,
}

impl SpriteAnimation {
    pub(crate) fn new(
        transformation: crate::TimedTransformation,
        center: Point<Pixels>,
        scale_factor: f32,
    ) -> Self {
        Self {
            transformation,
            center,
            scale_factor,
            pose: transformation.at(Duration::ZERO),
            base_color: Hsla::default(),
            sprite_indices: smallvec::SmallVec::new(),
            revision: 0,
        }
    }

    fn apply(&self, sprite: &mut MonochromeSprite) {
        sprite.transformation = self.pose.into_matrix(self.center, self.scale_factor);
        sprite.color = self.base_color.opacity(self.pose.alpha_factor());
    }
}

#[allow(non_camel_case_types, unused)]
#[expect(missing_docs)]
pub type PathVertex_ScaledPixels = PathVertex<ScaledPixels>;

#[expect(missing_docs)]
pub type DrawOrder = u32;

/// A boolean stored as a `u32` so that GPU-facing structs contain no
/// compiler-inserted padding bytes, which would be undefined behavior to
/// reinterpret as `&[u8]` when writing instance buffers. Guaranteed to be
/// `0` or `1` by construction; shaders read it as a `u32`/`uint`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct PaddedBool32(u32);

impl From<bool> for PaddedBool32 {
    fn from(value: bool) -> Self {
        PaddedBool32(value as u32)
    }
}

#[derive(Default)]
#[expect(missing_docs)]
pub struct Scene {
    pub(crate) preview_pages: gpui_util::collections::FxHashMap<AtlasTextureId, Arc<()>>,
    pub(crate) deferred_preview: bool,
    pub(crate) retry_preview_upload: bool,
    pub(crate) blocked_preview_pages: gpui_util::collections::FxHashSet<AtlasTextureId>,
    pub(crate) paint_operations: Vec<PaintOperation>,
    /// Kind-free by design (#583 decision D2): insert only with
    /// `BoundsTree::insert_kind_free`, so fences keep consecutive orders.
    primitive_bounds: BoundsTree,
    layer_stack: Vec<DrawOrder>,
    /// The bounds of each layer in `layer_stack`. A native view in a layer
    /// fences them all, so what the layer paints after the view stays above
    /// what is painted over the layer later.
    layer_bounds_stack: Vec<Bounds<ScaledPixels>>,
    sort_keys: Vec<(u64, usize)>,
    sprite_animations: gpui_util::collections::FxHashMap<u64, SpriteAnimation>,
    pub shadows: Vec<Shadow>,
    pub quads: Vec<Quad>,
    pub paths: Vec<Path<ScaledPixels>>,
    pub underlines: Vec<Underline>,
    pub monochrome_sprites: Vec<MonochromeSprite>,
    pub subpixel_sprites: Vec<SubpixelSprite>,
    pub polychrome_sprites: Vec<PolychromeSprite>,
    pub surfaces: Vec<PaintSurface>,
    pub custom_draws: Vec<CustomDraw>,
    /// Ordered, directly rendered fragment shader instances.
    pub shader_draws: Vec<ShaderDraw>,
    /// Explicit backdrop sampling boundaries.
    pub backdrops: Vec<crate::BackdropDraw>,
    /// Ordered begin/end markers for captured subtrees.
    pub layer_boundaries: Vec<crate::LayerBoundary>,
    /// Where platform views show through the scene, in draw order.
    pub native_views: Vec<PaintNativeView>,
}

#[expect(missing_docs)]
impl Scene {
    pub fn clear(&mut self) {
        self.preview_pages.clear();
        self.deferred_preview = false;
        self.retry_preview_upload = false;
        self.blocked_preview_pages.clear();
        self.paint_operations.clear();
        self.sprite_animations.clear();
        self.primitive_bounds.clear();
        self.layer_stack.clear();
        self.layer_bounds_stack.clear();
        self.paths.clear();
        self.shadows.clear();
        self.quads.clear();
        self.underlines.clear();
        self.monochrome_sprites.clear();
        self.subpixel_sprites.clear();
        self.polychrome_sprites.clear();
        self.surfaces.clear();
        self.custom_draws.clear();
        self.shader_draws.clear();
        self.backdrops.clear();
        self.layer_boundaries.clear();
        self.native_views.clear();
    }

    pub fn len(&self) -> usize {
        self.paint_operations.len()
    }

    pub fn push_layer(&mut self, bounds: Bounds<ScaledPixels>) {
        let order = self.primitive_bounds.insert_kind_free(bounds);
        self.layer_stack.push(order);
        self.layer_bounds_stack.push(bounds);
        self.paint_operations
            .push(PaintOperation::StartLayer(bounds));
    }

    pub fn pop_layer(&mut self) {
        self.layer_stack.pop();
        self.layer_bounds_stack.pop();
        self.paint_operations.push(PaintOperation::EndLayer);
    }

    pub fn insert_primitive(&mut self, primitive: impl Into<Primitive>) {
        self.insert_retained_primitive(primitive.into(), next_command_identity());
    }

    fn insert_retained_primitive(&mut self, mut primitive: Primitive, identity: u64) {
        // The animation can move beyond its starting bounds. Order it
        // against every primitive it can touch within the sprite's clip.
        let mut bounds = if self.sprite_animations.contains_key(&identity) {
            primitive.content_mask().bounds
        } else {
            *primitive.bounds()
        };
        if let Primitive::Path(path) = &primitive
            && let Some(tiles) = path.winding_tiles()
        {
            bounds = bounds.union(&tiles.painted_bounds());
        }
        let clipped_bounds = bounds.intersect(&primitive.content_mask().bounds);

        if clipped_bounds.is_empty() {
            return;
        }

        // A backdrop is a global pass barrier, including inside a native layer
        // whose children would otherwise share a draw order. Inserting the
        // fence twice gives two consecutive orders, because the scene's tree
        // never shares an order between intersecting bounds.
        let order = if matches!(
            primitive,
            Primitive::Backdrop(_) | Primitive::LayerBoundary(_)
        ) {
            let fence = primitive.content_mask().bounds;
            let order = self.primitive_bounds.insert_kind_free(fence);
            let after = self.primitive_bounds.insert_kind_free(fence);
            self.layer_stack.fill(after);
            order
        } else if matches!(primitive, Primitive::NativeView(_)) && !self.layer_stack.is_empty() {
            // A native view erases what was drawn before it within its bounds,
            // so what its layers paint after it must be drawn after it, not
            // with the layers' shared order. The fence covers the layers too:
            // their later primitives take the order after the view, which is
            // what overlapping primitives painted after the layers must exceed.
            let fence = self
                .layer_bounds_stack
                .iter()
                .fold(clipped_bounds, |fence, layer| fence.union(layer));
            let order = self.primitive_bounds.insert_kind_free(fence);
            let after = self.primitive_bounds.insert_kind_free(fence);
            self.layer_stack.fill(after);
            order
        } else {
            self.layer_stack
                .last()
                .copied()
                .unwrap_or_else(|| self.primitive_bounds.insert_kind_free(clipped_bounds))
        };
        match &mut primitive {
            Primitive::LayerBoundary(draw) => {
                draw.order = order;
                self.layer_boundaries.push(draw.clone());
            }
            Primitive::Backdrop(draw) => {
                draw.order = order;
                self.backdrops.push(draw.clone());
            }
            Primitive::Shadow(shadow) => {
                shadow.order = order;
                self.shadows.push(*shadow);
            }
            Primitive::Quad(quad) => {
                quad.order = order;
                self.quads.push(*quad);
            }
            Primitive::Path(path) => {
                path.order = order;
                path.id = PathId(self.paths.len());
                self.paths.push(path.clone());
            }
            Primitive::Underline(underline) => {
                underline.order = order;
                self.underlines.push(*underline);
            }
            Primitive::MonochromeSprite(sprite) => {
                sprite.order = order;
                self.monochrome_sprites.push(*sprite);
            }
            Primitive::SubpixelSprite(sprite) => {
                sprite.order = order;
                self.subpixel_sprites.push(*sprite);
            }
            Primitive::PolychromeSprite(sprite) => {
                sprite.order = order;
                self.polychrome_sprites.push(*sprite);
            }
            Primitive::Shader(draw) => {
                draw.order = order;
                self.shader_draws.push(draw.clone());
            }
            Primitive::Custom(draw) => {
                draw.order = order;
                self.custom_draws.push(draw.clone());
            }
            Primitive::Surface(surface) => {
                surface.order = order;
                self.surfaces.push(surface.clone());
            }
            Primitive::NativeView(native_view) => {
                native_view.order = order;
                self.native_views.push(*native_view);
            }
        }
        self.paint_operations
            .push(PaintOperation::Primitive(primitive, identity));
    }

    pub(crate) fn insert_animated_sprite(
        &mut self,
        sprite: MonochromeSprite,
        mut animation: SpriteAnimation,
    ) {
        if sprite.content_mask.bounds.is_empty() {
            return;
        }
        let identity = next_command_identity();
        animation.revision = identity;
        animation.base_color = sprite.color;
        self.sprite_animations.insert(identity, animation);
        self.insert_retained_primitive(sprite.into(), identity);
    }

    pub(crate) fn animation_frame_interval(&self) -> Option<Duration> {
        self.sprite_animations
            .values()
            .map(|animation| {
                animation
                    .transformation
                    .min_frame_interval()
                    .unwrap_or_default()
            })
            .min()
    }

    pub(crate) fn advance_animations(&mut self, elapsed: Duration) {
        for animation in self.sprite_animations.values_mut() {
            let pose = animation.transformation.at(elapsed);
            if animation.pose != pose {
                animation.pose = pose;
                animation.revision = next_command_identity();
                for &index in &animation.sprite_indices {
                    animation.apply(&mut self.monochrome_sprites[index]);
                }
            }
        }
    }

    fn visual_revision(&self, identity: u64) -> u64 {
        self.sprite_animations
            .get(&identity)
            .map_or(identity, |animation| animation.revision)
    }

    pub fn replay(&mut self, range: Range<usize>, prev_scene: &Scene) {
        for operation in &prev_scene.paint_operations[range] {
            match operation {
                PaintOperation::Primitive(primitive, identity) => {
                    if !prev_scene.preview_pages.is_empty() {
                        let tile = match primitive {
                            Primitive::MonochromeSprite(s) => Some(s.tile),
                            Primitive::SubpixelSprite(s) => Some(s.tile),
                            Primitive::PolychromeSprite(s) => Some(s.tile),
                            Primitive::Shader(s) => s.glyph_mask,
                            _ => None,
                        };
                        if let Some(tile) = tile
                            && let Some(page) = prev_scene.preview_pages.get(&tile.texture_id)
                        {
                            self.preview_pages
                                .entry(tile.texture_id)
                                .or_insert_with(|| page.clone());
                        }
                    }
                    if let Some(animation) = prev_scene.sprite_animations.get(identity) {
                        self.sprite_animations.insert(*identity, animation.clone());
                    }
                    self.insert_retained_primitive(primitive.clone(), *identity)
                }
                PaintOperation::StartLayer(bounds) => self.push_layer(*bounds),
                PaintOperation::EndLayer => self.pop_layer(),
            }
        }
    }

    /// Begin an explicit captured subtree. End with the returned description.
    pub fn begin_layer_capture(
        &mut self,
        capture: std::sync::Arc<crate::LayerCapture>,
        viewport: ContentMask<ScaledPixels>,
    ) {
        self.insert_primitive(Primitive::LayerBoundary(crate::LayerBoundary {
            order: 0,
            bounds: viewport.bounds,
            content_mask: viewport,
            capture,
            begin: true,
        }));
    }
    /// End the matching captured subtree.
    pub fn end_layer_capture(
        &mut self,
        capture: std::sync::Arc<crate::LayerCapture>,
        viewport: ContentMask<ScaledPixels>,
    ) {
        self.insert_primitive(Primitive::LayerBoundary(crate::LayerBoundary {
            order: 0,
            bounds: viewport.bounds,
            content_mask: viewport,
            capture,
            begin: false,
        }));
    }
    /// Validate nesting, bounds and command revisions before any group GPU work.
    pub fn layer_plans(
        &self,
        viewport: Size<crate::DevicePixels>,
    ) -> anyhow::Result<Vec<crate::LayerPlan>> {
        use anyhow::ensure;
        use std::sync::Arc;
        if self.layer_boundaries.is_empty() {
            return Ok(Vec::new());
        }
        ensure!(
            self.layer_boundaries.len() <= crate::MAX_LAYER_GROUPS * 2,
            "at most four captured groups per frame"
        );
        let mut plans: Vec<crate::LayerPlan> = Vec::new();
        let mut revisions: Vec<Vec<u64>> = Vec::new();
        let mut stack: Vec<(Arc<crate::LayerCapture>, usize)> = Vec::new();
        for operation in &self.paint_operations {
            let PaintOperation::Primitive(primitive, identity) = operation else {
                continue;
            };
            let closing = matches!(primitive,Primitive::LayerBoundary(boundary) if !boundary.begin);
            for (depth, (_, slot)) in stack.iter().enumerate() {
                // The group's own opacity/boundary can change without repainting
                // its retained descendants. Nested boundaries remain part of the
                // parent's revision because they affect its captured pixels.
                if closing && depth + 1 == stack.len() {
                    continue;
                }
                revisions[*slot].push(self.visual_revision(*identity));
                ensure!(
                    revisions[*slot].len() <= crate::MAX_LAYER_COMMANDS,
                    "captured group exceeds 65536 commands"
                );
            }
            if let Primitive::LayerBoundary(boundary) = primitive {
                let index = self
                    .layer_boundaries
                    .iter()
                    .position(|b| {
                        b.order == boundary.order
                            && b.begin == boundary.begin
                            && Arc::ptr_eq(&b.capture, &boundary.capture)
                    })
                    .ok_or_else(|| anyhow::anyhow!("missing layer boundary"))?;
                if boundary.begin {
                    ensure!(
                        plans.len() < crate::MAX_LAYER_GROUPS,
                        "at most four captured groups per frame"
                    );
                    let plan = crate::LayerPlan::new(&boundary.capture, viewport, index)?;
                    if let Some((_, parent)) = stack.last() {
                        let p = &plans[*parent];
                        ensure!(
                            plan.origin[0] >= p.origin[0]
                                && plan.origin[1] >= p.origin[1]
                                && plan.origin[0] + plan.size[0] <= p.origin[0] + p.size[0]
                                && plan.origin[1] + plan.size[1] <= p.origin[1] + p.size[1],
                            "nested layer escapes its parent capture"
                        );
                    }
                    let slot = plans.len();
                    plans.push(plan);
                    revisions.push(Vec::new());
                    stack.push((boundary.capture.clone(), slot));
                } else {
                    let (capture, slot) = stack
                        .pop()
                        .ok_or_else(|| anyhow::anyhow!("unmatched layer end"))?;
                    ensure!(
                        Arc::ptr_eq(&capture, &boundary.capture),
                        "crossed layer boundaries"
                    );
                    plans[slot].end_index = index;
                    plans[slot].revision = std::mem::take(&mut revisions[slot]).into();
                }
                continue;
            }
            if !stack.is_empty() {
                ensure!(
                    !matches!(primitive, Primitive::Backdrop(_)),
                    "backdrop sampling inside captured groups is not supported"
                );
                ensure!(
                    !matches!(primitive, Primitive::SubpixelSprite(_)),
                    "captured text requires grayscale glyph coverage"
                );
                // A platform view is composited by the window system beneath
                // the rendered content, so it can't be captured into a texture.
                ensure!(
                    !matches!(primitive, Primitive::NativeView(_)),
                    "native views inside captured groups are not supported"
                );
            }
            for (_, slot) in &stack {
                let plan = &mut plans[*slot];
                if matches!(primitive, Primitive::Custom(_) | Primitive::Surface(_)) {
                    plan.reusable = false;
                }
                let clipped = primitive
                    .bounds()
                    .intersect(&primitive.content_mask().bounds);
                ensure!(
                    clipped.is_empty()
                        || (clipped.left().0 >= plan.origin[0] as f32
                            && clipped.top().0 >= plan.origin[1] as f32
                            && clipped.right().0 <= (plan.origin[0] + plan.size[0]) as f32
                            && clipped.bottom().0 <= (plan.origin[1] + plan.size[1]) as f32),
                    "paint escapes its layer capture; apply the capture content mask"
                );
            }
        }
        ensure!(stack.is_empty(), "unclosed layer capture");
        Ok(plans)
    }

    /// Conservative whole-prefix dependencies for backdrop capture reuse.
    /// Retained replay preserves identities; newly painted commands invalidate.
    pub fn backdrop_cache_keys(
        &self,
        viewport: Size<crate::DevicePixels>,
    ) -> anyhow::Result<Vec<crate::BackdropCacheKey>> {
        if self.backdrops.is_empty() {
            return Ok(Vec::new());
        }
        anyhow::ensure!(
            self.backdrops.len() <= crate::MAX_BACKDROPS,
            "at most four backdrop boundaries per frame"
        );
        let mut keys = Vec::new();
        let mut revision = Vec::new();
        let mut reusable = true;
        for operation in &self.paint_operations {
            let PaintOperation::Primitive(primitive, identity) = operation else {
                continue;
            };
            if let Primitive::Backdrop(draw) = primitive {
                let plan = draw.plan(viewport)?;
                keys.push((
                    draw.order,
                    crate::BackdropCacheKey {
                        viewport,
                        origin: plan.origin,
                        size: plan.size,
                        filter: [plan.parameters[0], plan.parameters[1]],
                        revision: revision.clone().into(),
                        reusable,
                    },
                ));
            }
            // These producers can mutate pixels without new retained commands.
            if matches!(primitive, Primitive::Custom(_) | Primitive::Surface(_)) {
                reusable = false;
            }
            if revision.len() < crate::MAX_LAYER_COMMANDS {
                let order = match primitive {
                    Primitive::Shadow(p) => p.order,
                    Primitive::Quad(p) => p.order,
                    Primitive::Path(p) => p.order,
                    Primitive::Underline(p) => p.order,
                    Primitive::MonochromeSprite(p) => p.order,
                    Primitive::SubpixelSprite(p) => p.order,
                    Primitive::PolychromeSprite(p) => p.order,
                    Primitive::Surface(p) => p.order,
                    Primitive::Custom(p) => p.order,
                    Primitive::Shader(p) => p.order,
                    Primitive::Backdrop(p) => p.order,
                    Primitive::LayerBoundary(p) => p.order,
                    Primitive::NativeView(p) => p.order,
                };
                revision.push((self.visual_revision(*identity), order));
            } else {
                reusable = false;
            }
        }
        anyhow::ensure!(
            keys.len() == self.backdrops.len(),
            "backdrops require scene insertion/replay"
        );
        keys.sort_by_key(|(order, _)| *order);
        Ok(keys.into_iter().map(|(_, key)| key).collect())
    }

    pub fn finish(&mut self) {
        let keys = &mut self.sort_keys;
        sort_in_place(&mut self.shadows, keys, |shadow| (shadow.order, 0));
        sort_in_place(&mut self.quads, keys, |quad| (quad.order, 0));
        self.paths.sort_by_key(|path| path.order);
        sort_in_place(&mut self.underlines, keys, |underline| (underline.order, 0));
        sort_in_place(&mut self.monochrome_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        if !self.sprite_animations.is_empty() {
            // Match the same stable order as the renderer vector without
            // changing MonochromeSprite's public layout.
            for animation in self.sprite_animations.values_mut() {
                animation.sprite_indices.clear();
            }
            let mut identities: Vec<_> = self
                .paint_operations
                .iter()
                .filter_map(|op| match op {
                    PaintOperation::Primitive(Primitive::MonochromeSprite(sprite), identity) => {
                        Some(((sprite.order, sprite.tile.texture_id.index), *identity))
                    }
                    _ => None,
                })
                .collect();
            identities.sort_by_key(|entry| entry.0);
            for (index, (_, identity)) in identities.into_iter().enumerate() {
                if let Some(animation) = self.sprite_animations.get_mut(&identity) {
                    animation.sprite_indices.push(index);
                    animation.apply(&mut self.monochrome_sprites[index]);
                }
            }
        }
        sort_in_place(&mut self.subpixel_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        sort_in_place(&mut self.polychrome_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        self.surfaces.sort_by_key(|surface| surface.order);
        self.custom_draws.sort_by_key(|draw| draw.order);
        self.shader_draws.sort_by_key(|draw| draw.order);
        self.backdrops.sort_by_key(|draw| draw.order);
        self.layer_boundaries.sort_by_key(|draw| draw.order);
        self.native_views
            .sort_by_key(|native_view| native_view.order);
        self.keep_first_painted_native_views();
    }

    /// Drops every occurrence of a native view but the one painted first,
    /// because a platform view can only be in one place.
    ///
    /// That is the occurrence whose hitbox takes the view's mouse input. It
    /// isn't always the first in the drawing order, which depends on what each
    /// occurrence overlaps.
    fn keep_first_painted_native_views(&mut self) {
        let native_views = &self.native_views;
        let is_repeated = native_views.iter().enumerate().any(|(index, native_view)| {
            native_views[..index]
                .iter()
                .any(|earlier| earlier.id == native_view.id)
        });
        if !is_repeated {
            return;
        }
        let mut first_painted: Vec<(NativeViewId, HitboxId)> = Vec::new();
        for operation in &self.paint_operations {
            if let PaintOperation::Primitive(Primitive::NativeView(native_view), _) = operation
                && !first_painted.iter().any(|(id, _)| *id == native_view.id)
            {
                first_painted.push((native_view.id, native_view.hitbox_id));
            }
        }
        self.native_views
            .retain(|native_view| first_painted.contains(&(native_view.id, native_view.hitbox_id)));
    }

    #[cfg_attr(
        all(
            any(target_os = "linux", target_os = "freebsd"),
            not(any(feature = "x11", feature = "wayland"))
        ),
        allow(dead_code)
    )]
    pub fn batches(&self) -> impl Iterator<Item = PrimitiveBatch> + '_ {
        BatchIterator {
            shadows_start: 0,
            shadows_iter: self.shadows.iter().peekable(),
            quads_start: 0,
            quads_iter: self.quads.iter().peekable(),
            paths_start: 0,
            paths_iter: self.paths.iter().peekable(),
            underlines_start: 0,
            underlines_iter: self.underlines.iter().peekable(),
            monochrome_sprites_start: 0,
            monochrome_sprites_iter: self.monochrome_sprites.iter().peekable(),
            subpixel_sprites_start: 0,
            subpixel_sprites_iter: self.subpixel_sprites.iter().peekable(),
            polychrome_sprites_start: 0,
            polychrome_sprites_iter: self.polychrome_sprites.iter().peekable(),
            layer_boundary_start: 0,
            layer_boundary_iter: self.layer_boundaries.iter().peekable(),
            backdrop_start: 0,
            backdrop_iter: self.backdrops.iter().peekable(),
            shader_start: 0,
            shader_iter: self.shader_draws.iter().peekable(),
            custom_start: 0,
            custom_iter: self.custom_draws.iter().peekable(),
            surfaces_start: 0,
            surfaces_iter: self.surfaces.iter().peekable(),
            native_views_start: 0,
            native_views_iter: self.native_views.iter().peekable(),
        }
    }
}

/// Sort compact keys, keeping insertion order for ties, then permute the primitives once.
fn sort_in_place<T: Copy>(
    primitives: &mut [T],
    keys: &mut Vec<(u64, usize)>,
    key: impl Fn(&T) -> (u32, u32),
) {
    if primitives.is_sorted_by_key(&key) {
        return;
    }
    keys.clear();
    keys.extend(primitives.iter().enumerate().map(|(index, primitive)| {
        let (major, minor) = key(primitive);
        ((u64::from(major) << 32) | u64::from(minor), index)
    }));
    keys.sort_unstable();

    // Each index maps a target to its source. Visit each permutation cycle once.
    for start in 0..primitives.len() {
        if keys[start].1 == start {
            continue;
        }
        let displaced = primitives[start];
        let mut target = start;
        loop {
            let source = keys[target].1;
            keys[target].1 = target;
            if source == start {
                primitives[target] = displaced;
                break;
            }
            primitives[target] = primitives[source];
            target = source;
        }
    }
}

#[cfg(test)]
#[test]
fn primitive_sort_preserves_insertion_order_for_equal_keys() {
    let mut entries = [(2, 0, 'a'), (1, 1, 'b'), (2, 0, 'c'), (1, 0, 'd')];
    sort_in_place(&mut entries, &mut Vec::new(), |entry| (entry.0, entry.1));
    assert_eq!(
        entries,
        [(1, 0, 'd'), (1, 1, 'b'), (2, 0, 'a'), (2, 0, 'c')]
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Default)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
pub(crate) enum PrimitiveKind {
    Shadow,
    #[default]
    Quad,
    Path,
    Underline,
    MonochromeSprite,
    SubpixelSprite,
    PolychromeSprite,
    Surface,
    NativeView,
    Custom,
    Shader,
    Backdrop,
    LayerBoundary,
}

pub(crate) enum PaintOperation {
    Primitive(Primitive, u64),
    StartLayer(Bounds<ScaledPixels>),
    EndLayer,
}

#[derive(Clone)]
#[expect(missing_docs)]
pub enum Primitive {
    Shadow(Shadow),
    Quad(Quad),
    Path(Path<ScaledPixels>),
    Underline(Underline),
    MonochromeSprite(MonochromeSprite),
    SubpixelSprite(SubpixelSprite),
    PolychromeSprite(PolychromeSprite),
    Surface(PaintSurface),
    NativeView(PaintNativeView),
    Custom(CustomDraw),
    Shader(ShaderDraw),
    Backdrop(crate::BackdropDraw),
    LayerBoundary(crate::LayerBoundary),
}

#[expect(missing_docs)]
impl Primitive {
    pub fn bounds(&self) -> &Bounds<ScaledPixels> {
        match self {
            // An inset shadow paints its element's box around the hole in `bounds`.
            Primitive::Shadow(shadow) if shadow.inset != 0 => &shadow.element_bounds,
            Primitive::Shadow(shadow) => &shadow.bounds,
            Primitive::Quad(quad) => &quad.bounds,
            Primitive::Path(path) => &path.bounds,
            Primitive::Underline(underline) => &underline.bounds,
            Primitive::MonochromeSprite(sprite) => &sprite.bounds,
            Primitive::SubpixelSprite(sprite) => &sprite.bounds,
            Primitive::PolychromeSprite(sprite) => &sprite.bounds,
            Primitive::Surface(surface) => &surface.bounds,
            Primitive::NativeView(native_view) => &native_view.bounds,
            Primitive::Custom(draw) => &draw.bounds,
            Primitive::Shader(draw) => &draw.bounds,
            Primitive::Backdrop(draw) => &draw.bounds,
            Primitive::LayerBoundary(draw) => &draw.bounds,
        }
    }

    pub fn content_mask(&self) -> &ContentMask<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.content_mask,
            Primitive::Quad(quad) => &quad.content_mask,
            Primitive::Path(path) => &path.content_mask,
            Primitive::Underline(underline) => &underline.content_mask,
            Primitive::MonochromeSprite(sprite) => &sprite.content_mask,
            Primitive::SubpixelSprite(sprite) => &sprite.content_mask,
            Primitive::PolychromeSprite(sprite) => &sprite.content_mask,
            Primitive::Surface(surface) => &surface.content_mask,
            Primitive::NativeView(native_view) => &native_view.content_mask,
            Primitive::Custom(draw) => &draw.content_mask,
            Primitive::Shader(draw) => &draw.content_mask,
            Primitive::Backdrop(draw) => &draw.content_mask,
            Primitive::LayerBoundary(draw) => &draw.content_mask,
        }
    }
}

#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
struct BatchIterator<'a> {
    layer_boundary_start: usize,
    layer_boundary_iter: Peekable<slice::Iter<'a, crate::LayerBoundary>>,
    backdrop_start: usize,
    backdrop_iter: Peekable<slice::Iter<'a, crate::BackdropDraw>>,
    shader_start: usize,
    shader_iter: Peekable<slice::Iter<'a, ShaderDraw>>,
    custom_start: usize,
    custom_iter: Peekable<slice::Iter<'a, CustomDraw>>,
    shadows_start: usize,
    shadows_iter: Peekable<slice::Iter<'a, Shadow>>,
    quads_start: usize,
    quads_iter: Peekable<slice::Iter<'a, Quad>>,
    paths_start: usize,
    paths_iter: Peekable<slice::Iter<'a, Path<ScaledPixels>>>,
    underlines_start: usize,
    underlines_iter: Peekable<slice::Iter<'a, Underline>>,
    monochrome_sprites_start: usize,
    monochrome_sprites_iter: Peekable<slice::Iter<'a, MonochromeSprite>>,
    subpixel_sprites_start: usize,
    subpixel_sprites_iter: Peekable<slice::Iter<'a, SubpixelSprite>>,
    polychrome_sprites_start: usize,
    polychrome_sprites_iter: Peekable<slice::Iter<'a, PolychromeSprite>>,
    surfaces_start: usize,
    surfaces_iter: Peekable<slice::Iter<'a, PaintSurface>>,
    native_views_start: usize,
    native_views_iter: Peekable<slice::Iter<'a, PaintNativeView>>,
}

impl<'a> Iterator for BatchIterator<'a> {
    type Item = PrimitiveBatch;

    fn next(&mut self) -> Option<Self::Item> {
        let orders_and_kinds = [
            (
                self.layer_boundary_iter.peek().map(|d| d.order),
                PrimitiveKind::LayerBoundary,
            ),
            (
                self.backdrop_iter.peek().map(|d| d.order),
                PrimitiveKind::Backdrop,
            ),
            (
                self.shader_iter.peek().map(|d| d.order),
                PrimitiveKind::Shader,
            ),
            (
                self.custom_iter.peek().map(|d| d.order),
                PrimitiveKind::Custom,
            ),
            (
                self.shadows_iter.peek().map(|s| s.order),
                PrimitiveKind::Shadow,
            ),
            (self.quads_iter.peek().map(|q| q.order), PrimitiveKind::Quad),
            (self.paths_iter.peek().map(|q| q.order), PrimitiveKind::Path),
            (
                self.underlines_iter.peek().map(|u| u.order),
                PrimitiveKind::Underline,
            ),
            (
                self.monochrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::MonochromeSprite,
            ),
            (
                self.subpixel_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::SubpixelSprite,
            ),
            (
                self.polychrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::PolychromeSprite,
            ),
            (
                self.surfaces_iter.peek().map(|s| s.order),
                PrimitiveKind::Surface,
            ),
            (
                self.native_views_iter
                    .peek()
                    .map(|native_view| native_view.order),
                PrimitiveKind::NativeView,
            ),
        ];
        // Only the next batch and the first competing primitive constrain this batch.
        // The kind tie-break is the same as painting the fully sorted sequence.
        let mut first = None;
        let mut second = None;
        for (order, kind) in orders_and_kinds {
            let Some(order) = order else { continue };
            let candidate = (order, kind);
            if first.is_none_or(|first| candidate < first) {
                second = first;
                first = Some(candidate);
            } else if second.is_none_or(|second| candidate < second) {
                second = Some(candidate);
            }
        }
        let (_, batch_kind) = first?;
        let max_order_and_kind = second.unwrap_or((u32::MAX, PrimitiveKind::LayerBoundary));

        match batch_kind {
            PrimitiveKind::LayerBoundary => {
                let index = self.layer_boundary_start;
                self.layer_boundary_iter.next();
                self.layer_boundary_start += 1;
                Some(PrimitiveBatch::LayerBoundary(index))
            }
            PrimitiveKind::Backdrop => {
                let index = self.backdrop_start;
                self.backdrop_iter.next();
                self.backdrop_start += 1;
                Some(PrimitiveBatch::Backdrop(index))
            }
            PrimitiveKind::Shader => {
                let start = self.shader_start;
                let first = self.shader_iter.next().unwrap();
                let program_id = first.program.id();
                let texture_id = first.glyph_mask.map(|tile| tile.texture_id);
                self.shader_start += 1;
                let mut coverage_bounds = Vec::new();
                if first.path_mask.is_some() {
                    coverage_bounds.push(first.bounds.dilate(ScaledPixels(1.)));
                }
                while self
                    .shader_iter
                    .next_if(|draw| {
                        let compatible = draw.program.id() == program_id
                            && draw.glyph_mask.map(|tile| tile.texture_id) == texture_id
                            && (draw.order, batch_kind) < max_order_and_kind;
                        if !compatible || first.path_mask.is_some() != draw.path_mask.is_some() {
                            return false;
                        }
                        if first.path_mask.is_some() {
                            if coverage_bounds.len() >= 64 {
                                return false;
                            }
                            // Keep each composite rectangle clear of every other mask,
                            // including a device-pixel gutter for antialiasing/filtering.
                            let bounds = draw.bounds.dilate(ScaledPixels(1.));
                            if coverage_bounds
                                .iter()
                                .any(|previous| previous.intersects(&bounds))
                            {
                                return false;
                            }
                            coverage_bounds.push(bounds);
                        }
                        true
                    })
                    .is_some()
                {
                    self.shader_start += 1;
                }
                Some(PrimitiveBatch::Shaders {
                    program_id,
                    range: start..self.shader_start,
                })
            }
            PrimitiveKind::Custom => {
                let start = self.custom_start;
                self.custom_iter.next();
                self.custom_start += 1;
                while self
                    .custom_iter
                    .next_if(|d| (d.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    self.custom_start += 1;
                }
                Some(PrimitiveBatch::Custom(start..self.custom_start))
            }
            PrimitiveKind::Shadow => {
                let shadows_start = self.shadows_start;
                let mut shadows_end = shadows_start + 1;
                self.shadows_iter.next();
                while self
                    .shadows_iter
                    .next_if(|shadow| (shadow.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    shadows_end += 1;
                }
                self.shadows_start = shadows_end;
                Some(PrimitiveBatch::Shadows(shadows_start..shadows_end))
            }
            PrimitiveKind::Quad => {
                let quads_start = self.quads_start;
                let mut quads_end = quads_start + 1;
                self.quads_iter.next();
                while self
                    .quads_iter
                    .next_if(|quad| (quad.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    quads_end += 1;
                }
                self.quads_start = quads_end;
                Some(PrimitiveBatch::Quads(quads_start..quads_end))
            }
            PrimitiveKind::Path => {
                let paths_start = self.paths_start;
                let mut paths_end = paths_start + 1;
                self.paths_iter.next();
                while self
                    .paths_iter
                    .next_if(|path| (path.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    paths_end += 1;
                }
                self.paths_start = paths_end;
                Some(PrimitiveBatch::Paths(paths_start..paths_end))
            }
            PrimitiveKind::Underline => {
                let underlines_start = self.underlines_start;
                let mut underlines_end = underlines_start + 1;
                self.underlines_iter.next();
                while self
                    .underlines_iter
                    .next_if(|underline| (underline.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    underlines_end += 1;
                }
                self.underlines_start = underlines_end;
                Some(PrimitiveBatch::Underlines(underlines_start..underlines_end))
            }
            PrimitiveKind::MonochromeSprite => {
                let texture_id = self.monochrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.monochrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.monochrome_sprites_iter.next();
                while self
                    .monochrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.monochrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::MonochromeSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::SubpixelSprite => {
                let texture_id = self.subpixel_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.subpixel_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.subpixel_sprites_iter.next();
                while self
                    .subpixel_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.subpixel_sprites_start = sprites_end;
                Some(PrimitiveBatch::SubpixelSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::PolychromeSprite => {
                let texture_id = self.polychrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.polychrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.polychrome_sprites_iter.next();
                while self
                    .polychrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.polychrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::PolychromeSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::Surface => {
                let surfaces_start = self.surfaces_start;
                let mut surfaces_end = surfaces_start + 1;
                self.surfaces_iter.next();
                while self
                    .surfaces_iter
                    .next_if(|surface| (surface.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    surfaces_end += 1;
                }
                self.surfaces_start = surfaces_end;
                Some(PrimitiveBatch::Surfaces(surfaces_start..surfaces_end))
            }
            PrimitiveKind::NativeView => {
                let native_views_start = self.native_views_start;
                let mut native_views_end = native_views_start + 1;
                self.native_views_iter.next();
                while self
                    .native_views_iter
                    .next_if(|native_view| (native_view.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    native_views_end += 1;
                }
                self.native_views_start = native_views_end;
                Some(PrimitiveBatch::NativeViews(
                    native_views_start..native_views_end,
                ))
            }
        }
    }
}

#[derive(Debug)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
#[allow(missing_docs)]
pub enum PrimitiveBatch {
    /// End the current pass, sample the existing framebuffer, then resume it.
    Backdrop(usize),
    /// Capture entry/exit pass barrier.
    LayerBoundary(usize),
    Shadows(Range<usize>),
    Quads(Range<usize>),
    Paths(Range<usize>),
    Underlines(Range<usize>),
    MonochromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    SubpixelSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    PolychromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    Surfaces(Range<usize>),
    /// Where native views show through: the renderer erases what was drawn
    /// beneath them, so they are drawn opaque by the platform underneath.
    NativeViews(Range<usize>),
    Custom(Range<usize>),
    /// A compatible run of fragment shader instances, in scene order.
    Shaders {
        program_id: u64,
        range: Range<usize>,
    },
}

impl PrimitiveBatch {
    #[expect(missing_docs)]
    pub fn label(&self) -> String {
        match self {
            Self::LayerBoundary(index) => format!("layer boundary ({index})"),
            Self::Backdrop(index) => format!("backdrop ({index})"),
            Self::Shaders { range, .. } => format!("shaders ({})", range.len()),
            Self::Shadows(range) => format!("shadows ({})", range.len()),
            Self::Quads(range) => format!("quads ({})", range.len()),
            Self::Paths(range) => format!("paths ({})", range.len()),
            Self::Underlines(range) => format!("underlines ({})", range.len()),
            Self::MonochromeSprites { texture_id, range } => {
                format!(
                    "monochrome sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::SubpixelSprites { texture_id, range } => {
                format!(
                    "subpixel sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::PolychromeSprites { texture_id, range } => {
                format!(
                    "polychrome sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::Custom(range) => format!("custom ({})", range.len()),
            Self::Surfaces(range) => format!("surfaces ({})", range.len()),
            Self::NativeViews(range) => format!("native views ({})", range.len()),
        }
    }
}

#[derive(Default, Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Quad {
    pub order: DrawOrder,
    pub border_style: BorderStyle,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub background: Background,
    pub border_color: Hsla,
    pub corner_radii: Corners<ScaledPixels>,
    pub border_widths: Edges<ScaledPixels>,
}

impl From<Quad> for Primitive {
    fn from(quad: Quad) -> Self {
        Primitive::Quad(quad)
    }
}

#[derive(Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Underline {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub thickness: ScaledPixels,
    pub wavy: PaddedBool32,
}

impl From<Underline> for Primitive {
    fn from(underline: Underline) -> Self {
        Primitive::Underline(underline)
    }
}

#[derive(Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Shadow {
    pub order: DrawOrder,
    pub blur_radius: ScaledPixels,
    pub bounds: Bounds<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub element_bounds: Bounds<ScaledPixels>,
    pub element_corner_radii: Corners<ScaledPixels>,
    /// 0 = drop shadow (rendered outside the element), 1 = inset shadow (rendered inside).
    pub inset: u32,
    pub pad: u32, // align to 8 bytes
}

impl From<Shadow> for Primitive {
    fn from(shadow: Shadow) -> Self {
        Primitive::Shadow(shadow)
    }
}

/// The style of a border.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[repr(C)]
pub enum BorderStyle {
    /// A solid border.
    #[default]
    Solid = 0,
    /// A dashed border.
    Dashed = 1,
}

/// A data type representing a 2 dimensional transformation that can be applied to an element.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct TransformationMatrix {
    /// 2x2 matrix containing rotation and scale,
    /// stored row-major
    pub rotation_scale: [[f32; 2]; 2],
    /// translation vector
    pub translation: [f32; 2],
}

impl Eq for TransformationMatrix {}

impl TransformationMatrix {
    /// The unit matrix, has no effect.
    pub fn unit() -> Self {
        Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [0.0, 0.0],
        }
    }

    /// Move the origin by a given point
    pub fn translate(self, point: Point<ScaledPixels>) -> Self {
        self.compose(Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [point.x.0, point.y.0],
        })
    }

    /// Clockwise rotation in radians around the origin
    pub fn rotate(self, angle: Radians) -> Self {
        self.compose(Self {
            rotation_scale: [
                [angle.0.cos(), -angle.0.sin()],
                [angle.0.sin(), angle.0.cos()],
            ],
            translation: [0.0, 0.0],
        })
    }

    /// Scale around the origin
    pub fn scale(self, size: Size<f32>) -> Self {
        self.compose(Self {
            rotation_scale: [[size.width, 0.0], [0.0, size.height]],
            translation: [0.0, 0.0],
        })
    }

    /// Perform matrix multiplication with another transformation
    /// to produce a new transformation that is the result of
    /// applying both transformations: first, `other`, then `self`.
    #[inline]
    pub fn compose(self, other: TransformationMatrix) -> TransformationMatrix {
        if other == Self::unit() {
            return self;
        }
        // Perform matrix multiplication
        TransformationMatrix {
            rotation_scale: [
                [
                    self.rotation_scale[0][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][0],
                    self.rotation_scale[0][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][1],
                ],
                [
                    self.rotation_scale[1][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][0],
                    self.rotation_scale[1][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][1],
                ],
            ],
            translation: [
                self.translation[0]
                    + self.rotation_scale[0][0] * other.translation[0]
                    + self.rotation_scale[0][1] * other.translation[1],
                self.translation[1]
                    + self.rotation_scale[1][0] * other.translation[0]
                    + self.rotation_scale[1][1] * other.translation[1],
            ],
        }
    }

    /// Apply transformation to a point, mainly useful for debugging
    pub fn apply(&self, point: Point<Pixels>) -> Point<Pixels> {
        let input = [point.x.0, point.y.0];
        let mut output = self.translation;
        for (i, output_cell) in output.iter_mut().enumerate() {
            for (k, input_cell) in input.iter().enumerate() {
                *output_cell += self.rotation_scale[i][k] * *input_cell;
            }
        }
        Point::new(output[0].into(), output[1].into())
    }
}

impl Default for TransformationMatrix {
    fn default() -> Self {
        Self::unit()
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct MonochromeSprite {
    pub order: DrawOrder,
    pub pad: u32,
    pub tile: AtlasTile,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub transformation: TransformationMatrix,
}

impl From<MonochromeSprite> for Primitive {
    fn from(sprite: MonochromeSprite) -> Self {
        Primitive::MonochromeSprite(sprite)
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct SubpixelSprite {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub tile: AtlasTile,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub transformation: TransformationMatrix,
}

impl From<SubpixelSprite> for Primitive {
    fn from(sprite: SubpixelSprite) -> Self {
        Primitive::SubpixelSprite(sprite)
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PolychromeSprite {
    pub order: DrawOrder,
    pub pad: u32,
    pub tile: AtlasTile,
    pub grayscale: PaddedBool32,
    pub opacity: f32,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
}

impl From<PolychromeSprite> for Primitive {
    fn from(sprite: PolychromeSprite) -> Self {
        Primitive::PolychromeSprite(sprite)
    }
}

#[derive(Clone, Debug)]
#[allow(missing_docs)]
pub struct PaintSurface {
    pub order: DrawOrder,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub image_buffer: objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>,
}

impl From<PaintSurface> for Primitive {
    fn from(surface: PaintSurface) -> Self {
        Primitive::Surface(surface)
    }
}

/// Where a platform view shows through the scene.
///
/// The view sits beneath the window's rendered content, so the renderer
/// erases everything painted earlier within these bounds, and everything
/// painted later covers the view. The view is therefore treated as opaque.
#[derive(Clone, Copy, Debug)]
pub struct PaintNativeView {
    /// The view's position among the scene's other primitives.
    pub order: DrawOrder,
    /// The view these bounds belong to.
    pub id: NativeViewId,
    /// The hitbox that decides whether a mouse position reaches the view.
    pub hitbox_id: HitboxId,
    /// Where the view is laid out, before clipping.
    pub bounds: Bounds<ScaledPixels>,
    /// The clip applied to the view.
    pub content_mask: ContentMask<ScaledPixels>,
    /// The color to show where the view has not caught up with these bounds,
    /// or a transparent color for none.
    pub background: Hsla,
}

impl From<PaintNativeView> for Primitive {
    fn from(native_view: PaintNativeView) -> Self {
        Primitive::NativeView(native_view)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[expect(missing_docs)]
pub struct PathId(pub usize);

/// A line made up of a series of vertices and control points.
#[derive(Clone, Debug)]
#[expect(missing_docs)]
pub struct Path<P: Clone + Debug + Default + PartialEq> {
    pub id: PathId,
    pub order: DrawOrder,
    pub bounds: Bounds<P>,
    pub content_mask: ContentMask<P>,
    pub vertices: Vec<PathVertex<P>>,
    pub color: Background,
    start: Point<P>,
    current: Point<P>,
    contour_count: usize,
    winding: Option<std::sync::Arc<PathWinding>>,
    tiles: Option<std::sync::Arc<crate::PathTiles>>,
}

#[derive(Debug)]
struct PathWinding {
    curves: Vec<crate::PathCurve>,
    even_odd: bool,
    original_vertices: Vec<PathVertex<Pixels>>,
    original_bounds: Bounds<Pixels>,
}

impl Path<Pixels> {
    /// Create a new path with the given starting point.
    pub fn new(start: Point<Pixels>) -> Self {
        Self {
            id: PathId(0),
            order: DrawOrder::default(),
            vertices: Vec::new(),
            start,
            current: start,
            bounds: Bounds {
                origin: start,
                size: Default::default(),
            },
            content_mask: Default::default(),
            color: Default::default(),
            contour_count: 0,
            winding: None,
            tiles: None,
        }
    }

    pub(crate) fn set_winding_curves(&mut self, curves: Vec<crate::PathCurve>, even_odd: bool) {
        if curves.is_empty() || self.vertices.is_empty() {
            return;
        }
        // The public triangle stream remains authoritative for callers that
        // edit it. Only unmodified builder output uses the winding outline.
        self.winding = Some(std::sync::Arc::new(PathWinding {
            curves,
            even_odd,
            original_vertices: self.vertices.clone(),
            original_bounds: self.bounds,
        }));
    }

    pub(crate) fn scale_for_stock_paint(&self, factor: f32) -> Path<ScaledPixels> {
        let mut path = self.scale(factor);
        if let Some(winding) = &self.winding
            && self.vertices == winding.original_vertices
            && self.bounds == winding.original_bounds
            && factor.is_finite()
            && factor > 0.
        {
            let mut tiles = crate::path_winding::bin(&winding.curves, winding.even_odd, factor);
            tiles.retain_visible(path.content_mask.bounds);
            if !tiles.tiles().is_empty() {
                path.tiles = Some(std::sync::Arc::new(tiles));
            }
        }
        path
    }

    /// Scale this path by the given factor.
    pub fn scale(&self, factor: f32) -> Path<ScaledPixels> {
        Path {
            id: self.id,
            order: self.order,
            bounds: self.bounds.scale(factor),
            content_mask: self.content_mask.scale(factor),
            vertices: self
                .vertices
                .iter()
                .map(|vertex| vertex.scale(factor))
                .collect(),
            start: self.start.map(|start| start.scale(factor)),
            current: self.current.scale(factor),
            contour_count: self.contour_count,
            winding: None,
            tiles: None,
            color: self.color,
        }
    }

    /// Move the start, current point to the given point.
    pub fn move_to(&mut self, to: Point<Pixels>) {
        self.contour_count += 1;
        self.start = to;
        self.current = to;
    }

    /// Draw a straight line from the current point to the given point.
    pub fn line_to(&mut self, to: Point<Pixels>) {
        self.contour_count += 1;
        if self.contour_count > 1 {
            self.push_triangle(
                (self.start, self.current, to),
                (point(0., 1.), point(0., 1.), point(0., 1.)),
            );
        }
        self.current = to;
    }

    /// Draw a curve from the current point to the given point, using the given control point.
    pub fn curve_to(&mut self, to: Point<Pixels>, ctrl: Point<Pixels>) {
        self.contour_count += 1;
        if self.contour_count > 1 {
            self.push_triangle(
                (self.start, self.current, to),
                (point(0., 1.), point(0., 1.), point(0., 1.)),
            );
        }

        self.push_triangle(
            (self.current, ctrl, to),
            (point(0., 0.), point(0.5, 0.), point(1., 1.)),
        );
        self.current = to;
    }

    /// Push a triangle to the Path.
    pub fn push_triangle(
        &mut self,
        xy: (Point<Pixels>, Point<Pixels>, Point<Pixels>),
        st: (Point<f32>, Point<f32>, Point<f32>),
    ) {
        self.bounds = self
            .bounds
            .union(&Bounds {
                origin: xy.0,
                size: Default::default(),
            })
            .union(&Bounds {
                origin: xy.1,
                size: Default::default(),
            })
            .union(&Bounds {
                origin: xy.2,
                size: Default::default(),
            });

        self.vertices.push(PathVertex {
            xy_position: xy.0,
            st_position: st.0,
            content_mask: Default::default(),
        });
        self.vertices.push(PathVertex {
            xy_position: xy.1,
            st_position: st.1,
            content_mask: Default::default(),
        });
        self.vertices.push(PathVertex {
            xy_position: xy.2,
            st_position: st.2,
            content_mask: Default::default(),
        });
    }
}

impl<T> Path<T>
where
    T: Clone + Debug + Default + PartialEq + PartialOrd + Add<T, Output = T> + Sub<Output = T>,
{
    #[allow(unused)]
    #[expect(missing_docs)]
    pub fn clipped_bounds(&self) -> Bounds<T> {
        self.bounds.intersect(&self.content_mask.bounds)
    }
}

impl From<Path<ScaledPixels>> for Primitive {
    fn from(path: Path<ScaledPixels>) -> Self {
        Primitive::Path(path)
    }
}

impl Path<ScaledPixels> {
    #[doc(hidden)]
    #[allow(missing_docs)]
    pub fn winding_tile_paint(&self) -> Option<crate::PathTilePaint> {
        let tiles = self.winding_tiles()?;
        Some(crate::PathTilePaint {
            bounds: self.bounds,
            content_mask: self.content_mask.bounds,
            color: self.color,
            even_odd: tiles.even_odd().into(),
            pad: 0,
        })
    }

    #[doc(hidden)]
    #[allow(missing_docs)]
    pub fn winding_tiles(&self) -> Option<&crate::PathTiles> {
        self.tiles.as_deref()
    }
}

#[derive(Clone, Debug, PartialEq)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PathVertex<P: Clone + Debug + Default + PartialEq> {
    pub xy_position: Point<P>,
    pub st_position: Point<f32>,
    pub content_mask: ContentMask<P>,
}

#[expect(missing_docs)]
impl PathVertex<Pixels> {
    pub fn scale(&self, factor: f32) -> PathVertex<ScaledPixels> {
        PathVertex {
            xy_position: self.xy_position.scale(factor),
            st_position: self.st_position,
            content_mask: self.content_mask.scale(factor),
        }
    }
}

/// Geometry needed to prepare an unclipped, local custom paint source.
///
/// Raster dimensions are chosen by the renderer after snapping. They need not
/// equal logical dimensions multiplied by the window scale factor. Color,
/// clipping, opacity and submission are not part of this request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreparationRequest {
    logical_size: Size<Pixels>,
    raster_size: Size<crate::DevicePixels>,
    scale_factor: f32,
}

impl PreparationRequest {
    /// Construct a request with finite, positive dimensions and scale.
    pub fn new(
        logical_size: Size<Pixels>,
        raster_size: Size<crate::DevicePixels>,
        scale_factor: f32,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            logical_size.width.0.is_finite()
                && logical_size.width.0 > 0.
                && logical_size.height.0.is_finite()
                && logical_size.height.0 > 0.
                && raster_size.width.0 > 0
                && raster_size.height.0 > 0
                && scale_factor.is_finite()
                && scale_factor > 0.,
            "invalid custom preparation geometry"
        );
        Ok(Self {
            logical_size,
            raster_size,
            scale_factor,
        })
    }

    /// Full source size in logical GPUI pixels, before clipping or snapping.
    pub fn logical_size(&self) -> Size<Pixels> {
        self.logical_size
    }

    /// Exact physical dimensions required for the prepared texture.
    pub fn raster_size(&self) -> Size<crate::DevicePixels> {
        self.raster_size
    }

    /// Window scale factor; use `raster_size` for texture allocation.
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }
}

/// An immutable, replayable description of independent GPU content.
/// Backend contexts and outputs use checked type erasure; backend crates define
/// their concrete types. Implementations must not submit or present GPU work.
pub trait CustomContent: std::fmt::Debug + Send + Sync + 'static {
    /// Encoded-sRGB RGB affine rows, applied after sampling/unassociation and
    /// before coverage/opacity. Alpha is preserved. Identity keeps legacy output.
    fn image_color_transform(&self) -> [[f32; 4]; 3] {
        [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]]
    }

    /// Actual dimensions of an immutable source-sized texture. A large virtual
    /// destination need not allocate a destination-sized preparation target.
    /// Only valid for retained source-sized outputs, without geometry coverage.
    fn image_source_size(&self) -> Option<Size<crate::DevicePixels>> {
        None
    }
    /// Sampling visibility independent of preparation. Zero permits warming a
    /// source without compositing it over a progressive fallback.
    fn image_sample_opacity(&self) -> f32 {
        1.
    }
    /// Source color interpretation and explicit output policy.
    fn image_color_mode(&self) -> crate::ImageColorMode {
        crate::ImageColorMode::EncodedSrgb
    }
    /// Linear matrix and vignette in the declared working primaries.
    /// Replaces encoded image_color_transform; does not change source identity.
    fn image_linear_adjustments(&self) -> Option<crate::LinearImagePaint> {
        None
    }

    /// Prepare content on the host device. Return an explicit error for unsupported backends.
    fn prepare(
        &self,
        backend: &dyn std::any::Any,
        size: Size<crate::DevicePixels>,
    ) -> anyhow::Result<Box<dyn std::any::Any>>;

    /// Prepare within shared scene-frame admission. Existing producers retain
    /// their request-aware behavior without a new required implementation.
    fn prepare_in_frame(
        &self,
        backend: &dyn std::any::Any,
        request: &PreparationRequest,
        _frame: &crate::PreparationFrame,
    ) -> anyhow::Result<Box<dyn std::any::Any>> {
        self.prepare_with_request(backend, request)
    }

    /// Prepare using logical geometry and the renderer's exact raster extent.
    /// Existing producers receive the same physical size through `prepare`.
    /// Request-aware producers may override this without changing submission.
    fn prepare_with_request(
        &self,
        backend: &dyn std::any::Any,
        request: &PreparationRequest,
    ) -> anyhow::Result<Box<dyn std::any::Any>> {
        self.prepare(backend, request.raster_size())
    }
}

// Preserve unsnapped logical geometry without adding fields to public scene
// records. The original producer still owns its snapshots and preparation cache.
#[derive(Debug)]
struct ContentWithPreparationGeometry {
    content: std::sync::Arc<dyn CustomContent>,
    logical_size: Size<Pixels>,
    scale_factor: f32,
}

impl CustomContent for ContentWithPreparationGeometry {
    fn image_source_size(&self) -> Option<Size<crate::DevicePixels>> {
        self.content.image_source_size()
    }
    fn image_sample_opacity(&self) -> f32 {
        self.content.image_sample_opacity()
    }
    fn image_color_mode(&self) -> crate::ImageColorMode {
        self.content.image_color_mode()
    }
    fn image_linear_adjustments(&self) -> Option<crate::LinearImagePaint> {
        self.content.image_linear_adjustments()
    }

    fn image_color_transform(&self) -> [[f32; 4]; 3] {
        self.content.image_color_transform()
    }

    fn prepare(
        &self,
        backend: &dyn std::any::Any,
        size: Size<crate::DevicePixels>,
    ) -> anyhow::Result<Box<dyn std::any::Any>> {
        let request = PreparationRequest::new(self.logical_size, size, self.scale_factor)?;
        self.content.prepare_with_request(backend, &request)
    }

    fn prepare_in_frame(
        &self,
        backend: &dyn std::any::Any,
        request: &PreparationRequest,
        frame: &crate::PreparationFrame,
    ) -> anyhow::Result<Box<dyn std::any::Any>> {
        let request =
            PreparationRequest::new(self.logical_size, request.raster_size(), self.scale_factor)?;
        self.content.prepare_in_frame(backend, &request, frame)
    }

    fn prepare_with_request(
        &self,
        backend: &dyn std::any::Any,
        request: &PreparationRequest,
    ) -> anyhow::Result<Box<dyn std::any::Any>> {
        self.prepare(backend, request.raster_size())
    }
}

pub(crate) fn content_with_preparation_geometry(
    content: std::sync::Arc<dyn CustomContent>,
    logical_size: Size<Pixels>,
    scale_factor: f32,
) -> std::sync::Arc<dyn CustomContent> {
    std::sync::Arc::new(ContentWithPreparationGeometry {
        content,
        logical_size,
        scale_factor,
    })
}

#[cfg(test)]
mod preparation_tests;

/// Logical geometry covered by independent GPU content. GPUI owns snapping,
/// inherited clipping/opacity, native coverage, and retained scene insertion.
#[derive(Clone)]
pub enum CustomGeometry {
    /// A filled rounded rectangle over its full unclipped bounds.
    RoundedRect {
        /// Full source rectangle in logical GPUI pixels.
        bounds: Bounds<Pixels>,
        /// Logical corner radii, clamped and scaled by the host.
        corner_radii: Corners<Pixels>,
    },
    /// A native border ring/dashes. Only the quad's geometry fields are used.
    Border(crate::PaintQuad),
    /// An existing tessellated native fill or stroke.
    Path(Path<Pixels>),
}

/// Native geometry used as coverage for extension-produced paint.
#[derive(Clone, Debug)]
pub enum CustomCoverage {
    /// Border coverage over the full outer paint rectangle.
    Border {
        /// Physical border widths.
        widths: Edges<ScaledPixels>,
        /// Existing border style.
        style: BorderStyle,
    },
    /// Existing tessellated path; paint maps over its unclipped bounds.
    Path(std::sync::Arc<Path<ScaledPixels>>),
}

/// Retained custom drawing. CPU ownership data is never uploaded as an instance struct.
#[derive(Clone, Debug)]
pub struct CustomDraw {
    /// Assigned by scene insertion.
    pub order: DrawOrder,
    /// Destination in scaled scene coordinates.
    pub bounds: Bounds<ScaledPixels>,
    /// Inherited rectangular clip.
    pub content_mask: ContentMask<ScaledPixels>,
    /// Local corner coverage, in scaled pixels.
    pub corner_radii: Corners<ScaledPixels>,
    /// Inherited element opacity, applied once at composition.
    pub opacity: f32,
    /// Owned immutable content snapshot, shared across scene replay.
    /// Window painting retains original logical geometry internally. For directly
    /// constructed records, preparation uses `bounds.size` as logical size at 1x.
    pub content: std::sync::Arc<dyn CustomContent>,
    /// Optional native shape mask; None uses rounded rectangle coverage.
    pub coverage: Option<CustomCoverage>,
}

impl From<CustomDraw> for Primitive {
    fn from(draw: CustomDraw) -> Self {
        Self::Custom(draw)
    }
}

/// Maximum portable payload: eight float4 slots (128 bytes) per instance.
pub const SHADER_DATA_SLOTS: usize = 8;

/// Explicit color meaning of an instanced fragment program's output.
/// Wide output requires an opted-in native wide-SDR compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShaderOutputEncoding {
    /// Legacy straight-alpha encoded-sRGB SDR producer output.
    EncodedSrgb,
    /// Bounded straight-alpha linear Display P3/D65 producer output.
    /// The host wrapper associates alpha and converts to composition primaries.
    LinearDisplayP3,
    /// Bounded straight-alpha linear Rec.2020/D65 SDR producer output.
    /// The host converts to extended composition primaries after association.
    LinearRec2020,
}

/// Backend-independent compiled fragment program. Created by shader extensions;
/// backend pipeline caches belong to the host renderer and its device.
#[derive(Debug)]
pub struct SceneShaderProgram {
    id: u64,
    output_encoding: ShaderOutputEncoding,
    glyph_mask: bool,
    path_mask: bool,
    /// Validated WGSL with host vertex/fragment entry points.
    wgsl: String,
    /// Translated Metal source and actual generated entry point names.
    metal: (String, String, String),
    /// Translated shader-model-5 HLSL and actual generated entry point names.
    hlsl: (String, String, String),
}
impl SceneShaderProgram {
    /// Allocate a unique identity for validated backend sources.
    pub fn new(
        wgsl: String,
        metal: (String, String, String),
        hlsl: (String, String, String),
    ) -> Self {
        Self::new_with_output_encoding(wgsl, metal, hlsl, ShaderOutputEncoding::EncodedSrgb)
    }
    /// Create an immutable program with explicit output meaning. Encoding is part
    /// of the unique program identity used by backend pipeline caches.
    pub fn new_with_output_encoding(
        wgsl: String,
        metal: (String, String, String),
        hlsl: (String, String, String),
        output_encoding: ShaderOutputEncoding,
    ) -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            output_encoding,
            glyph_mask: false,
            path_mask: false,
            wgsl,
            metal,
            hlsl,
        }
    }
    /// Declare that the validated program reads a grayscale glyph atlas at
    /// texture binding group 1/binding 0. Call before sharing the program.
    pub fn with_glyph_mask(mut self) -> Self {
        self.glyph_mask = true;
        self.path_mask = false;
        self
    }
    /// Declare a host-provided native path coverage texture at group 1/binding 0.
    pub fn with_path_mask(mut self) -> Self {
        self.path_mask = true;
        self.glyph_mask = false;
        self
    }
    /// Whether the host must rasterize retained path coverage before this draw.
    pub fn uses_path_mask(&self) -> bool {
        self.path_mask
    }
    /// Whether each instance requires a retained monochrome atlas tile.
    pub fn uses_glyph_mask(&self) -> bool {
        self.glyph_mask
    }
    /// Immutable output meaning; part of this program's unique cache identity.
    pub fn output_encoding(&self) -> ShaderOutputEncoding {
        self.output_encoding
    }
    /// Immutable validated WGSL source.
    pub fn wgsl(&self) -> &str {
        &self.wgsl
    }
    /// Metal source, vertex entry and fragment entry.
    pub fn metal(&self) -> &(String, String, String) {
        &self.metal
    }
    /// HLSL source, vertex entry and fragment entry.
    pub fn hlsl(&self) -> &(String, String, String) {
        &self.hlsl
    }
    /// Stable across clones of an immutable program handle.
    pub fn id(&self) -> u64 {
        self.id
    }
}

/// Immutable instance recorded into a scene and retained through paint replay.
#[derive(Clone, Debug)]
pub struct ShaderDraw {
    /// Host draw order, assigned on insertion.
    pub order: DrawOrder,
    /// Full source bounds in device pixels, including any effect outset.
    pub bounds: Bounds<ScaledPixels>,
    /// Host clipping in device pixels.
    pub content_mask: ContentMask<ScaledPixels>,
    /// Inherited element opacity, applied exactly once by the generated wrapper.
    pub opacity: f32,
    /// Logical-to-device scale used for shader coordinates.
    pub scale_factor: f32,
    /// Immutable program handle.
    pub program: std::sync::Arc<SceneShaderProgram>,
    /// Optional retained grayscale atlas tile. Masked programs batch by texture.
    pub glyph_mask: Option<AtlasTile>,
    /// Native opaque-white coverage, rasterized into the existing path target.
    /// Disjoint composite bounds can share a coverage/composition batch.
    pub path_mask: Option<std::sync::Arc<Path<ScaledPixels>>>,
    /// Reflected and packed payload. Unused slots are zero.
    pub data: [[f32; 4]; SHADER_DATA_SLOTS],
}
impl ShaderDraw {
    /// Check mask ownership before preparing backend resources.
    pub fn validate_masks(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.program.uses_glyph_mask() == self.glyph_mask.is_some(),
            "shader glyph mask/program mismatch"
        );
        anyhow::ensure!(
            self.program.uses_path_mask() == self.path_mask.is_some(),
            "shader path mask/program mismatch"
        );
        anyhow::ensure!(
            self.glyph_mask.is_none() || self.path_mask.is_none(),
            "shader cannot combine glyph and path masks"
        );
        if let Some(path) = &self.path_mask {
            anyhow::ensure!(
                !path.vertices.is_empty()
                    && path.vertices.len() <= 65_536
                    && path.vertices.len() % 3 == 0,
                "path brush requires 1..65536 triangle vertices"
            );
            anyhow::ensure!(
                path.color.as_solid().is_some_and(|c| c.a == 1.),
                "path brush coverage must be opaque"
            );
        }
        Ok(())
    }
    /// Transport layout: bounds, clip, opacity/scale, then payload; 176 bytes.
    pub fn instance_data(&self) -> [[f32; 4]; 3 + SHADER_DATA_SLOTS] {
        let mut result = [[0.; 4]; 3 + SHADER_DATA_SLOTS];
        result[0] = [
            self.bounds.origin.x.0,
            self.bounds.origin.y.0,
            self.bounds.size.width.0,
            self.bounds.size.height.0,
        ];
        let clip = self.content_mask.bounds;
        result[1] = [
            clip.origin.x.0,
            clip.origin.y.0,
            clip.origin.x.0 + clip.size.width.0,
            clip.origin.y.0 + clip.size.height.0,
        ];
        result[2] = [self.opacity, self.scale_factor, 0., 0.];
        result[3..].copy_from_slice(&self.data);
        result
    }
}

/// Extension hook for drawing monochrome glyph coverage in the main pass.
/// Emoji bypass this hook. Implementations must retain the atlas tile in their
/// recorded primitive and use the supplied inherited opacity exactly once.
pub trait GlyphBrush: std::fmt::Debug + Send + Sync + 'static {
    /// Retained identity of this immutable paint snapshot. Return the same token
    /// for identical clones and a new token whenever paint parameters change.
    fn cache_key(&self) -> std::sync::Arc<()>;
    /// Record this glyph using full brush coordinates and inherited opacity.
    fn paint_glyph(
        &self,
        window: &mut crate::Window,
        glyph: MonochromeSprite,
        brush_bounds: Bounds<Pixels>,
        opacity: f32,
    ) -> anyhow::Result<()>;
}

#[cfg(test)]
mod preview_atlas_tests {
    use super::*;
    use crate::{AtlasTextureKind, DevicePixels, TileId, size};

    #[test]
    fn cached_paint_replay_retains_only_the_referenced_preview_pages() {
        let mut original = Scene::default();
        let mut observers = Vec::new();
        for index in 0..2 {
            let id = AtlasTextureId {
                index,
                kind: AtlasTextureKind::Monochrome,
            };
            let page = Arc::new(());
            observers.push(Arc::downgrade(&page));
            original.preview_pages.insert(id, page);
            let bounds = Bounds::new(
                point(ScaledPixels(0.), ScaledPixels(0.)),
                size(ScaledPixels(8.), ScaledPixels(8.)),
            );
            original.insert_primitive(MonochromeSprite {
                order: 0,
                pad: 0,
                bounds,
                content_mask: ContentMask { bounds },
                color: crate::white(),
                transformation: Default::default(),
                tile: AtlasTile {
                    texture_id: id,
                    tile_id: TileId(0),
                    padding: 0,
                    bounds: Bounds::new(
                        point(DevicePixels(0), DevicePixels(0)),
                        size(DevicePixels(8), DevicePixels(8)),
                    ),
                },
            });
        }
        let mut cached = Scene::default();
        cached.replay(1..2, &original);
        original.clear();
        assert!(observers[0].upgrade().is_none());
        assert!(observers[1].upgrade().is_some());
        cached.clear();
        assert!(observers[1].upgrade().is_none());
    }
}

/// Pin tests for the GPUI 1.32.0 port (gpui-luma-dev/xgpui#583).
///
/// Upstream 1.32.0's kind-aware `BoundsTree` can return the same order twice;
/// the scene uses it only through `insert_kind_free` (D2). xgpui's backdrop and
/// layer-capture fences insert their fence bounds twice to get two consecutive
/// orders, and layers share one order across their children. These tests pin
/// the exact draw orders and batch sequence the scene produces, so a later
/// change cannot silently drop a pass barrier or reorder batches.
#[cfg(test)]
mod draw_order_tests {
    use super::*;
    use crate::{LayerBlendMode, LayerBlurQuality, PathBuilder, px};

    fn scaled(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds::new(
            point(ScaledPixels(x), ScaledPixels(y)),
            Size {
                width: ScaledPixels(width),
                height: ScaledPixels(height),
            },
        )
    }

    fn viewport() -> Bounds<ScaledPixels> {
        scaled(0., 0., 100., 100.)
    }

    fn quad(bounds: Bounds<ScaledPixels>) -> Quad {
        quad_with_mask(bounds, viewport())
    }

    fn quad_with_mask(bounds: Bounds<ScaledPixels>, mask: Bounds<ScaledPixels>) -> Quad {
        Quad {
            bounds,
            content_mask: ContentMask { bounds: mask },
            ..Default::default()
        }
    }

    fn program() -> Arc<SceneShaderProgram> {
        let empty = || (String::new(), String::new(), String::new());
        Arc::new(SceneShaderProgram::new(String::new(), empty(), empty()))
    }

    fn backdrop(bounds: Bounds<ScaledPixels>) -> crate::BackdropDraw {
        crate::BackdropDraw {
            order: 0,
            bounds,
            content_mask: ContentMask { bounds: viewport() },
            surface_bounds: bounds,
            clip: ContentMask { bounds: viewport() },
            corner_radii: Corners::default(),
            radius: 8.,
            opacity: 1.,
            program: program(),
        }
    }

    fn capture() -> Arc<crate::LayerCapture> {
        Arc::new(crate::LayerCapture {
            blur_quality: LayerBlurQuality::Adaptive,
            blur_radius: ScaledPixels(0.),
            blend_mode: LayerBlendMode::Normal,
            bounds: viewport(),
            clip: None,
            opacity: 1.,
            saturation: 1.,
            brightness: 1.,
            contrast: 1.,
            invert: 0.,
            program: program(),
        })
    }

    fn shader(bounds: Bounds<ScaledPixels>) -> ShaderDraw {
        ShaderDraw {
            order: 0,
            bounds,
            content_mask: ContentMask { bounds: viewport() },
            opacity: 1.,
            scale_factor: 1.,
            program: program(),
            glyph_mask: None,
            path_mask: None,
            data: [[0.; 4]; SHADER_DATA_SLOTS],
        }
    }

    #[derive(Debug)]
    struct NoContent;

    impl CustomContent for NoContent {
        fn prepare(
            &self,
            _: &dyn std::any::Any,
            _: Size<crate::DevicePixels>,
        ) -> anyhow::Result<Box<dyn std::any::Any>> {
            anyhow::bail!("not prepared in scene order tests")
        }
    }

    fn custom(bounds: Bounds<ScaledPixels>) -> CustomDraw {
        CustomDraw {
            order: 0,
            bounds,
            content_mask: ContentMask { bounds: viewport() },
            corner_radii: Corners::default(),
            opacity: 1.,
            content: Arc::new(NoContent),
            coverage: None,
        }
    }

    /// A tessellated triangle without winding tiles (direct `Path::scale`).
    fn stock_path(x: f32, y: f32, size: f32) -> Path<ScaledPixels> {
        let mut path = Path::new(point(px(x), px(y)));
        path.line_to(point(px(x + size), px(y)));
        path.line_to(point(px(x), px(y + size)));
        path.content_mask = ContentMask {
            bounds: Bounds::new(point(px(0.), px(0.)), crate::size(px(100.), px(100.))),
        };
        path.scale(1.)
    }

    /// A filled rectangle painted the way `Window::paint_path` does, so it
    /// carries winding tiles.
    fn tiled_path(x: f32, y: f32, size: f32) -> Path<ScaledPixels> {
        let mut builder = PathBuilder::fill();
        builder.move_to(point(px(x), px(y)));
        builder.line_to(point(px(x + size), px(y)));
        builder.line_to(point(px(x + size), px(y + size)));
        builder.line_to(point(px(x), px(y + size)));
        builder.close();
        let mut path = builder.build().unwrap();
        path.content_mask = ContentMask {
            bounds: Bounds::new(point(px(0.), px(0.)), crate::size(px(100.), px(100.))),
        };
        path.color = crate::black().into();
        path.scale_for_stock_paint(1.)
    }

    fn labels(scene: &Scene) -> Vec<String> {
        scene.batches().map(|batch| batch.label()).collect()
    }

    /// #583 pin: a backdrop fence outside any layer takes two consecutive
    /// orders. Its own order follows everything painted before it, and every
    /// later primitive inside its content mask (the fence) is ordered after
    /// the second fence order, even when it overlaps nothing else.
    /// An inset shadow paints its element's box around the hole in `bounds`,
    /// so the scene must cull it by the element's box. Before #583 package 04
    /// (decision L5) an inset shadow whose hole fell outside the content mask
    /// was dropped although its ring was still visible.
    #[test]
    fn inset_shadow_is_culled_by_its_element_box_not_its_hole() {
        fn shadow(inset: u32) -> Shadow {
            let element = scaled(10., 10., 50., 50.);
            Shadow {
                order: 0,
                blur_radius: ScaledPixels(4.),
                // Offset so far that the hole lies outside the element.
                bounds: scaled(70., 70., 50., 50.),
                corner_radii: Corners::default(),
                content_mask: ContentMask { bounds: element },
                color: Hsla::default(),
                element_bounds: element,
                element_corner_radii: Corners::default(),
                inset,
                pad: 0,
            }
        }

        let mut scene = Scene::default();
        scene.insert_primitive(shadow(1));
        assert_eq!(scene.shadows.len(), 1);
        assert_eq!(scene.shadows[0].order, 1);

        // A drop shadow with the same bounds paints only outside its element,
        // here entirely outside the mask, so it is still culled.
        scene.insert_primitive(shadow(0));
        assert_eq!(scene.shadows.len(), 1);
    }

    #[test]
    fn pin_583_backdrop_fence_outside_layer_orders() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));
        scene.insert_primitive(quad(scaled(50., 50., 10., 10.)));
        scene.insert_primitive(Primitive::Backdrop(backdrop(scaled(20., 20., 10., 10.))));
        // Overlaps a pre-fence quad and the fence.
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));
        // Overlaps only the fence.
        scene.insert_primitive(quad(scaled(80., 80., 5., 5.)));
        // Outside the fence's content mask: not ordered after the fence.
        let outside = scaled(200., 200., 10., 10.);
        scene.insert_primitive(quad_with_mask(outside, outside));

        assert_eq!(scene.backdrops.len(), 1);
        // The fence took orders 2 (the barrier) and 3 (`after`); the first
        // primitive after it gets 4, not 3.
        assert_eq!(scene.backdrops[0].order, 2);
        let orders: Vec<_> = scene.quads.iter().map(|quad| quad.order).collect();
        assert_eq!(orders, [1, 1, 4, 4, 1]);

        // An identical fence right after takes the next two orders.
        scene.insert_primitive(Primitive::Backdrop(backdrop(scaled(20., 20., 10., 10.))));
        assert_eq!(scene.backdrops[1].order, 5);
        scene.insert_primitive(quad(scaled(90., 0., 5., 5.)));
        assert_eq!(scene.quads.last().unwrap().order, 7);

        scene.finish();
        assert_eq!(
            labels(&scene),
            [
                "quads (3)",
                "backdrop (0)",
                "quads (2)",
                "backdrop (1)",
                "quads (1)",
            ]
        );
    }

    /// #583 pin: layer-capture begin and end markers are fences too. Each
    /// takes two consecutive orders and splits the quads into separate
    /// batches around it.
    #[test]
    fn pin_583_layer_capture_fences_orders() {
        let mut scene = Scene::default();
        let capture = capture();
        let mask = ContentMask { bounds: viewport() };
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));
        scene.begin_layer_capture(capture.clone(), mask);
        scene.insert_primitive(quad(scaled(10., 10., 10., 10.)));
        scene.end_layer_capture(capture, mask);
        scene.insert_primitive(quad(scaled(60., 60., 5., 5.)));

        let boundaries: Vec<_> = scene
            .layer_boundaries
            .iter()
            .map(|boundary| (boundary.order, boundary.begin))
            .collect();
        assert_eq!(boundaries, [(2, true), (5, false)]);
        let orders: Vec<_> = scene.quads.iter().map(|quad| quad.order).collect();
        assert_eq!(orders, [1, 4, 7]);

        scene.finish();
        assert_eq!(
            labels(&scene),
            [
                "quads (1)",
                "layer boundary (0)",
                "quads (1)",
                "layer boundary (1)",
                "quads (1)",
            ]
        );
    }

    /// #583 pin: children of a pushed layer share the layer's order, nested
    /// layers take a new order, children after a nested layer return to the
    /// outer layer's order, and a fence inside nested layers advances the
    /// order of every enclosing layer for the children that follow it.
    #[test]
    fn pin_583_nested_layers_share_orders_and_fence_advances_them() {
        let mut scene = Scene::default();
        scene.push_layer(scaled(0., 0., 50., 50.));
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));
        scene.insert_primitive(quad(scaled(40., 40., 10., 10.)));
        scene.push_layer(scaled(10., 10., 20., 20.));
        scene.insert_primitive(quad(scaled(10., 10., 5., 5.)));
        scene.pop_layer();
        scene.insert_primitive(quad(scaled(0., 0., 5., 5.)));
        scene.push_layer(scaled(20., 20., 10., 10.));
        scene.insert_primitive(Primitive::Backdrop(backdrop(scaled(20., 20., 10., 10.))));
        scene.insert_primitive(quad(scaled(20., 20., 5., 5.)));
        scene.pop_layer();
        scene.insert_primitive(quad(scaled(0., 0., 5., 5.)));
        scene.pop_layer();
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));

        // Layers: outer = 1, first nested = 2, second nested = 3.
        // The fence inside the second nested layer takes 4 and 5; both open
        // layers continue at 5; the top-level quad after them gets 6.
        assert_eq!(scene.backdrops[0].order, 4);
        let orders: Vec<_> = scene.quads.iter().map(|quad| quad.order).collect();
        assert_eq!(orders, [1, 1, 2, 1, 5, 5, 6]);

        scene.finish();
        assert_eq!(labels(&scene), ["quads (4)", "backdrop (0)", "quads (3)"]);
    }

    /// #583 pin: outside layers, non-overlapping primitives share an order,
    /// overlapping ones take the next order, shared edges do not count as
    /// overlap, ordering uses the clipped bounds, and fully clipped
    /// primitives are dropped.
    #[test]
    fn pin_583_overlap_decides_order() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));
        scene.insert_primitive(quad(scaled(20., 0., 10., 10.)));
        // Shares an edge with the first quad.
        scene.insert_primitive(quad(scaled(10., 0., 10., 10.)));
        // Overlaps the first and third quads.
        scene.insert_primitive(quad(scaled(5., 0., 10., 10.)));
        // Overlaps the previous quad.
        scene.insert_primitive(quad(scaled(5., 5., 2., 2.)));
        // Its bounds overlap the first quad, but its clip keeps it clear.
        scene.insert_primitive(quad_with_mask(
            scaled(0., 0., 60., 60.),
            scaled(40., 40., 20., 20.),
        ));
        // Fully clipped: not recorded at all.
        scene.insert_primitive(quad_with_mask(
            scaled(0., 0., 10., 10.),
            scaled(50., 0., 10., 10.),
        ));

        let orders: Vec<_> = scene.quads.iter().map(|quad| quad.order).collect();
        assert_eq!(orders, [1, 1, 1, 2, 3, 1]);
        assert_eq!(scene.len(), 6);

        scene.finish();
        assert_eq!(labels(&scene), ["quads (6)"]);
    }

    /// #583 pin: golden batch sequence for a scene mixing quads, a stock
    /// path, a tiled (winding) path, a shader draw, a custom draw, a backdrop
    /// fence and a layer capture. Underlines, sprites and surfaces are not
    /// covered here.
    #[test]
    fn pin_583_golden_batch_sequence() {
        let mut scene = Scene::default();
        let capture = capture();
        let mask = ContentMask { bounds: viewport() };

        scene.insert_primitive(quad(scaled(0., 0., 20., 20.)));
        scene.insert_primitive(stock_path(30., 0., 20.));
        scene.insert_primitive(quad(scaled(80., 0., 10., 10.)));
        scene.insert_primitive(Primitive::Shader(shader(scaled(0., 0., 20., 20.))));
        scene.insert_primitive(Primitive::Backdrop(backdrop(scaled(0., 0., 20., 20.))));
        scene.insert_primitive(quad(scaled(0., 0., 20., 20.)));
        let tiled = tiled_path(50., 50., 20.);
        assert!(tiled.winding_tiles().is_some());
        scene.insert_primitive(tiled);
        scene.insert_primitive(Primitive::Custom(custom(scaled(0., 0., 20., 20.))));
        scene.begin_layer_capture(capture.clone(), mask);
        scene.insert_primitive(quad(scaled(10., 10., 10., 10.)));
        scene.end_layer_capture(capture, mask);
        scene.insert_primitive(quad(scaled(0., 0., 5., 5.)));

        let quads: Vec<_> = scene.quads.iter().map(|quad| quad.order).collect();
        assert_eq!(quads, [1, 1, 5, 9, 12]);
        let paths: Vec<_> = scene.paths.iter().map(|path| path.order).collect();
        assert_eq!(paths, [1, 5]);
        assert_eq!(scene.shader_draws[0].order, 2);
        assert_eq!(scene.backdrops[0].order, 3);
        assert_eq!(scene.custom_draws[0].order, 6);
        let boundaries: Vec<_> = scene
            .layer_boundaries
            .iter()
            .map(|boundary| boundary.order)
            .collect();
        assert_eq!(boundaries, [7, 10]);

        scene.finish();
        assert_eq!(
            labels(&scene),
            [
                "quads (2)",
                "paths (1)",
                "shaders (1)",
                "backdrop (0)",
                "quads (1)",
                "paths (1)",
                "custom (1)",
                "layer boundary (0)",
                "quads (1)",
                "layer boundary (1)",
                "quads (1)",
            ]
        );
    }

    fn native_view(id: u64, hitbox_id: HitboxId, bounds: Bounds<ScaledPixels>) -> PaintNativeView {
        PaintNativeView {
            order: 0,
            id: NativeViewId::for_test(id),
            hitbox_id,
            bounds,
            content_mask: ContentMask { bounds: viewport() },
            background: Hsla::default(),
        }
    }

    /// Upstream (zed#67311), adapted to xgpui's kind-free layers: what a layer
    /// paints after a native view is drawn after the view, which erases what
    /// was drawn before it.
    #[test]
    fn a_native_view_in_a_layer_is_covered_by_what_the_layer_paints_after_it() {
        let mut scene = Scene::default();
        scene.push_layer(scaled(0., 0., 40., 40.));
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));
        scene.insert_primitive(native_view(
            1,
            HitboxId::placeholder(),
            scaled(0., 0., 10., 10.),
        ));
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));
        // A quad beside the view shares the layer's order after the view.
        scene.insert_primitive(quad(scaled(20., 20., 10., 10.)));
        scene.pop_layer();
        scene.finish();
        assert_eq!(
            labels(&scene),
            ["quads (1)", "native views (1)", "quads (2)"]
        );
    }

    /// Upstream (zed#67316): a native view painted twice is kept where it was
    /// painted first, which isn't always first in the drawing order.
    #[test]
    fn a_native_view_painted_twice_is_kept_where_it_was_painted_first() {
        let first_hitbox = HitboxId::placeholder();
        let second_hitbox = first_hitbox.next();
        let mut scene = Scene::default();
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));
        scene.insert_primitive(native_view(1, first_hitbox, scaled(0., 0., 10., 10.)));
        scene.insert_primitive(native_view(1, second_hitbox, scaled(20., 20., 10., 10.)));
        scene.finish();

        let shown: Vec<_> = scene
            .native_views
            .iter()
            .map(|native_view| native_view.bounds)
            .collect();
        assert_eq!(shown, [scaled(0., 0., 10., 10.)]);
    }

    /// xgpui: outside layers a native view takes one order like any other
    /// primitive, so scenes around it keep their orders.
    #[test]
    fn a_native_view_outside_layers_takes_one_order() {
        let mut scene = Scene::default();
        scene.insert_primitive(quad(scaled(0., 0., 10., 10.)));
        scene.insert_primitive(native_view(
            1,
            HitboxId::placeholder(),
            scaled(0., 0., 10., 10.),
        ));
        scene.insert_primitive(quad(scaled(5., 5., 10., 10.)));
        let orders: Vec<_> = scene.quads.iter().map(|quad| quad.order).collect();
        assert_eq!(orders, [1, 3]);
        assert_eq!(scene.native_views[0].order, 2);
        scene.finish();
        assert_eq!(
            labels(&scene),
            ["quads (1)", "native views (1)", "quads (1)"]
        );
    }

    /// xgpui: the fence of a native view in a layer covers the layer, so a
    /// primitive painted over the layer later, even beside the view, is drawn
    /// after what the layer painted after the view.
    #[test]
    fn a_native_view_fence_keeps_later_paint_above_its_layer() {
        let mut scene = Scene::default();
        scene.push_layer(scaled(0., 0., 60., 60.));
        scene.insert_primitive(native_view(
            1,
            HitboxId::placeholder(),
            scaled(0., 0., 10., 10.),
        ));
        scene.insert_primitive(quad(scaled(40., 40., 10., 10.)));
        scene.pop_layer();
        scene.insert_primitive(quad(scaled(40., 40., 10., 10.)));
        let orders: Vec<_> = scene.quads.iter().map(|quad| quad.order).collect();
        assert!(orders[0] < orders[1], "orders: {orders:?}");
        assert!(scene.native_views[0].order < orders[0]);
    }

    /// xgpui: a platform view can't be captured into a texture.
    #[test]
    fn a_native_view_in_a_layer_capture_is_rejected() {
        let mut scene = Scene::default();
        let capture = capture();
        let mask = ContentMask { bounds: viewport() };
        scene.begin_layer_capture(capture.clone(), mask);
        scene.insert_primitive(native_view(
            1,
            HitboxId::placeholder(),
            scaled(10., 10., 10., 10.),
        ));
        scene.end_layer_capture(capture, mask);
        scene.finish();
        let error = scene
            .layer_plans(Size {
                width: crate::DevicePixels(100),
                height: crate::DevicePixels(100),
            })
            .unwrap_err();
        assert!(
            error.to_string().contains("native views"),
            "unexpected error: {error}"
        );
    }
}

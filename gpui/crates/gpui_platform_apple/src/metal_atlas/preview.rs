use super::{
    AtlasTextureHandle, AtlasUpload, DEFAULT_ATLAS_SIZE, MAX_ATLAS_SIZE, MetalAtlasTexture,
    page_descriptor, size_to_etagere,
};
use anyhow::{Context as _, Result, ensure};
use gpui::AtlasKey;
use gpui::{
    AtlasTextureId, AtlasTextureKind, AtlasTile, DevicePixels, PreviewAtlasTile, RenderGlyphParams,
    Size,
};
use objc2::runtime::ProtocolObject;
use objc2_metal::{MTLDevice, MTLResource, MTLTexture as _};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

const BUDGET: usize = 56 * 1024 * 1024;
const PREVIEW_BIT: u32 = 1 << 31;

pub(super) fn is_preview_page(id: AtlasTextureId) -> bool {
    id.index & PREVIEW_BIT != 0
}

struct Page {
    texture: MetalAtlasTexture,
    scene: Arc<()>,
    gpu: Arc<()>,
    keys: Vec<RenderGlyphParams>,
    bytes: usize,
}

impl Page {
    fn idle(&self) -> bool {
        Arc::strong_count(&self.scene) == 1 && Arc::strong_count(&self.gpu) == 1
    }
}

#[derive(Default)]
pub(super) struct PreviewPages {
    pages: VecDeque<Page>,
    tiles: HashMap<RenderGlyphParams, AtlasTile>,
    allocated: usize,
    next_id: u32,
}

impl PreviewPages {
    pub(super) fn texture(&self, id: AtlasTextureId) -> Option<&MetalAtlasTexture> {
        self.pages
            .iter()
            .find(|p| p.texture.id == id)
            .map(|p| &p.texture)
    }

    #[cfg(all(test, feature = "font-kit"))]
    pub(super) fn textures(&self) -> impl Iterator<Item = &MetalAtlasTexture> {
        self.pages.iter().map(|p| &p.texture)
    }

    pub(super) fn forget(&mut self, params: &RenderGlyphParams) {
        // The allocation remains occupied until its entire page retires.
        self.tiles.remove(params);
    }

    /// Forgets every preview glyph whose key matches, as `forget` does.
    pub(super) fn forget_where(&mut self, predicate: &mut dyn FnMut(&AtlasKey) -> bool) {
        self.tiles
            .retain(|params, _| !predicate(&AtlasKey::Glyph(params.clone())));
    }

    pub(super) fn pin_for_submission(&self, scene: &gpui::Scene) -> Vec<Arc<()>> {
        if self.pages.is_empty() {
            return Vec::new();
        }
        let sampled: HashSet<_> = scene
            .monochrome_sprites
            .iter()
            .map(|s| s.tile)
            .chain(scene.polychrome_sprites.iter().map(|s| s.tile))
            .chain(scene.shader_draws.iter().filter_map(|s| s.glyph_mask))
            .map(|tile| tile.texture_id)
            .filter(|id| is_preview_page(*id))
            .collect();
        self.pages
            .iter()
            .filter(|p| sampled.contains(&p.texture.id))
            .map(|p| p.gpu.clone())
            .collect()
    }

    pub(super) fn glyph(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        shared: bool,
        params: &RenderGlyphParams,
        build: &mut dyn FnMut() -> Result<(Size<DevicePixels>, Vec<u8>)>,
    ) -> Result<PreviewAtlasTile> {
        if let Some(&tile) = self.tiles.get(params) {
            let page = self
                .pages
                .iter()
                .find(|p| p.texture.id == tile.texture_id)
                .context("preview tile lost its atlas page")?;
            return Ok(PreviewAtlasTile::Resident(tile, Some(page.scene.clone())));
        }
        let (size, bytes) = build()?;
        ensure!(
            !params.subpixel_rendering,
            "Metal preview glyphs require grayscale or color coverage"
        );
        let kind = if params.is_emoji {
            AtlasTextureKind::Polychrome
        } else {
            AtlasTextureKind::Monochrome
        };
        let upload = AtlasUpload::new(kind, size, &bytes)?;
        for page in self.pages.iter_mut().rev() {
            // Managed and shared textures both stay read-only while commands sample them.
            if page.texture.id.kind == kind
                && Arc::strong_count(&page.gpu) == 1
                && let Some(tile) = page.texture.allocate(size)
            {
                return Self::upload(&mut self.tiles, page, tile, params, &upload);
            }
        }
        if size.width > MAX_ATLAS_SIZE.width || size.height > MAX_ATLAS_SIZE.height {
            return Ok(PreviewAtlasTile::Deferred(Vec::new()));
        }
        let descriptor = page_descriptor(
            size.min(&MAX_ATLAS_SIZE).max(&DEFAULT_ATLAS_SIZE),
            kind,
            shared,
        );
        // These are standalone CPU-visible textures. Metal's heap sizing API
        // can report an unsupported size for their storage mode. Reuse the
        // measured footprint for this page shape when it is already resident.
        let required = self
            .pages
            .iter()
            .find(|page| {
                page.texture.id.kind == kind
                    && page.texture.metal_texture.width() == descriptor.width()
                    && page.texture.metal_texture.height() == descriptor.height()
            })
            .map_or_else(
                || descriptor.width() * descriptor.height() * if params.is_emoji { 4 } else { 1 },
                |page| page.bytes,
            );
        if let Some(blocked) = self.make_room(required) {
            return Ok(self.deferred_upload(blocked, kind, size));
        }
        let texture = device
            .newTextureWithDescriptor(&descriptor)
            .context("allocating preview atlas texture")?;
        let actual = texture.allocatedSize();
        if actual > required
            && let Some(blocked) = self.make_room(actual)
        {
            return Ok(self.deferred_upload(blocked, kind, size));
        }
        ensure!(
            self.next_id < PREVIEW_BIT,
            "preview atlas exhausted texture IDs"
        );
        let id = AtlasTextureId {
            index: PREVIEW_BIT | self.next_id,
            kind,
        };
        self.next_id += 1;
        let extent = Size {
            width: DevicePixels(descriptor.width() as i32),
            height: DevicePixels(descriptor.height() as i32),
        };
        let mut page = Page {
            texture: MetalAtlasTexture {
                id,
                // Preview pages retire whole; tile deallocation and the
                // in-flight frame list never apply to them.
                generation: 0,
                dedicated: false,
                is_image: false,
                byte_size: actual,
                allocator: etagere::AtlasAllocator::new(size_to_etagere(extent)),
                metal_texture: AtlasTextureHandle(texture),
                live_atlas_keys: 0,
                allocated_tiles: 0,
            },
            scene: Arc::new(()),
            gpu: Arc::new(()),
            keys: Vec::new(),
            bytes: actual,
        };
        let tile = page
            .texture
            .allocate(size)
            .context("allocating first preview glyph on page")?;
        let result = Self::upload(&mut self.tiles, &mut page, tile, params, &upload)?;
        self.allocated += actual;
        self.pages.push_back(page);
        Ok(result)
    }

    fn deferred_upload(
        &self,
        blocked: Vec<AtlasTextureId>,
        kind: AtlasTextureKind,
        size: Size<DevicePixels>,
    ) -> PreviewAtlasTile {
        // A retained scene can keep this page alive indefinitely. Its unused
        // space becomes writable as soon as the command sampling it completes.
        let size = size_to_etagere(size);
        if self.pages.iter().any(|page| {
            page.texture.id.kind == kind
                && page.texture.allocator.free_space() >= size.area()
                && page.texture.allocator.clone().allocate(size).is_some()
        }) {
            PreviewAtlasTile::RetryAfterGpuRead
        } else {
            PreviewAtlasTile::Deferred(blocked)
        }
    }

    fn upload(
        tiles: &mut HashMap<RenderGlyphParams, AtlasTile>,
        page: &mut Page,
        tile: AtlasTile,
        params: &RenderGlyphParams,
        upload: &AtlasUpload<'_>,
    ) -> Result<PreviewAtlasTile> {
        page.texture.upload(tile.bounds.origin, upload)?;
        page.keys.push(params.clone());
        tiles.insert(params.clone(), tile);
        Ok(PreviewAtlasTile::Resident(tile, Some(page.scene.clone())))
    }

    fn make_room(&mut self, required: usize) -> Option<Vec<AtlasTextureId>> {
        if required > BUDGET {
            return Some(Vec::new());
        }
        let limit = BUDGET - required;
        if self.allocated <= limit {
            return None;
        }
        while self.allocated > limit {
            let Some(index) = self.pages.iter().position(Page::idle) else {
                // The remaining pages were all protected during this scan. A
                // completion racing with it still leaves a page to retry.
                return Some(self.pages.iter().map(|p| p.texture.id).collect());
            };
            let page = self.pages.remove(index).unwrap();
            for key in &page.keys {
                if self
                    .tiles
                    .get(key)
                    .is_some_and(|tile| tile.texture_id == page.texture.id)
                {
                    self.tiles.remove(key);
                }
            }
            self.allocated -= page.bytes;
        }
        None
    }
}

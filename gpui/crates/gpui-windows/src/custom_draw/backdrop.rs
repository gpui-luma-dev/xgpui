use super::*;
mod groups;
use gpui::{BackdropPlan, MAX_BACKDROPS, Scene, SceneShaderProgram};
fn bytes_per_pixel(format: DXGI_FORMAT) -> u64 {
    if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
        8
    } else {
        4
    }
}
/// The largest capture either plan type allows, 1024x1024.
fn max_capture_bytes(format: DXGI_FORMAT) -> u64 {
    1024 * 1024 * bytes_per_pixel(format)
}
struct Slot {
    size: [u32; 2],
    textures: [TextureBundle; 3],
}
pub(crate) struct Backdrops {
    pipeline: CompositorPipeline,
    uniform: ID3D11Buffer,
    state: DrawContextState,
    slots: Vec<Slot>,
    plans: Vec<BackdropPlan>,
    program: u64,
    format: DXGI_FORMAT,
    pub groups: groups::Groups,
    pub cache: gpui::BackdropCache,
}
impl Backdrops {
    /// `format` is the composition's: BGRA8 for encoded sRGB, or RGBA16F for
    /// associated extended linear scRGB in wide-gamut windows.
    pub fn new(
        device: &ID3D11Device,
        program: &SceneShaderProgram,
        format: DXGI_FORMAT,
    ) -> Result<Self> {
        let (source, vertex, fragment) = program.hlsl();
        let pipeline = CompositorPipeline::new(device, source, vertex, fragment)?;
        let mut uniform = None;
        unsafe {
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: 96,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut uniform),
            )?;
        }
        Ok(Self {
            pipeline,
            uniform: uniform.context("backdrop uniform")?,
            state: DrawContextState::new(device)?,
            slots: Vec::new(),
            plans: Vec::new(),
            program: program.id(),
            format,
            groups: Default::default(),
            cache: Default::default(),
        })
    }
    pub fn format(&self) -> DXGI_FORMAT {
        self.format
    }
    /// Release frame-owned captures while preserving pipelines and lifetime statistics.
    pub fn clear(&mut self) {
        self.slots.clear();
        self.plans.clear();
        self.groups.clear();
        self.cache.prepare(Vec::new(), &[]);
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn texture_count(&self) -> usize {
        self.slots.len() * 3 + self.groups.texture_count()
    }
    pub fn prepare(
        &mut self,
        device: &ID3D11Device,
        scene: &Scene,
        size: Size<DevicePixels>,
        context: &[u64],
    ) -> Result<()> {
        ensure!(
            scene.backdrops.len() <= MAX_BACKDROPS,
            "at most four backdrop boundaries per frame"
        );
        anyhow::ensure!(
            scene
                .layer_boundaries
                .iter()
                .all(|b| b.capture.program.id() == self.program),
            "layer capture program mismatch"
        );
        self.plans = scene
            .backdrops
            .iter()
            .map(|d| {
                ensure!(
                    d.program.id() == self.program,
                    "backdrop programs must match"
                );
                d.plan(size)
            })
            .collect::<Result<_>>()?;
        for (i, p) in self.plans.iter().enumerate() {
            if self.slots.get(i).is_none_or(|s| s.size != p.size) {
                self.cache.invalidate(i);
                let make = |sz: [u32; 2]| {
                    allocate_texture_limited(
                        device,
                        gpui::size(DevicePixels(sz[0] as i32), DevicePixels(sz[1] as i32)),
                        self.format,
                        bytes_per_pixel(self.format),
                        max_capture_bytes(self.format),
                    )
                };
                let slot = Slot {
                    size: p.size,
                    textures: [make(p.size)?, make(p.reduced)?, make(p.reduced)?],
                };
                if i == self.slots.len() {
                    self.slots.push(slot)
                } else {
                    self.slots[i] = slot
                }
            }
        }
        self.slots.truncate(self.plans.len());
        self.cache
            .prepare(scene.backdrop_cache_keys(size)?, context);
        self.groups.prepare(device, scene, size, self.format)?;
        Ok(())
    }
    pub fn group_boundary(
        &self,
        context: &ID3D11DeviceContext,
        source: &ID3D11Texture2D,
        target: &ID3D11RenderTargetView,
        size: Size<DevicePixels>,
        index: usize,
    ) -> Result<()> {
        let (slot, begin) = self.groups.boundary(index);
        let _state = self.state.bind(context)?;
        self.groups.draw(
            &self.pipeline,
            &self.uniform,
            context,
            source,
            target,
            size,
            slot,
            begin,
        )
    }
    pub fn draw(
        &mut self,
        dc: &ID3D11DeviceContext,
        source: &ID3D11Texture2D,
        target: &ID3D11RenderTargetView,
        size: Size<DevicePixels>,
        index: usize,
    ) -> Result<()> {
        self.cache.start(index);
        let hit = self.cache.hit(index);
        let _state = self.state.bind(dc)?;
        let plan = &self.plans[index];
        let textures = &self.slots[index].textures;
        self.pipeline.bind(dc);
        unsafe {
            dc.OMSetRenderTargets(None, None);
            if !hit {
                dc.CopySubresourceRegion(
                    &textures[0].texture,
                    0,
                    0,
                    0,
                    0,
                    source,
                    0,
                    Some(&D3D11_BOX {
                        left: plan.origin[0],
                        top: plan.origin[1],
                        front: 0,
                        right: plan.origin[0] + plan.size[0],
                        bottom: plan.origin[1] + plan.size[1],
                        back: 1,
                    }),
                );
            }
            dc.VSSetConstantBuffers(0, Some(&[Some(self.uniform.clone())]));
            dc.PSSetConstantBuffers(0, Some(&[Some(self.uniform.clone())]));
            for pass in (if hit { 2 } else { 0 })..3 {
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                dc.Map(
                    &self.uniform,
                    0,
                    D3D11_MAP_WRITE_DISCARD,
                    0,
                    Some(&mut mapped),
                )?;
                std::ptr::copy_nonoverlapping(
                    plan.parameters[pass].as_ptr().cast::<u8>(),
                    mapped.pData.cast(),
                    96,
                );
                dc.Unmap(&self.uniform, 0);
                let destination = if pass == 2 {
                    target
                } else {
                    &textures[pass + 1].rtv
                };
                dc.OMSetRenderTargets(Some(&[Some(destination.clone())]), None);
                dc.RSSetViewports(Some(&[viewport(if pass == 2 {
                    size
                } else {
                    textures[pass + 1].extent
                })]));
                dc.OMSetBlendState(None, None, u32::MAX);
                dc.PSSetShaderResources(
                    0,
                    Some(&[
                        Some(textures[pass].srv.clone()),
                        Some(textures[0].srv.clone()),
                    ]),
                );
                dc.Draw(6, 0);
                dc.PSSetShaderResources(0, Some(&[None, None]));
            }
            dc.OMSetRenderTargets(None, None);
            self.pipeline.device.GetDeviceRemovedReason()?;
        }
        Ok(())
    }
}

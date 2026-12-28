#[path = "surface_frame.rs"]
mod surface_frame;
use crate::{CompositorGpuHint, DeviceErrorState, WgpuAtlas, WgpuContext};
use anyhow::{Context as _, Result};
use bytemuck::{Pod, Zeroable};
use gpui::{
    AtlasTextureId, Background, Bounds, DevicePixels, GpuSpecs, Path, Point, PrimitiveBatch,
    ScaledPixels, Scene, Size, get_gamma_correction_ratios,
};
use gpui_util::collections::FxHashMap;
use log::warn;
#[cfg(not(target_family = "wasm"))]
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::num::NonZeroU64;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

const MAX_INSTANCE_BUFFER_SIZE: u64 = 256 * 1024 * 1024;
const OPAQUE_QUAD_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

const INSTANCE_TEXTURE_TEXEL_SIZE: u64 = 16;

/// Shader variant for backends with storage buffer support: the shared shader
/// logic plus the storage-buffer instance transport.
const STORAGE_BUFFER_SHADERS: &str = concat!(
    include_str!("shaders.wgsl"),
    include_str!("shaders_storage.wgsl"),
);

/// Shader variant for adapters without storage buffers (WebGL2 and some OpenGL
/// ES drivers): the shared shader logic plus the texture-based instance transport.
const WEBGL_SHADERS: &str = concat!(
    include_str!("shaders.wgsl"),
    include_str!("shaders_webgl.wgsl"),
);

/// Subpixel text rendering requires dual-source blending, so it gets its own
/// variant for each instance transport. The `enable` directive must precede all
/// declarations.
const SUBPIXEL_STORAGE_BUFFER_SHADERS: &str = concat!(
    "enable dual_source_blending;\n",
    include_str!("shaders.wgsl"),
    include_str!("shaders_storage.wgsl"),
    include_str!("shaders_subpixel.wgsl"),
);

const SUBPIXEL_WEBGL_SHADERS: &str = concat!(
    "enable dual_source_blending;\n",
    include_str!("shaders.wgsl"),
    include_str!("shaders_webgl.wgsl"),
    include_str!("shaders_subpixel.wgsl"),
);

fn least_common_multiple(left: u64, right: u64) -> u64 {
    let mut first = left;
    let mut second = right;
    while second != 0 {
        let remainder = first % second;
        first = second;
        second = remainder;
    }
    left / first * right
}

struct PathTileUpload {
    alignment: u64,
    curve_offset: u64,
    paint_offset: u64,
    size: u64,
}

impl PathTileUpload {
    fn new(tile_count: usize, curve_count: usize, texture: bool, storage_alignment: u64) -> Self {
        let tile_stride = std::mem::size_of::<gpui::PathTile>() as u64;
        let curve_stride = std::mem::size_of::<gpui::PathCurve>() as u64;
        let paint_stride = std::mem::size_of::<gpui::PathTilePaint>() as u64;
        let (alignment, curve_alignment, paint_alignment) = if texture {
            let curve_alignment = least_common_multiple(INSTANCE_TEXTURE_TEXEL_SIZE, curve_stride);
            let paint_alignment = least_common_multiple(INSTANCE_TEXTURE_TEXEL_SIZE, paint_stride);
            (
                least_common_multiple(
                    tile_stride,
                    least_common_multiple(curve_alignment, paint_alignment),
                ),
                curve_alignment,
                paint_alignment,
            )
        } else {
            (storage_alignment, storage_alignment, storage_alignment)
        };
        let curve_offset = (tile_count as u64 * tile_stride).next_multiple_of(curve_alignment);
        let paint_offset = (curve_offset + curve_count.max(1) as u64 * curve_stride)
            .next_multiple_of(paint_alignment);
        Self {
            alignment,
            curve_offset,
            paint_offset,
            size: paint_offset + paint_stride,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlobalParams {
    viewport_size: [f32; 2],
    premultiplied_alpha: u32,
    opaque_quad_reverse_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PodBounds {
    origin: [f32; 2],
    size: [f32; 2],
}

impl From<Bounds<ScaledPixels>> for PodBounds {
    fn from(bounds: Bounds<ScaledPixels>) -> Self {
        Self {
            origin: [bounds.origin.x.0, bounds.origin.y.0],
            size: [bounds.size.width.0, bounds.size.height.0],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SurfaceParams {
    bounds: PodBounds,
    content_mask: PodBounds,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GammaParams {
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
    is_bgr: u32,
    _pad: u32,
}

#[derive(Clone, Debug)]
#[repr(C)]
struct PathSprite {
    bounds: Bounds<ScaledPixels>,
}

#[derive(Clone, Debug)]
#[repr(C)]
struct PathRasterizationVertex {
    xy_position: Point<ScaledPixels>,
    st_position: Point<f32>,
    color: Background,
    bounds: Bounds<ScaledPixels>,
}

/// Log target for surface acquire and present outcomes (#271).
const PRESENT_LOG_TARGET: &str = "xgpui::present";
/// An acquire this slow means the presentation engine is withholding images.
const SLOW_ACQUIRE: std::time::Duration = std::time::Duration::from_millis(50);

pub struct WgpuSurfaceConfig {
    pub size: Size<DevicePixels>,
    pub transparent: bool,
    /// Preferred presentation mode. When `Some`, the renderer will use this
    /// mode if supported by the surface, falling back to `Fifo`.
    /// When `None`, defaults to `Fifo` (VSync).
    ///
    /// Mobile platforms may prefer `Mailbox` (triple-buffering) to avoid
    /// blocking in `get_current_texture()` during lifecycle transitions.
    pub preferred_present_mode: Option<wgpu::PresentMode>,
}

struct WgpuPipelines {
    quads: wgpu::RenderPipeline,
    opaque_quads: Option<wgpu::RenderPipeline>,
    shadows: wgpu::RenderPipeline,
    path_rasterization: wgpu::RenderPipeline,
    path_tiles: wgpu::RenderPipeline,
    paths: wgpu::RenderPipeline,
    underlines: wgpu::RenderPipeline,
    mono_sprites: wgpu::RenderPipeline,
    subpixel_sprites: Option<wgpu::RenderPipeline>,
    poly_sprites: wgpu::RenderPipeline,
    #[allow(dead_code)]
    surfaces: wgpu::RenderPipeline,
}

/// One frame allocation of instance data, ready to bind.
struct InstanceBinding {
    bind_group: wgpu::BindGroup,
    /// Index of the allocation's first instance within the bound data. Always
    /// zero on the storage-buffer path, where the binding offset already
    /// positions the array; on the texture path the shader indexes the
    /// shared instance texture absolutely, so draws must offset their
    /// instance (or vertex) ranges by this value.
    first_instance: u32,
}

struct InstanceBindings {
    quads: InstanceBinding,
    shadows: InstanceBinding,
    underlines: InstanceBinding,
    monochrome_sprites: InstanceBinding,
    subpixel_sprites: InstanceBinding,
    polychrome_sprites: InstanceBinding,
}

struct WgpuBindGroupLayouts {
    path_tiles: Option<wgpu::BindGroupLayout>,
    globals: wgpu::BindGroupLayout,
    instances: wgpu::BindGroupLayout,
    texture: wgpu::BindGroupLayout,
    surfaces: wgpu::BindGroupLayout,
}

/// Shared GPU context reference, used to coordinate device recovery across multiple windows.
pub type GpuContext = Rc<RefCell<Option<WgpuContext>>>;

enum InstanceData {
    Storage(wgpu::Buffer),
    // Used when storage buffers are unavailable. A uint texture keeps the records available to
    // both shader stages while preserving integer and floating-point bit patterns exactly.
    Texture {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        width: u32,
        height: u32,
    },
}

/// GPU resources that must be dropped together during device recovery.
struct WgpuResources {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    pipelines: WgpuPipelines,
    bind_group_layouts: WgpuBindGroupLayouts,
    atlas_sampler: wgpu::Sampler,
    atlas_texture_bind_groups: FxHashMap<AtlasTextureId, CachedTextureBindGroup>,
    globals_buffer: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    path_globals_bind_group: wgpu::BindGroup,
    instance_data: InstanceData,
    path_intermediate_texture: Option<wgpu::Texture>,
    path_intermediate_view: Option<wgpu::TextureView>,
    path_msaa_texture: Option<wgpu::Texture>,
    path_msaa_view: Option<wgpu::TextureView>,
}

struct CachedTextureBindGroup {
    texture_generation: u64,
    bind_group: wgpu::BindGroup,
}

impl WgpuResources {
    fn invalidate_intermediate_textures(&mut self) {
        self.path_intermediate_texture = None;
        self.path_intermediate_view = None;
        self.path_msaa_texture = None;
        self.path_msaa_view = None;
    }
}

struct WgpuRendererCore {
    adapter: wgpu::Adapter,
    resources: WgpuResources,
    custom_compositor: Option<crate::custom_draw::CustomCompositor>,
    shaders: ShaderRenderer,
    backdrops: Option<crate::backdrop::Backdrops>,
    surface_frame: Option<surface_frame::SurfaceFrame>,
    opaque_quad_depth: Option<(wgpu::Extent3d, wgpu::TextureView)>,
    atlas: Arc<WgpuAtlas>,
    path_globals_offset: u64,
    gamma_offset: u64,
    instance_data_capacity: u64,
    max_instance_data_size: u64,
    instance_data_alignment: u64,
    uses_texture_instance_data: bool,
    rendering_params: RenderingParameters,
    is_bgr: bool,
    dual_source_blending: bool,
    adapter_info: wgpu::AdapterInfo,
    encoding: SdrEncoding,
    target_format: wgpu::TextureFormat,
    max_texture_size: u32,
}

/// GPU resources of a windowed renderer. A surface is only ever configured against the
/// device that owns `core`, so it cannot outlive it: there is no surface-only state.
enum RendererState {
    /// Frames can be drawn.
    Ready {
        surface: wgpu::Surface<'static>,
        core: WgpuRendererCore,
    },
    /// The native surface is gone (Android `TerminateWindow`, browser context loss) but
    /// the device, pipelines, and atlas remain so `replace_surface` can resume without
    /// re-uploading cached textures.
    Unconfigured { core: WgpuRendererCore },
    /// Released by `destroy`, or dropped for a device recovery that has not succeeded yet.
    Released,
}

// Values shared by the global, custom-content and instanced uniforms.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum SdrEncoding {
    #[default]
    Srgb = 0,
    P3Gamma22 = 1,
    DisplayP3 = 2,
    LinearP3 = 3,
    #[cfg(all(
        not(target_family = "wasm"),
        any(all(test, target_os = "linux"), feature = "test-support")
    ))]
    Preview = 4,
}

pub struct WgpuRenderer {
    display_p3: bool,
    /// Shared GPU context for device recovery coordination (unused on WASM).
    #[allow(dead_code)]
    context: Option<GpuContext>,
    /// Compositor GPU hint for adapter selection (unused on WASM).
    #[allow(dead_code)]
    compositor_gpu: Option<CompositorGpuHint>,
    state: RendererState,
    surface_config: wgpu::SurfaceConfiguration,
    atlas: Arc<WgpuAtlas>,
    transparent_alpha_mode: wgpu::CompositeAlphaMode,
    opaque_alpha_mode: wgpu::CompositeAlphaMode,
    max_texture_size: u32,
    is_bgr: bool,
    failed_frame_count: u32,
    device_errors: Arc<DeviceErrorState>,
    observed_error_generation: u64,
    last_surface_error: Option<String>,
    needs_redraw: bool,
}

impl WgpuRenderer {
    fn core(&self) -> Option<&WgpuRendererCore> {
        match &self.state {
            RendererState::Ready { core, .. } | RendererState::Unconfigured { core } => Some(core),
            RendererState::Released => None,
        }
    }

    fn core_mut(&mut self) -> Option<&mut WgpuRendererCore> {
        match &mut self.state {
            RendererState::Ready { core, .. } | RendererState::Unconfigured { core } => Some(core),
            RendererState::Released => None,
        }
    }

    /// Creates a new WgpuRenderer from raw window handles.
    ///
    /// The `gpu_context` is a shared reference that coordinates GPU context across
    /// multiple windows. The first window to create a renderer will initialize the
    /// context; subsequent windows will share it.
    ///
    /// # Safety
    /// The caller must ensure that the window handle remains valid for the lifetime
    /// of the returned renderer.
    #[cfg(not(target_family = "wasm"))]
    pub fn new<W>(
        gpu_context: GpuContext,
        window: &W,
        config: WgpuSurfaceConfig,
        compositor_gpu: Option<CompositorGpuHint>,
    ) -> anyhow::Result<Self>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            // Fall back to the display handle already provided via InstanceDescriptor::display.
            raw_display_handle: None,
            raw_window_handle: window_handle.as_raw(),
        };

        // Use the existing context's instance if available, otherwise create a new one.
        // The surface must be created with the same instance that will be used for
        // adapter selection, otherwise wgpu will panic.
        let instance = gpu_context
            .borrow()
            .as_ref()
            .map(|ctx| ctx.instance.clone())
            .unwrap_or_else(|| WgpuContext::instance(Some(Box::new(window.clone()))));

        // Safety: The caller guarantees that the window handle is valid for the
        // lifetime of this renderer. In practice, the RawWindow struct is created
        // from the native window handles and the surface is dropped before the window.
        let surface = unsafe {
            instance
                .create_surface_unsafe(target)
                .map_err(|e| anyhow::anyhow!("Failed to create surface: {e}"))?
        };

        let mut ctx_ref = gpu_context.borrow_mut();
        let surface_configured = ctx_ref.is_none();
        let context = match ctx_ref.as_mut() {
            Some(context) => {
                context.check_compatible_with_surface(&surface)?;
                context
            }
            None => ctx_ref.insert(WgpuContext::new(
                instance,
                &surface,
                &config,
                compositor_gpu,
            )?),
        };

        let atlas = Arc::new(WgpuAtlas::from_context(context));

        Self::new_internal(
            Some(Rc::clone(&gpu_context)),
            context,
            surface,
            config,
            surface_configured,
            compositor_gpu,
            atlas,
        )
    }

    #[cfg(target_family = "wasm")]
    pub fn new_from_canvas(
        context: &WgpuContext,
        canvas: &web_sys::HtmlCanvasElement,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let surface = context
            .instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(|e| anyhow::anyhow!("Failed to create surface: {e}"))?;
        Self::new_from_surface(context, surface, config)
    }

    #[cfg(target_family = "wasm")]
    #[allow(clippy::arc_with_non_send_sync)]
    pub fn new_from_surface(
        context: &WgpuContext,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let atlas = Arc::new(WgpuAtlas::from_context(context));
        Self::new_internal(None, context, surface, config, false, None, atlas)
    }

    /// Returns the surface configuration for `config`, along with the transparent and
    /// opaque alpha modes that the surface supports.
    pub(crate) fn surface_configuration(
        surface: &wgpu::Surface<'_>,
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        config: &WgpuSurfaceConfig,
    ) -> anyhow::Result<(
        wgpu::SurfaceConfiguration,
        wgpu::CompositeAlphaMode,
        wgpu::CompositeAlphaMode,
        bool,
    )> {
        let surface_caps = surface.get_capabilities(adapter);
        let preferred_formats = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8Unorm,
        ];
        let surface_format = preferred_formats
            .iter()
            .find(|f| surface_caps.formats.contains(f))
            .copied()
            .or_else(|| {
                surface_caps
                    .formats
                    .iter()
                    .find(|format| !format.is_srgb())
                    .copied()
            })
            .or_else(|| surface_caps.formats.first().copied())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Surface reports no supported texture formats for adapter {:?}",
                    adapter.get_info().name
                )
            })?;

        let pick_alpha_mode =
            |preferences: &[wgpu::CompositeAlphaMode]| -> anyhow::Result<wgpu::CompositeAlphaMode> {
                preferences
                    .iter()
                    .find(|p| surface_caps.alpha_modes.contains(p))
                    .copied()
                    .or_else(|| surface_caps.alpha_modes.first().copied())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Surface reports no supported alpha modes for adapter {:?}",
                            adapter.get_info().name
                        )
                    })
            };

        let transparent_alpha_mode = pick_alpha_mode(&[
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::Inherit,
        ])?;

        let opaque_alpha_mode = pick_alpha_mode(&[
            wgpu::CompositeAlphaMode::Opaque,
            wgpu::CompositeAlphaMode::Inherit,
        ])?;

        let alpha_mode = if config.transparent {
            transparent_alpha_mode
        } else {
            opaque_alpha_mode
        };

        let max_texture_size = device.limits().max_texture_dimension_2d;

        let requested_width = config.size.width.0 as u32;
        let requested_height = config.size.height.0 as u32;
        let clamped_width = requested_width.min(max_texture_size);
        let clamped_height = requested_height.min(max_texture_size);

        if clamped_width != requested_width || clamped_height != requested_height {
            warn!(
                "Requested surface size ({}, {}) exceeds maximum texture dimension {}. \
                 Clamping to ({}, {}). Window content may not fill the entire window.",
                requested_width, requested_height, max_texture_size, clamped_width, clamped_height
            );
        }

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | (surface_caps.usages & wgpu::TextureUsages::COPY_SRC),
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: clamped_width.max(1),
            height: clamped_height.max(1),
            present_mode: config
                .preferred_present_mode
                .filter(|mode| surface_caps.present_modes.contains(mode))
                .unwrap_or(wgpu::PresentMode::Fifo),
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
        };

        let display_p3 = surface_caps
            .color_spaces(surface_format)
            .contains(wgpu::SurfaceColorSpaces::DISPLAY_P3);
        Ok((
            surface_config,
            transparent_alpha_mode,
            opaque_alpha_mode,
            display_p3,
        ))
    }

    fn new_internal(
        gpu_context: Option<GpuContext>,
        context: &WgpuContext,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
        surface_configured: bool,
        compositor_gpu: Option<CompositorGpuHint>,
        atlas: Arc<WgpuAtlas>,
    ) -> anyhow::Result<Self> {
        let (surface_config, transparent_alpha_mode, opaque_alpha_mode, display_p3) =
            Self::surface_configuration(&surface, &context.adapter, &context.device, &config)?;
        // Adapter selection configures the surface with this same configuration when it
        // creates the context, so only configure it here when that did not happen.
        if !surface_configured {
            surface.configure(&context.device, &surface_config);
        }

        let surface_format = surface_config.format;
        let alpha_mode = surface_config.alpha_mode;
        let max_texture_size = context.device.limits().max_texture_dimension_2d;
        let core = WgpuRendererCore::new(
            context,
            atlas.clone(),
            surface_format,
            alpha_mode,
            context.uses_texture_instance_data(),
        );

        Ok(Self {
            display_p3,
            context: gpu_context,
            compositor_gpu,
            state: RendererState::Ready { surface, core },
            surface_config,
            atlas,
            transparent_alpha_mode,
            opaque_alpha_mode,
            max_texture_size,
            is_bgr: false,
            failed_frame_count: 0,
            device_errors: Arc::clone(context.errors()),
            observed_error_generation: 0,
            last_surface_error: None,
            needs_redraw: false,
        })
    }
}

impl WgpuRendererCore {
    fn create_bind_group_layouts(
        device: &wgpu::Device,
        uses_texture_instance_data: bool,
    ) -> WgpuBindGroupLayouts {
        let globals =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("globals_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<GlobalParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<GammaParams>() as u64
                            ),
                        },
                        count: None,
                    },
                ],
            });

        let instance_data_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: if uses_texture_instance_data {
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                }
            } else {
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                }
            },
            count: None,
        };

        let instances = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("instances_layout"),
            entries: &[instance_data_entry],
        });

        let texture = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let surfaces = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("surfaces_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(
                            std::mem::size_of::<SurfaceParams>() as u64
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let path_tiles = (!uses_texture_instance_data).then(|| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("path_tiles_layout"),
                entries: &[0, 1, 2].map(|binding| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: if binding == 1 {
                        wgpu::ShaderStages::FRAGMENT
                    } else {
                        wgpu::ShaderStages::VERTEX_FRAGMENT
                    },
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }),
            })
        });

        WgpuBindGroupLayouts {
            path_tiles,
            globals,
            instances,
            texture,
            surfaces,
        }
    }

    fn create_instance_texture(
        device: &wgpu::Device,
        requested_capacity: u64,
        max_texture_dimension: u32,
    ) -> (InstanceData, u64) {
        let texel_count = requested_capacity.div_ceil(INSTANCE_TEXTURE_TEXEL_SIZE);
        let width = texel_count.min(u64::from(max_texture_dimension)).max(1) as u32;
        let height = texel_count
            .div_ceil(u64::from(width))
            .min(u64::from(max_texture_dimension))
            .max(1) as u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("instance_texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let capacity = u64::from(width) * u64::from(height) * INSTANCE_TEXTURE_TEXEL_SIZE;
        (
            InstanceData::Texture {
                texture,
                view,
                width,
                height,
            },
            capacity,
        )
    }

    fn create_pipelines(
        device: &wgpu::Device,
        layouts: &WgpuBindGroupLayouts,
        surface_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
        path_sample_count: u32,
        dual_source_blending: bool,
        uses_texture_instance_data: bool,
    ) -> WgpuPipelines {
        // Diagnostic guard: verify the device actually has
        // DUAL_SOURCE_BLENDING. We have a crash report (ZED-5G1) where a
        // feature mismatch caused a wgpu-hal abort, but we haven't
        // identified the code path that produces the mismatch. This
        // guard prevents the crash and logs more evidence.
        // Remove this check once:
        // a) We find and fix the root cause, or
        // b) There are no reports of this warning appearing for some time.
        let device_has_feature = device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING);
        if dual_source_blending && !device_has_feature {
            log::error!(
                "BUG: dual_source_blending flag is true but device does not \
                 have DUAL_SOURCE_BLENDING enabled (device features: {:?}). \
                 Falling back to mono text rendering. Please report this at \
                 https://github.com/zed-industries/zed/issues",
                device.features(),
            );
        }
        let dual_source_blending = dual_source_blending && device_has_feature;

        let (shader_source, subpixel_shader_source) = if uses_texture_instance_data {
            (WEBGL_SHADERS, SUBPIXEL_WEBGL_SHADERS)
        } else {
            (STORAGE_BUFFER_SHADERS, SUBPIXEL_STORAGE_BUFFER_SHADERS)
        };
        let shader_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gpui_shaders"),
            source: wgpu::ShaderSource::Wgsl(shader_source.into()),
        });

        let subpixel_shader_module = if dual_source_blending {
            Some(device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("gpui_subpixel_shaders"),
                source: wgpu::ShaderSource::Wgsl(subpixel_shader_source.into()),
            }))
        } else {
            None
        };

        let blend_mode = match alpha_mode {
            wgpu::CompositeAlphaMode::PreMultiplied => {
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
            }
            _ => wgpu::BlendState::ALPHA_BLENDING,
        };

        let color_target = wgpu::ColorTargetState {
            format: surface_format,
            blend: Some(blend_mode),
            write_mask: wgpu::ColorWrites::ALL,
        };

        let create_pipeline = |name: &str,
                               vs_entry: &str,
                               fs_entry: &str,
                               globals_layout: &wgpu::BindGroupLayout,
                               data_layout: &wgpu::BindGroupLayout,
                               texture_layout: Option<&wgpu::BindGroupLayout>,
                               topology: wgpu::PrimitiveTopology,
                               color_targets: &[Option<wgpu::ColorTargetState>],
                               sample_count: u32,
                               module: &wgpu::ShaderModule| {
            let mut bind_group_layouts = vec![Some(globals_layout), Some(data_layout)];
            bind_group_layouts.extend(texture_layout.map(Some));
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(&format!("{name}_layout")),
                bind_group_layouts: &bind_group_layouts,
                immediate_size: 0,
            });

            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(vs_entry),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fs_entry),
                    targets: color_targets,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: (vs_entry == "vs_opaque_quad").then(|| wgpu::DepthStencilState {
                    format: OPAQUE_QUAD_DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: None,
            })
        };

        let quads = create_pipeline(
            "quads",
            "vs_quad",
            "fs_quad",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let opaque_quads = (!uses_texture_instance_data).then(|| {
            create_pipeline(
                "opaque_quads",
                "vs_opaque_quad",
                "fs_quad",
                &layouts.globals,
                &layouts.instances,
                None,
                wgpu::PrimitiveTopology::TriangleStrip,
                &[Some(color_target.clone())],
                1,
                &shader_module,
            )
        });

        let shadows = create_pipeline(
            "shadows",
            "vs_shadow",
            "fs_shadow",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let path_tiles = create_pipeline(
            "path_tiles",
            "vs_path_tile",
            "fs_path_tile",
            &layouts.globals,
            layouts.path_tiles.as_ref().unwrap_or(&layouts.instances),
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let path_rasterization = create_pipeline(
            "path_rasterization",
            "vs_path_rasterization",
            "fs_path_rasterization",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleList,
            &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            path_sample_count,
            &shader_module,
        );

        let paths = create_pipeline(
            "paths",
            "vs_path",
            "fs_path",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            1,
            &shader_module,
        );

        let underlines = create_pipeline(
            "underlines",
            "vs_underline",
            "fs_underline",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let mono_sprites = create_pipeline(
            "mono_sprites",
            "vs_mono_sprite",
            "fs_mono_sprite",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let subpixel_sprites = if let Some(subpixel_module) = &subpixel_shader_module {
            let subpixel_blend = wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Src1,
                    dst_factor: wgpu::BlendFactor::OneMinusSrc1,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
            };

            Some(create_pipeline(
                "subpixel_sprites",
                "vs_mono_sprite",
                "fs_subpixel_sprite",
                &layouts.globals,
                &layouts.instances,
                Some(&layouts.texture),
                wgpu::PrimitiveTopology::TriangleStrip,
                &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(subpixel_blend),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
                1,
                subpixel_module,
            ))
        } else {
            None
        };

        let poly_sprites = create_pipeline(
            "poly_sprites",
            "vs_poly_sprite",
            "fs_poly_sprite",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let surfaces = create_pipeline(
            "surfaces",
            "vs_surface",
            "fs_surface",
            &layouts.globals,
            &layouts.surfaces,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target)],
            1,
            &shader_module,
        );

        WgpuPipelines {
            quads,
            opaque_quads,
            shadows,
            path_rasterization,
            path_tiles,
            paths,
            underlines,
            mono_sprites,
            subpixel_sprites,
            poly_sprites,
            surfaces,
        }
    }

    fn create_path_intermediate(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("path_intermediate"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    fn create_msaa_if_needed(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        sample_count: u32,
    ) -> Option<(wgpu::Texture, wgpu::TextureView)> {
        if sample_count <= 1 {
            return None;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("path_msaa"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Some((texture, view))
    }
}

impl WgpuRenderer {
    /// Records the new drawable size and reconfigures the surface when one is present.
    /// The size is kept even without GPU resources so that recovery restores it.
    pub fn update_drawable_size(&mut self, size: Size<DevicePixels>) {
        let width = size.width.0 as u32;
        let height = size.height.0 as u32;

        if width == self.surface_config.width && height == self.surface_config.height {
            return;
        }

        let clamped_width = width.min(self.max_texture_size);
        let clamped_height = height.min(self.max_texture_size);
        if clamped_width != width || clamped_height != height {
            warn!(
                "Requested surface size ({}, {}) exceeds maximum texture dimension {}. \
                 Clamping to ({}, {}). Window content may not fill the entire window.",
                width, height, self.max_texture_size, clamped_width, clamped_height
            );
        }
        self.surface_config.width = clamped_width.max(1);
        self.surface_config.height = clamped_height.max(1);

        let Some(core) = self.core_mut() else {
            return;
        };
        let resources = &mut core.resources;

        // Wait for any in-flight GPU work to complete before destroying textures
        if let Err(e) = resources.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        }) {
            warn!("Failed to poll device during resize: {e:?}");
        }

        // Destroy old textures before allocating new ones to avoid GPU memory spikes
        if let Some(ref texture) = resources.path_intermediate_texture {
            texture.destroy();
        }
        if let Some(ref texture) = resources.path_msaa_texture {
            texture.destroy();
        }

        // Invalidate intermediate textures - they will be lazily recreated
        // in draw() after we confirm the surface is healthy. This avoids
        // panics when the device/surface is in an invalid state during resize.
        resources.invalidate_intermediate_textures();

        if let RendererState::Ready { surface, core } = &self.state {
            surface.configure(&core.resources.device, &self.surface_config);
        }
    }

    pub fn set_subpixel_layout(&mut self, is_bgr: bool) {
        self.is_bgr = is_bgr;
        if let Some(core) = self.core_mut() {
            core.is_bgr = is_bgr;
        }
    }

    pub fn update_transparency(&mut self, transparent: bool) {
        let new_alpha_mode = if transparent {
            self.transparent_alpha_mode
        } else {
            self.opaque_alpha_mode
        };
        if new_alpha_mode == self.surface_config.alpha_mode {
            return;
        }
        self.surface_config.alpha_mode = new_alpha_mode;
        let format = self.surface_config.format;
        let Some(core) = self.core_mut() else { return };
        if core.target_format == format {
            core.rebuild_pipelines(format, new_alpha_mode);
        } else {
            core.surface_frame = None;
        }

        if let RendererState::Ready { surface, core } = &self.state {
            surface.configure(&core.resources.device, &self.surface_config);
        }
    }

    #[allow(dead_code)]
    pub fn viewport_size(&self) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(self.surface_config.width as i32),
            height: DevicePixels(self.surface_config.height as i32),
        }
    }

    pub fn sprite_atlas(&self) -> &Arc<WgpuAtlas> {
        &self.atlas
    }

    pub fn supports_dual_source_blending(&self) -> bool {
        self.core().is_some_and(|core| core.dual_source_blending)
    }

    /// Returns `None` once GPU resources have been released by `destroy` or a pending
    /// device recovery.
    pub fn gpu_specs(&self) -> Option<GpuSpecs> {
        let adapter_info = &self.core()?.adapter_info;
        Some(GpuSpecs {
            is_software_emulated: adapter_info.device_type == wgpu::DeviceType::Cpu,
            device_name: adapter_info.name.clone(),
            driver_name: adapter_info.driver.clone(),
            driver_info: adapter_info.driver_info.clone(),
        })
    }

    pub fn max_texture_size(&self) -> u32 {
        self.max_texture_size
    }

    pub fn draw(&mut self, scene: &Scene) -> bool {
        self.draw_with_presentation(scene, false, || {})
    }

    /// Whether wgpu itself can negotiate the Display P3 swapchain color space.
    pub fn supports_display_p3(&self) -> bool {
        self.display_p3 && self.supports_p3_gamma22()
    }

    /// Whether this format accepts P3 samples with platform-managed gamma 2.2 signaling.
    pub fn supports_p3_gamma22(&self) -> bool {
        matches!(
            self.surface_config.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
        ) && self.core().is_some_and(|core| {
            let fp16 = core
                .adapter
                .get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
            fp16.allowed_usages.contains(
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
            ) && fp16.flags.contains(
                wgpu::TextureFormatFeatureFlags::BLENDABLE
                    | wgpu::TextureFormatFeatureFlags::FILTERABLE,
            )
        })
    }

    /// Prefer a native Display P3 swapchain for wide SDR. Otherwise the host
    /// must negotiate P3 / gamma 2.2 and tag the buffer in `before_present`.
    /// The callback only runs after a successful render, before the WSI commit.
    pub fn draw_with_presentation(
        &mut self,
        scene: &Scene,
        wide: bool,
        before_present: impl FnOnce(),
    ) -> bool {
        if wide && !self.supports_p3_gamma22() {
            return false;
        }
        #[cfg(target_family = "wasm")]
        if self.device_lost() {
            if matches!(self.state, RendererState::Ready { .. }) {
                log::error!(
                    "Browser graphics context was lost; rendering has stopped. Reload the page to recover."
                );
                self.unconfigure_surface();
            }
            return false;
        }

        // Bail out early if the surface has been unconfigured (e.g. during
        // Android background/rotation transitions).  Attempting to acquire
        // a texture from an unconfigured surface can block indefinitely on
        // some drivers (Adreno).
        let RendererState::Ready { surface, core } = &mut self.state else {
            return false;
        };

        let (encoding, space) = match (wide, self.display_p3) {
            (true, true) => (SdrEncoding::DisplayP3, wgpu::SurfaceColorSpace::DisplayP3),
            (true, false) => (SdrEncoding::P3Gamma22, wgpu::SurfaceColorSpace::Auto),
            _ => (SdrEncoding::Srgb, wgpu::SurfaceColorSpace::Auto),
        };
        if self.surface_config.color_space != space {
            self.surface_config.color_space = space;
            surface.configure(&core.resources.device, &self.surface_config);
        }

        if let Some(error) = self.last_surface_error.take().or_else(|| {
            self.device_errors
                .observe_error(&mut self.observed_error_generation)
        }) {
            self.failed_frame_count += 1;
            log::error!(
                "GPU error during frame (failure {} of 10): {error}",
                self.failed_frame_count
            );

            // TBD. Does retrying more actually help?
            if self.failed_frame_count > 10 {
                panic!("Too many consecutive GPU errors. Last error: {error}");
            } else if self.failed_frame_count > 5 {
                core.resources.invalidate_intermediate_textures();
                self.atlas.clear();
                self.needs_redraw = true;
                self.failed_frame_count = 0;
                return false;
            }
        } else {
            self.failed_frame_count = 0;
        }

        // `Instant` is unavailable on wasm32-unknown-unknown.
        #[cfg(not(target_family = "wasm"))]
        let acquire_started = std::time::Instant::now();
        let acquired = surface.get_current_texture();
        #[cfg(not(target_family = "wasm"))]
        let acquire_time = Some(acquire_started.elapsed());
        #[cfg(target_family = "wasm")]
        let acquire_time: Option<std::time::Duration> = None;
        if acquire_time.is_some_and(|time| time >= SLOW_ACQUIRE) {
            log::debug!(
                target: PRESENT_LOG_TARGET,
                "surface texture acquire took {acquire_time:?} ({:?})",
                self.surface_config.present_mode
            );
        }
        let frame = match acquired {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                log::debug!(target: PRESENT_LOG_TARGET, "surface suboptimal; reconfiguring");
                // Textures must be destroyed before the surface can be reconfigured.
                drop(frame);
                surface.configure(&core.resources.device, &self.surface_config);
                return false;
            }
            outcome @ (wgpu::CurrentSurfaceTexture::Lost
            | wgpu::CurrentSurfaceTexture::Outdated) => {
                log::debug!(target: PRESENT_LOG_TARGET, "surface {outcome:?}; reconfiguring");
                surface.configure(&core.resources.device, &self.surface_config);
                return false;
            }
            outcome @ (wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded) => {
                log::debug!(
                    target: PRESENT_LOG_TARGET,
                    "surface acquire {outcome:?} after {acquire_time:?}; frame skipped"
                );
                return false;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                self.last_surface_error = Some("Surface texture validation error".to_string());
                return false;
            }
        };

        // The acquired texture is the authority on frame dimensions; the surface
        // configuration is only a request.
        let size = Size {
            width: DevicePixels(frame.texture.width() as i32),
            height: DevicePixels(frame.texture.height() as i32),
        };
        let frame_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let premultiplied_alpha =
            self.surface_config.alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
        if let Err(error) =
            core.render_output(scene, &frame_view, size, premultiplied_alpha, encoding)
        {
            log::error!("{error:#}");
            return false;
        }

        before_present();
        core.resources.queue.present(frame);
        #[cfg(not(target_family = "wasm"))]
        if core.atlas.take_dropped_textures() {
            core.atlas.schedule_reclaim_poll();
        }
        true
    }
}

impl WgpuRendererCore {
    // Rebuild only on a format or alpha-mode transition. Atlas pages are
    // independent of the target, but cached effects and pipelines are not.
    fn rebuild_pipelines(&mut self, format: wgpu::TextureFormat, alpha: wgpu::CompositeAlphaMode) {
        self.target_format = format;
        self.rendering_params = RenderingParameters::new(&self.adapter, format);
        self.resources.invalidate_intermediate_textures();
        self.custom_compositor = None;
        self.backdrops = None;
        self.surface_frame = None;
        self.shaders = ShaderRenderer::default();
        self.resources.pipelines = Self::create_pipelines(
            &self.resources.device,
            &self.resources.bind_group_layouts,
            format,
            alpha,
            self.rendering_params.path_sample_count,
            self.dual_source_blending,
            self.uses_texture_instance_data,
        );
    }

    fn new(
        context: &WgpuContext,
        atlas: Arc<WgpuAtlas>,
        target_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
        uses_texture_instance_data: bool,
    ) -> Self {
        let device = Arc::clone(&context.device);
        let queue = Arc::clone(&context.queue);
        let rendering_params = RenderingParameters::new(&context.adapter, target_format);
        let dual_source_blending = context.supports_dual_source_blending();
        let bind_group_layouts =
            Self::create_bind_group_layouts(&device, uses_texture_instance_data);
        let pipelines = Self::create_pipelines(
            &device,
            &bind_group_layouts,
            target_format,
            alpha_mode,
            rendering_params.path_sample_count,
            dual_source_blending,
            uses_texture_instance_data,
        );
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform_alignment = device.limits().min_uniform_buffer_offset_alignment as u64;
        let globals_size = std::mem::size_of::<GlobalParams>() as u64;
        let gamma_size = std::mem::size_of::<GammaParams>() as u64;
        let path_globals_offset = globals_size.next_multiple_of(uniform_alignment);
        let gamma_offset = (path_globals_offset + globals_size).next_multiple_of(uniform_alignment);
        let globals_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals_buffer"),
            size: gamma_offset + gamma_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (
            instance_data,
            instance_data_capacity,
            max_instance_data_size,
            instance_data_alignment,
        ) = if uses_texture_instance_data {
            let max_texture_dimension = device.limits().max_texture_dimension_2d;
            let max_instance_data_size = (u64::from(max_texture_dimension).pow(2)
                * INSTANCE_TEXTURE_TEXEL_SIZE)
                .min(MAX_INSTANCE_BUFFER_SIZE);
            let initial_capacity = (2 * 1024 * 1024).min(max_instance_data_size);
            let (instance_data, capacity) =
                Self::create_instance_texture(&device, initial_capacity, max_texture_dimension);
            (
                instance_data,
                capacity,
                max_instance_data_size,
                INSTANCE_TEXTURE_TEXEL_SIZE,
            )
        } else {
            let max_buffer_size = device
                .limits()
                .max_buffer_size
                .min(device.limits().max_storage_buffer_binding_size)
                .min(MAX_INSTANCE_BUFFER_SIZE);
            let initial_capacity = (2 * 1024 * 1024).min(max_buffer_size);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instance_buffer"),
                size: initial_capacity,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            (
                InstanceData::Storage(buffer),
                initial_capacity,
                max_buffer_size,
                device.limits().min_storage_buffer_offset_alignment as u64,
            )
        };
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals_bind_group"),
            layout: &bind_group_layouts.globals,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: 0,
                        size: NonZeroU64::new(globals_size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: gamma_offset,
                        size: NonZeroU64::new(gamma_size),
                    }),
                },
            ],
        });
        let path_globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("path_globals_bind_group"),
            layout: &bind_group_layouts.globals,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: path_globals_offset,
                        size: NonZeroU64::new(globals_size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: gamma_offset,
                        size: NonZeroU64::new(gamma_size),
                    }),
                },
            ],
        });
        let max_texture_size = device.limits().max_texture_dimension_2d;

        Self {
            adapter: context.adapter.clone(),
            encoding: SdrEncoding::Srgb,
            custom_compositor: None,
            shaders: ShaderRenderer::default(),
            backdrops: None,
            surface_frame: None,
            opaque_quad_depth: None,
            resources: WgpuResources {
                device,
                queue,
                pipelines,
                bind_group_layouts,
                atlas_sampler,
                atlas_texture_bind_groups: FxHashMap::default(),
                globals_buffer,
                globals_bind_group,
                path_globals_bind_group,
                instance_data,
                path_intermediate_texture: None,
                path_intermediate_view: None,
                path_msaa_texture: None,
                path_msaa_view: None,
            },
            atlas,
            path_globals_offset,
            gamma_offset,
            instance_data_capacity,
            max_instance_data_size,
            instance_data_alignment,
            uses_texture_instance_data,
            rendering_params,
            is_bgr: false,
            dual_source_blending,
            adapter_info: context.adapter.get_info(),
            target_format,
            max_texture_size,
        }
    }

    fn resources(&self) -> &WgpuResources {
        &self.resources
    }

    fn resources_mut(&mut self) -> &mut WgpuResources {
        &mut self.resources
    }

    /// Path rendering goes through an intermediate texture that must match the frame
    /// target's dimensions, so the textures are keyed by size and rebuilt on mismatch.
    fn ensure_intermediate_textures(&mut self, size: Size<DevicePixels>) {
        let width = size.width.0 as u32;
        let height = size.height.0 as u32;
        if self
            .resources
            .path_intermediate_texture
            .as_ref()
            .is_some_and(|texture| texture.width() == width && texture.height() == height)
        {
            return;
        }

        let format = self.target_format;
        let path_sample_count = self.rendering_params.path_sample_count;
        let resources = &mut self.resources;

        let (texture, view) =
            Self::create_path_intermediate(&resources.device, format, width, height);
        resources.path_intermediate_texture = Some(texture);
        resources.path_intermediate_view = Some(view);

        let (path_msaa_texture, path_msaa_view) = Self::create_msaa_if_needed(
            &resources.device,
            format,
            width,
            height,
            path_sample_count,
        )
        .map(|(texture, view)| (Some(texture), Some(view)))
        .unwrap_or((None, None));
        resources.path_msaa_texture = path_msaa_texture;
        resources.path_msaa_view = path_msaa_view;
    }

    fn prepare_custom_draws(
        &mut self,
        scene: &Scene,
        viewport: Size<DevicePixels>,
    ) -> Result<Vec<crate::custom_draw::PreparedDraw>> {
        use crate::custom_draw::*;
        if scene.custom_draws.is_empty() {
            return Ok(Vec::new());
        }
        let device = self.resources.device.clone();
        let queue = self.resources.queue.clone();
        let mut batch = PreparationBatch::new(device.clone(), &queue);
        let mut compositor = self
            .custom_compositor
            .take()
            .unwrap_or_else(|| CustomCompositor::new(&device, self.target_format));
        // Native coverage subframes must not release the main frame's effect cache.
        let effects = self.backdrops.take();
        let result = (|| {
            compositor.begin_uniforms(&device, scene.custom_draws.len(), self.encoding)?;
            let mut prepared = Vec::with_capacity(scene.custom_draws.len());
            let preparation_frame = gpui::PreparationFrame::default();
            for draw in &scene.custom_draws {
                let prepared_draw = batch.prepare(|context| {
                    let extent = extent(draw)?;
                    anyhow::ensure!(
                        self.encoding != SdrEncoding::Srgb
                            || !matches!(
                                draw.content.image_color_mode(),
                                gpui::ImageColorMode::LinearP3Wide
                                    | gpui::ImageColorMode::LinearRec2020Wide
                            ),
                        "wide image presentation requires an active wide-SDR surface"
                    );
                    let request = gpui::PreparationRequest::new(
                        draw.bounds.size.map(|v| gpui::px(v.0)),
                        extent,
                        1.,
                    )?;
                    let output =
                        draw.content
                            .prepare_in_frame(context, &request, &preparation_frame)?;
                    let (texture, kind) = if output.is::<Background>() {
                        let background = *output.downcast::<Background>().unwrap();
                        let texture = new_texture(&device, extent, self.target_format)?;
                        let bounds = Bounds::new(
                            gpui::point(ScaledPixels(0.), ScaledPixels(0.)),
                            gpui::size(
                                ScaledPixels(extent.width.0 as f32),
                                ScaledPixels(extent.height.0 as f32),
                            ),
                        );
                        let mut native_scene = Scene::default();
                        native_scene.insert_primitive(gpui::Quad {
                            bounds,
                            content_mask: gpui::ContentMask { bounds },
                            background,
                            ..Default::default()
                        });
                        native_scene.finish();
                        self.render_srgb_subframe(
                            &native_scene,
                            &texture.create_view(&Default::default()),
                            extent,
                            false,
                            wgpu::Color::TRANSPARENT,
                        )?;
                        (texture, SourceKind::Native)
                    } else if output.is::<WgpuDisplayP3Output>() {
                        let source = output.downcast::<WgpuDisplayP3Output>().unwrap().0.validate(context, extent)?;
                        anyhow::ensure!(
                            self.encoding != SdrEncoding::Srgb
                                && matches!(source.texture().format(), wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm)
                                && draw.content.image_color_mode() == gpui::ImageColorMode::EncodedSrgb
                                && draw.content.image_linear_adjustments().is_none()
                                && draw.content.image_color_transform() == [[1.,0.,0.,0.],[0.,1.,0.,0.],[0.,0.,1.,0.]],
                            "encoded Display P3 requires an unadjusted 8-bit source and wide SDR surface"
                        );
                        (source.texture().clone(), SourceKind::DisplayP3)
                    } else {
                        let source = output.downcast::<WgpuCustomOutput>()
                            .map_err(|_| anyhow::anyhow!("producer returned a non-wgpu output"))?
                            .validate(context, extent)?;
                        (source.texture().clone(), SourceKind::Custom)
                    };
                    anyhow::ensure!(
                        draw.content.image_color_mode() == gpui::ImageColorMode::EncodedSrgb
                            || texture.format() == wgpu::TextureFormat::Rgba16Float,
                        "linear P3 image metadata requires RGBA16F texture"
                    );
                    let mask = if draw.coverage.is_some() {
                        let key = CoverageKey::new(draw)?;
                        if let Some(mask) = compositor.masks.get(&key) {
                            Some(mask.clone())
                        } else {
                            let mask = new_texture(&device, extent, self.target_format)?;
                            let mask_scene = coverage_scene(draw, extent)?;
                            self.render_srgb_subframe(
                                &mask_scene,
                                &mask.create_view(&Default::default()),
                                extent,
                                false,
                                wgpu::Color::TRANSPARENT,
                            )?;
                            let bytes = extent.width.0 as usize * extent.height.0 as usize * if self.target_format == wgpu::TextureFormat::Rgba16Float { 8 } else { 4 }
                                + key.byte_len();
                            if compositor.mask_bytes + bytes > 64 * 1024 * 1024 {
                                compositor.masks.clear();
                                compositor.mask_bytes = 0;
                            }
                            if bytes <= 64 * 1024 * 1024 {
                                compositor.mask_bytes += bytes;
                                compositor.masks.insert(&key, mask.clone());
                            }
                            Some(mask)
                        }
                    } else {
                        None
                    };
                    Ok(
                        compositor.prepare(
                            &device,
                            draw,
                            &texture,
                            mask.as_ref(),
                            kind,
                            viewport,
                        ),
                    )
                })?;
                prepared.push(prepared_draw);
            }
            batch.submit()?;
            // No uploads from failed preparations; all offsets are distinct.
            compositor.upload_uniforms(&queue);
            Ok(prepared)
        })();
        self.backdrops = effects;
        self.custom_compositor = Some(compositor);
        result
    }

    // Coverage and native background subframes remain sRGB inputs.
    fn render_srgb_subframe(
        &mut self,
        scene: &Scene,
        view: &wgpu::TextureView,
        size: Size<DevicePixels>,
        premultiplied: bool,
        clear: wgpu::Color,
    ) -> Result<wgpu::SubmissionIndex> {
        let wide = std::mem::take(&mut self.encoding);
        let result = self.render_frame(scene, view, size, premultiplied, clear);
        self.encoding = wide;
        result
    }

    fn render_frame(
        &mut self,
        scene: &Scene,
        target_view: &wgpu::TextureView,
        size: Size<DevicePixels>,
        premultiplied_alpha: bool,
        clear_color: wgpu::Color,
    ) -> Result<wgpu::SubmissionIndex> {
        if scene.backdrops.is_empty() && scene.layer_boundaries.is_empty() {
            if let Some(effects) = &mut self.backdrops {
                effects.clear();
            }
        }

        anyhow::ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "invalid render target size: {size:?}"
        );
        anyhow::ensure!(
            size.width.0 as u32 <= self.max_texture_size
                && size.height.0 as u32 <= self.max_texture_size,
            "render target size {size:?} exceeds maximum texture dimension {}",
            self.max_texture_size
        );

        anyhow::ensure!(
            self.encoding != SdrEncoding::Srgb || scene
                .shader_draws
                .iter()
                .all(|d| d.program.output_encoding() == gpui::ShaderOutputEncoding::EncodedSrgb),
            "wide shaders require an active wide-SDR surface"
        );
        let custom_draws = self.prepare_custom_draws(scene, size)?;
        if !scene.shader_draws.is_empty() && self.shaders.premultiplied != premultiplied_alpha {
            self.shaders.pipelines.clear();
            self.shaders.premultiplied = premultiplied_alpha;
        }

        if let Some(program) = scene
            .backdrops
            .first()
            .map(|d| &d.program)
            .or_else(|| scene.layer_boundaries.first().map(|b| &b.capture.program))
        {
            anyhow::ensure!(
                matches!(
                    self.target_format,
                    wgpu::TextureFormat::Bgra8Unorm
                        | wgpu::TextureFormat::Rgba8Unorm
                        | wgpu::TextureFormat::Rgba16Float
                ),
                "unsupported backdrop target"
            );
            anyhow::ensure!(
                target_view
                    .texture()
                    .usage()
                    .contains(wgpu::TextureUsages::COPY_SRC),
                "target does not support backdrop copies"
            );
            if self
                .backdrops
                .as_ref()
                .is_none_or(|b| b.format != self.target_format)
            {
                self.backdrops = Some(crate::backdrop::Backdrops::new(
                    &self.resources.device,
                    self.target_format,
                    program,
                ));
            }
            self.backdrops.as_mut().unwrap().prepare(
                &self.resources.device,
                &self.resources.queue,
                scene,
                size,
                &[
                    clear_color.r.to_bits(),
                    clear_color.g.to_bits(),
                    clear_color.b.to_bits(),
                    clear_color.a.to_bits(),
                    premultiplied_alpha as u64,
                    self.encoding as u64,
                    self.is_bgr as u64,
                    self.rendering_params.gamma_ratios[0].to_bits() as u64,
                    self.rendering_params.gamma_ratios[1].to_bits() as u64,
                    self.rendering_params.gamma_ratios[2].to_bits() as u64,
                    self.rendering_params.gamma_ratios[3].to_bits() as u64,
                    self.rendering_params.grayscale_enhanced_contrast.to_bits() as u64,
                    self.rendering_params.subpixel_enhanced_contrast.to_bits() as u64,
                ],
            )?;
        }

        self.atlas.before_frame();
        self.ensure_intermediate_textures(size);

        let gamma_params = GammaParams {
            gamma_ratios: self.rendering_params.gamma_ratios,
            grayscale_enhanced_contrast: self.rendering_params.grayscale_enhanced_contrast,
            subpixel_enhanced_contrast: self.rendering_params.subpixel_enhanced_contrast,
            is_bgr: self.is_bgr as u32,
            _pad: 0,
        };
        let opaque_quad_batch = self
            .resources
            .pipelines
            .opaque_quads
            .as_ref()
            .and_then(|_| opaque_quad_batch(scene));
        let globals = GlobalParams {
            viewport_size: [size.width.0 as f32, size.height.0 as f32],
            premultiplied_alpha: premultiplied_alpha as u32,
            // Bits 30–31 carry the SDR encoding. The instanced shader ABI
            // reserves the two low bits for native
            // scRGB / Metal glyph flags. Quad indices fit in 25 bits.
            opaque_quad_reverse_index: ((self.encoding as u32) << 30)
                | (opaque_quad_batch
                    .as_ref()
                    .map_or(0, |range| (range.start + range.end - 1) as u32)
                    << 2),
        };
        let path_globals = GlobalParams {
            premultiplied_alpha: 0,
            ..globals
        };
        self.resources.queue.write_buffer(
            &self.resources.globals_buffer,
            0,
            bytemuck::bytes_of(&globals),
        );
        self.resources.queue.write_buffer(
            &self.resources.globals_buffer,
            self.path_globals_offset,
            bytemuck::bytes_of(&path_globals),
        );
        self.resources.queue.write_buffer(
            &self.resources.globals_buffer,
            self.gamma_offset,
            bytemuck::bytes_of(&gamma_params),
        );

        self.record_frame(
            scene,
            target_view,
            clear_color,
            &custom_draws,
            opaque_quad_batch,
        )
        .inspect_err(|_| {
            // Queue writes are staged before encoding; flush them even if the frame fails.
            self.resources.queue.submit(std::iter::empty());
        })
    }

    fn record_frame(
        &mut self,
        scene: &Scene,
        frame_view: &wgpu::TextureView,
        clear_color: wgpu::Color,
        custom_draws: &[crate::custom_draw::PreparedDraw],
        opaque_quad_batch: Option<Range<usize>>,
    ) -> Result<wgpu::SubmissionIndex> {
        if opaque_quad_batch.is_some() {
            let size = frame_view.texture().size();
            if self
                .opaque_quad_depth
                .as_ref()
                .is_none_or(|(old, _)| *old != size)
            {
                let depth = self
                    .resources
                    .device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("opaque_quad_depth"),
                        size,
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: OPAQUE_QUAD_DEPTH_FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    });
                self.opaque_quad_depth = Some((size, depth.create_view(&Default::default())));
            }
        }
        let mut executed_backdrops = Vec::new();
        let mut executed_groups = Vec::new();
        let mut skip_group_end = None;
        let mut instance_offset = 0;
        let instance_bindings = self
            .write_instances(scene, &mut instance_offset)
            .with_context(|| {
                format!(
                    "scene too large: {} paths, {} shadows, {} quads, {} underlines, {} monochrome sprites, {} subpixel sprites, {} polychrome sprites",
                    scene.paths.len(),
                    scene.shadows.len(),
                    scene.quads.len(),
                    scene.underlines.len(),
                    scene.monochrome_sprites.len(),
                    scene.subpixel_sprites.len(),
                    scene.polychrome_sprites.len(),
                )
            })?;
        self.prepare_texture_bind_groups(scene);
        self.shaders.prepare(
            &self.resources.device,
            &self.resources.queue,
            &self.resources.bind_group_layouts.globals,
            &self.resources.bind_group_layouts.texture,
            self.target_format,
            scene,
        )?;

        let mut encoder =
            self.resources()
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("main_encoder"),
                });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: frame_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });

            for batch in scene.batches() {
                if let Some(end) = skip_group_end {
                    if !matches!(&batch,PrimitiveBatch::LayerBoundary(index) if *index==end) {
                        continue;
                    }
                    skip_group_end = None;
                }
                match batch {
                    PrimitiveBatch::LayerBoundary(index) => {
                        drop(pass);
                        let effects = self.backdrops.as_mut().unwrap();
                        let (slot, begin) = effects.groups.boundary(index);
                        if begin {
                            effects.groups.start(slot);
                        }
                        let hit = effects.groups.hit(slot);
                        if begin {
                            executed_groups.push(slot);
                        }
                        if begin || !hit {
                            effects
                                .groups
                                .copy(&mut encoder, &frame_view.texture(), slot, begin);
                        }
                        if !begin {
                            effects.group_filter(&mut encoder, slot);
                        }
                        pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("captured group boundary"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: frame_view,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                                depth_slice: None,
                            })],
                            ..Default::default()
                        });
                        if begin && hit {
                            skip_group_end = Some(effects.groups.end(slot));
                        } else {
                            effects.group_draw(&mut pass, slot, begin);
                        }
                    }

                    PrimitiveBatch::Shaders { program_id, range } => {
                        if scene.shader_draws[range.start].path_mask.is_some() {
                            let paths: Vec<_> = scene.shader_draws[range.clone()]
                                .iter()
                                .map(|draw| draw.path_mask.as_ref().unwrap().as_ref().clone())
                                .collect();
                            drop(pass);
                            let rasterized = self.draw_paths_to_intermediate(
                                &mut encoder,
                                &paths,
                                &mut instance_offset,
                            )?;
                            pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("main after path brush coverage"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: frame_view,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                    depth_slice: None,
                                })],
                                ..Default::default()
                            });
                            if !rasterized {
                                continue;
                            }
                            let texture = self.create_texture_bind_group(
                                "path brush coverage",
                                self.resources.path_intermediate_view.as_ref().unwrap(),
                            );
                            pass.set_bind_group(1, &texture, &[]);
                        }
                        if let Some(tile) = scene.shader_draws[range.start].glyph_mask {
                            let Some(texture) = self
                                .resources
                                .atlas_texture_bind_groups
                                .get(&tile.texture_id)
                            else {
                                continue;
                            };
                            pass.set_bind_group(1, &texture.bind_group, &[]);
                        }
                        pass.set_pipeline(&self.shaders.pipelines[&program_id]);
                        pass.set_bind_group(0, &self.resources.globals_bind_group, &[]);
                        // Bind the slice at zero instance index: WebGL2 has no base-instance draw.
                        let stride = std::mem::size_of::<[[f32; 4]; 11]>() as u64;
                        pass.set_vertex_buffer(
                            0,
                            self.shaders
                                .buffer
                                .as_ref()
                                .unwrap()
                                .slice(range.start as u64 * stride..range.end as u64 * stride),
                        );
                        pass.draw(0..6, 0..range.len() as u32);
                    }
                    PrimitiveBatch::Backdrop(index) => {
                        drop(pass);
                        let backdrops = self.backdrops.as_mut().unwrap();
                        executed_backdrops.push(index);
                        backdrops.filter(&mut encoder, &frame_view.texture(), index);
                        pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("main after backdrop"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: frame_view,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                                depth_slice: None,
                            })],
                            ..Default::default()
                        });
                        backdrops.composite(&mut pass, index);
                    }
                    PrimitiveBatch::Quads(range) if opaque_quad_batch.as_ref() == Some(&range) => {
                        drop(pass);
                        let depth = &self.opaque_quad_depth.as_ref().unwrap().1;
                        {
                            let mut opaque = begin_quad_pass(&mut encoder, frame_view, Some(depth));
                            self.draw_instances(
                                &instance_bindings.quads,
                                self.resources.pipelines.opaque_quads.as_ref().unwrap(),
                                instance_range(range),
                                &mut opaque,
                            );
                        }
                        pass = begin_quad_pass(&mut encoder, frame_view, None);
                    }
                    PrimitiveBatch::Quads(range) => self.draw_instances(
                        &instance_bindings.quads,
                        &self.resources().pipelines.quads,
                        instance_range(range),
                        &mut pass,
                    ),
                    PrimitiveBatch::Shadows(range) => self.draw_instances(
                        &instance_bindings.shadows,
                        &self.resources().pipelines.shadows,
                        instance_range(range),
                        &mut pass,
                    ),
                    PrimitiveBatch::Paths(range) => {
                        let mut paths = &scene.paths[range];
                        while let Some((first, rest)) = paths.split_first() {
                            if self.draw_path_tiles(first, &mut instance_offset, &mut pass)? {
                                paths = rest;
                                continue;
                            }
                            let legacy_count = paths
                                .iter()
                                .skip(1)
                                .position(|path| self.can_draw_path_tiles(path))
                                .map_or(paths.len(), |index| index + 1);
                            let (legacy, rest) = paths.split_at(legacy_count);
                            paths = rest;
                            drop(pass);
                            let rasterized = self.draw_paths_to_intermediate(
                                &mut encoder,
                                legacy,
                                &mut instance_offset,
                            )?;

                            pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                label: Some("main_pass_continued"),
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view: frame_view,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                    depth_slice: None,
                                })],
                                depth_stencil_attachment: None,
                                ..Default::default()
                            });

                            if rasterized {
                                self.draw_paths_from_intermediate(
                                    legacy,
                                    &mut instance_offset,
                                    &mut pass,
                                )?;
                            }
                        }
                    }
                    PrimitiveBatch::Underlines(range) => self.draw_instances(
                        &instance_bindings.underlines,
                        &self.resources().pipelines.underlines,
                        instance_range(range),
                        &mut pass,
                    ),
                    PrimitiveBatch::MonochromeSprites { texture_id, range } => {
                        self.draw_sprites(
                            &instance_bindings.monochrome_sprites,
                            texture_id,
                            &self.resources().pipelines.mono_sprites,
                            instance_range(range),
                            &mut pass,
                        )?;
                    }
                    PrimitiveBatch::SubpixelSprites { texture_id, range } => {
                        let resources = self.resources();
                        self.draw_sprites(
                            &instance_bindings.subpixel_sprites,
                            texture_id,
                            resources
                                .pipelines
                                .subpixel_sprites
                                .as_ref()
                                .unwrap_or(&resources.pipelines.mono_sprites),
                            instance_range(range),
                            &mut pass,
                        )?;
                    }
                    PrimitiveBatch::PolychromeSprites { texture_id, range } => {
                        self.draw_sprites(
                            &instance_bindings.polychrome_sprites,
                            texture_id,
                            &self.resources().pipelines.poly_sprites,
                            instance_range(range),
                            &mut pass,
                        )?;
                    }
                    // Surfaces are macOS-only for video playback and are not
                    // implemented by the WGPU renderer.
                    PrimitiveBatch::Custom(range) => {
                        let compositor = self
                            .custom_compositor
                            .as_ref()
                            .expect("prepared custom draws");
                        pass.set_pipeline(&compositor.pipeline);
                        for draw in &custom_draws[range] {
                            pass.set_bind_group(0, &draw.bind_group, &[draw.uniform_offset]);
                            pass.draw(0..6, 0..1);
                        }
                    }
                    PrimitiveBatch::Surfaces(_surfaces) => {}
                    // Native views are only composited by the Metal renderer;
                    // no other platform attaches one, so scenes never hold any.
                    PrimitiveBatch::NativeViews(_) => {}
                }
            }
        }

        let submission = self
            .resources()
            .queue
            .submit(std::iter::once(encoder.finish()));
        // Retain complete immutable source snapshots through GPU sampling, not
        // merely their texture handles. This also retains canvas budget leases.
        let content = scene
            .custom_draws
            .iter()
            .map(|d| d.content.clone())
            .collect::<Vec<_>>();
        let previews = self.atlas.sampled_preview_pages(scene);
        if !content.is_empty() || !previews.is_empty() {
            self.resources()
                .queue
                .on_submitted_work_done(move || drop((content, previews)));
        }
        if let Some(effects) = &mut self.backdrops {
            effects.groups.commit(&executed_groups);
            effects.cache.commit(&executed_backdrops);
        }
        Ok(submission)
    }

    fn write_instances(
        &mut self,
        scene: &Scene,
        instance_offset: &mut u64,
    ) -> Result<InstanceBindings> {
        Ok(InstanceBindings {
            quads: self.write_instance_binding(
                "quads_bind_group",
                instance_offset,
                &scene.quads,
            )?,
            shadows: self.write_instance_binding(
                "shadows_bind_group",
                instance_offset,
                &scene.shadows,
            )?,
            underlines: self.write_instance_binding(
                "underlines_bind_group",
                instance_offset,
                &scene.underlines,
            )?,
            monochrome_sprites: self.write_instance_binding(
                "monochrome_sprites_bind_group",
                instance_offset,
                &scene.monochrome_sprites,
            )?,
            subpixel_sprites: self.write_instance_binding(
                "subpixel_sprites_bind_group",
                instance_offset,
                &scene.subpixel_sprites,
            )?,
            polychrome_sprites: self.write_instance_binding(
                "polychrome_sprites_bind_group",
                instance_offset,
                &scene.polychrome_sprites,
            )?,
        })
    }

    fn create_texture_bind_group(
        &self,
        label: &str,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let resources = self.resources();
        resources
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &resources.bind_group_layouts.texture,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(texture_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&resources.atlas_sampler),
                    },
                ],
            })
    }

    fn prepare_texture_bind_groups(&mut self, scene: &Scene) {
        let mut texture_ids = SmallVec::<[AtlasTextureId; 8]>::new();
        for batch in scene.batches() {
            let texture_id = match batch {
                PrimitiveBatch::MonochromeSprites { texture_id, .. }
                | PrimitiveBatch::SubpixelSprites { texture_id, .. }
                | PrimitiveBatch::PolychromeSprites { texture_id, .. } => texture_id,
                PrimitiveBatch::Shaders { range, .. } => {
                    let Some(tile) = scene.shader_draws[range.start].glyph_mask else {
                        continue;
                    };
                    tile.texture_id
                }
                _ => continue,
            };
            if !texture_ids.contains(&texture_id) {
                texture_ids.push(texture_id);
            }
        }

        self.resources_mut()
            .atlas_texture_bind_groups
            .retain(|texture_id, _| texture_ids.contains(texture_id));

        for texture_id in texture_ids {
            let Some(texture_info) = self.atlas.get_texture_info(texture_id) else {
                self.resources_mut()
                    .atlas_texture_bind_groups
                    .remove(&texture_id);
                continue;
            };
            let is_current = self
                .resources()
                .atlas_texture_bind_groups
                .get(&texture_id)
                .is_some_and(|cached| cached.texture_generation == texture_info.generation);
            if is_current {
                continue;
            }

            let bind_group =
                self.create_texture_bind_group("atlas_texture_bind_group", &texture_info.view);
            self.resources_mut().atlas_texture_bind_groups.insert(
                texture_id,
                CachedTextureBindGroup {
                    texture_generation: texture_info.generation,
                    bind_group,
                },
            );
        }
    }

    fn path_tile_upload(&self, tiles: &gpui::PathTiles) -> PathTileUpload {
        PathTileUpload::new(
            tiles.tiles().len(),
            tiles.curves().len(),
            self.uses_texture_instance_data,
            self.instance_data_alignment,
        )
    }

    fn can_draw_path_tiles(&self, path: &Path<ScaledPixels>) -> bool {
        path.winding_tiles()
            .is_some_and(|tiles| self.path_tile_upload(tiles).size <= self.max_instance_data_size)
    }

    fn draw_path_tiles(
        &mut self,
        path: &Path<ScaledPixels>,
        instance_offset: &mut u64,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<bool> {
        let Some(tiles) = path.winding_tiles() else {
            return Ok(false);
        };
        let upload = self.path_tile_upload(tiles);
        if upload.size > self.max_instance_data_size {
            return Ok(false);
        }
        let mut base = instance_offset.next_multiple_of(upload.alignment);
        if base + upload.size > self.instance_data_capacity {
            self.grow_instance_data(upload.size)?;
            base = 0;
        }
        *instance_offset = base + upload.size;

        let paint = path.winding_tile_paint().unwrap();
        let resources = self.resources();
        let layout = &resources.bind_group_layouts;
        let first_instance;
        let binding = match &resources.instance_data {
            InstanceData::Storage(buffer) => {
                // With offset bindings each path can use its relative tile indices.
                first_instance = 0;
                let dummy = [0; std::mem::size_of::<gpui::PathCurve>()];
                let data = [
                    unsafe { Self::instance_bytes(tiles.tiles()) },
                    if tiles.curves().is_empty() {
                        &dummy
                    } else {
                        unsafe { Self::instance_bytes(tiles.curves()) }
                    },
                    unsafe { Self::instance_bytes(std::slice::from_ref(&paint)) },
                ];
                let offsets = [base, base + upload.curve_offset, base + upload.paint_offset];
                let entries = [0, 1, 2].map(|index| {
                    resources
                        .queue
                        .write_buffer(buffer, offsets[index], data[index]);
                    wgpu::BindGroupEntry {
                        binding: index as u32,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer,
                            offset: offsets[index],
                            size: NonZeroU64::new(data[index].len() as u64),
                        }),
                    }
                });
                resources
                    .device
                    .create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("path_tiles"),
                        layout: layout.path_tiles.as_ref().unwrap(),
                        entries: &entries,
                    })
            }
            InstanceData::Texture { view, .. } => {
                // The texture binds its whole address space. Rebase each tile
                // to the location of its paint and curves within that texture.
                first_instance = (base / std::mem::size_of::<gpui::PathTile>() as u64) as u32;
                let paint_index = ((base + upload.paint_offset)
                    / std::mem::size_of::<gpui::PathTilePaint>() as u64)
                    as u32;
                let curve_index = ((base + upload.curve_offset)
                    / std::mem::size_of::<gpui::PathCurve>() as u64)
                    as u32;
                let rebased: Vec<_> = tiles
                    .tiles()
                    .iter()
                    .map(|tile| gpui::PathTile {
                        paint: paint_index,
                        curve_start: tile.curve_start + curve_index,
                        ..*tile
                    })
                    .collect();
                Self::write_instance_texture(resources, base, unsafe {
                    Self::instance_bytes(&rebased)
                });
                Self::write_instance_texture(resources, base + upload.curve_offset, unsafe {
                    Self::instance_bytes(tiles.curves())
                });
                Self::write_instance_texture(resources, base + upload.paint_offset, unsafe {
                    Self::instance_bytes(std::slice::from_ref(&paint))
                });
                resources
                    .device
                    .create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("path_tiles_texture"),
                        layout: &layout.instances,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(view),
                        }],
                    })
            }
        };
        pass.set_pipeline(&resources.pipelines.path_tiles);
        pass.set_bind_group(0, &resources.globals_bind_group, &[]);
        pass.set_bind_group(1, &binding, &[]);
        pass.draw(
            0..4,
            first_instance..first_instance + tiles.tiles().len() as u32,
        );
        Ok(true)
    }

    fn draw_instances(
        &self,
        instances: &InstanceBinding,
        pipeline: &wgpu::RenderPipeline,
        range: Range<u32>,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.resources().globals_bind_group, &[]);
        pass.set_bind_group(1, &instances.bind_group, &[]);
        pass.draw(
            0..4,
            instances.first_instance + range.start..instances.first_instance + range.end,
        );
    }

    fn draw_sprites(
        &self,
        sprite_instances: &InstanceBinding,
        texture_id: AtlasTextureId,
        pipeline: &wgpu::RenderPipeline,
        range: Range<u32>,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<()> {
        if range.is_empty() {
            return Ok(());
        }
        let resources = self.resources();
        // The atlas has released this texture; the batch belongs to a stale
        // paint that will be replaced once its view re-renders.
        let Some(texture) = resources.atlas_texture_bind_groups.get(&texture_id) else {
            return Ok(());
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &resources.globals_bind_group, &[]);
        pass.set_bind_group(1, &sprite_instances.bind_group, &[]);
        pass.set_bind_group(2, &texture.bind_group, &[]);
        pass.draw(
            0..4,
            sprite_instances.first_instance + range.start
                ..sprite_instances.first_instance + range.end,
        );
        Ok(())
    }

    unsafe fn instance_bytes<T>(instances: &[T]) -> &[u8] {
        unsafe {
            std::slice::from_raw_parts(
                instances.as_ptr() as *const u8,
                std::mem::size_of_val(instances),
            )
        }
    }

    fn draw_paths_from_intermediate(
        &mut self,
        paths: &[Path<ScaledPixels>],
        instance_offset: &mut u64,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<()> {
        let first_path = &paths[0];
        let sprites: Vec<PathSprite> = if paths.last().map(|p| &p.order) == Some(&first_path.order)
        {
            paths
                .iter()
                .map(|p| PathSprite {
                    bounds: p.clipped_bounds(),
                })
                .collect()
        } else {
            let mut bounds = first_path.clipped_bounds();
            for path in paths.iter().skip(1) {
                bounds = bounds.union(&path.clipped_bounds());
            }
            vec![PathSprite { bounds }]
        };

        let Some(path_intermediate_view) = self.resources().path_intermediate_view.clone() else {
            return Ok(());
        };
        let instances =
            self.write_instance_binding("path_sprites_bind_group", instance_offset, &sprites)?;
        let texture = self.create_texture_bind_group(
            "path_intermediate_texture_bind_group",
            &path_intermediate_view,
        );
        let resources = self.resources();
        pass.set_pipeline(&resources.pipelines.paths);
        pass.set_bind_group(0, &resources.globals_bind_group, &[]);
        pass.set_bind_group(1, &instances.bind_group, &[]);
        pass.set_bind_group(2, &texture, &[]);
        pass.draw(
            0..4,
            instances.first_instance..instances.first_instance + sprites.len() as u32,
        );
        Ok(())
    }

    fn draw_paths_to_intermediate(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        paths: &[Path<ScaledPixels>],
        instance_offset: &mut u64,
    ) -> Result<bool> {
        let mut vertices = Vec::new();
        for path in paths {
            let bounds = path.clipped_bounds();
            vertices.extend(path.vertices.iter().map(|v| PathRasterizationVertex {
                xy_position: v.xy_position,
                st_position: v.st_position,
                color: path.color,
                bounds,
            }));
        }

        if vertices.is_empty() {
            return Ok(false);
        }

        let vertex_binding = self.write_instance_binding(
            "path_rasterization_bind_group",
            instance_offset,
            &vertices,
        )?;

        let resources = self.resources();
        let Some(path_intermediate_view) = resources.path_intermediate_view.as_ref() else {
            return Ok(false);
        };

        let (target_view, resolve_target) = if let Some(ref msaa_view) = resources.path_msaa_view {
            (msaa_view, Some(path_intermediate_view))
        } else {
            (path_intermediate_view, None)
        };

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("path_rasterization_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });

            pass.set_pipeline(&resources.pipelines.path_rasterization);
            pass.set_bind_group(0, &resources.path_globals_bind_group, &[]);
            pass.set_bind_group(1, &vertex_binding.bind_group, &[]);
            // The path rasterization shader loads records by vertex index
            // rather than instance index, so the allocation's base shifts the
            // vertex range here.
            pass.draw(
                vertex_binding.first_instance
                    ..vertex_binding.first_instance + vertices.len() as u32,
                0..1,
            );
        }

        Ok(true)
    }

    fn write_instance_binding<T>(
        &mut self,
        label: &str,
        instance_offset: &mut u64,
        instances: &[T],
    ) -> Result<InstanceBinding> {
        let data = unsafe { Self::instance_bytes(instances) };
        // wgpu rejects zero-sized bindings, so empty primitive arrays still
        // reserve the 16-byte minimum.
        let size = (data.len() as u64).max(16);
        let stride = (std::mem::size_of::<T>() as u64).max(1);
        let (alignment, allocation_size) = if self.uses_texture_instance_data {
            // The texture transport has no binding offset: the shader indexes
            // the instance texture absolutely, so each allocation must start on
            // a whole instance (a stride multiple) and a whole texel, and must
            // end on a texel boundary so the zero padding of its final partial
            // texel cannot overlap the next allocation.
            (
                least_common_multiple(self.instance_data_alignment, stride),
                size.next_multiple_of(INSTANCE_TEXTURE_TEXEL_SIZE),
            )
        } else {
            (self.instance_data_alignment.max(1), size)
        };
        let mut offset = (*instance_offset).next_multiple_of(alignment);
        if offset + allocation_size > self.instance_data_capacity {
            self.grow_instance_data(allocation_size)?;
            offset = 0;
        }
        *instance_offset = offset + allocation_size;

        let first_instance = if self.uses_texture_instance_data {
            u32::try_from(offset / stride).context("instance index exceeds u32 range")?
        } else {
            0
        };

        let resources = self.resources();
        if !data.is_empty() {
            match &resources.instance_data {
                InstanceData::Storage(buffer) => resources.queue.write_buffer(buffer, offset, data),
                InstanceData::Texture { .. } => {
                    Self::write_instance_texture(resources, offset, data)
                }
            }
        }
        let bind_group = resources
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &resources.bind_group_layouts.instances,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: match &resources.instance_data {
                        InstanceData::Storage(buffer) => {
                            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer,
                                offset,
                                size: NonZeroU64::new(size),
                            })
                        }
                        InstanceData::Texture { view, .. } => {
                            wgpu::BindingResource::TextureView(view)
                        }
                    },
                }],
            });
        Ok(InstanceBinding {
            bind_group,
            first_instance,
        })
    }

    fn write_instance_texture(resources: &WgpuResources, offset: u64, data: &[u8]) {
        let InstanceData::Texture {
            texture,
            width,
            height,
            ..
        } = &resources.instance_data
        else {
            return;
        };
        let mut byte_offset = 0usize;
        let mut texel_offset = offset / INSTANCE_TEXTURE_TEXEL_SIZE;
        while byte_offset < data.len() {
            let x = (texel_offset % u64::from(*width)) as u32;
            let y = (texel_offset / u64::from(*width)) as u32;
            if y >= *height {
                // The capacity check in write_instance_binding should make this
                // unreachable. Truncating silently would leave stale bytes in the
                // texture and draw garbage for the remaining instances.
                debug_assert!(
                    false,
                    "instance texture write out of bounds: row {y} >= height {}",
                    *height
                );
                log::error!(
                    "instance texture write out of bounds; dropping {} bytes of instance data",
                    data.len() - byte_offset
                );
                return;
            }
            let available_texels = u64::from(*width - x);
            let remaining_bytes = data.len() - byte_offset;
            let complete_texels = remaining_bytes as u64 / INSTANCE_TEXTURE_TEXEL_SIZE;
            let texels = complete_texels.min(available_texels);
            if texels > 0 {
                let byte_count = (texels * INSTANCE_TEXTURE_TEXEL_SIZE) as usize;
                resources.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x, y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &data[byte_offset..byte_offset + byte_count],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(byte_count as u32),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width: texels as u32,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                );
                byte_offset += byte_count;
                texel_offset += texels;
                continue;
            }

            let mut final_texel = [0; INSTANCE_TEXTURE_TEXEL_SIZE as usize];
            final_texel[..remaining_bytes].copy_from_slice(&data[byte_offset..]);
            resources.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &final_texel,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(INSTANCE_TEXTURE_TEXEL_SIZE as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            break;
        }
    }

    fn grow_instance_data(&mut self, required: u64) -> Result<()> {
        let capacity = (self.instance_data_capacity * 2)
            .max(required.next_power_of_two())
            .min(self.max_instance_data_size);
        anyhow::ensure!(
            capacity >= required,
            "instance data needs {required} bytes, above the maximum of {}",
            self.max_instance_data_size
        );
        anyhow::ensure!(
            capacity > self.instance_data_capacity,
            "frame instance data exceeds the {}-byte maximum",
            self.max_instance_data_size
        );
        log::debug!(
            "instance data grown from {} to {capacity}",
            self.instance_data_capacity
        );
        // Bind groups created earlier in the frame keep the previous buffer or
        // texture alive, so allocations written before the grow remain valid;
        // only subsequent writes land in the new allocation.
        let uses_texture_instance_data = self.uses_texture_instance_data;
        let resources = self.resources_mut();
        if uses_texture_instance_data {
            let max_texture_dimension = resources.device.limits().max_texture_dimension_2d;
            let (instance_data, actual_capacity) =
                Self::create_instance_texture(&resources.device, capacity, max_texture_dimension);
            resources.instance_data = instance_data;
            self.instance_data_capacity = actual_capacity;
        } else {
            resources.instance_data =
                InstanceData::Storage(resources.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("instance_buffer"),
                    size: capacity,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            self.instance_data_capacity = capacity;
        }
        Ok(())
    }
}

impl WgpuRenderer {
    /// Mark the surface as unconfigured so rendering is skipped until a new
    /// surface is provided via [`replace_surface`](Self::replace_surface).
    ///
    /// This does **not** drop the renderer — the device, queue, atlas, and
    /// pipelines stay alive.  Use this when the native window is destroyed
    /// (e.g. Android `TerminateWindow`) but you intend to re-create the
    /// surface later without losing cached atlas textures.
    pub fn unconfigure_surface(&mut self) {
        self.state = match std::mem::replace(&mut self.state, RendererState::Released) {
            RendererState::Ready { core, surface } => {
                drop(surface);
                RendererState::Unconfigured { core }
            }
            state @ (RendererState::Unconfigured { .. } | RendererState::Released) => state,
        };
        // Drop intermediate textures since they reference the old surface size.
        if let Some(core) = self.core_mut() {
            core.resources.invalidate_intermediate_textures();
        }
    }

    /// Replace the wgpu surface with a new one (e.g. after Android destroys
    /// and recreates the native window).  Keeps the device, queue, atlas, and
    /// all pipelines intact so cached `AtlasTextureId`s remain valid.
    ///
    /// The `instance` **must** be the same [`wgpu::Instance`] that was used to
    /// create the adapter and device (i.e. from the [`WgpuContext`]).  Using a
    /// different instance will cause a "Device does not exist" panic because
    /// the wgpu device is bound to its originating instance.
    #[cfg(not(target_family = "wasm"))]
    pub fn replace_surface<W: HasWindowHandle>(
        &mut self,
        window: &W,
        config: WgpuSurfaceConfig,
        instance: &wgpu::Instance,
    ) -> anyhow::Result<()> {
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let surface = create_surface(instance, window_handle.as_raw())?;

        let width = (config.size.width.0 as u32).max(1);
        let height = (config.size.height.0 as u32).max(1);

        let alpha_mode = if config.transparent {
            self.transparent_alpha_mode
        } else {
            self.opaque_alpha_mode
        };

        self.surface_config.width = width;
        self.surface_config.height = height;
        self.surface_config.alpha_mode = alpha_mode;
        if let Some(mode) = config.preferred_present_mode {
            self.surface_config.present_mode = mode;
        }

        let mut core = match std::mem::replace(&mut self.state, RendererState::Released) {
            RendererState::Ready {
                core,
                surface: old_surface,
            } => {
                drop(old_surface);
                core
            }
            RendererState::Unconfigured { core } => core,
            RendererState::Released => {
                anyhow::bail!("Cannot replace the surface: GPU resources have been released")
            }
        };
        surface.configure(&core.resources.device, &self.surface_config);
        core.resources.invalidate_intermediate_textures();
        self.state = RendererState::Ready { surface, core };

        Ok(())
    }

    pub fn destroy(&mut self) {
        // Release surface-bound GPU resources eagerly so the underlying native
        // window can be destroyed before the renderer itself is dropped.
        self.state = RendererState::Released;
    }

    /// Returns true if the GPU device was lost and recovery is needed.
    pub fn device_lost(&self) -> bool {
        self.device_errors.device_lost()
    }

    /// Returns true if a redraw is needed because GPU state was cleared.
    /// Calling this method clears the flag.
    pub fn needs_redraw(&mut self) -> bool {
        std::mem::take(&mut self.needs_redraw)
    }

    /// Recovers from a lost GPU device by recreating the renderer with a new context.
    ///
    /// Call this after detecting `device_lost()` returns true.
    ///
    /// This method coordinates recovery across multiple windows:
    /// - The first window to call this will recreate the shared context
    /// - Subsequent windows will adopt the already-recovered context
    #[cfg(not(target_family = "wasm"))]
    pub fn recover<W>(&mut self, window: &W) -> anyhow::Result<()>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let gpu_context = self.context.as_ref().expect("recover requires gpu_context");

        // Check if another window already recovered the context
        let needs_new_context = gpu_context
            .borrow()
            .as_ref()
            .is_none_or(|ctx| ctx.device_lost());

        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let config = WgpuSurfaceConfig {
            size: gpui::Size {
                width: gpui::DevicePixels(self.surface_config.width as i32),
                height: gpui::DevicePixels(self.surface_config.height as i32),
            },
            transparent: self.surface_config.alpha_mode != wgpu::CompositeAlphaMode::Opaque,
            preferred_present_mode: Some(self.surface_config.present_mode),
        };

        let surface = if needs_new_context {
            log::warn!("GPU device lost, recreating context...");

            // Drop old resources to release Arc<Device>/Arc<Queue> and GPU resources
            self.state = RendererState::Released;
            *gpu_context.borrow_mut() = None;

            // Wait briefly for the GPU driver to stabilize, then try to
            // recreate the context without software renderers. If this fails
            // the caller should request another frame and retry — the real GPU
            // may need more time to come back (e.g. after suspend/resume).
            std::thread::sleep(std::time::Duration::from_millis(350));

            let instance = WgpuContext::instance(Some(Box::new(window.clone())));
            let surface = create_surface(&instance, window_handle.as_raw())?;
            let new_context = WgpuContext::new_rejecting_software(
                instance,
                &surface,
                &config,
                self.compositor_gpu,
            )?;
            *gpu_context.borrow_mut() = Some(new_context);
            surface
        } else {
            let ctx_ref = gpu_context.borrow();
            let instance = &ctx_ref.as_ref().unwrap().instance;
            create_surface(instance, window_handle.as_raw())?
        };

        let gpu_context = Rc::clone(gpu_context);
        let ctx_ref = gpu_context.borrow();
        let context = ctx_ref.as_ref().expect("context should exist");

        self.state = RendererState::Released;
        self.atlas.handle_device_lost(context);

        let is_bgr = self.is_bgr;
        *self = Self::new_internal(
            Some(gpu_context.clone()),
            context,
            surface,
            config,
            needs_new_context,
            self.compositor_gpu,
            self.atlas.clone(),
        )?;
        self.set_subpixel_layout(is_bgr);

        log::info!("GPU recovery complete");
        Ok(())
    }
}

#[cfg(all(not(target_family = "wasm"), feature = "test-support"))]
impl WgpuRenderer {
    /// Replay a negotiated wide scene and return its associated binary16
    /// Display P3 samples before clipping, transfer encoding or presentation.
    pub fn render_to_linear_p3(&mut self, scene: &Scene) -> anyhow::Result<gpui::LinearP3Image> {
        anyhow::ensure!(!self.device_lost(), "cannot capture a lost device");
        let size = self.viewport_size();
        let RendererState::Ready { core, .. } = &mut self.state else {
            anyhow::bail!("cannot capture an unconfigured window");
        };
        let output = if self.display_p3 {
            SdrEncoding::DisplayP3
        } else {
            SdrEncoding::P3Gamma22
        };
        let associated = self.surface_config.alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
        let frame =
            core.capture_linear(scene, size, self.surface_config.format, associated, output)?;
        if let Some(error) = self
            .device_errors
            .observe_error(&mut self.observed_error_generation)
        {
            anyhow::bail!("GPU error during linear capture: {error}");
        }
        Ok(frame)
    }

    /// Replays the window scene into a private RGBA8 target using the window's
    /// device and atlas. Returns a clipped sRGB preview with the surface alpha
    /// convention. Does not acquire or present a surface.
    /// Pass the negotiated wide SDR mode even before the first presentation.
    pub fn render_to_image(
        &mut self,
        scene: &Scene,
        wide: bool,
    ) -> anyhow::Result<image::RgbaImage> {
        anyhow::ensure!(!self.device_lost(), "cannot capture a lost device");
        let RendererState::Ready { core, .. } = &mut self.state else {
            anyhow::bail!("cannot capture an unconfigured window");
        };
        let encoding = if wide {
            SdrEncoding::Preview
        } else {
            SdrEncoding::Srgb
        };
        let (width, height) = (self.surface_config.width, self.surface_config.height);
        anyhow::ensure!(width > 0 && height > 0, "empty window capture");
        anyhow::ensure!(
            matches!(
                self.surface_config.format,
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
            ),
            "readback requires an 8-bit SDR surface"
        );
        let target = core
            .resources
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("window_readback"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.surface_config.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
        let size = Size {
            width: DevicePixels(width as i32),
            height: DevicePixels(height as i32),
        };
        let view = target.create_view(&Default::default());
        let associated = self.surface_config.alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
        core.render_output(scene, &view, size, associated, encoding)?;
        let pixels = core.read_texture(&target)?;
        if let Some(error) = self
            .device_errors
            .observe_error(&mut self.observed_error_generation)
        {
            anyhow::bail!("GPU error during window capture: {error}");
        }
        Ok(pixels)
    }
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
struct HeadlessRenderTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
impl HeadlessRenderTarget {
    fn size(&self) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(self.texture.width() as i32),
            height: DevicePixels(self.texture.height() as i32),
        }
    }
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
pub struct WgpuHeadlessRenderer {
    default_format: wgpu::TextureFormat,
    context: WgpuContext,
    core: WgpuRendererCore,
    render_target: Option<HeadlessRenderTarget>,
    observed_error_generation: u64,
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
impl WgpuHeadlessRenderer {
    pub fn new() -> anyhow::Result<Self> {
        Self::new_with_texture_transport(false)
    }

    fn new_with_texture_transport(texture_transport: bool) -> anyhow::Result<Self> {
        let (context, target_format) = WgpuContext::new_headless()?;
        // The device may be shared with earlier renderers; observe only errors raised from
        // here on, including any while this renderer builds its pipelines.
        let observed_error_generation = context.errors().current_generation();
        let atlas = Arc::new(WgpuAtlas::from_context(&context));
        let core = WgpuRendererCore::new(
            &context,
            atlas,
            target_format,
            wgpu::CompositeAlphaMode::Opaque,
            texture_transport,
        );

        Ok(Self {
            context,
            core,
            default_format: target_format,
            render_target: None,
            observed_error_generation,
        })
    }

    /// Render a wide SDR reference frame without a display. The returned
    /// pixels are associated extended linear P3, before output conversion.
    #[cfg(any(test, feature = "test-support"))]
    pub fn render_scene_to_linear_p3(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<gpui::LinearP3Image> {
        self.check_gpu_errors()?;
        let frame = self.core.capture_linear(
            scene,
            size,
            self.default_format,
            false,
            SdrEncoding::DisplayP3,
        )?;
        self.check_gpu_errors()?;
        Ok(frame)
    }

    fn ensure_render_target(&mut self, size: Size<DevicePixels>) -> anyhow::Result<()> {
        anyhow::ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "invalid headless render target size: {size:?}"
        );
        anyhow::ensure!(
            size.width.0 as u32 <= self.core.max_texture_size
                && size.height.0 as u32 <= self.core.max_texture_size,
            "headless render target size {size:?} exceeds maximum texture dimension {}",
            self.core.max_texture_size
        );
        if self
            .render_target
            .as_ref()
            .is_some_and(|target| target.size() == size)
        {
            return Ok(());
        }

        let texture = self
            .core
            .resources
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("headless_render_target"),
                size: wgpu::Extent3d {
                    width: size.width.0 as u32,
                    height: size.height.0 as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.core.target_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.render_target = Some(HeadlessRenderTarget { texture, view });
        Ok(())
    }

    fn check_gpu_errors(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.context.device_lost(),
            "GPU device was lost during headless rendering"
        );
        if let Some(error) = self
            .context
            .errors()
            .observe_error(&mut self.observed_error_generation)
        {
            anyhow::bail!("GPU error during headless rendering: {error}");
        }
        Ok(())
    }

    /// Bytes in retained subtree textures, excluding driver/in-flight references.
    pub fn layer_texture_bytes(&self) -> u64 {
        self.core
            .backdrops
            .as_ref()
            .map(|effects| effects.groups.texture_bytes())
            .unwrap_or(0)
    }

    /// Number of retained effect textures; excludes driver and in-flight references.
    pub fn effect_texture_count(&self) -> usize {
        self.core
            .backdrops
            .as_ref()
            .map(|effects| effects.texture_count())
            .unwrap_or(0)
    }

    /// Cumulative backdrop filter cache statistics.
    pub fn backdrop_cache_stats(&self) -> gpui::BackdropCacheStats {
        self.core
            .backdrops
            .as_ref()
            .map(|e| e.cache.stats)
            .unwrap_or_default()
    }

    /// Cumulative captured-subtree cache statistics.
    pub fn layer_cache_stats(&self) -> gpui::LayerCacheStats {
        self.core
            .backdrops
            .as_ref()
            .map(|e| e.groups.stats)
            .unwrap_or_default()
    }

    fn render(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.check_gpu_errors()?;
        if self.core.target_format != self.default_format {
            self.core
                .rebuild_pipelines(self.default_format, wgpu::CompositeAlphaMode::Opaque);
            self.core.encoding = SdrEncoding::Srgb;
        }
        self.ensure_render_target(size)?;
        let view = self
            .render_target
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Headless render target was not created"))?
            .view
            .clone();
        self.core
            .render_frame(scene, &view, size, false, wgpu::Color::BLACK)?;
        Ok(())
    }

    /// Copies the current render target back to the CPU. Dimensions come from the
    /// target texture itself, so the copy can never disagree with what was rendered.
    fn read_image(&mut self) -> anyhow::Result<image::RgbaImage> {
        let target = self
            .render_target
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Headless render target was not created"))?;
        let pixels = self.core.read_texture(&target.texture)?;
        self.check_gpu_errors()?;
        Ok(pixels)
    }
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
impl WgpuRendererCore {
    #[cfg(any(test, feature = "test-support"))]
    fn capture_linear(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
        format: wgpu::TextureFormat,
        associated: bool,
        output: SdrEncoding,
    ) -> anyhow::Result<gpui::LinearP3Image> {
        anyhow::ensure!(
            [size.width.0, size.height.0]
                .into_iter()
                .all(|n| n > 0 && n as u32 <= self.max_texture_size),
            "invalid wide capture size"
        );
        self.compose_wide(scene, size, format, associated, output)?;
        let frame = self
            .surface_frame
            .as_ref()
            .context("missing wide composition")?;
        let bytes = self.read_bytes(frame.view.texture(), 8)?;
        let pixels = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|pixel| bytemuck::pod_read_unaligned::<[u16; 4]>(pixel))
            .collect();
        Ok(gpui::LinearP3Image { size, pixels })
    }

    fn read_bytes(&self, texture: &wgpu::Texture, bytes_per_pixel: u32) -> anyhow::Result<Vec<u8>> {
        let width = texture.width();
        let height = texture.height();
        let bytes_per_row = width
            .checked_mul(bytes_per_pixel)
            .ok_or_else(|| anyhow::anyhow!("render target row size overflowed"))?;
        let padded_bytes_per_row = bytes_per_row
            .checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            .ok_or_else(|| anyhow::anyhow!("padded row size overflowed"))?;
        let buffer_size = u64::from(padded_bytes_per_row)
            .checked_mul(u64::from(height))
            .ok_or_else(|| anyhow::anyhow!("readback buffer size overflowed"))?;
        anyhow::ensure!(
            buffer_size <= self.resources.device.limits().max_buffer_size,
            "readback buffer size {buffer_size} exceeds maximum buffer size {}",
            self.resources.device.limits().max_buffer_size
        );
        let readback_buffer = self
            .resources
            .device
            .create_buffer(&wgpu::BufferDescriptor {
                label: Some("headless_readback_buffer"),
                size: buffer_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
        let mut encoder =
            self.resources
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("headless_readback_encoder"),
                });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let submission = self
            .resources
            .queue
            .submit(std::iter::once(encoder.finish()));
        let (sender, receiver) = std::sync::mpsc::channel();
        readback_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                if sender.send(result).is_err() {
                    log::error!("readback receiver was dropped before mapping completed");
                }
            });
        self.resources
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .map_err(|error| anyhow::anyhow!("Failed to wait for rendering: {error}"))?;
        receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .map_err(|error| anyhow::anyhow!("Failed to receive mapping result: {error}"))?
            .map_err(|error| anyhow::anyhow!("Failed to map readback buffer: {error}"))?;

        let mapped_data = readback_buffer.slice(..).get_mapped_range()?;
        let pixel_capacity = usize::try_from(u64::from(bytes_per_row) * u64::from(height))
            .map_err(|_| anyhow::anyhow!("image size exceeds addressable memory"))?;
        let mut pixels = Vec::with_capacity(pixel_capacity);
        for row in mapped_data
            .chunks_exact(padded_bytes_per_row as usize)
            .take(height as usize)
        {
            pixels.extend_from_slice(&row[..bytes_per_row as usize]);
        }
        drop(mapped_data);
        readback_buffer.unmap();

        Ok(pixels)
    }

    fn read_texture(&self, texture: &wgpu::Texture) -> anyhow::Result<image::RgbaImage> {
        let (width, height) = (texture.width(), texture.height());
        let mut pixels = self.read_bytes(texture, 4)?;
        if texture.format() == wgpu::TextureFormat::Bgra8Unorm {
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }

        image::RgbaImage::from_raw(width, height, pixels)
            .ok_or_else(|| anyhow::anyhow!("Failed to create image from pixel data"))
    }
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
impl gpui::PlatformHeadlessRenderer for WgpuHeadlessRenderer {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        self.render(scene, size)?;
        self.read_image()
    }

    fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.render(scene, size)
    }

    fn sprite_atlas(&self) -> Arc<dyn gpui::PlatformAtlas> {
        self.core.atlas.clone()
    }
}

fn opaque_quad_batch(scene: &Scene) -> Option<Range<usize>> {
    // Retained capture groups can redirect or skip draws. Keep their existing
    // pass structure and only optimize batches in the normal target.
    if !scene.layer_boundaries.is_empty() || scene.quads.len() < 8 {
        return None;
    }
    scene
        .batches()
        .filter_map(|batch| match batch {
            PrimitiveBatch::Quads(range) if range.len() >= 8 && range.end <= (1 << 24) => {
                let quads = &scene.quads[range.clone()];
                let opaque = quads.iter().all(|quad| {
                    quad.background
                        .as_solid()
                        .is_some_and(|color| color.is_opaque())
                        && quad.corner_radii == gpui::Corners::default()
                        && quad.border_widths == gpui::Edges::default()
                });
                (opaque
                    && quads
                        .windows(2)
                        .any(|pair| pair[0].bounds.intersects(&pair[1].bounds)))
                .then_some(range)
            }
            _ => None,
        })
        .max_by_key(|range| range.len())
}

fn begin_quad_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    color: &wgpu::TextureView,
    depth: Option<&wgpu::TextureView>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("quad batch"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: depth.map(|view| wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Discard,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    })
}

fn instance_range(range: Range<usize>) -> Range<u32> {
    range.start as u32..range.end as u32
}

#[cfg(not(target_family = "wasm"))]
fn create_surface(
    instance: &wgpu::Instance,
    raw_window_handle: raw_window_handle::RawWindowHandle,
) -> anyhow::Result<wgpu::Surface<'static>> {
    unsafe {
        instance
            .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                // Fall back to the display handle already provided via InstanceDescriptor::display.
                raw_display_handle: None,
                raw_window_handle,
            })
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

struct RenderingParameters {
    path_sample_count: u32,
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
}

impl RenderingParameters {
    fn new(adapter: &wgpu::Adapter, surface_format: wgpu::TextureFormat) -> Self {
        use std::env;

        let format_features = adapter.get_texture_format_features(surface_format);
        let path_sample_count = [4, 2, 1]
            .into_iter()
            .find(|&n| format_features.flags.sample_count_supported(n))
            .unwrap_or(1);

        let gamma = env::var("ZED_FONTS_GAMMA")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.8_f32)
            .clamp(1.0, 2.2);
        let gamma_ratios = get_gamma_correction_ratios(gamma);

        let grayscale_enhanced_contrast = env::var("ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.0_f32)
            .max(0.0);

        let subpixel_enhanced_contrast = env::var("ZED_FONTS_SUBPIXEL_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.5_f32)
            .max(0.0);

        Self {
            path_sample_count,
            gamma_ratios,
            grayscale_enhanced_contrast,
            subpixel_enhanced_contrast,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        BorderStyle, ColorSpace, ContentMask, Corners, Edges, Hsla, MonochromeSprite,
        PolychromeSprite, Quad, Shadow, Size, SubpixelSprite, Underline, linear_color_stop,
        linear_gradient,
    };
    #[cfg(target_os = "linux")]
    use gpui::{DevicePixels, PlatformHeadlessRenderer, Scene};

    #[cfg(target_os = "linux")]
    fn device_size(width: i32, height: i32) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(width),
            height: DevicePixels(height),
        }
    }

    #[cfg(target_os = "linux")]
    fn solid_quad(x: f32, y: f32, width: f32, height: f32, color: Hsla) -> Quad {
        let bounds = Bounds {
            origin: Point {
                x: x.into(),
                y: y.into(),
            },
            size: Size {
                width: width.into(),
                height: height.into(),
            },
        };
        Quad {
            order: 0,
            border_style: BorderStyle::Solid,
            bounds,
            content_mask: ContentMask { bounds },
            background: color.into(),
            border_color: color,
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        }
    }

    /// Channels are compared with a small tolerance so the assertions hold across
    /// drivers without pinning exact rasterizer output.
    #[cfg(target_os = "linux")]
    fn assert_pixel(image: &image::RgbaImage, x: u32, y: u32, expected: [u8; 4]) {
        let actual = image.get_pixel(x, y).0;
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(expected) <= 3),
            "pixel ({x}, {y}) was {actual:?}, expected {expected:?}"
        );
    }

    #[cfg(target_os = "linux")]
    const RED: [u8; 4] = [255, 0, 0, 255];
    #[cfg(target_os = "linux")]
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    #[cfg(target_os = "linux")]
    const BLACK: [u8; 4] = [0, 0, 0, 255];

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn webgl_texture_transport_draws_paths_at_distinct_offsets() -> anyhow::Result<()> {
        use gpui::{
            AppContext, Context, HeadlessAppContext, IntoElement, PathBuilder, Render, Styled as _,
            Window, canvas, fill, point, px, size,
        };

        struct TestPaths;
        impl Render for TestPaths {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                canvas(
                    |_, _, _| (),
                    |bounds, (), window, _| {
                        window.paint_quad(fill(bounds, gpui::black()));
                        for (x, color) in [(3., gpui::red()), (24., gpui::blue())] {
                            let mut path = PathBuilder::fill();
                            path.move_to(point(px(x), px(4.)));
                            path.line_to(point(px(x + 12.), px(4.)));
                            path.line_to(point(px(x + 12.), px(20.)));
                            path.line_to(point(px(x), px(20.)));
                            path.close();
                            window.paint_path(path.build().unwrap(), color);
                        }
                    },
                )
                .size_full()
            }
        }
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(gpui::NoopTextSystem::new()),
            Arc::new(()),
            || {
                Ok(Some(Box::new(
                    WgpuHeadlessRenderer::new_with_texture_transport(true)?,
                )))
            },
        );
        let window = cx.open_window(size(px(48.), px(24.)), |_, cx| cx.new(|_| TestPaths))?;
        cx.simulate_window_scale_factor_change(window.into(), 1.);
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))?;
        let image = cx.capture_screenshot(window.into())?;
        assert_eq!(image.get_pixel(8, 12).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(18, 12).0, [0, 0, 0, 255]);
        assert_eq!(image.get_pixel(30, 12).0, [0, 0, 255, 255]);
        Ok(())
    }

    /// Subpixel text used to need the storage-buffer transport. Adapters without
    /// storage buffers now draw it from the instance texture whenever they support
    /// dual-source blending (zed#67323), through `vs_mono_sprite`.
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn texture_transport_draws_subpixel_sprites() -> anyhow::Result<()> {
        use gpui::{
            AtlasKey, ColorGlyphStyle, DevicePixels, FontId, GlyphId, PlatformAtlas as _,
            PlatformHeadlessRenderer as _, RenderGlyphParams, ScaledPixels, Scene,
            TransformationMatrix, point, px,
        };
        use std::borrow::Cow;

        let scaled = |x: f32, y: f32, width: f32, height: f32| Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(y)),
            size: Size {
                width: ScaledPixels(width),
                height: ScaledPixels(height),
            },
        };
        for texture_transport in [false, true] {
            let mut renderer = WgpuHeadlessRenderer::new_with_texture_transport(texture_transport)?;
            if !renderer.context.supports_dual_source_blending() {
                eprintln!("skipping: adapter lacks dual-source blending");
                return Ok(());
            }
            assert!(renderer.core.dual_source_blending);
            assert!(
                renderer
                    .core
                    .resources()
                    .pipelines
                    .subpixel_sprites
                    .is_some()
            );

            let key = AtlasKey::Glyph(RenderGlyphParams {
                font_id: FontId(0),
                glyph_id: GlyphId(1),
                font_size: px(16.),
                subpixel_variant: Point::default(),
                scale_factor: 1.,
                is_emoji: false,
                subpixel_rendering: true,
                dilation: 0,
                color_glyph: ColorGlyphStyle::default(),
            });
            let tile_size = Size {
                width: DevicePixels(8),
                height: DevicePixels(8),
            };
            let tile = renderer
                .core
                .atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((tile_size, Cow::Owned(vec![255; 8 * 8 * 4]))))
                })?
                .expect("tile");

            // The quad gives the sprite allocation a nonzero first instance on the
            // texture path.
            let background = scaled(0., 0., 24., 16.);
            let mut scene = Scene::default();
            scene.insert_primitive(Quad {
                order: 0,
                border_style: BorderStyle::Solid,
                bounds: background,
                content_mask: ContentMask { bounds: background },
                background: gpui::blue().into(),
                border_color: gpui::blue(),
                corner_radii: Corners::default(),
                border_widths: Edges::default(),
            });
            let sprite = scaled(8., 4., 8., 8.);
            scene.insert_primitive(SubpixelSprite {
                order: 0,
                pad: 0,
                tile,
                bounds: sprite,
                content_mask: ContentMask { bounds: background },
                color: gpui::red(),
                transformation: TransformationMatrix::unit(),
            });
            scene.finish();

            let image = renderer.render_scene_to_image(
                &scene,
                Size {
                    width: DevicePixels(24),
                    height: DevicePixels(16),
                },
            )?;
            let mut observed = renderer.observed_error_generation;
            assert_eq!(renderer.context.errors().observe_error(&mut observed), None);
            for (x, y, expected) in [(12, 8, [255, 0, 0, 255]), (2, 8, [0, 0, 255, 255])] {
                let actual = image.get_pixel(x, y).0;
                assert!(
                    actual.iter().zip(expected).all(|(a, e)| a.abs_diff(e) <= 3),
                    "texture_transport={texture_transport}: pixel ({x}, {y}) was {actual:?}, \
                     expected {expected:?}"
                );
            }
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linear_capture_preserves_near_black_and_switches_back_to_sdr() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        for value in 0..=16u32 {
            scene.insert_primitive(solid_quad(
                value as f32,
                0.,
                1.,
                2.,
                gpui::rgb(value * 0x010101).into(),
            ));
        }
        scene.finish();
        let size = device_size(17, 2);
        let frame = renderer.render_scene_to_linear_p3(&scene, size)?;
        assert_eq!(frame.pixels.len(), 34);
        for (i, pixel) in frame.pixels.iter().enumerate() {
            let code = (i % 17) as f64 / 255.;
            let expected = if code <= 0.04045 {
                code / 12.92
            } else {
                ((code + 0.055) / 1.055).powf(2.4)
            };
            for &bits in &pixel[..3] {
                let actual = if bits == 0 {
                    0.
                } else {
                    (1024 + (bits & 1023)) as f64 * 2f64.powi(i32::from(bits >> 10) - 25)
                };
                assert!(
                    (actual - expected).abs() <= expected * 0.002 + 1e-7,
                    "{i}: {actual} vs {expected}"
                );
            }
            assert_eq!(pixel[3], 0x3c00);
        }
        assert_pixel(
            &renderer.render_scene_to_image(&scene, size)?,
            16,
            1,
            [16, 16, 16, 255],
        );
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wide_frame_blends_before_output_encoding() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let size = device_size(13, 7);
        renderer.ensure_render_target(size)?;
        let target = renderer.render_target.as_ref().unwrap().view.clone();
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 13., 7., gpui::black()));
        scene.insert_primitive(solid_quad(0., 0., 13., 7., gpui::rgba(0xffffff80).into()));
        scene.finish();
        for (encoding, expected) in [(SdrEncoding::DisplayP3, 188), (SdrEncoding::P3Gamma22, 186)] {
            renderer
                .core
                .render_output(&scene, &target, size, false, encoding)?;
            assert_pixel(
                &renderer.read_image()?,
                6,
                3,
                [expected, expected, expected, 255],
            );
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wide_sdr_transparent_quads_use_associated_alpha() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let size = device_size(16, 16);
        renderer.ensure_render_target(size)?;
        let target = renderer.render_target.as_ref().unwrap().view.clone();
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 8., 16., gpui::rgba(0xff000080).into()));
        scene.finish();
        for (encoding, expected) in [
            (SdrEncoding::Preview, [128, 0, 0, 128]),
            (SdrEncoding::P3Gamma22, [117, 27, 20, 128]),
            (SdrEncoding::DisplayP3, [117, 26, 18, 128]),
        ] {
            renderer
                .core
                .render_output(&scene, &target, size, true, encoding)?;
            let image = renderer.read_image()?;
            assert_pixel(&image, 4, 8, expected);
            assert_pixel(&image, 12, 8, [0; 4]);
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn p3_gamma22_preserves_native_red_and_converts_srgb_controls() -> anyhow::Result<()> {
        #[derive(Debug)]
        struct P3Red(bool);
        impl gpui::CustomContent for P3Red {
            fn image_color_mode(&self) -> gpui::ImageColorMode {
                if self.0 {
                    gpui::ImageColorMode::EncodedSrgb
                } else {
                    gpui::ImageColorMode::LinearP3Wide
                }
            }
            fn prepare(
                &self,
                backend: &dyn std::any::Any,
                _: Size<DevicePixels>,
            ) -> Result<Box<dyn std::any::Any>> {
                let context = backend
                    .downcast_ref::<crate::custom_draw::WgpuCustomContext>()
                    .unwrap();
                if self.0 {
                    let data = gpui::ImageTextureData::new(1, 1, vec![vec![255, 0, 0, 255]])?;
                    return Ok(Box::new(crate::custom_draw::WgpuDisplayP3Output(
                        context.create_image_output(&data)?,
                    )));
                }
                let data = gpui::ImageTextureData::new_linear_p3_rgba16f(
                    1,
                    1,
                    // Binary16 (1, 0, 0, 1) in little-endian byte order.
                    vec![vec![0, 60, 0, 0, 0, 0, 0, 60]],
                )?;
                Ok(Box::new(context.create_image_output(&data)?))
            }
        }
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0., 0., 16., 16., gpui::red()));
        for encoded in [true, false] {
            let bounds =
                solid_quad(if encoded { 32. } else { 16. }, 0., 16., 16., gpui::red()).bounds;
            scene.insert_primitive(gpui::CustomDraw {
                order: 0,
                bounds,
                content_mask: ContentMask { bounds },
                corner_radii: Corners::default(),
                opacity: 1.,
                content: Arc::new(P3Red(encoded)),
                coverage: None,
            });
        }
        scene.finish();
        let size = device_size(48, 16);
        assert!(renderer.render_scene_to_image(&scene, size).is_err());
        let target = renderer.render_target.as_ref().unwrap().view.clone();
        for (encoding, expected) in [
            (SdrEncoding::P3Gamma22, [233, 54, 40, 255]),
            (SdrEncoding::DisplayP3, [234, 51, 36, 255]),
            (SdrEncoding::Preview, RED),
        ] {
            renderer
                .core
                .render_output(&scene, &target, size, false, encoding)?;
            let image = renderer.read_image()?;
            assert_pixel(&image, 8, 8, expected);
            assert_pixel(&image, 24, 8, RED);
            assert_pixel(&image, 40, 8, RED);
        }
        let mut baseline = Scene::default();
        baseline.insert_primitive(solid_quad(0., 0., 16., 16., gpui::red()));
        baseline.finish();
        renderer
            .core
            .render_output(&baseline, &target, size, false, SdrEncoding::Srgb)?;
        assert_pixel(&renderer.read_image()?, 8, 8, RED);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_draws_quads_with_distinct_colors() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0.0, 0.0, 32.0, 32.0, gpui::red()));
        scene.insert_primitive(solid_quad(32.0, 0.0, 32.0, 32.0, gpui::blue()));
        scene.finish();

        let image = renderer.render_scene_to_image(&scene, device_size(64, 32))?;
        assert_eq!(image.dimensions(), (64, 32));
        assert_pixel(&image, 8, 16, RED);
        assert_pixel(&image, 24, 16, RED);
        assert_pixel(&image, 40, 16, BLUE);
        assert_pixel(&image, 56, 16, BLUE);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_captures_each_requested_size() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(2.0, 2.0, 4.0, 3.0, gpui::red()));
        scene.finish();

        // 13 px rows are 52 bytes, forcing readback to strip copy-row padding.
        let image = renderer.render_scene_to_image(&scene, device_size(13, 7))?;
        assert_eq!(image.dimensions(), (13, 7));
        assert_pixel(&image, 0, 0, BLACK);
        assert_pixel(&image, 3, 3, RED);
        assert_pixel(&image, 12, 6, BLACK);

        let image = renderer.render_scene_to_image(&scene, device_size(17, 9))?;
        assert_eq!(image.dimensions(), (17, 9));
        assert_pixel(&image, 3, 3, RED);
        assert_pixel(&image, 16, 8, BLACK);

        let image = renderer.render_scene_to_image(&Scene::default(), device_size(13, 7))?;
        assert_eq!(image.dimensions(), (13, 7));
        assert!(image.pixels().all(|pixel| pixel.0 == BLACK));
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_reuses_target_for_same_size() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let target_texture = |renderer: &WgpuHeadlessRenderer| {
            renderer
                .render_target
                .as_ref()
                .map(|target| target.texture.clone())
        };

        renderer.render_scene(&Scene::default(), device_size(16, 16))?;
        let first = target_texture(&renderer);
        assert!(first.is_some());

        renderer.render_scene(&Scene::default(), device_size(16, 16))?;
        assert_eq!(target_texture(&renderer), first);

        renderer.render_scene(&Scene::default(), device_size(16, 17))?;
        assert_ne!(target_texture(&renderer), first);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_rejects_invalid_sizes() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let too_large = renderer.core.max_texture_size as i32 + 1;

        for size in [
            device_size(0, 8),
            device_size(8, 0),
            device_size(-1, 8),
            device_size(too_large, 8),
        ] {
            assert!(
                renderer.render_scene(&Scene::default(), size).is_err(),
                "{size:?} should be rejected"
            );
            assert!(
                renderer
                    .render_scene_to_image(&Scene::default(), size)
                    .is_err(),
                "{size:?} should be rejected"
            );
        }

        // Rejection must leave the renderer usable.
        let image = renderer.render_scene_to_image(&Scene::default(), device_size(4, 4))?;
        assert_eq!(image.dimensions(), (4, 4));
        Ok(())
    }

    #[test]
    fn webgl_shader_is_valid_wgsl_without_storage_buffers() {
        assert!(!WEBGL_SHADERS.contains("var<storage"));
        validate_wgsl(WEBGL_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn storage_buffer_shader_is_valid_wgsl() {
        validate_wgsl(STORAGE_BUFFER_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn subpixel_storage_buffer_shader_is_valid_wgsl() {
        validate_wgsl(
            SUBPIXEL_STORAGE_BUFFER_SHADERS,
            naga::valid::Capabilities::DUAL_SOURCE_BLENDING,
        );
    }

    #[test]
    fn subpixel_webgl_shader_is_valid_wgsl_without_storage_buffers() {
        assert!(!SUBPIXEL_WEBGL_SHADERS.contains("var<storage"));
        validate_wgsl(
            SUBPIXEL_WEBGL_SHADERS,
            naga::valid::Capabilities::DUAL_SOURCE_BLENDING,
        );
    }

    fn validate_wgsl(source: &str, capabilities: naga::valid::Capabilities) {
        let module = naga::front::wgsl::parse_str(source).expect("shader should parse");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), capabilities)
            .validate(&module)
            .expect("shader should validate");
    }

    #[test]
    fn webgl_record_sizes_match_shader_word_strides() {
        assert_eq!(std::mem::size_of::<Quad>(), 40 * 4);
        assert_eq!(std::mem::size_of::<Shadow>(), 28 * 4);
        assert_eq!(std::mem::size_of::<PathRasterizationVertex>(), 26 * 4);
        assert_eq!(std::mem::size_of::<PathSprite>(), 4 * 4);
        assert_eq!(std::mem::size_of::<gpui::PathTile>(), 14 * 4);
        assert_eq!(std::mem::size_of::<gpui::PathCurve>(), 10 * 4);
        assert_eq!(std::mem::size_of::<gpui::PathTilePaint>(), 28 * 4);
        assert_eq!(std::mem::size_of::<Underline>(), 16 * 4);
        assert_eq!(std::mem::size_of::<MonochromeSprite>(), 28 * 4);
        assert_eq!(std::mem::size_of::<SubpixelSprite>(), 28 * 4);
        assert_eq!(std::mem::size_of::<PolychromeSprite>(), 24 * 4);
    }

    #[test]
    fn webgl_quad_layout_matches_fixed_decoder() {
        let quad = Quad {
            order: 41,
            border_style: BorderStyle::Dashed,
            bounds: Bounds {
                origin: Point {
                    x: 1.0.into(),
                    y: 2.0.into(),
                },
                size: Size {
                    width: 3.0.into(),
                    height: 4.0.into(),
                },
            },
            content_mask: ContentMask {
                bounds: Bounds {
                    origin: Point {
                        x: 5.0.into(),
                        y: 6.0.into(),
                    },
                    size: Size {
                        width: 7.0.into(),
                        height: 8.0.into(),
                    },
                },
            },
            background: linear_gradient(
                11.0,
                linear_color_stop(
                    Hsla {
                        h: 12.0,
                        s: 13.0,
                        l: 14.0,
                        a: 15.0,
                    },
                    16.0,
                ),
                linear_color_stop(
                    Hsla {
                        h: 17.0,
                        s: 18.0,
                        l: 19.0,
                        a: 20.0,
                    },
                    21.0,
                ),
            )
            .color_space(ColorSpace::Oklab),
            border_color: Hsla {
                h: 22.0,
                s: 23.0,
                l: 24.0,
                a: 25.0,
            },
            corner_radii: Corners {
                top_left: 26.0.into(),
                top_right: 27.0.into(),
                bottom_right: 28.0.into(),
                bottom_left: 29.0.into(),
            },
            border_widths: Edges {
                top: 30.0.into(),
                right: 31.0.into(),
                bottom: 32.0.into(),
                left: 33.0.into(),
            },
        };

        let bytes = unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&quad)) };
        let words: &[u32] = bytemuck::cast_slice(bytes);
        assert_eq!(
            words,
            &[
                41,
                1,
                1.0_f32.to_bits(),
                2.0_f32.to_bits(),
                3.0_f32.to_bits(),
                4.0_f32.to_bits(),
                5.0_f32.to_bits(),
                6.0_f32.to_bits(),
                7.0_f32.to_bits(),
                8.0_f32.to_bits(),
                1,
                1,
                0,
                0,
                0,
                0,
                11.0_f32.to_bits(),
                12.0_f32.to_bits(),
                13.0_f32.to_bits(),
                14.0_f32.to_bits(),
                15.0_f32.to_bits(),
                16.0_f32.to_bits(),
                17.0_f32.to_bits(),
                18.0_f32.to_bits(),
                19.0_f32.to_bits(),
                20.0_f32.to_bits(),
                21.0_f32.to_bits(),
                0,
                22.0_f32.to_bits(),
                23.0_f32.to_bits(),
                24.0_f32.to_bits(),
                25.0_f32.to_bits(),
                26.0_f32.to_bits(),
                27.0_f32.to_bits(),
                28.0_f32.to_bits(),
                29.0_f32.to_bits(),
                30.0_f32.to_bits(),
                31.0_f32.to_bits(),
                32.0_f32.to_bits(),
                33.0_f32.to_bits(),
            ]
        );
    }
}

#[derive(Default)]
struct ShaderRenderer {
    pipelines: FxHashMap<u64, wgpu::RenderPipeline>,
    buffer: Option<wgpu::Buffer>,
    capacity: u64,
    premultiplied: bool,
}
impl ShaderRenderer {
    fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        globals: &wgpu::BindGroupLayout,
        atlas: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        scene: &Scene,
    ) -> Result<()> {
        // Native-only coverage subpasses must not evict the main scene's pipelines.
        if scene.shader_draws.is_empty() {
            return Ok(());
        }
        self.pipelines
            .retain(|id, _| scene.shader_draws.iter().any(|d| d.program.id() == *id));
        let bytes = scene
            .shader_draws
            .len()
            .checked_mul(176)
            .context("shader instance size overflow")? as u64;
        anyhow::ensure!(
            bytes <= device.limits().max_buffer_size.min(64 * 1024 * 1024),
            "shader instances exceed 64 MiB/device buffer limit"
        );
        if bytes > self.capacity {
            self.capacity = bytes
                .next_power_of_two()
                .min(device.limits().max_buffer_size)
                .min(64 * 1024 * 1024);
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("fragment shader instances"),
                size: self.capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let records: Vec<_> = scene
            .shader_draws
            .iter()
            .map(|d| d.instance_data())
            .collect();
        queue.write_buffer(
            self.buffer.as_ref().unwrap(),
            0,
            bytemuck::cast_slice(&records),
        );
        let attributes: Vec<_> = (0..11)
            .map(|index| wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: index * 16,
                shader_location: index as u32,
            })
            .collect();
        for draw in &scene.shader_draws {
            draw.validate_masks()?;
            self.pipelines.entry(draw.program.id()).or_insert_with(|| {
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("instanced fragment shader"),
                    source: wgpu::ShaderSource::Wgsl(draw.program.wgsl().into()),
                });
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("instanced fragment shader"),
                    bind_group_layouts: &if draw.program.uses_glyph_mask()
                        || draw.program.uses_path_mask()
                    {
                        vec![Some(globals), Some(atlas)]
                    } else {
                        vec![Some(globals)]
                    },
                    immediate_size: 0,
                });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("instanced fragment shader"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some("shader_vertex"),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: 176,
                            step_mode: wgpu::VertexStepMode::Instance,
                            attributes: &attributes,
                        })],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some("shader_fragment"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend: Some(if self.premultiplied {
                                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
                            } else {
                                wgpu::BlendState::ALPHA_BLENDING
                            }),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                })
            });
        }
        Ok(())
    }
}

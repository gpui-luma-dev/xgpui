//! Linux transport: opaque-fd Vulkan memory and timeline semaphores.
//!
//! The engine is a wgpu device of its own (Vulkan). `WgpuSurfaceTarget` creates
//! one exportable image per slot on the engine device and exports its memory as
//! an opaque fd. The compositor imports each slot once per host device and
//! adopts it through `WgpuCustomContext::adopt_texture`.
//!
//! Each frame the engine transitions the slot to shader-read, releases it to
//! `VK_QUEUE_FAMILY_EXTERNAL` and signals a shared timeline semaphore, then
//! presents without waiting. The compositor imports the semaphore once, stages
//! a GPU-side wait with its preparation batch (#197 K1/K3), and acquires the
//! slot from `VK_QUEUE_FAMILY_EXTERNAL` in a raw-only encoder before sampling
//! (issue #198, spike 2). Without `VK_KHR_external_semaphore_fd` on the engine
//! device the engine waits for completion on its own thread instead; without it
//! on the compositor device, preparation waits on the CPU.
use crate::{EngineSurface, SurfaceDesc, SurfaceFormat, SurfaceSlot, Unsupported};
use anyhow::{Context as _, Result, bail, ensure};
use ash::vk;
use gpui_wgpu::custom_draw::WgpuCustomContext;
use gpui_wgpu::wgpu;
use gpui_wgpu::wgpu::hal::api::Vulkan;
use std::any::Any;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(test)]
mod tests;

const HANDLE: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD;

/// Readiness of a presented slot: already complete, or a value on the engine's
/// shared timeline that the compositor waits for on the GPU.
#[derive(Clone)]
pub struct SyncPoint(Readiness);
#[derive(Clone)]
enum Readiness {
    Completed,
    /// The flag caches "reached" so recompositing a finished frame never
    /// queries an engine device that may since have been lost.
    Timeline(Arc<Timeline>, u64, Arc<std::sync::atomic::AtomicBool>),
}
impl std::fmt::Debug for SyncPoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Readiness::Completed => f.write_str("SyncPoint::Completed"),
            Readiness::Timeline(_, value, _) => write!(f, "SyncPoint::Timeline({value})"),
        }
    }
}
impl SyncPoint {
    /// The slot's writes have completed on the engine's GPU queue.
    pub fn completed() -> Self {
        Self(Readiness::Completed)
    }
    /// Whether the compositor waits for this point on the GPU.
    pub fn is_gpu_wait(&self) -> bool {
        matches!(self.0, Readiness::Timeline(..))
    }
    pub(crate) fn reached(&self) -> bool {
        match &self.0 {
            Readiness::Completed => true,
            Readiness::Timeline(timeline, value, seen) => {
                seen.load(Ordering::Acquire)
                    || (timeline.reached(*value) && {
                        seen.store(true, Ordering::Release);
                        true
                    })
            }
        }
    }
    /// Whether a frame with this point can be composited now. Timeline
    /// points come only from `WgpuSurfaceTarget`, which submits the signal
    /// before presenting, so the compositor may wait for them on the GPU,
    /// unless it cannot import the semaphore.
    pub(crate) fn ready(&self) -> bool {
        match &self.0 {
            Readiness::Completed => true,
            Readiness::Timeline(timeline, ..) => {
                (!timeline.no_host_wait.load(Ordering::Acquire)
                    && !timeline.observe_only.load(Ordering::Acquire))
                    || self.reached()
            }
        }
    }
    /// Block up to `timeout` for the point (waiter thread only).
    pub(crate) fn wait_reached(&self, timeout: Duration) -> bool {
        match &self.0 {
            Readiness::Completed => true,
            Readiness::Timeline(timeline, value, _) => {
                self.reached() || (timeline.wait(*value, timeout) && self.reached())
            }
        }
    }
}

/// Bounded CPU wait for the first frame on a compositor that cannot import
/// the engine's semaphore (later frames are never waited for).
const FIRST_FRAME_WAIT: Duration = Duration::from_millis(100);

static ENGINE_LOW_PRIORITY: AtomicBool = AtomicBool::new(false);

const SEMAPHORE_HANDLE: vk::ExternalSemaphoreHandleTypeFlags =
    vk::ExternalSemaphoreHandleTypeFlags::OPAQUE_FD;

unsafe fn timeline_semaphore(raw: &ash::Device, exportable: bool) -> Result<vk::Semaphore> {
    let mut kind = vk::SemaphoreTypeCreateInfo::default()
        .semaphore_type(vk::SemaphoreType::TIMELINE)
        .initial_value(0);
    let mut export = vk::ExportSemaphoreCreateInfo::default().handle_types(SEMAPHORE_HANDLE);
    let mut info = vk::SemaphoreCreateInfo::default().push_next(&mut kind);
    if exportable {
        info = info.push_next(&mut export);
    }
    unsafe { raw.create_semaphore(&info, None) }.context("timeline semaphore creation failed")
}

/// The engine's exportable timeline semaphore and the compositor's import.
/// Holding device clones keeps both Vulkan devices alive until it is dropped.
pub(crate) struct Timeline {
    _engine: wgpu::Device,
    raw: ash::Device,
    semaphore: vk::Semaphore,
    fd: OwnedFd,
    host: Mutex<Option<HostSemaphore>>,
    /// Set once a compositor could not import the semaphore: its frames are
    /// then shown only once observed reached, never waited for.
    no_host_wait: AtomicBool,
    /// Set by `WgpuSurfaceTarget::set_gpu_wait(false)`: frames are only
    /// observed, never waited for.
    observe_only: AtomicBool,
}
struct HostSemaphore {
    key: usize,
    _device: Arc<wgpu::Device>,
    raw: ash::Device,
    semaphore: vk::Semaphore,
}
impl Timeline {
    fn reached(&self, value: u64) -> bool {
        unsafe { self.raw.get_semaphore_counter_value(self.semaphore) }
            .is_ok_and(|current| current >= value)
    }
    /// The compositor's import, or `None` when its device cannot import.
    fn host_semaphore(&self, context: &WgpuCustomContext) -> Result<Option<vk::Semaphore>> {
        let key = context.cache_key();
        let mut host = self.host.lock().unwrap();
        // Also match the device object (held alive here): a recreated
        // compositor queue may reuse the old queue's address (#197 K6).
        if let Some(import) = host
            .as_ref()
            .filter(|import| import.key == key && Arc::ptr_eq(&import._device, &context.device))
        {
            return Ok(Some(import.semaphore));
        }
        let hal_device = unsafe { context.device.as_hal::<Vulkan>() }
            .ok_or_else(|| Unsupported("engine surfaces require the Vulkan compositor".into()))?;
        if !hal_device
            .enabled_device_extensions()
            .contains(&ash::khr::external_semaphore_fd::NAME)
        {
            self.no_host_wait.store(true, Ordering::Release);
            return Ok(None);
        }
        let raw = hal_device.raw_device().clone();
        let instance = hal_device.shared_instance().raw_instance().clone();
        drop(hal_device);
        let semaphore = unsafe { timeline_semaphore(&raw, false)? };
        let fd = self.fd.try_clone()?.into_raw_fd();
        let imported = unsafe {
            ash::khr::external_semaphore_fd::Device::new(&instance, &raw).import_semaphore_fd(
                &vk::ImportSemaphoreFdInfoKHR::default()
                    .semaphore(semaphore)
                    .handle_type(SEMAPHORE_HANDLE)
                    .fd(fd),
            )
        };
        if let Err(error) = imported {
            unsafe {
                // A failed import leaves fd ownership with the caller.
                drop(OwnedFd::from_raw_fd(fd));
                raw.destroy_semaphore(semaphore, None);
            }
            bail!("compositor timeline semaphore import failed: {error:?}");
        }
        if let Some(previous) = host.take() {
            unsafe { previous.raw.destroy_semaphore(previous.semaphore, None) };
        }
        *host = Some(HostSemaphore {
            key,
            _device: context.device.clone(),
            raw,
            semaphore,
        });
        Ok(Some(semaphore))
    }
    /// Block up to `timeout` for `value`; never call on the UI thread
    /// except for the bounded first-frame fallback.
    fn wait(&self, value: u64, timeout: Duration) -> bool {
        let semaphores = [self.semaphore];
        let values = [value];
        unsafe {
            self.raw.wait_semaphores(
                &vk::SemaphoreWaitInfo::default()
                    .semaphores(&semaphores)
                    .values(&values),
                timeout.as_nanos().min(u64::MAX as u128) as u64,
            )
        }
        .is_ok_and(|()| self.reached(value))
    }
}
impl Drop for Timeline {
    fn drop(&mut self) {
        // Frames holding this timeline are released only after the host GPU
        // work that waited on it completed; the engine target waits for its
        // queue before dropping its reference.
        unsafe {
            if let Some(host) = self.host.lock().unwrap().take() {
                host.raw.destroy_semaphore(host.semaphore, None);
            }
            self.raw.destroy_semaphore(self.semaphore, None);
        }
    }
}

fn vk_format(format: SurfaceFormat) -> vk::Format {
    match format {
        SurfaceFormat::Bgra8Srgb => vk::Format::B8G8R8A8_UNORM,
        SurfaceFormat::Rgba16FloatLinearP3 => vk::Format::R16G16B16A16_SFLOAT,
    }
}
fn wgpu_format(format: SurfaceFormat) -> wgpu::TextureFormat {
    match format {
        SurfaceFormat::Bgra8Srgb => wgpu::TextureFormat::Bgra8Unorm,
        SurfaceFormat::Rgba16FloatLinearP3 => wgpu::TextureFormat::Rgba16Float,
    }
}
// Engine and host images must be created identically for opaque-fd import.
fn vk_usage(format: SurfaceFormat) -> vk::ImageUsageFlags {
    let usage = vk::ImageUsageFlags::SAMPLED
        | vk::ImageUsageFlags::COLOR_ATTACHMENT
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::TRANSFER_DST;
    match format {
        SurfaceFormat::Bgra8Srgb => usage,
        SurfaceFormat::Rgba16FloatLinearP3 => usage | vk::ImageUsageFlags::STORAGE,
    }
}
fn wgpu_usage(format: SurfaceFormat) -> wgpu::TextureUsages {
    let usage = wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST;
    match format {
        SurfaceFormat::Bgra8Srgb => usage,
        SurfaceFormat::Rgba16FloatLinearP3 => usage | wgpu::TextureUsages::STORAGE_BINDING,
    }
}
fn hal_usage(format: SurfaceFormat) -> wgpu::TextureUses {
    let usage = wgpu::TextureUses::RESOURCE
        | wgpu::TextureUses::COLOR_TARGET
        | wgpu::TextureUses::COPY_SRC
        | wgpu::TextureUses::COPY_DST;
    match format {
        SurfaceFormat::Bgra8Srgb => usage,
        SurfaceFormat::Rgba16FloatLinearP3 => usage | wgpu::TextureUses::STORAGE_READ_WRITE,
    }
}
fn extent(desc: &SurfaceDesc) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: desc.width,
        height: desc.height,
        depth_or_array_layers: 1,
    }
}
fn hal_desc(desc: &SurfaceDesc) -> wgpu::hal::TextureDescriptor<'static> {
    wgpu::hal::TextureDescriptor {
        label: Some("engine_surface_slot"),
        size: extent(desc),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu_format(desc.format),
        usage: hal_usage(desc.format),
        memory_flags: wgpu::hal::MemoryFlags::empty(),
        view_formats: vec![],
    }
}
fn wgpu_desc(desc: &SurfaceDesc) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some("engine_surface_slot"),
        size: extent(desc),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu_format(desc.format),
        usage: wgpu_usage(desc.format),
        view_formats: &[],
    }
}
fn color_range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
    }
}

unsafe fn create_image(raw: &ash::Device, desc: &SurfaceDesc) -> Result<vk::Image> {
    let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(HANDLE);
    let info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(vk_format(desc.format))
        .extent(vk::Extent3D {
            width: desc.width,
            height: desc.height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(vk_usage(desc.format))
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED)
        .push_next(&mut external);
    unsafe { raw.create_image(&info, None) }.context("external image creation failed")
}

/// One slot's exported memory plus the compositor's import of it.
pub(crate) struct SlotResources {
    fd: OwnedFd,
    allocation_size: u64,
    memory_type: u32,
    host: Mutex<Option<HostImport>>,
}
struct HostImport {
    key: usize,
    device: Arc<wgpu::Device>,
    texture: wgpu::Texture,
    raw: ash::Device,
    family: u32,
    image: vk::Image,
}
impl std::fmt::Debug for SlotResources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlotResources")
            .field("allocation_size", &self.allocation_size)
            .field("memory_type", &self.memory_type)
            .finish_non_exhaustive()
    }
}

impl SlotResources {
    /// Nothing to release here: only D3D12 devices are per-adapter singletons
    /// that a surviving object keeps lost (see the Windows transport).
    pub(crate) fn release_engine(&self) {}

    /// The compositor's texture over this slot, imported once per host queue.
    fn host_import(
        &self,
        context: &WgpuCustomContext,
        desc: &SurfaceDesc,
    ) -> Result<(wgpu::Texture, ash::Device, u32, vk::Image)> {
        let key = context.cache_key();
        let mut host = self.host.lock().unwrap();
        // Also match the device object (held alive here): a recreated
        // compositor queue may reuse the old queue's address (#197 K6).
        if let Some(import) = host
            .as_ref()
            .filter(|import| import.key == key && Arc::ptr_eq(&import.device, &context.device))
        {
            return Ok((
                import.texture.clone(),
                import.raw.clone(),
                import.family,
                import.image,
            ));
        }
        ensure!(
            context
                .device
                .features()
                .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_FD),
            Unsupported(
                "the compositor device lacks VULKAN_EXTERNAL_MEMORY_FD \
                 (gpui-wgpu feature `external-memory`)"
                    .into()
            )
        );
        let hal_device = unsafe { context.device.as_hal::<Vulkan>() }
            .ok_or_else(|| Unsupported("engine surfaces require the Vulkan compositor".into()))?;
        let raw = hal_device.raw_device().clone();
        let family = hal_device.queue_family_index();
        let hal_texture = unsafe {
            let image = create_image(&raw, desc)?;
            let requirements = raw.get_image_memory_requirements(image);
            if requirements.memory_type_bits & (1 << self.memory_type) == 0
                || requirements.size > self.allocation_size
            {
                raw.destroy_image(image, None);
                bail!(Unsupported(
                    "the compositor cannot import the engine's memory (different GPU or driver?)"
                        .into()
                ));
            }
            let fd = self.fd.try_clone()?.into_raw_fd();
            let mut import = vk::ImportMemoryFdInfoKHR::default()
                .handle_type(HANDLE)
                .fd(fd);
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let memory = match raw.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(self.allocation_size)
                    .memory_type_index(self.memory_type)
                    .push_next(&mut import)
                    .push_next(&mut dedicated),
                None,
            ) {
                Ok(memory) => memory,
                Err(error) => {
                    // A failed import leaves fd ownership with the caller.
                    drop(OwnedFd::from_raw_fd(fd));
                    raw.destroy_image(image, None);
                    return Err(Unsupported(format!(
                        "the compositor cannot import the engine's memory \
                         (engine and compositor on different GPUs?): {error:?}"
                    ))
                    .into());
                }
            };
            if let Err(error) = raw.bind_image_memory(image, memory, 0) {
                raw.free_memory(memory, None);
                raw.destroy_image(image, None);
                bail!("compositor image bind failed: {error:?}");
            }
            hal_device.texture_from_raw(
                image,
                &hal_desc(desc),
                None,
                wgpu::hal::vulkan::TextureMemory::Dedicated(memory),
            )
        };
        let image = unsafe { hal_texture.raw_handle() };
        drop(hal_device);
        // The engine releases each frame in SHADER_READ_ONLY_OPTIMAL; the host
        // acquires without a layout change, so wgpu tracks it as RESOURCE.
        let texture = unsafe {
            context.device.create_texture_from_hal::<Vulkan>(
                hal_texture,
                &wgpu_desc(desc),
                wgpu::TextureUses::RESOURCE,
            )
        };
        *host = Some(HostImport {
            key,
            device: context.device.clone(),
            texture: texture.clone(),
            raw: raw.clone(),
            family,
            image,
        });
        Ok((texture, raw, family, image))
    }
}

/// wgpu runs the compositor's completion callbacks (which release retained
/// frames) only when its device is polled or submits again. Poll each
/// compositor device these slots were imported into, without blocking.
pub(crate) fn retire_completed(slots: &[Arc<SlotResources>]) {
    let mut devices: Vec<Arc<wgpu::Device>> = Vec::new();
    for slot in slots {
        let host = slot.host.lock().unwrap();
        if let Some(import) = host.as_ref()
            && !devices
                .iter()
                .any(|device| Arc::ptr_eq(device, &import.device))
        {
            devices.push(import.device.clone());
        }
    }
    for device in devices {
        let _ = device.poll(wgpu::PollType::Poll);
    }
}

pub(crate) fn prepare_frame(
    desc: &SurfaceDesc,
    resources: &SlotResources,
    sync: &SyncPoint,
    _color: gpui::ImageColorMode,
    backend: &dyn Any,
) -> Result<Box<dyn Any>> {
    let context = backend
        .downcast_ref::<WgpuCustomContext>()
        .ok_or_else(|| Unsupported("engine surfaces require the wgpu compositor".into()))?;
    let (texture, raw, family, image) = resources.host_import(context, desc)?;
    if let Readiness::Timeline(timeline, value, _) = &sync.0
        && !sync.reached()
    {
        match timeline.host_semaphore(context)? {
            // SAFETY: imported on the host device from the engine's timeline,
            // kept alive by this frame, and the engine submitted the signal
            // before presenting.
            Some(semaphore) => unsafe { context.wait_vulkan_semaphore(semaphore, *value)? },
            // Learned on the first frame only; later frames from this
            // timeline are selected only once reached (`SyncPoint::ready`).
            None => anyhow::ensure!(
                timeline.wait(*value, FIRST_FRAME_WAIT) && sync.reached(),
                "engine frame not ready and the compositor cannot wait on the GPU"
            ),
        }
    }
    // Raw commands get the producer's own encoder: wgpu forbids mixing raw and
    // wgpu commands in one encoder, and this producer records nothing else.
    context.record(|encoder| unsafe {
        encoder.as_hal_mut::<Vulkan, _, _>(|encoder| -> Result<()> {
            let encoder = encoder.context("missing Vulkan preparation encoder")?;
            let acquire = vk::ImageMemoryBarrier::default()
                .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
                .dst_queue_family_index(family)
                .src_access_mask(vk::AccessFlags::empty())
                .dst_access_mask(vk::AccessFlags::SHADER_READ)
                .image(image)
                .subresource_range(color_range());
            // ALL_COMMANDS in the first scope chains the batch's semaphore
            // wait to this barrier, and its second scope to the composition.
            raw.cmd_pipeline_barrier(
                encoder.raw_handle(),
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[acquire],
            );
            Ok(())
        })
    })?;
    // SAFETY: `texture` belongs to the host device, its contents completed
    // before present, the acquire above makes them visible, and the slot's
    // lease keeps it unmodified while this frame can be sampled.
    Ok(Box::new(unsafe { context.adopt_texture(texture) }?))
}

struct OwnedImage {
    raw: ash::Device,
    image: vk::Image,
    memory: vk::DeviceMemory,
}

impl Drop for OwnedImage {
    fn drop(&mut self) {
        // Vulkan permits null handles, including during partial allocation.
        unsafe {
            self.raw.destroy_image(self.image, None);
            self.raw.free_memory(self.memory, None);
        }
    }
}

/// Raw Vulkan producer for the Linux opaque-fd compositor transport.
/// Acquire a slot from [Self::surface], draw to [Self::image], then call
/// [Self::present_completed] on the producer thread after fence completion.
pub struct VulkanSurfaceTarget {
    surface: EngineSurface,
    images: Vec<OwnedImage>,
}

impl VulkanSurfaceTarget {
    /// Allocate dedicated exportable images on an existing Vulkan device.
    ///
    /// # Safety
    /// The handles must belong to the same live Vulkan 1.1+ instance and GPU
    /// as one another. Use the compositor's physical GPU, enable
    /// VK_KHR_external_memory_fd and support opaque-fd export for this format.
    /// Keep the device alive until this target drops and finish all producer
    /// work before releasing its slots or dropping the target.
    pub unsafe fn new(
        desc: SurfaceDesc,
        instance: &ash::Instance,
        physical: vk::PhysicalDevice,
        raw: &ash::Device,
    ) -> Result<Self> {
        desc.validate()?;
        let exporter = ash::khr::external_memory_fd::Device::new(instance, raw);
        let properties = unsafe { instance.get_physical_device_memory_properties(physical) };
        let mut slots = Vec::new();
        let mut images = Vec::new();
        for _ in 0..desc.slots {
            unsafe {
                let image = create_image(raw, &desc)?;
                let mut owned = OwnedImage {
                    raw: raw.clone(),
                    image,
                    memory: vk::DeviceMemory::null(),
                };
                let requirements = raw.get_image_memory_requirements(image);
                let Some(memory_type) = (0..properties.memory_type_count).find(|&index| {
                    requirements.memory_type_bits & (1 << index) != 0
                        && properties.memory_types[index as usize]
                            .property_flags
                            .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                }) else {
                    bail!("no device-local memory type for engine surface slots");
                };
                let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(HANDLE);
                let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
                let memory = match raw.allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(requirements.size)
                        .memory_type_index(memory_type)
                        .push_next(&mut export)
                        .push_next(&mut dedicated),
                    None,
                ) {
                    Ok(memory) => memory,
                    Err(error) => {
                        bail!("exportable slot memory allocation failed: {error:?}");
                    }
                };
                owned.memory = memory;
                raw.bind_image_memory(image, memory, 0)
                    .context("slot image bind failed")?;
                let fd = exporter
                    .get_memory_fd(
                        &vk::MemoryGetFdInfoKHR::default()
                            .memory(memory)
                            .handle_type(HANDLE),
                    )
                    .context("slot memory fd export failed")?;

                images.push(owned);
                slots.push(Arc::new(SlotResources {
                    fd: OwnedFd::from_raw_fd(fd),
                    allocation_size: requirements.size,
                    memory_type,
                    host: Mutex::new(None),
                }));
            }
        }
        Ok(Self {
            surface: EngineSurface::from_slots(desc, slots)?,
            images,
        })
    }

    /// Shared ring for acquisition and GPUI composition.
    pub fn surface(&self) -> &EngineSurface {
        &self.surface
    }

    /// Borrow the slot image for this write only. Discard previous contents
    /// with UNDEFINED, then overwrite the entire image. Never free the handle.
    pub fn image(&self, slot: &SurfaceSlot) -> Result<vk::Image> {
        ensure!(self.surface.owns(slot), "slot belongs to another surface");
        Ok(self.images[slot.index()].image)
    }

    /// Publish without scheduling any GPU waits.
    ///
    /// # Safety
    /// Transition to SHADER_READ_ONLY_OPTIMAL, then release ownership to
    /// QUEUE_FAMILY_EXTERNAL in that layout. Wait for the submission fence
    /// before calling this method. Do not modify the image until reacquired.
    pub unsafe fn present_completed(&self, slot: SurfaceSlot) -> Result<()> {
        self.surface.present(slot, SyncPoint::completed())
    }
}

/// A wgpu engine (Vulkan) on its own device rendering into surface slots.
///
/// The engine device must enable [`WgpuSurfaceTarget::required_features`] and
/// run on the compositor's GPU. `present` waits for the engine's GPU work on
/// the calling thread, so call it from the engine thread, not the UI thread.
pub struct WgpuSurfaceTarget {
    surface: EngineSurface,
    device: wgpu::Device,
    queue: wgpu::Queue,
    raw: ash::Device,
    family: u32,
    textures: Vec<wgpu::Texture>,
    images: Vec<vk::Image>,
    timeline: Option<Arc<Timeline>>,
    next: u64,
    heavy: Option<crate::heavy::Heavy>,
    heavy_sync: Option<SyncPoint>,
    presenter: crate::presentation::Presenter,
}

impl Drop for WgpuSurfaceTarget {
    fn drop(&mut self) {
        // Let pending signals of the shared timeline complete before it can be
        // destroyed.
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(5)),
        });
    }
}

impl WgpuSurfaceTarget {
    /// Features the engine's wgpu device must enable.
    pub fn required_features() -> wgpu::Features {
        wgpu::Features::VULKAN_EXTERNAL_MEMORY_FD
    }

    /// Create an engine device on `adapter` with [`Self::required_features`]
    /// and wgpu's default limits (2D textures up to 8192 px, storage buffer
    /// bindings up to 128 MiB). Where supported it also enables
    /// `VK_KHR_external_semaphore_fd` for GPU-side handoff and a low-priority
    /// engine queue. Use
    /// [`Self::request_device_with_limits`] for larger images or buffers.
    pub fn request_device(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue)> {
        Self::request_device_with_limits(adapter, wgpu::Limits::default())
    }

    /// Like [`Self::request_device`], with explicit limits. Pass
    /// `adapter.limits()` for everything the GPU offers, or raise only the
    /// limits the engine needs. Fails when a limit exceeds the adapter's.
    pub fn request_device_with_limits(
        adapter: &wgpu::Adapter,
        limits: wgpu::Limits,
    ) -> Result<(wgpu::Device, wgpu::Queue)> {
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("engine"),
            required_features: Self::required_features(),
            required_limits: limits,
            ..Default::default()
        };
        let name = ash::khr::external_semaphore_fd::NAME;
        let mut low_priority = false;
        // Lives until device creation inside `open_with_callback` returns.
        let mut priority = vk::DeviceQueueGlobalPriorityCreateInfoKHR::default()
            .global_priority(vk::QueueGlobalPriorityKHR::LOW);
        let open = unsafe { adapter.as_hal::<Vulkan>() }.and_then(|hal_adapter| {
            let available = unsafe {
                hal_adapter
                    .shared_instance()
                    .raw_instance()
                    .enumerate_device_extension_properties(hal_adapter.raw_physical_device())
            }
            .ok()?;
            let has = |wanted: &std::ffi::CStr| {
                available
                    .iter()
                    .any(|extension| extension.extension_name_as_c_str() == Ok(wanted))
            };
            if !has(name) {
                return None;
            }
            // Engines yield to the compositor: a low-priority queue needs no
            // privileges where the driver supports global priorities.
            let priority_extension = [
                ash::khr::global_priority::NAME,
                ash::ext::global_priority::NAME,
            ]
            .into_iter()
            .find(|extension| has(extension));
            low_priority = priority_extension.is_some();
            let priority = &mut priority;
            let callback: Box<wgpu::hal::vulkan::CreateDeviceCallback<'_>> =
                Box::new(move |args| {
                    if !args.extensions.contains(&name) {
                        args.extensions.push(name);
                    }
                    if let Some(extension) = priority_extension
                        && let Some(queue) = args.queue_create_infos.first_mut()
                    {
                        if !args.extensions.contains(&extension) {
                            args.extensions.push(extension);
                        }
                        *queue = queue.push_next(priority);
                    }
                });
            // SAFETY: the callback only adds extensions the adapter supports
            // and chains a queue priority those extensions define.
            unsafe {
                hal_adapter.open_with_callback(
                    descriptor.required_features,
                    &descriptor.required_limits,
                    &descriptor.memory_hints,
                    Some(callback),
                )
            }
            .ok()
        });
        if let Some(open) = open {
            // SAFETY: `open` came from this adapter with the descriptor's features.
            if let Ok(pair) = unsafe { adapter.create_device_from_hal(open, &descriptor) } {
                ENGINE_LOW_PRIORITY.store(low_priority, std::sync::atomic::Ordering::Relaxed);
                return Ok(pair);
            }
        }
        ENGINE_LOW_PRIORITY.store(false, std::sync::atomic::Ordering::Relaxed);
        Ok(gpui::block_on(adapter.request_device(&descriptor))?)
    }

    /// Whether the last `request_device` created a low-priority engine queue.
    pub fn engine_queue_low_priority() -> bool {
        ENGINE_LOW_PRIORITY.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether the compositor may wait on the GPU for this target's frames
    /// (default). With `false` (observe-only) a frame is shown only once its
    /// GPU work is observed complete, so a slow engine frame never holds up
    /// composition; the last complete frame stays on screen meanwhile.
    /// Costs up to a frame of latency. Applies to frames presented after the
    /// call.
    pub fn set_gpu_wait(&mut self, enabled: bool) {
        self.set_presentation(if enabled {
            crate::Presentation::GpuWait
        } else {
            crate::Presentation::ObserveOnly
        });
    }

    fn apply_gpu_wait(&self, enabled: bool) {
        if let Some(shared) = &self.timeline {
            shared.observe_only.store(!enabled, Ordering::Release);
        }
    }

    /// Whether frames presented now get a GPU-side wait: the mode chosen with
    /// [`Self::set_gpu_wait`] (on by default), and only when [`Self::gpu_sync`]
    /// is available. `false` means observe-only presentation.
    pub fn gpu_wait(&self) -> bool {
        self.timeline
            .as_ref()
            .is_some_and(|shared| !shared.observe_only.load(Ordering::Acquire))
    }

    /// Whether this device can hand frames over with GPU-side synchronization
    /// at all (a shared timeline semaphore), fixed when the target is created.
    /// When `false`, every frame is observe-only whatever
    /// [`Self::set_gpu_wait`] says; [`Self::gpu_wait`] is the mode in use.
    pub fn gpu_sync(&self) -> bool {
        self.timeline.is_some()
    }

    /// How the compositor treats this target's frames; `GpuWait` by default.
    /// `Auto` chooses per frame from [`Self::step_gpu_ms`] and the window's
    /// refresh interval. Without [`Self::gpu_sync`] every frame is
    /// observe-only. Applies to frames presented after the call.
    pub fn set_presentation(&mut self, mode: crate::Presentation) {
        self.presenter.set(mode);
        self.apply_gpu_wait(self.presenter.gpu_wait());
    }

    /// The presentation in effect for the next frame: `GpuWait` or
    /// `ObserveOnly` (`Auto` resolves to one of them).
    pub fn presentation(&self) -> crate::Presentation {
        if self.gpu_wait() {
            crate::Presentation::GpuWait
        } else {
            crate::Presentation::ObserveOnly
        }
    }

    /// Smoothed GPU time per present, from submission to observed
    /// completion, once measured (after a few presents). Measured in every
    /// mode.
    pub fn step_gpu_ms(&self) -> Option<f32> {
        self.presenter.gpu_ms()
    }

    /// Allocate exportable slots on the engine device and create the surface.
    pub fn new(desc: SurfaceDesc, device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self> {
        desc.validate()?;
        ensure!(
            device.features().contains(Self::required_features()),
            Unsupported("the engine device must enable VULKAN_EXTERNAL_MEMORY_FD".into())
        );
        let hal_device = unsafe { device.as_hal::<Vulkan>() }
            .ok_or_else(|| Unsupported("wgpu engine surfaces require the Vulkan backend".into()))?;
        let raw = hal_device.raw_device().clone();
        let family = hal_device.queue_family_index();
        let instance = hal_device.shared_instance().raw_instance().clone();
        let physical = hal_device.raw_physical_device();
        let target = unsafe { VulkanSurfaceTarget::new(desc, &instance, physical, &raw)? };
        // The FD extension can be present for binary semaphores alone.
        // Use the existing CPU wait path unless timelines are exportable.
        let mut kind =
            vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
        let info = vk::PhysicalDeviceExternalSemaphoreInfo::default()
            .handle_type(SEMAPHORE_HANDLE)
            .push_next(&mut kind);
        let mut properties = vk::ExternalSemaphoreProperties::default();
        unsafe {
            instance.get_physical_device_external_semaphore_properties(
                physical,
                &info,
                &mut properties,
            );
        }
        let timeline = if properties
            .external_semaphore_features
            .contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE)
            && hal_device
                .enabled_device_extensions()
                .contains(&ash::khr::external_semaphore_fd::NAME)
        {
            let semaphore = unsafe { timeline_semaphore(&raw, true)? };
            let fd = unsafe {
                ash::khr::external_semaphore_fd::Device::new(&instance, &raw).get_semaphore_fd(
                    &vk::SemaphoreGetFdInfoKHR::default()
                        .semaphore(semaphore)
                        .handle_type(SEMAPHORE_HANDLE),
                )
            };
            match fd {
                Ok(fd) => Some(Arc::new(Timeline {
                    _engine: device.clone(),
                    raw: raw.clone(),
                    semaphore,
                    fd: unsafe { OwnedFd::from_raw_fd(fd) },
                    host: Mutex::new(None),
                    no_host_wait: AtomicBool::new(false),
                    observe_only: AtomicBool::new(false),
                })),
                Err(_) => {
                    unsafe { raw.destroy_semaphore(semaphore, None) };
                    None
                }
            }
        } else {
            None
        };
        let mut hal_textures = Vec::new();
        let mut images = Vec::new();
        for mut owned in target.images {
            let image = owned.image;
            unsafe {
                hal_textures.push(hal_device.texture_from_raw(
                    image,
                    &hal_desc(&desc),
                    None,
                    wgpu::hal::vulkan::TextureMemory::Dedicated(owned.memory),
                ));
            }
            // The HAL texture now owns both handles.
            owned.image = vk::Image::null();
            owned.memory = vk::DeviceMemory::null();
            images.push(image);
        }
        drop(hal_device);
        let textures = hal_textures
            .into_iter()
            .map(|hal| unsafe {
                device.create_texture_from_hal::<Vulkan>(
                    hal,
                    &wgpu_desc(&desc),
                    wgpu::TextureUses::UNINITIALIZED,
                )
            })
            .collect();
        Ok(Self {
            surface: target.surface,
            device: device.clone(),
            queue: queue.clone(),
            raw,
            family,
            textures,
            images,
            timeline,
            next: 0,
            heavy: None,
            heavy_sync: None,
            presenter: crate::presentation::Presenter::new(device),
        })
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        wgpu_format(self.surface.desc().format)
    }

    /// The engine's texture over `slot`.
    pub fn texture(&mut self, slot: &SurfaceSlot) -> Result<wgpu::Texture> {
        Ok(self.textures[slot.index()].clone())
    }

    /// Submit `commands`, release the slot to the compositor, wait for the
    /// engine's GPU work to complete, then publish the slot.
    pub fn present(
        &mut self,
        slot: SurfaceSlot,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
    ) -> Result<()> {
        let gpu_wait = self.presenter.update(self.surface.refresh_interval());
        self.apply_gpu_wait(gpu_wait);
        let submitted = std::time::Instant::now();
        let texture = &self.textures[slot.index()];
        let image = self.images[slot.index()];
        let mut transition = self.device.create_command_encoder(&Default::default());
        transition.transition_resources(
            std::iter::empty(),
            std::iter::once(wgpu::TextureTransition {
                texture,
                selector: None,
                state: wgpu::TextureUses::RESOURCE,
            }),
        );
        let mut release = self.device.create_command_encoder(&Default::default());
        let raw = &self.raw;
        let family = self.family;
        unsafe {
            release.as_hal_mut::<Vulkan, _, _>(|encoder| -> Result<()> {
                let encoder = encoder.context("missing Vulkan engine encoder")?;
                let barrier = vk::ImageMemoryBarrier::default()
                    .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .src_queue_family_index(family)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
                    .src_access_mask(vk::AccessFlags::empty())
                    .dst_access_mask(vk::AccessFlags::empty())
                    .image(image)
                    .subresource_range(color_range());
                raw.cmd_pipeline_barrier(
                    encoder.raw_handle(),
                    vk::PipelineStageFlags::ALL_COMMANDS,
                    vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[barrier],
                );
                Ok(())
            })?;
        }
        let commands = commands
            .into_iter()
            .chain([transition.finish(), release.finish()]);
        if let Some(timeline) = &self.timeline {
            // Signal after this submission; present only once it is submitted.
            self.next += 1;
            unsafe { self.queue.as_hal::<Vulkan>() }
                .context("missing Vulkan engine queue")?
                .add_signal_semaphore(timeline.semaphore, Some(self.next));
            let index = self.queue.submit(commands);
            self.presenter.submitted(index, submitted);
            return self.publish(
                slot,
                SyncPoint(Readiness::Timeline(
                    timeline.clone(),
                    self.next,
                    Arc::new(std::sync::atomic::AtomicBool::new(false)),
                )),
                submitted,
            );
        }
        let index = self.queue.submit(commands);
        self.presenter.submitted(index.clone(), submitted);
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(index),
                timeout: Some(Duration::from_secs(5)),
            })
            .context("engine GPU work did not complete")?;
        self.publish(slot, SyncPoint::completed(), submitted)
    }

    /// Heavy-engine mode (see the `heavy` module): observe-only
    /// presentation, pacing on compositor lag ([`Self::pace`]) and chunk
    /// advice ([`Self::suggested_chunks`]). `None` restores the defaults
    /// (GPU-side wait, no pacing).
    pub fn set_heavy(&mut self, config: Option<crate::HeavyEngine>) {
        self.set_gpu_wait(config.is_none());
        self.heavy = config.map(crate::heavy::Heavy::new);
        self.heavy_sync = None;
    }

    /// Heavy-engine state, when enabled.
    pub fn heavy(&self) -> Option<crate::HeavyStatus> {
        self.heavy.as_ref().map(|heavy| heavy.status())
    }

    /// In heavy-engine mode, how long to wait before rendering the next
    /// frame (backs off while the compositor lags); zero otherwise. Also
    /// measures the previous frame's GPU time for [`Self::suggested_chunks`].
    pub fn pace(&mut self) -> std::time::Duration {
        let Some(heavy) = &mut self.heavy else {
            return std::time::Duration::ZERO;
        };
        if let Some(sync) = &self.heavy_sync {
            let reached = sync.reached();
            heavy.observe(reached);
            if reached {
                self.heavy_sync = None;
            }
        }
        heavy.pace(&self.surface.stats())
    }

    /// In heavy-engine mode, how many separate submissions to split a
    /// frame's work into so each stays near the chunk budget; 1 otherwise.
    /// Submit all but the last chunk with the engine's queue, the last with
    /// [`Self::present`].
    pub fn suggested_chunks(&self) -> u32 {
        self.heavy
            .as_ref()
            .map_or(1, |heavy| heavy.suggested_chunks())
    }

    fn publish(
        &mut self,
        slot: SurfaceSlot,
        sync: SyncPoint,
        submitted: std::time::Instant,
    ) -> Result<()> {
        if let Some(heavy) = &mut self.heavy {
            heavy.on_present(submitted);
            if self.heavy_sync.is_none() {
                self.heavy_sync = Some(sync.clone());
            }
        }
        self.surface.present(slot, sync)
    }

    pub fn surface(&self) -> &EngineSurface {
        &self.surface
    }
}

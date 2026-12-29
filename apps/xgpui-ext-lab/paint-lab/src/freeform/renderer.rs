//! Independent SDR wgpu pass into a retained, three-slot interop surface.
use anyhow::{Context as _, Result, ensure};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use xgpui_gpu_interop::{
    AcquireError, EngineSurface, SurfaceDesc, SurfaceFormat, WgpuSurfaceTarget, wgpu,
};
use xgpui_shader::{TransformedBrushPoint, brush::MAX_FREEFORM_POINTS};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable, PartialEq)]
struct Field {
    size: [f32; 2],
    count: u32,
    exponential: u32,
    points: [[f32; 8]; MAX_FREEFORM_POINTS],
}

impl Field {
    fn new(points: &[TransformedBrushPoint], size: [u32; 2], exponential: bool) -> Self {
        let mut field = Self {
            size: size.map(|v| v as f32),
            count: points.len() as u32,
            exponential: exponential.into(),
            points: [[0.; 8]; MAX_FREEFORM_POINTS],
        };
        for (out, p) in field.points.iter_mut().zip(points) {
            let [x, y] = p.point.position;
            let [r, g, b, _] = p.point.color;
            let (sin, cos) = p.angle_degrees.to_radians().sin_cos();
            *out = [x, y, cos, sin, r, g, b, p.stretch];
        }
        field
    }
}

pub(super) struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    bind: wgpu::BindGroup,
    target: Option<WgpuSurfaceTarget>,
    lost: Arc<AtomicBool>,
    previous: Option<Field>,
    cpu_us: f32,
}

pub(super) struct Preview {
    pub surface: EngineSurface,
    pub diagnostics: String,
    pub retry: bool,
    pub submitted: bool,
}

impl Renderer {
    fn adapter() -> Result<wgpu::Adapter> {
        #[cfg(target_os = "linux")]
        let backend = wgpu::Backends::VULKAN;
        #[cfg(target_os = "macos")]
        let backend = wgpu::Backends::METAL;
        #[cfg(target_os = "windows")]
        let backend = wgpu::Backends::DX12;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: backend,
            flags: Default::default(),
            backend_options: Default::default(),
            memory_budget_thresholds: Default::default(),
            display: None,
        });
        gpui::block_on(instance.request_adapter(&Default::default()))
            .context("No wgpu adapter for Freeform")
    }

    pub fn new() -> Result<Self> {
        let adapter = Self::adapter()?;
        #[cfg(target_os = "linux")]
        let (device, queue) = WgpuSurfaceTarget::request_device(&adapter)?;
        #[cfg(not(target_os = "linux"))]
        let (device, queue) = gpui::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: WgpuSurfaceTarget::required_features(),
            ..Default::default()
        }))?;
        Self::from_device(device, queue)
    }

    fn from_device(device: wgpu::Device, queue: wgpu::Queue) -> Result<Self> {
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |_, _| flag.store(true, Ordering::Release));
        let errors = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Freeform SDR"),
            source: wgpu::ShaderSource::Wgsl(include_str!("field.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Freeform SDR"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::TextureFormat::Bgra8Unorm.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        if let Some(error) = gpui::block_on(errors.pop()) {
            anyhow::bail!("{error}");
        }
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Freeform field"),
            size: size_of::<Field>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });
        Ok(Self {
            device,
            queue,
            pipeline,
            uniforms,
            bind,
            target: None,
            lost,
            previous: None,
            cpu_us: 0.,
        })
    }

    fn encode(&self, field: &Field, texture: &wgpu::Texture) -> wgpu::CommandBuffer {
        self.queue
            .write_buffer(&self.uniforms, 0, bytemuck::bytes_of(field));
        let view = texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.finish()
    }

    pub fn render(
        &mut self,
        points: &[TransformedBrushPoint],
        size: [u32; 2],
        exponential: bool,
    ) -> Result<Preview> {
        ensure!(!self.lost.load(Ordering::Acquire), "wgpu device lost");
        let desc = SurfaceDesc {
            width: size[0],
            height: size[1],
            slots: 3,
            format: SurfaceFormat::Bgra8Srgb,
        };
        desc.validate()?;
        if self
            .target
            .as_ref()
            .is_none_or(|t| t.surface().desc() != desc)
        {
            self.target = Some(WgpuSurfaceTarget::new(desc, &self.device, &self.queue)?);
            self.previous = None;
        }
        let target = self.target.as_mut().unwrap();
        let surface = target.surface().clone();
        if let Some(error) = surface.unsupported() {
            anyhow::bail!("{error}");
        }
        let start = Instant::now();
        let field = Field::new(points, size, exponential);
        let mut retry = false;
        let changed = self.previous.as_ref() != Some(&field);
        if changed {
            match surface.acquire() {
                Ok(slot) => {
                    let texture = target.texture(&slot)?;
                    let command = self.encode(&field, &texture);
                    self.target.as_mut().unwrap().present(slot, [command])?;
                    self.previous = Some(field);
                    self.cpu_us = start.elapsed().as_secs_f32() * 1e6;
                }
                Err(AcquireError::WouldBlock) => retry = true,
                Err(e) => return Err(e.into()),
            }
        }
        let stats = surface.stats();
        let target = self.target.as_ref().unwrap();
        let completion = target
            .step_gpu_ms()
            .map_or_else(|| "—".into(), |ms| format!("{ms:.2}"));
        let diagnostics = format!(
            "CPU submit {:.1} µs  ·  Completion {completion} ms  ·  {} shown  ·  {} skipped  ·  {} busy",
            self.cpu_us, stats.composited, stats.unshown, stats.would_block
        );
        Ok(Preview {
            surface,
            diagnostics,
            submitted: changed && !retry,
            retry: retry || stats.waiting > 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::FreeformLab;
    use super::*;

    #[test]
    #[ignore = "requires a hardware adapter supporting native surface interop"]
    fn freeform_shared_surface_reuses_paused_frames() {
        let mut renderer = Renderer::new().unwrap();
        let mut lab = FreeformLab::example(16);
        for extent in [[480, 300], [800, 500]] {
            for exponential in [true, false] {
                lab.advance(0.05);
                let first = renderer.render(&lab.points, extent, exponential).unwrap();
                assert!(first.submitted);
                let count = first.surface.stats().presents;
                assert!(count > 0);
                let repeat = renderer.render(&lab.points, extent, exponential).unwrap();
                assert!(!repeat.submitted);
                assert_eq!(repeat.surface.stats().presents, count);
            }
        }
    }

    #[test]
    fn freeform_wgpu_pixels_follow_both_falloffs() {
        // CPU adapters in CI can render the field without exporting a native texture.
        let adapter = Renderer::adapter().unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let renderer = Renderer::from_device(device, queue).unwrap();
        let texture = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 64,
                height: 32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let buffer = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256 * 32,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        for count in [3, 4, 16] {
            let mut lab = FreeformLab::example(count);
            lab.all = true;
            lab.advance(0.37);
            for exponential in [false, true] {
                let field = Field::new(&lab.points, [64, 32], exponential);
                let draw = renderer.encode(&field, &texture);
                let mut copy = renderer.device.create_command_encoder(&Default::default());
                copy.copy_texture_to_buffer(
                    texture.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            bytes_per_row: Some(256),
                            ..Default::default()
                        },
                    },
                    texture.size(),
                );
                let index = renderer.queue.submit([draw, copy.finish()]);
                let (tx, rx) = std::sync::mpsc::channel();
                buffer
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
                let timeout = std::time::Duration::from_secs(15);
                renderer
                    .device
                    .poll(wgpu::PollType::Wait {
                        submission_index: Some(index),
                        timeout: Some(timeout),
                    })
                    .unwrap();
                rx.recv_timeout(timeout).unwrap().unwrap();
                let pixels = buffer.slice(..).get_mapped_range().unwrap();
                for (i, bgra) in pixels.as_chunks::<4>().0.iter().enumerate() {
                    let mut sum = [0.; 3];
                    let mut total = 0.;
                    for p in &lab.points {
                        let dx = ((i % 64) as f64 + 0.5) / 64. - f64::from(p.point.position[0]);
                        let dy = ((i / 64) as f64 + 0.5) / 32. - f64::from(p.point.position[1]);
                        let theta = dy.atan2(dx) - f64::from(p.angle_degrees).to_radians();
                        let s = f64::from(p.stretch);
                        let d = (dx * dx + dy * dy)
                            * (theta.cos().powi(2) / s + theta.sin().powi(2) * s);
                        let w = if exponential {
                            (-5. * d).exp()
                        } else {
                            d.recip()
                        };
                        total += w;
                        for (v, c) in sum.iter_mut().zip(p.point.color) {
                            *v += w * f64::from(c);
                        }
                    }
                    for (actual, weighted) in bgra[..3].iter().rev().zip(sum) {
                        assert!(
                            (f64::from(*actual) - 255. * weighted / total).abs() < 1.1,
                            "pixel {i} count {count} exponential {exponential}"
                        );
                    }
                    assert_eq!(bgra[3], 255);
                }
                drop(pixels);
                buffer.unmap();
            }
        }
    }
}

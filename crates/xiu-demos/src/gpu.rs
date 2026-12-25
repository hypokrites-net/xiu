//! What both schemes draw with on the GPU: their parts made inside wgpu error scopes and dropped if
//! the GPU refuses them ([`OnGpu`]), vertex buffers that grow ([`Growing`]), a uniform buffer with
//! its bind group ([`uniform`]), and a pipeline blending premultiplied colour ([`pipeline`]). Each
//! scheme makes only its own parts: nothing of the other's is made, written or drawn.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use xiu_scheme::Gpu;

/// An error scope's answer, still to come (WebGPU answers later; wgpu-core at once).
pub(crate) type Check = Pin<Box<dyn Future<Output = Option<wgpu::Error>>>>;

/// A scheme's parts on the GPU, once made, and what the GPU has still to say of them.
pub(crate) struct OnGpu<P> {
    /// The scheme's name, for the log.
    name: &'static str,
    parts: Option<P>,
    /// What the GPU said of the pipelines, if it has not said yet.
    pub(crate) checks: Vec<Check>,
}

impl<P> OnGpu<P> {
    /// Nothing made yet.
    pub(crate) fn new(name: &'static str) -> Self {
        OnGpu {
            name,
            parts: None,
            checks: Vec::new(),
        }
    }

    /// Makes the parts with `make`: what goes wrong making them (a shader this driver will not
    /// take) is caught in error scopes, not left to the device's handler, which would end Xiu.
    pub(crate) fn make(&mut self, gpu: &Gpu<'_>, make: impl FnOnce(&Gpu<'_>) -> P) {
        let internal = gpu.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let parts = make(gpu);
        self.checks = vec![Box::pin(validation.pop()), Box::pin(internal.pop())];
        self.parts = Some(parts);
        self.check();
    }

    /// Asks the GPU's pending answers once (at each frame until all have come): a failure drops
    /// the parts, so the scheme draws nothing rather than something broken.
    pub(crate) fn check(&mut self) {
        if self.checks.is_empty() {
            return;
        }
        let mut cx = Context::from_waker(Waker::noop());
        let mut failed = None;
        self.checks
            .retain_mut(|check| match check.as_mut().poll(&mut cx) {
                Poll::Ready(Some(error)) => {
                    failed = Some(error);
                    false
                }
                Poll::Ready(None) => false,
                Poll::Pending => true,
            });
        if let Some(error) = failed {
            log::error!(
                "the {} scheme could not be made on this GPU, so it draws nothing: {error}",
                self.name
            );
            self.parts = None;
            self.checks.clear();
        }
    }

    pub(crate) fn get(&self) -> Option<&P> {
        self.parts.as_ref()
    }

    pub(crate) fn get_mut(&mut self) -> Option<&mut P> {
        self.parts.as_mut()
    }

    /// Whether the parts were made and nothing failed there.
    pub(crate) fn ready(&self) -> bool {
        self.parts.is_some()
    }
}

/// A vertex buffer that grows (to the next power of two) when what it holds outgrows it.
pub(crate) struct Growing {
    label: &'static str,
    pub(crate) buffer: wgpu::Buffer,
}

impl Growing {
    pub(crate) fn new(device: &wgpu::Device, label: &'static str, bytes: u64) -> Growing {
        Growing {
            label,
            buffer: Growing::make(device, label, bytes),
        }
    }

    fn make(device: &wgpu::Device, label: &'static str, bytes: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes.max(256).next_power_of_two(),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub(crate) fn write(&mut self, gpu: &Gpu<'_>, floats: &[f32]) {
        if floats.is_empty() {
            return;
        }
        let bytes = as_bytes(floats);
        if bytes.len() as u64 > self.buffer.size() {
            self.buffer = Growing::make(gpu.device, self.label, bytes.len() as u64);
        }
        gpu.queue.write_buffer(&self.buffer, 0, &bytes);
    }
}

pub(crate) fn as_bytes(floats: &[f32]) -> Vec<u8> {
    floats.iter().flat_map(|f| f.to_le_bytes()).collect()
}

/// A uniform buffer of `floats` floats with its bind group (binding 0, seen by both stages).
pub(crate) fn uniform(
    device: &wgpu::Device,
    label: &'static str,
    floats: usize,
) -> (wgpu::Buffer, wgpu::BindGroupLayout, wgpu::BindGroup) {
    let size = (floats * 4) as u64;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(size),
            },
            count: None,
        }],
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: &layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    });
    (buffer, layout, group)
}

/// A pipeline drawing premultiplied colour over what is there, with one bind group.
pub(crate) fn pipeline(
    gpu: &Gpu<'_>,
    label: &'static str,
    source: &'static str,
    group: &wgpu::BindGroupLayout,
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
) -> wgpu::RenderPipeline {
    let module = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
    let layout = gpu
        .device
        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(group)],
            immediate_size: 0,
        });
    gpu.device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers,
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: gpu.format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
}

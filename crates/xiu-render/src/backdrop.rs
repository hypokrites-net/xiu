//! Xiu's own shapes in window space above the console and page: triangles built on the CPU in clip
//! space, each vertex with its colour, drawn by a pipeline of its own, blended over what the scheme
//! drew. One buffer written and one draw: the overlay's circle ([`crate::toggle`]).

use wgpu::util::DeviceExt;

/// A vertex: its place in clip space and its colour (RGBA, not premultiplied).
pub const VERTEX_FLOATS: usize = 6;
const VERTEX_BYTES: u64 = (VERTEX_FLOATS * 4) as u64;

const SHADER: &str = "
struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) colour: vec4<f32>,
};

@vertex
fn vs(@location(0) position: vec2<f32>, @location(1) colour: vec4<f32>) -> Out {
    var out: Out;
    out.position = vec4<f32>(position, 0.0, 1.0);
    out.colour = colour;
    return out;
}

@fragment
fn fs(input: Out) -> @location(0) vec4<f32> {
    return input.colour;
}
";

/// The pipeline and its vertex buffer, made for one texture format.
pub struct Backdrop {
    pipeline: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    srgb: bool,
    vertices: u32,
}

/// What is there keeps as much of its colour as a vertex's colour says, and takes the vertex's
/// alpha in place of its own: a see-through ground under a picture that left its alpha open.
pub const VEIL: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::Src,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::REPLACE,
};

impl Backdrop {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        Self::with_blend(device, format, wgpu::BlendState::ALPHA_BLENDING)
    }

    /// As [`Backdrop::new`], laid on what is there by `blend`.
    pub fn with_blend(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        blend: wgpu::BlendState,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("liminal-xiu backdrop"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("liminal-xiu backdrop"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("liminal-xiu backdrop"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: VERTEX_BYTES,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let buffer = Self::buffer(device, &[0.0; VERTEX_FLOATS * 6 * 96]);
        Backdrop {
            pipeline,
            buffer,
            srgb: format.is_srgb(),
            vertices: 0,
        }
    }

    fn buffer(device: &wgpu::Device, contents: &[f32]) -> wgpu::Buffer {
        let bytes: Vec<u8> = contents.iter().flat_map(|f| f.to_le_bytes()).collect();
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("liminal-xiu backdrop"),
            contents: &bytes,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        })
    }

    /// Whether the target is sRGB (its colours are then given in linear light).
    pub fn srgb(&self) -> bool {
        self.srgb
    }

    /// Puts `floats` in the buffer (triangles of [`VERTEX_FLOATS`] a vertex: the overlay's circle),
    /// a larger buffer made when they outgrow it.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, floats: &[f32]) {
        self.vertices = (floats.len() / VERTEX_FLOATS) as u32;
        if floats.is_empty() {
            return;
        }
        let bytes = (floats.len() * 4) as u64;
        if bytes > self.buffer.size() {
            self.buffer = Self::buffer(device, floats);
        } else {
            let data: Vec<u8> = floats.iter().flat_map(|f| f.to_le_bytes()).collect();
            queue.write_buffer(&self.buffer, 0, &data);
        }
    }

    /// Draws what was prepared.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.vertices == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        pass.draw(0..self.vertices, 0..1);
    }
}

//! Thin lines drawn flat on the screen: Mystify's polygons. Each line is a thin quad (two
//! triangles) built on the CPU in clip space and drawn by one pipeline, blended over what is there:
//! a few hundred vertices a frame, one buffer written and one draw.

/// A vertex: its place in clip space and its colour (RGBA, not premultiplied).
pub const VERTEX_FLOATS: usize = 6;
pub const VERTEX_BYTES: u64 = (VERTEX_FLOATS * 4) as u64;

pub const SHADER: &str = include_str!("shaders/lines.wgsl");

/// One straight line to draw, in pixels from the surface's top left, with its colour at each end
/// (RGBA, not premultiplied, each 0 to 1; the colour runs from one to the other along it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub rgba: [f32; 4],
    pub rgba_to: [f32; 4],
}

impl Segment {
    /// A line of one colour.
    pub fn new(from: (f32, f32), to: (f32, f32), rgba: [f32; 4]) -> Segment {
        Segment {
            from,
            to,
            rgba,
            rgba_to: rgba,
        }
    }
}

/// The triangles for `segments` on a surface of `size` pixels, each line `width` pixels wide:
/// six vertices a line (x, y in clip space, then r, g, b, a), a line of no length skipped. On an
/// sRGB target the colours are given in linear light, so they show as on any other.
pub fn triangles(segments: &[Segment], width: f32, size: (u32, u32), srgb: bool) -> Vec<f32> {
    let mut out = Vec::with_capacity(segments.len() * 6 * VERTEX_FLOATS);
    extend(&mut out, segments, width, size, srgb);
    out
}

/// [`triangles`], added to `out`.
pub fn extend(out: &mut Vec<f32>, segments: &[Segment], width: f32, size: (u32, u32), srgb: bool) {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let half = width.max(1.0) / 2.0;
    let clip = |x: f32, y: f32| [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0];
    let colour = |[r, g, b, a]: [f32; 4]| {
        if srgb {
            [
                xiu_scheme::linear(r),
                xiu_scheme::linear(g),
                xiu_scheme::linear(b),
                a,
            ]
        } else {
            [r, g, b, a]
        }
    };
    for s in segments {
        let (dx, dy) = (s.to.0 - s.from.0, s.to.1 - s.from.1);
        let length = (dx * dx + dy * dy).sqrt();
        if length < f32::EPSILON {
            continue;
        }
        // across the line, half its width each way (pixel centres: +0.5)
        let (nx, ny) = (-dy / length * half, dx / length * half);
        let (ax, ay) = (s.from.0 + 0.5, s.from.1 + 0.5);
        let (bx, by) = (s.to.0 + 0.5, s.to.1 + 0.5);
        let corners = [
            clip(ax + nx, ay + ny),
            clip(ax - nx, ay - ny),
            clip(bx + nx, by + ny),
            clip(bx - nx, by - ny),
        ];
        let ends = [colour(s.rgba), colour(s.rgba_to)];
        for i in [0, 1, 2, 2, 1, 3] {
            out.extend_from_slice(&corners[i]);
            out.extend_from_slice(&ends[i / 2]);
        }
    }
}

/// The lines' pipeline (alpha blended, no bind group) for targets of `format`.
pub fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("xiu-demos lines"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("xiu-demos lines"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("xiu-demos lines"),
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
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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

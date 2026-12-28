//! Page geometry is in global device pixels until the vertex shader maps it into an
//! attachment. A cropped layer or coverage mask therefore uses the same paint commands.
use lhtml_display_list::{BorderStyle, Color, ImageRendering, Radii, Rect, Sides, Size};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Affine(pub [f32; 6]);

impl Affine {
    pub fn root(scale: f32, origin: [f32; 2], offset: [u32; 2]) -> Self {
        Self([
            scale,
            0.,
            0.,
            scale,
            offset[0] as f32 - origin[0] * scale,
            offset[1] as f32 - origin[1] * scale,
        ])
    }

    pub const IDENTITY: Self = Self([1., 0., 0., 1., 0., 0.]);

    pub fn then(self, matrix: [f32; 6]) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let [g, h, i, j, k, l] = matrix;
        Self([
            a * g + c * h,
            b * g + d * h,
            a * i + c * j,
            b * i + d * j,
            a * k + c * l + e,
            b * k + d * l + f,
        ])
    }

    pub fn point(self, x: f32, y: f32) -> [f32; 2] {
        let [a, b, c, d, e, f] = self.0;
        [a * x + c * y + e, b * x + d * y + f]
    }
}

/// Half-open device pixels, already intersected with the viewport.
#[derive(Default, Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub(crate) struct Bounds {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Bounds {
    pub fn full([w, h]: [u32; 2]) -> Self {
        Self { x: 0, y: 0, w, h }
    }

    pub fn rect(self) -> Rect {
        Rect::new(self.x as f32, self.y as f32, self.w as f32, self.h as f32)
    }

    fn edges(x: u32, y: u32, right: u32, bottom: u32) -> Self {
        Self {
            x,
            y,
            w: right.saturating_sub(x),
            h: bottom.saturating_sub(y),
        }
    }

    /// A device-space atlas quad, with hard edges and no transform.
    pub fn quad([x, y, w, h]: [f32; 4], viewport: Bounds) -> Self {
        if w <= 0. || h <= 0. {
            return Self::default();
        }
        Self::visible(x, y, x + w, y + h, viewport)
    }

    fn visible(left: f32, top: f32, right: f32, bottom: f32, viewport: Bounds) -> Self {
        // Float-to-u32 saturation keeps huge or negative coordinates in range.
        Self::edges(
            left.floor() as u32,
            top.floor() as u32,
            right.ceil() as u32,
            bottom.ceil() as u32,
        )
        .intersection(viewport)
    }

    pub fn is_empty(self) -> bool {
        self.w == 0 || self.h == 0
    }

    pub fn intersection(self, other: Self) -> Self {
        Self::edges(
            self.x.max(other.x),
            self.y.max(other.y),
            (self.x + self.w).min(other.x + other.w),
            (self.y + self.h).min(other.y + other.h),
        )
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self::edges(
            self.x.min(other.x),
            self.y.min(other.y),
            (self.x + self.w).max(other.x + other.w),
            (self.y + self.h).max(other.y + other.h),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Mode {
    Solid,
    Rounded,
    Ring,
    Sides,
    Image,
    Clip,
    Underlay,
    StyledBorder,
}

#[derive(Clone)]
pub(crate) struct Shape {
    transform: Affine,
    rect: Rect,
    mode: Mode,
    corners: [Size; 4],
    widths: [f32; 4],
    styles: [u8; 4],
    colors: [Color; 4],
    opacity: f32,
    nearest: bool,
}

/// CSS Backgrounds 3 §4.5 scales every corner by the same factor.
fn corners(rect: Rect, radii: Radii) -> [Size; 4] {
    let [tl, tr, br, bl] = [
        radii.top_left,
        radii.top_right,
        radii.bottom_right,
        radii.bottom_left,
    ]
    .map(|r| {
        if r.width > 0. && r.height > 0. {
            r
        } else {
            Size::default()
        }
    });
    let mut ratio: f32 = 1.;
    for (side, total) in [
        (rect.width, tl.width + tr.width),
        (rect.width, bl.width + br.width),
        (rect.height, tl.height + bl.height),
        (rect.height, tr.height + br.height),
    ] {
        if total > side {
            ratio = ratio.min(side / total);
        }
    }
    [tl, tr, br, bl].map(|r| Size {
        width: r.width * ratio,
        height: r.height * ratio,
    })
}

impl Shape {
    pub fn underlay(viewport: Bounds, color: Color) -> Self {
        Self {
            mode: Mode::Underlay,
            ..Self::rect(Affine::IDENTITY, viewport.rect(), color, None)
        }
    }

    pub fn rect(transform: Affine, rect: Rect, color: Color, radii: Option<Radii>) -> Self {
        let radii = radii.unwrap_or_default();
        Self {
            transform,
            rect,
            mode: if radii.is_zero() {
                Mode::Solid
            } else {
                Mode::Rounded
            },
            corners: corners(rect, radii),
            widths: [0.; 4],
            styles: [0; 4],
            colors: [color; 4],
            opacity: 1.,
            nearest: true,
        }
    }

    pub fn clip(transform: Affine, rect: Rect, radii: Option<Radii>) -> Self {
        Self {
            mode: Mode::Clip,
            ..Self::rect(transform, rect, Color::WHITE, radii)
        }
    }

    /// This clip without what lies far outside `viewport`. A clip of one axis only is millions of pixels long in the
    /// other, and so far from its corner the shader cannot tell a pixel from the next.
    pub fn within(mut self, viewport: Bounds) -> Self {
        let [a, b, c, d, e, f] = self.transform.0;
        let upright = b == 0. && c == 0. && a != 0. && d != 0.;
        if !upright || self.scissor_clip() || self.corners.iter().any(|r| r.width != 0.) {
            return self;
        }
        let cut = |start: &mut f32, size: &mut f32, scale: f32, offset: f32, low: u32, len: u32| {
            const ROOM: f64 = 8.;
            let local = |device: f64| (device - f64::from(offset)) / f64::from(scale);
            let ends = [
                local(f64::from(low) - ROOM),
                local(f64::from(low) + f64::from(len) + ROOM),
            ];
            let (from, to) = (f64::from(*start), f64::from(*start) + f64::from(*size));
            let (first, last) = (ends[0].min(ends[1]), ends[0].max(ends[1]));
            if from < first || to > last {
                let from = from.max(first);
                *size = (to.min(last) - from).max(0.) as f32;
                *start = from as f32;
            }
        };
        let r = &mut self.rect;
        cut(&mut r.x, &mut r.width, a, e, viewport.x, viewport.w);
        cut(&mut r.y, &mut r.height, d, f, viewport.y, viewport.h);
        self
    }

    pub fn border(
        transform: Affine,
        rect: Rect,
        widths: Sides<f32>,
        styles: Sides<BorderStyle>,
        colors: Sides<Color>,
        radii: Option<Radii>,
    ) -> (Self, usize) {
        let mut widths = widths.to_array();
        let mut patterns = [0; 4];
        let mut colors = colors.to_array();
        let mut fallback = 0;
        let mut all_same = true;
        for (i, style) in styles.to_array().into_iter().enumerate() {
            // Match geometry.wgsl independently of the wire-format enum order.
            // The fallback counter is for a style that a newer lhtml-display-list may add.
            #[allow(unreachable_patterns)]
            let pattern = match style {
                BorderStyle::None | BorderStyle::Hidden => {
                    widths[i] = 0.;
                    0
                }
                BorderStyle::Solid => 0,
                BorderStyle::Dotted => 1,
                BorderStyle::Dashed => 2,
                BorderStyle::Double => 3,
                BorderStyle::Groove => 4,
                BorderStyle::Ridge => 5,
                BorderStyle::Inset => 6,
                BorderStyle::Outset => 7,
                _ => {
                    fallback += usize::from(widths[i] > 0.);
                    0
                }
            };
            patterns[i] = pattern;
            all_same &= widths[i] > 0. && colors[i] == colors[0];
            if widths[i] == 0. {
                colors[i] = Color::TRANSPARENT;
            }
        }
        let mut shape = Self::rect(transform, rect, colors[0], radii);
        shape.mode = if patterns != [0; 4] {
            Mode::StyledBorder
        } else if all_same && shape.mode == Mode::Rounded {
            Mode::Ring
        } else {
            Mode::Sides
        };
        shape.widths = widths;
        shape.styles = patterns;
        shape.colors = colors;
        (shape, fallback)
    }

    pub fn image(transform: Affine, rect: Rect, rendering: ImageRendering) -> Self {
        // Appended image-rendering modes use the default bilinear filter.
        #[allow(unreachable_patterns)]
        let nearest = match rendering {
            ImageRendering::Pixelated | ImageRendering::CrispEdges => true,
            ImageRendering::Auto | ImageRendering::Smooth => false,
            _ => false,
        };
        Self {
            mode: Mode::Image,
            // How much of the picture is shown, across and down.
            widths: [1., 1., 0., 0.],
            nearest,
            ..Self::rect(transform, rect, Color::WHITE, None)
        }
    }

    /// The layer with these bounds, from the upper left corner of its surface.
    pub fn composite(bounds: Bounds, surface: &wgpu::Texture, opacity: f32) -> Self {
        let part = |side: u32, whole: u32| side as f32 / whole as f32;
        Self {
            opacity,
            widths: [
                part(bounds.w, surface.width()),
                part(bounds.h, surface.height()),
                0.,
                0.,
            ],
            ..Self::image(Affine::IDENTITY, bounds.rect(), ImageRendering::Pixelated)
        }
    }

    fn antialias(&self) -> bool {
        matches!(
            self.mode,
            Mode::Rounded | Mode::Ring | Mode::Clip | Mode::StyledBorder
        )
    }

    fn vertices(&self) -> [[f32; 2]; 4] {
        let r = self.rect;
        let (w, h) = (r.width, r.height);
        [[0., 0.], [w, 0.], [w, h], [0., h]].map(|[x, y]| self.transform.point(r.x + x, r.y + y))
    }

    pub fn scissor_clip(&self) -> bool {
        let [a, b, c, d, ..] = self.transform.0;
        self.mode == Mode::Clip
            && self.corners.iter().all(|r| r.width == 0.)
            && ((a == 0. && d == 0.) || (b == 0. && c == 0.))
            && self
                .vertices()
                .iter()
                .flatten()
                .all(|v| v.is_finite() && v.fract() == 0.)
    }

    /// Whether this clip leaves every pixel of `ink` as it is. In doubt it does not say so.
    pub fn spares(&self, ink: Bounds) -> bool {
        /// Past the soft edge, which reaches less than a pixel inward.
        const EDGE: f32 = 2.;
        let [a, b, c, d, ..] = self.transform.0;
        let round = self.corners.iter().any(|r| r.width != 0.);
        if self.mode != Mode::Clip || b != 0. || c != 0. || (round && a.abs() != d.abs()) {
            return false;
        }
        let ends = |axis: usize, from: u32, size: u32| {
            let [start, _, end, _] = self.vertices().map(|v| v[axis]);
            let (from, to) = (from as f32, (from + size) as f32);
            let (first, last) = (from - start.min(end), start.max(end) - to);
            // The distance from the start and the end of the shape's own axis.
            if start <= end {
                [first, last]
            } else {
                [last, first]
            }
        };
        let [left, right] = ends(0, ink.x, ink.w);
        let [top, bottom] = ends(1, ink.y, ink.h);
        // False also where a number is none.
        [left, right, top, bottom].iter().all(|v| *v >= EDGE)
            && [(left, top), (right, top), (right, bottom), (left, bottom)]
                .iter()
                .zip(self.corners)
                .all(|(&(x, y), r)| x >= r.width * a.abs() + EDGE || y >= r.height * d.abs() + EDGE)
    }

    /// Whether nothing of it is drawn outside of `bounds`. The soft edge of a skewed one reaches further at its sharp
    /// corners.
    pub fn stays_in_bounds(&self) -> bool {
        let [a, b, c, d, ..] = self.transform.0;
        !self.antialias() || (b == 0. && c == 0.) || (a == 0. && d == 0.)
    }

    pub fn bounds(&self, viewport: Bounds) -> Bounds {
        let [a, b, c, d, ..] = self.transform.0;
        let det = a * d - b * c;
        if self.rect.width <= 0. || self.rect.height <= 0. || !det.is_finite() || det == 0. {
            return Bounds::default();
        }
        let vertices = self.vertices();
        if !vertices.iter().flatten().all(|v| v.is_finite()) {
            return Bounds::default();
        }
        let [mut left, mut top] = vertices[0];
        let [mut right, mut bottom] = vertices[0];
        for [x, y] in vertices {
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
        }
        let pad = if self.antialias() && !self.scissor_clip() {
            0.5
        } else {
            0.
        };
        Bounds::visible(left - pad, top - pad, right + pad, bottom + pad, viewport)
    }
}

// The fixed 256-byte slot meets the device descriptor's uniform-offset alignment.
pub(crate) const COMMAND_BYTES: usize = 256;
pub(crate) const CHUNK_BYTES: usize = 64 * 1024;
/// So many shapes go into one draw call: a binding shows no more than the 16 KiB of uniforms of the smallest devices.
const RUN: usize = 16 * 1024 / COMMAND_BYTES;
/// A binding that starts at the last slot of a chunk reaches past it.
const PADDING: usize = (RUN - 1) * COMMAND_BYTES;

/// Shapes one after the other that differ in their numbers alone.
struct Run {
    pipeline: wgpu::RenderPipeline,
    textures: (wgpu::TextureView, wgpu::TextureView, bool),
    /// Each of the four sides of a border is an instance, so such a shape is alone.
    sides: bool,
    start: usize,
    shapes: usize,
}

/// The numbers of the shapes, and the draw calls that are not recorded yet.
#[derive(Default)]
pub(crate) struct Commands {
    chunk: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    bytes: Vec<u8>,
    run: Option<Run>,
    textures: HashMap<(wgpu::TextureView, wgpu::TextureView, bool), wgpu::BindGroup>,
    /// Draw calls so far.
    pub draws: usize,
}

impl Commands {
    /// Records what waits. Before the pass ends and before anything else is recorded in it, also another scissor.
    pub fn flush(&mut self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(run) = self.run.take() else {
            return;
        };
        let (_, uniform) = self.chunk.as_ref().expect("a run is in a chunk");
        pass.set_pipeline(&run.pipeline);
        pass.set_bind_group(0, uniform, &[run.start as u32]);
        pass.set_bind_group(1, &self.textures[&run.textures], &[]);
        let instances = if run.sides { 4 } else { run.shapes as u32 };
        pass.draw(0..4, 0..instances);
        self.draws += 1;
    }

    /// Hands the numbers over. Before the commands are submitted.
    pub fn upload(&mut self, queue: &wgpu::Queue) {
        if let Some((buffer, _)) = self.chunk.take()
            && !self.bytes.is_empty()
        {
            queue.write_buffer(&buffer, 0, &self.bytes);
        }
        self.bytes.clear();
    }
}

pub(crate) struct Paint<'a> {
    pub shape: &'a Shape,
    pub target: Bounds,
    pub image: Option<&'a wgpu::TextureView>,
    pub mask: Option<(&'a wgpu::TextureView, Bounds)>,
}

impl Paint<'_> {
    fn uniform(&self) -> [u8; COMMAND_BYTES] {
        let s = self.shape;
        let [a, b, c, d, ..] = s.transform.0;
        let [x, y] = s.transform.point(s.rect.x, s.rect.y);
        let target = self.target;
        let mask = self.mask.map_or(target, |(_, bounds)| bounds);
        let det = (a * d - b * c).abs();
        let pad = if s.antialias() && det > 0. {
            [(d.abs() + c.abs()) / det, (b.abs() + a.abs()) / det]
        } else {
            [0.; 2]
        };
        let mut data = [[0.; 4]; COMMAND_BYTES / 16];
        data[0] = [
            2. / target.w as f32,
            -2. / target.h as f32,
            x - target.x as f32,
            y - target.y as f32,
        ];
        data[1] = [a, b, c, d];
        data[2] = [s.rect.width, s.rect.height, pad[0], pad[1]];
        data[3] = [
            s.mode as u8 as f32,
            f32::from(self.mask.is_some()),
            target.x as f32 - mask.x as f32,
            target.y as f32 - mask.y as f32,
        ];
        data[4] = s.corners.map(|r| r.width);
        data[5] = s.corners.map(|r| r.height);
        data[6] = s.widths;
        data[11] = s.styles.map(f32::from);
        for (row, color) in data[7..11].iter_mut().zip(s.colors) {
            let a = f32::from(color.a) / 255. * s.opacity;
            *row = [
                f32::from(color.r) / 255. * a,
                f32::from(color.g) / 255. * a,
                f32::from(color.b) / 255. * a,
                a,
            ];
        }
        let mut bytes = [0; COMMAND_BYTES];
        for (out, float) in bytes
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(data.into_iter().flatten())
        {
            out.copy_from_slice(&float.to_le_bytes());
        }
        bytes
    }
}

pub(crate) struct Geometry {
    pipeline: wgpu::RenderPipeline,
    underlay: Option<wgpu::RenderPipeline>,
    uniform_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    dummy: wgpu::TextureView,
    samplers: [wgpu::Sampler; 2],
}

impl Geometry {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Page paint geometry"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                count: None,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new((RUN * COMMAND_BYTES) as u64),
                },
            }],
        });
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            count: None,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
        };
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Page paint textures"),
            entries: &[
                texture_entry(0),
                texture_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    count: None,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Page geometry"),
            bind_group_layouts: &[Some(&uniform_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("geometry.wgsl"));
        let pipeline_with = |blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Page shapes, images and coverage masks"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                multisample: Default::default(),
                depth_stencil: None,
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = pipeline_with(Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
        // The underlay replaces even translucent pixels. A coverage mask never has one.
        let underlay = (format != wgpu::TextureFormat::R8Unorm).then(|| pipeline_with(None));
        let dummy = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Unused page texture"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let samplers = [wgpu::FilterMode::Linear, wgpu::FilterMode::Nearest].map(|filter| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: filter,
                min_filter: filter,
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            })
        });
        Self {
            pipeline,
            underlay,
            uniform_layout,
            texture_layout,
            dummy,
            samplers,
        }
    }

    /// Adds a shape. It is recorded with those after it, by `Commands::flush`.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        commands: &mut Commands,
        pass: &mut wgpu::RenderPass<'_>,
        paint: Paint<'_>,
    ) {
        if commands.bytes.len() == CHUNK_BYTES {
            commands.flush(pass);
            commands.upload(queue);
        }
        commands.chunk.get_or_insert_with(|| {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Page paint commands"),
                size: (CHUNK_BYTES + PADDING) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Page geometry uniforms"),
                layout: &self.uniform_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new((RUN * COMMAND_BYTES) as u64),
                    }),
                }],
            });
            (buffer, group)
        });
        let img = paint.image.unwrap_or(&self.dummy);
        let mask = paint.mask.map_or(&self.dummy, |(view, _)| view);
        let textures = (img.clone(), mask.clone(), paint.shape.nearest);
        let pipeline = if paint.shape.mode == Mode::Underlay {
            self.underlay
                .as_ref()
                .expect("underlay on colour attachment")
        } else {
            &self.pipeline
        };
        let sides = paint.shape.mode == Mode::Sides;
        let start = commands.bytes.len();
        commands.bytes.extend_from_slice(&paint.uniform());
        if let Some(run) = &mut commands.run
            && !sides
            && !run.sides
            && run.shapes < RUN
            && run.pipeline == *pipeline
            && run.textures == textures
        {
            run.shapes += 1;
            return;
        }
        commands.flush(pass);
        commands
            .textures
            .entry(textures.clone())
            .or_insert_with(|| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Page images and clip"),
                    layout: &self.texture_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(img),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(mask),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(
                                &self.samplers[usize::from(paint.shape.nearest)],
                            ),
                        },
                    ],
                })
            });
        commands.run = Some(Run {
            pipeline: pipeline.clone(),
            textures,
            sides,
            start,
            shapes: 1,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Drawer, headless_device};
    use lhtml_display_list::{DisplayItem, DisplayList};
    use xiu_glyphs::GlyphCache;

    #[test]
    fn oversized_sides_do_not_expand_layer_bounds() {
        let viewport = Bounds::full([32, 32]);
        let mut colors = Sides::all(Color::BLACK);
        colors.right = Color::WHITE;
        let (border, _) = Shape::border(
            Affine::IDENTITY,
            Rect::new(4., 6., 10., 10.),
            Sides::all(14.),
            Sides::all(BorderStyle::Solid),
            colors,
            None,
        );
        assert_eq!(
            border.bounds(viewport),
            Bounds::quad([4., 6., 10., 10.], viewport)
        );
    }

    #[test]
    fn subpixel_clips_and_ellipses_cover_pixels_on_both_sides() {
        let Some(gpu) = headless_device() else { return };
        let mut list = DisplayList::new(Size {
            width: 4.,
            height: 8.,
        });
        let radius = Size {
            width: 0.25,
            height: 0.25,
        };
        list.items = vec![
            DisplayItem::PushClip {
                rect: Rect::new(0.75, 0., 0.5, 3.),
                radii: None,
            },
            DisplayItem::Rect {
                rect: Rect::new(0., 0., 4., 3.),
                color: Color::BLACK,
                radii: None,
            },
            DisplayItem::PopClip,
            DisplayItem::Rect {
                rect: Rect::new(0.75, 4.75, 0.5, 0.5),
                color: Color::BLACK,
                radii: Some(Radii {
                    top_left: radius,
                    top_right: radius,
                    bottom_left: radius,
                    bottom_right: radius,
                }),
            },
        ];
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let (image, _) = drawer
            .render_offscreen(&list, 1., &mut cache, &mut (), &mut ())
            .unwrap();
        // The vertical strip covers 1/4 pixel on either side. Each quarter of
        // the circle covers pi * (1/4)^2 / 4 of its pixel (12.52 out of 255).
        for (x, y, gray) in [
            (0, 1, 191),
            (1, 1, 191),
            (2, 1, 255),
            (0, 4, 242),
            (1, 4, 242),
            (0, 5, 242),
            (1, 5, 242),
        ] {
            let [r, g, b, a] = image.pixels.as_chunks::<4>().0[4 * y + x];
            assert_eq!([r, r, 255], [g, b, a]);
            assert!(
                r.abs_diff(gray) <= 1,
                "pixel ({x},{y}) was {r}, expected {gray}"
            );
        }
    }
}

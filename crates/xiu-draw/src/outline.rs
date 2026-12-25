//! Letters as shapes that scale and turn. A letter's outline is kept once, as straight pieces in
//! the pixels of its own box ([`Outline`], laid into a texture by [`Outlines`]), and a picture
//! of such letters, boxes and bitmaps ([`Letters`]) is drawn under any matrix: stretched in
//! width and height each on its own, turned, slanted or in perspective. The graphics card finds
//! for every pixel how much of it the letter covers (`outline.wgsl`), so the edge is as smooth
//! and as sharp at every size as at the one the letter was made for, and nothing is kept per
//! size.
//!
//! What has no outline (a colour emoji, a letter of a bitmap font, the signs Xiu draws itself)
//! is drawn from its bitmap in the same picture, averaged when smaller and blended when larger.
//! Boxes and bitmaps end exactly at their edges, so two that touch join without a gap under
//! every matrix.
//!
//! The still text of the terminal is not drawn here: that stays the bitmaps on whole pixels
//! (`text.rs`). At its own size and place a letter drawn here covers each pixel as its outline
//! does, and its bitmap is that outline filled (by the font library, whose curves are a little
//! coarser).

use std::{collections::HashMap, ops::Range};
use wgpu::util::DeviceExt;
use xiu_glyphs::{GlyphCache, Kind, Placement};

/// How far a curve may lie from the straight pieces it is cut into, in the letter's pixels: at
/// four times the size that is a sixteenth of a pixel.
pub const TOLERANCE: f32 = 1.0 / 64.0;

/// One letter's outline: closed runs of straight pieces, each from (x, y) to (x, y), x to the
/// right and y down, in the pixels of the letter's box. What lies inside is the letter (where the
/// runs wind about a point other than zero times).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    pieces: Vec<[f32; 4]>,
}

impl Outline {
    pub fn pieces(&self) -> &[[f32; 4]] {
        &self.pieces
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The left, top, right and bottom of all its pieces; none for an outline without any.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let mut pieces = self.pieces.iter();
        let &[x, y, ..] = pieces.next()?;
        Some(self.pieces.iter().fold([x, y, x, y], |b, p| {
            [
                b[0].min(p[0]).min(p[2]),
                b[1].min(p[1]).min(p[3]),
                b[2].max(p[0]).max(p[2]),
                b[3].max(p[1]).max(p[3]),
            ]
        }))
    }

    /// Whether the point lies inside.
    pub fn inside(&self, x: f32, y: f32) -> bool {
        let mut turns = 0;
        for &[x0, y0, x1, y1] in &self.pieces {
            if (y0 <= y) != (y1 <= y) && x0 + (y - y0) * (x1 - x0) / (y1 - y0) > x {
                turns += if y1 > y0 { 1 } else { -1 };
            }
        }
        turns != 0
    }

    /// The share of the box from `lo` to `hi` that lies inside: what the graphics card reckons
    /// for a pixel that is this box, here in double precision.
    pub fn cover(&self, lo: [f32; 2], hi: [f32; 2]) -> f32 {
        let [lx, ly, hx, hy] = [lo[0], lo[1], hi[0], hi[1]].map(f64::from);
        if hx <= lx || hy <= ly {
            return 0.0;
        }
        let wide = hx - lx;
        let mut sum = 0.0;
        for piece in &self.pieces {
            let [x0, y0, x1, y1] = piece.map(f64::from);
            if y0 == y1 {
                continue;
            }
            let (ya, yb) = (y0.clamp(ly, hy), y1.clamp(ly, hy));
            let slope = (x1 - x0) / (y1 - y0);
            let ua = hx - (x0 + (ya - y0) * slope);
            let ub = hx - (x0 + (yb - y0) * slope);
            let (low, high) = (ua.min(ub), ua.max(ub));
            let (cl, ch) = (low.clamp(0.0, wide), high.clamp(0.0, wide));
            let area = 0.5 * (ch - cl) * (ch + cl) + wide * (high - low.max(wide)).max(0.0);
            let mean = if high - low > 1e-12 {
                area / (high - low)
            } else {
                cl
            };
            sum += (yb - ya) * mean;
        }
        (sum.abs() / (wide * (hy - ly))).min(1.0) as f32
    }
}

/// Makes an [`Outline`] from the moves, lines and curves of a letter, each run closed.
#[derive(Debug, Default)]
pub struct Path {
    pieces: Vec<[f32; 4]>,
    start: [f32; 2],
    at: [f32; 2],
}

impl Path {
    pub fn new() -> Self {
        Self::default()
    }

    /// Closes the run before, and starts one at `to`.
    pub fn move_to(&mut self, to: [f32; 2]) {
        self.close();
        self.start = to;
        self.at = to;
    }

    pub fn line_to(&mut self, to: [f32; 2]) {
        if to != self.at {
            self.pieces.push([self.at[0], self.at[1], to[0], to[1]]);
            self.at = to;
        }
    }

    /// A curve with one control point, cut into as many pieces as keep within [`TOLERANCE`].
    pub fn quad_to(&mut self, control: [f32; 2], to: [f32; 2]) {
        let from = self.at;
        let bend = (from[0] - 2.0 * control[0] + to[0]).hypot(from[1] - 2.0 * control[1] + to[1]);
        let steps = ((bend / (4.0 * TOLERANCE)).sqrt().ceil() as usize).clamp(1, 64);
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let (a, b, c) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t);
            self.line_to(if step == steps {
                to
            } else {
                [0, 1].map(|i| a * from[i] + b * control[i] + c * to[i])
            });
        }
    }

    /// A curve with two control points, cut likewise.
    pub fn cubic_to(&mut self, first: [f32; 2], second: [f32; 2], to: [f32; 2]) {
        let from = self.at;
        let bend = (from[0] - 2.0 * first[0] + second[0])
            .hypot(from[1] - 2.0 * first[1] + second[1])
            .max((first[0] - 2.0 * second[0] + to[0]).hypot(first[1] - 2.0 * second[1] + to[1]));
        let steps = ((0.75 * bend / TOLERANCE).sqrt().ceil() as usize).clamp(1, 96);
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let s = 1.0 - t;
            let (a, b, c, d) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
            self.line_to(if step == steps {
                to
            } else {
                [0, 1].map(|i| a * from[i] + b * first[i] + c * second[i] + d * to[i])
            });
        }
    }

    /// Back to where the run started.
    pub fn close(&mut self) {
        self.line_to(self.start);
    }

    pub fn finish(mut self) -> Outline {
        self.close();
        Outline {
            pieces: self.pieces,
        }
    }
}

/// The store is this many texels wide (`outline.wgsl` reckons with it).
const WIDE: u32 = 1024;
/// A band's height in the letter's pixels, about, and the most bands a letter is cut into.
const BAND: f32 = 2.0;
const MOST_BANDS: usize = 32;
/// The most rows of the store: 32 MiB of pieces.
const MOST_ROWS: u32 = 2048;
const TEXEL_BYTES: u32 = 16;

/// Where a letter's outline lies in the store.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Whether its ink runs to the edges of its box, to meet that of the letter beside it (a
    /// low line, a long dash): it then ends exactly there, and the two join without a gap.
    pub joins: bool,
    start: u32,
    bands: u32,
    top: f32,
    band: f32,
}

/// The outlines of the letters in use, in one texture of four numbers a texel. A letter is cut
/// into bands from its top to its bottom; a band's texel says where its pieces lie, and a pixel
/// looks only at the bands it touches. A piece that crosses bands is kept in each, cut at their
/// edges.
pub struct Outlines {
    data: Vec<[f32; 4]>,
    sent: usize,
    rows: u32,
    most: usize,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// Counts the textures made: what was bound to an older one is bound anew.
    made: u64,
}

impl Outlines {
    pub fn new(device: &wgpu::Device) -> Self {
        let rows = 16;
        let texture = Self::texture(device, rows);
        let most_rows = MOST_ROWS.min(device.limits().max_texture_dimension_2d);
        Self {
            data: Vec::new(),
            sent: 0,
            rows,
            most: (most_rows * WIDE) as usize,
            view: texture.create_view(&Default::default()),
            texture,
            made: 0,
        }
    }

    fn texture(device: &wgpu::Device, rows: u32) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Xiu letter outlines"),
            size: wgpu::Extent3d {
                width: WIDE,
                height: rows,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    /// Lays `outline` into the store. None when it has no ink, or the store is full: the letter
    /// is then drawn from its bitmap.
    pub fn add(&mut self, outline: &Outline) -> Option<Shape> {
        let [_, top, _, bottom] = outline.bounds()?;
        let height = bottom - top;
        if !(height > 0.0 && height.is_finite()) {
            return None;
        }
        let bands = ((height / BAND).ceil() as usize).clamp(1, MOST_BANDS);
        let band = height / bands as f32;
        let start = self.data.len();
        let mut laid = vec![[0.0; 4]; bands];
        for index in 0..bands {
            let y0 = top + index as f32 * band;
            let y1 = if index + 1 == bands {
                bottom
            } else {
                top + (index + 1) as f32 * band
            };
            let first = start + laid.len();
            for &[xa, ya, xb, yb] in &outline.pieces {
                let (ca, cb) = (ya.clamp(y0, y1), yb.clamp(y0, y1));
                if ca != cb {
                    let slope = (xb - xa) / (yb - ya);
                    laid.push([xa + (ca - ya) * slope, ca, xa + (cb - ya) * slope, cb]);
                }
            }
            laid[index] = [first as f32, (start + laid.len() - first) as f32, 0.0, 0.0];
        }
        if start + laid.len() > self.most {
            return None;
        }
        self.data.extend(laid);
        Some(Shape {
            joins: false,
            start: start as u32,
            bands: bands as u32,
            top,
            band,
        })
    }

    /// Forgets every outline: no [`Shape`] given before may be drawn again.
    pub fn clear(&mut self) {
        self.data.clear();
        self.sent = 0;
    }

    /// How many texels are in use, and of how many the store may hold.
    pub fn used(&self) -> (usize, usize) {
        (self.data.len(), self.most)
    }

    /// The bytes the texture takes on the graphics card.
    pub fn bytes(&self) -> usize {
        (WIDE * self.rows * TEXEL_BYTES) as usize
    }

    /// Sends what was added since the last time, in whole rows.
    fn sync(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let needed = (self.data.len() as u32).div_ceil(WIDE).max(1);
        if needed > self.rows {
            self.rows = needed.next_power_of_two();
            self.texture = Self::texture(device, self.rows);
            self.view = self.texture.create_view(&Default::default());
            self.made += 1;
            self.sent = 0;
        }
        if self.sent >= self.data.len() {
            return;
        }
        let first = self.sent as u32 / WIDE;
        let mut bytes = Vec::with_capacity(((needed - first) * WIDE * TEXEL_BYTES) as usize);
        for texel in &self.data[(first * WIDE) as usize..] {
            for value in texel {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        bytes.resize(((needed - first) * WIDE * TEXEL_BYTES) as usize, 0);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d {
                    x: 0,
                    y: first,
                    z: 0,
                },
                ..self.texture.as_image_copy()
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(WIDE * TEXEL_BYTES),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: WIDE,
                height: needed - first,
                depth_or_array_layers: 1,
            },
        );
        self.sent = self.data.len();
    }
}

/// What a [`Letter`] is drawn from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink {
    /// A box of one colour that ends exactly at its edges: two that touch join.
    Solid,
    /// A thin box of one colour, a line under or through letters or a bar: its edges are smooth
    /// across and down as told, so it is never lost where it is thinner than a pixel.
    Stroke([bool; 2]),
    /// The letter's bitmap in the atlas: what has no outline.
    Bitmap(Placement),
    /// The letter's outline.
    Shape(Shape),
}

/// One thing of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Letter {
    /// Where it lies in the picture: left, top, width and height, in the picture's pixels.
    pub rect: [f32; 4],
    /// The part of the letter's own box that lies there, in the box's pixels (a bitmap's
    /// texels): all of it as a rule, half of it on a row of double height. A box's own is its
    /// width and height from (0, 0).
    pub part: [f32; 4],
    /// Straight RGBA in 0..=1, as [`crate::text::Quad::tint`].
    pub tint: [f32; 4],
    pub ink: Ink,
}

/// What the colours given are, and what is written: always colour times cover, and cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    /// The colours are written as they are given.
    Kept,
    /// The tints are light already; a colour bitmap's texels are sRGB and are made light.
    Decoded,
    /// Tints and texels are levels. Written is each level times a mix of 1 and itself, as
    /// [`Letters::show`] is told: the levels as they are, blended as the still text's are; or
    /// their squares, which are light as the tube's switch reckons it; or between the two.
    Squared,
}

/// The matrix, in columns as the graphics card takes it, that draws a picture on a target of
/// `size` pixels through `plane` ([`Letters::show`]).
fn onto(size: (u32, u32), plane: [[f32; 3]; 3]) -> [[f32; 4]; 4] {
    let [[a, b, c], [d, e, f], [g, h, i]] = plane;
    let (sx, sy) = (2.0 / size.0 as f32, 2.0 / size.1 as f32);
    [
        [a * sx - g, g - d * sy, 0.0, g],
        [b * sx - h, h - e * sy, 0.0, h],
        [0.0; 4],
        [c * sx - i, i - f * sy, 0.0, i],
    ]
}

/// How far one pixel of the target reaches in a picture of `picture` pixels drawn through
/// `plane`, across and down, in the picture's pixels: the most of its four corners.
fn reach(plane: [[f32; 3]; 3], picture: (f32, f32)) -> [f32; 2] {
    let [[a, b, c], [d, e, f], [g, h, i]] = plane;
    let mut most = [0.0f32; 2];
    for (x, y) in [(0.0, 0.0), (picture.0, 0.0), (0.0, picture.1), picture] {
        let w = g * x + h * y + i;
        let (u, v) = ((a * x + b * y + c) / w, (d * x + e * y + f) / w);
        // how the target's place changes with the picture's
        let (ux, uy, vx, vy) = (
            (a - u * g) / w,
            (b - u * h) / w,
            (d - v * g) / w,
            (e - v * h) / w,
        );
        let det = (ux * vy - uy * vx).abs();
        let here = if det > 1e-9 && det.is_finite() {
            [
                0.5 * (vy.abs() + uy.abs()) / det,
                0.5 * (vx.abs() + ux.abs()) / det,
            ]
        } else {
            [f32::MAX; 2]
        };
        most = [most[0].max(here[0]), most[1].max(here[1])];
    }
    most.map(|reach| (reach + 0.25).min(64.0))
}

/// `plane` backwards, from the target's pixels to the picture's, in columns as the graphics card
/// takes them. A plane seen from its edge has no way back: all 0, and nothing of it is drawn.
fn back(plane: [[f32; 3]; 3]) -> [[f32; 4]; 3] {
    let [[a, b, c], [d, e, f], [g, h, i]] = plane.map(|row| row.map(f64::from));
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    let by = if det == 0.0 { 0.0 } else { 1.0 / det };
    [
        [e * i - f * h, f * g - d * i, d * h - e * g],
        [c * h - b * i, a * i - c * g, b * g - a * h],
        [b * f - c * e, c * d - a * f, a * e - b * d],
    ]
    .map(|[x, y, z]| [(x * by) as f32, (y * by) as f32, (z * by) as f32, 0.0])
}

/// The shader's `Look`: a matrix, four numbers, and three columns.
const LOOK_BYTES: usize = 128;
const INSTANCE_BYTES: usize = 17 * 4;
/// The atlas pages a run of letters is drawn with: of coverage, and of colour.
type Pages = (usize, usize);

/// A picture of letters, boxes and bitmaps, and the pipeline that draws it under a matrix. The
/// picture is given once ([`Letters::upload`]); a new matrix costs one small write
/// ([`Letters::show`]).
pub struct Letters {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    look: wgpu::Buffer,
    bound: HashMap<Pages, wgpu::BindGroup>,
    made: u64,
    buffer: Option<wgpu::Buffer>,
    batches: Vec<(Pages, Range<u32>)>,
}

impl Letters {
    /// For a target of `format`, blended over what is there.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, light: Light) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("outline.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("outline.wgsl").into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Xiu letters as shapes"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                texture(3),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Xiu letters as shapes"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let light = match light {
            Light::Kept => 0.0,
            Light::Decoded => 1.0,
            Light::Squared => 2.0,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Xiu letters as shapes"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: INSTANCE_BYTES as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0=>Float32x4, 1=>Float32x4, 2=>Float32x4, 3=>Float32x4, 4=>Uint32],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[("light", light)],
                    ..Default::default()
                },
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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
        });
        let look = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Xiu letters' matrix"),
            contents: &[0; LOOK_BYTES],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        Self {
            pipeline,
            layout,
            look,
            bound: HashMap::new(),
            made: u64::MAX,
            buffer: None,
            batches: Vec::new(),
        }
    }

    /// The picture: its things in the order they lie over each other, the first undermost. Use
    /// the atlas the bitmaps were placed in; they must stay in it until the frame is submitted.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &GlyphCache,
        outlines: &mut Outlines,
        letters: impl IntoIterator<Item = Letter>,
    ) {
        outlines.sync(device, queue);
        if self.made != outlines.made {
            self.bound.clear();
            self.made = outlines.made;
        }
        let mut bytes = Vec::new();
        // the pages a run wants so far: none until a letter of it is a bitmap of that kind
        type Wants = (Option<usize>, Option<usize>);
        let mut runs: Vec<(Wants, Range<u32>)> = Vec::new();
        for (index, letter) in letters.into_iter().enumerate() {
            let index = index as u32;
            let (kind, data, wants) = match letter.ink {
                Ink::Solid => (0u32, [0.0; 4], (None, None)),
                Ink::Bitmap(p) => {
                    let data = [p.origin[0] as f32, p.origin[1] as f32, 0.0, 0.0];
                    if p.kind == Kind::Mask {
                        (1, data, (Some(p.page), None))
                    } else {
                        (2, data, (None, Some(p.page)))
                    }
                }
                Ink::Stroke(smooth) => {
                    let [x, y] = smooth.map(|smooth| f32::from(u8::from(smooth)));
                    (5, [x, y, 0.0, 0.0], (None, None))
                }
                Ink::Shape(s) => (
                    if s.joins { 4 } else { 3 },
                    [s.start as f32, s.bands as f32, s.top, s.band],
                    (None, None),
                ),
            };
            // A run goes on while its letters agree on the pages they are drawn from.
            let agree = |have: Option<usize>, want: Option<usize>| {
                have.is_none() || want.is_none() || have == want
            };
            match runs.last_mut() {
                Some((pages, range)) if agree(pages.0, wants.0) && agree(pages.1, wants.1) => {
                    *pages = (pages.0.or(wants.0), pages.1.or(wants.1));
                    range.end = index + 1;
                }
                _ => runs.push((wants, index..index + 1)),
            }
            for value in letter
                .rect
                .into_iter()
                .chain(letter.part)
                .chain(letter.tint)
                .chain(data)
            {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.extend_from_slice(&kind.to_le_bytes());
        }
        self.batches = runs
            .into_iter()
            .map(|((mask, colour), range)| ((mask.unwrap_or(0), colour.unwrap_or(0)), range))
            .collect();
        for &(pages, _) in &self.batches {
            self.bound.entry(pages).or_insert_with(|| {
                let page = |kind, page| {
                    wgpu::BindingResource::TextureView(
                        cache
                            .page_view(device, kind, page)
                            .expect("same renderer device"),
                    )
                };
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Xiu letters: matrix, outlines and atlases"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.look.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&outlines.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: page(Kind::Mask, pages.0),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: page(Kind::Colour, pages.1),
                        },
                    ],
                })
            });
        }
        if bytes.is_empty() {
            return;
        }
        if let Some(buffer) = &self.buffer
            && buffer.size() >= bytes.len() as u64
        {
            queue.write_buffer(buffer, 0, &bytes);
        } else {
            self.buffer = Some(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Xiu letters"),
                    contents: &bytes,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                }),
            );
        }
    }

    /// How the picture, of `picture` pixels, is drawn from now on on a target of `size` pixels:
    /// `plane` takes a point of the picture, in its pixels, to the target's pixels, as three rows
    /// (the third divides: all of it (0, 0, 1) but in perspective). `even` says for
    /// [`Light::Squared`] what is blended: 0 the levels, 1 their squares, between them a mix;
    /// for the others it says nothing.
    pub fn show(
        &self,
        queue: &wgpu::Queue,
        size: (u32, u32),
        plane: [[f32; 3]; 3],
        picture: (f32, f32),
        even: f32,
    ) {
        let [across, down] = reach(plane, picture);
        let mut bytes = [0; LOOK_BYTES];
        let values = onto(size, plane)
            .into_iter()
            .chain([[across, down, even, 0.0]])
            .chain(back(plane))
            .flatten();
        for (word, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(values) {
            *word = value.to_le_bytes();
        }
        queue.write_buffer(&self.look, 0, &bytes);
    }

    /// Draws the picture given last under the matrix given last.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(buffer) = &self.buffer else { return };
        if self.batches.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        let stride = INSTANCE_BYTES as u64;
        for (pages, range) in &self.batches {
            pass.set_bind_group(0, &self.bound[pages], &[]);
            pass.set_vertex_buffer(
                0,
                buffer.slice(u64::from(range.start) * stride..u64::from(range.end) * stride),
            );
            pass.draw(0..4, 0..range.end - range.start);
        }
    }

    /// How many things the picture given last has.
    pub fn count(&self) -> usize {
        self.batches
            .last()
            .map_or(0, |(_, range)| range.end as usize)
    }

    /// The bytes of the picture given last on the graphics card.
    pub fn bytes(&self) -> usize {
        self.buffer.as_ref().map_or(0, |b| b.size() as usize)
    }
}

#[cfg(test)]
mod tests;

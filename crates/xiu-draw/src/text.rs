//! Axis-aligned terminal quads and transformed page glyphs share the atlas bindings.
use std::{collections::HashMap, ops::Range};
use wgpu::util::DeviceExt;
use xiu_glyphs::{GlyphCache, Kind, Placement};

const INSTANCE_BYTES: usize = 13 * 4;
type Binding = (Kind, usize);
type Batch = (Binding, Range<u32>);

/// An axis-aligned quad in target pixels.
#[derive(Clone, Copy)]
pub struct Quad {
    /// Left, top, width and height. The full atlas placement maps to this rectangle.
    pub rect: [f32; 4],
    /// Straight RGBA channels in 0..=1. Supply linear RGB for an sRGB attachment.
    /// Mask coverage scales alpha. Colour glyphs use their own RGBA.
    pub tint: [f32; 4],
    /// Atlas texels for a glyph, or `None` for a solid box.
    pub placement: Option<Placement>,
}

impl Quad {
    fn write_instance(&self, bytes: &mut Vec<u8>, size: (u32, u32)) {
        let (sx, sy) = (2. / size.0 as f32, -2. / size.1 as f32);
        let [left, top, width, height] = self.rect;
        let (origin, kind) = self.placement.map_or(([0, 0], 0u32), |p| {
            (p.origin, if p.kind == Kind::Mask { 1 } else { 2 })
        });
        let [atlas_w, atlas_h] = self
            .placement
            .map_or([width, height], |p| p.size.map(|x| x as f32));
        for v in [
            left * sx - 1.,
            top * sy + 1.,
            width * sx,
            height * sy,
            origin[0] as f32,
            origin[1] as f32,
            atlas_w,
            atlas_h,
        ]
        .into_iter()
        .chain(self.tint)
        {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes.extend_from_slice(&kind.to_le_bytes());
    }
}

/// Solid boxes share (Mask, 0) with the first page's glyphs. Kind::Mask sorts first,
/// and appending within each bucket keeps boxes submitted before glyphs underneath them.
fn terminal_batches(
    size: (u32, u32),
    quads: impl IntoIterator<Item = Quad>,
) -> (Vec<u8>, Vec<Batch>) {
    let mut buckets: Vec<(Binding, Vec<u8>)> = Vec::new();
    for q in quads {
        let binding = q.placement.map_or((Kind::Mask, 0), |p| (p.kind, p.page));
        let index = buckets
            .binary_search_by_key(&binding, |b| b.0)
            .unwrap_or_else(|index| {
                buckets.insert(index, (binding, Vec::new()));
                index
            });
        q.write_instance(&mut buckets[index].1, size);
    }
    let mut bytes = Vec::with_capacity(buckets.iter().map(|(_, data)| data.len()).sum());
    let mut batches = Vec::with_capacity(buckets.len());
    for (binding, bucket) in buckets {
        let start = (bytes.len() / INSTANCE_BYTES) as u32;
        bytes.extend_from_slice(&bucket);
        let end = (bytes.len() / INSTANCE_BYTES) as u32;
        batches.push((binding, start..end));
    }
    (bytes, batches)
}

/// A quad pipeline, atlas bindings and GPU instance buffer.
pub struct Text {
    pipeline: wgpu::RenderPipeline,
    bindings: HashMap<Binding, wgpu::BindGroup>,
    batches: Vec<Batch>,
    buffer: Option<wgpu::Buffer>,
}

impl Text {
    /// Builds the pipeline for this cache's device and the render target's format.
    pub fn new(device: &wgpu::Device, cache: &GlyphCache, format: wgpu::TextureFormat) -> Self {
        const SOURCE: &str = concat!(
            include_str!("text.wgsl"),
            "@fragment fn fs(v: Vertex) -> @location(0) vec4f ",
            include_str!("text_colour.wgsl"),
        );
        Self::with_shader(device, cache, format, SOURCE, None)
    }

    fn with_shader(
        device: &wgpu::Device,
        cache: &GlyphCache,
        format: wgpu::TextureFormat,
        source: &'static str,
        layout: Option<wgpu::VertexBufferLayout<'_>>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("text.wgsl"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Xiu grid text"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(layout.unwrap_or(wgpu::VertexBufferLayout {
                    array_stride: INSTANCE_BYTES as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0=>Float32x4, 1=>Float32x4, 2=>Float32x4, 3=>Uint32],
                }))],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[("srgb_target", f64::from(format.is_srgb()))],
                    ..Default::default()
                },
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
        let bindings = HashMap::from([(
            (Kind::Mask, 0),
            Self::bind(device, cache, &pipeline, Kind::Mask, 0),
        )]);
        Self {
            pipeline,
            bindings,
            batches: Vec::new(),
            buffer: None,
        }
    }

    fn bind(
        device: &wgpu::Device,
        cache: &GlyphCache,
        pipeline: &wgpu::RenderPipeline,
        selected: Kind,
        page: usize,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Xiu glyph atlases"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[Kind::Mask, Kind::Colour].map(|kind| wgpu::BindGroupEntry {
                binding: u32::from(kind == Kind::Colour),
                resource: wgpu::BindingResource::TextureView(
                    cache
                        .page_view(device, kind, if selected == kind { page } else { 0 })
                        .expect("same renderer device"),
                ),
            }),
        })
    }

    /// Groups non-overlapping terminal glyphs by atlas page. Submit solid boxes first.
    /// Use the same atlas cache as in [`Self::new`]. Placements must stay pinned in it
    /// until this frame is submitted.
    pub fn upload_terminal(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &GlyphCache,
        size: (u32, u32),
        quads: impl IntoIterator<Item = Quad>,
    ) {
        let (bytes, batches) = terminal_batches(size, quads);
        self.batches = batches;
        for &((kind, page), _) in &self.batches {
            self.bindings
                .entry((kind, page))
                .or_insert_with(|| Self::bind(device, cache, &self.pipeline, kind, page));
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
                    label: Some("Xiu text instances"),
                    contents: &bytes,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                }),
            );
        }
    }

    /// Draws the most recently uploaded quads, one offset-rebound draw per atlas binding.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.batches.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        let buffer = self.buffer.as_ref().unwrap();
        self.draw_at_offset(
            pass,
            buffer,
            &self.batches,
            0,
            INSTANCE_BYTES as wgpu::BufferAddress,
        );
    }

    /// Batches count instances. Rebind the byte slice for each run so both
    /// layouts can draw from instance zero on WebGL 2.
    fn draw_at_offset(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        buffer: &wgpu::Buffer,
        batches: &[Batch],
        row_offset: u64,
        stride: wgpu::BufferAddress,
    ) {
        for (binding, range) in batches {
            pass.set_bind_group(0, &self.bindings[binding], &[]);
            let offset = row_offset + u64::from(range.start) * stride;
            let end = row_offset + u64::from(range.end) * stride;
            pass.set_vertex_buffer(0, buffer.slice(offset..end));
            pass.draw(0..4, 0..range.end - range.start);
        }
    }
}

/// Ordered layers of a console row, each with its own persistent instance buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layer {
    Back,
    Text,
    Front,
}

#[derive(Default)]
struct RowInstances {
    bytes: Vec<u8>,
    batches: Vec<Batch>,
}

impl RowInstances {
    fn new(size: (u32, u32), quads: Vec<Quad>) -> Self {
        let mut row = Self::default();
        // Boxes go under the glyphs after them. A box after a glyph covers it (the cursor on
        // redrawn ink), so it begins new batches.
        for part in quads.chunk_by(|a, b| a.placement.is_none() || b.placement.is_some()) {
            let start = (row.bytes.len() / INSTANCE_BYTES) as u32;
            let (bytes, batches) = terminal_batches(size, part.iter().copied());
            row.bytes.extend(bytes);
            row.batches.extend(
                batches
                    .into_iter()
                    .map(|(binding, range)| (binding, start + range.start..start + range.end)),
            );
        }
        row
    }

    /// Instance comparisons preserve the alignment required by queue writes.
    fn changed_bytes(&self, next: &Self) -> Range<usize> {
        let old = self.bytes.as_chunks::<INSTANCE_BYTES>().0;
        let new = next.bytes.as_chunks::<INSTANCE_BYTES>().0;
        let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let end = if old.len() == new.len() {
            new.len()
                - old[start..]
                    .iter()
                    .zip(&new[start..])
                    .rev()
                    .take_while(|(a, b)| a == b)
                    .count()
        } else {
            new.len()
        };
        start * INSTANCE_BYTES..end * INSTANCE_BYTES
    }
}

struct RowWrite<'a> {
    layer: Layer,
    offset: u64,
    bytes: &'a [u8],
}

struct UploadPlan<'a> {
    new_slots: Option<Vec<Range<u64>>>,
    writes: Vec<RowWrite<'a>>,
}

/// Slot capacity is measured in whole instances, so every write is 4-byte
/// aligned. Repack only when a slot overflows or the grid changes height.
fn row_upload_plan<'a>(
    layer: Layer,
    slots: &[Range<u64>],
    rows: &'a [RowInstances],
    dirty: &[(usize, Range<usize>)],
) -> UploadPlan<'a> {
    let rebuild = slots.len() != rows.len()
        || dirty
            .iter()
            .any(|(i, _)| rows[*i].bytes.len() as u64 > slots[*i].end - slots[*i].start);
    let mut writes = Vec::new();
    let new_slots = if rebuild {
        let mut end = 0;
        Some(
            rows.iter()
                .enumerate()
                .map(|(i, row)| {
                    let start = end;
                    let instances = row.bytes.len() / INSTANCE_BYTES;
                    let old_capacity = slots.get(i).map_or(0, |slot| slot.end - slot.start);
                    let needed = if instances == 0 {
                        0
                    } else {
                        instances.next_power_of_two() as u64 * INSTANCE_BYTES as u64
                    };
                    end += old_capacity.max(needed);
                    start..end
                })
                .collect(),
        )
    } else {
        None
    };
    let target = new_slots.as_deref().unwrap_or(slots);
    for (i, bytes) in dirty {
        if !bytes.is_empty() {
            writes.push(RowWrite {
                layer,
                offset: target[*i].start + bytes.start as u64,
                bytes: &rows[*i].bytes[bytes.clone()],
            });
        }
    }
    UploadPlan { new_slots, writes }
}

/// Ranged terminal instances for one layer, blended into a transparent console
/// using premultiplied "over". Rows may retain old instance bytes across atlas
/// eviction; a caller must resolve and upload a row anew before each repaint.
pub struct RowText {
    text: Text,
    layer: Layer,
    slots: Vec<Range<u64>>,
    rows: Vec<RowInstances>,
}

impl RowText {
    pub fn new(
        device: &wgpu::Device,
        cache: &GlyphCache,
        format: wgpu::TextureFormat,
        layer: Layer,
    ) -> Self {
        // The fixed-function blend multiplies straight source RGB by source
        // alpha. Over a transparent clear this stores premultiplied colour,
        // with the same rounding as terminal ink on an opaque cell.
        let text = Text::new(device, cache, format);
        Self {
            text,
            layer,
            slots: Vec::new(),
            rows: Vec::new(),
        }
    }

    /// Move row-local instances with their pixels, recycling the vacated slots.
    pub fn scroll_up(&mut self, rows: usize) {
        self.slots.rotate_left(rows);
        self.rows.rotate_left(rows);
    }

    /// Replace exactly the supplied rows, including rows that became empty.
    /// The grid height is independent of how many rows changed. Returns the
    /// number of instance bytes written from the CPU.
    pub fn upload_rows(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &GlyphCache,
        size: (u32, u32),
        row_count: usize,
        updates: impl IntoIterator<Item = (usize, Vec<Quad>)>,
    ) -> usize {
        self.rows.resize_with(row_count, RowInstances::default);
        let mut dirty = Vec::new();
        for (i, quads) in updates {
            let row = RowInstances::new(size, quads);
            for &((kind, page), _) in &row.batches {
                self.text
                    .bindings
                    .entry((kind, page))
                    .or_insert_with(|| Text::bind(device, cache, &self.text.pipeline, kind, page));
            }
            let changed = self.rows[i].changed_bytes(&row);
            self.rows[i] = row;
            dirty.push((i, changed));
        }
        let plan = row_upload_plan(self.layer, &self.slots, &self.rows, &dirty);
        if let Some(slots) = plan.new_slots {
            let size = slots.last().map_or(0, |slot| slot.end);
            let buffer = (size > 0).then(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Xiu console row instances"),
                    size,
                    usage: wgpu::BufferUsages::VERTEX
                        | wgpu::BufferUsages::COPY_DST
                        | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                })
            });
            if let (Some(old), Some(new)) = (&self.text.buffer, &buffer) {
                let mut copy = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("preserve console row slots"),
                });
                for (old_slot, new_slot) in self.slots.iter().zip(&slots) {
                    if !old_slot.is_empty() {
                        copy.copy_buffer_to_buffer(
                            old,
                            old_slot.start,
                            new,
                            new_slot.start,
                            old_slot.end - old_slot.start,
                        );
                    }
                }
                // Copy before queueing patches to the new slots.
                queue.submit([copy.finish()]);
            }
            self.text.buffer = buffer;
            self.slots = slots;
        }
        let mut sent = 0;
        if let Some(buffer) = &self.text.buffer {
            for write in plan.writes {
                debug_assert_eq!(write.layer, self.layer);
                queue.write_buffer(buffer, write.offset, write.bytes);
                sent += write.bytes.len();
            }
        }
        sent
    }

    /// Draw just this row, rebinding each batch at its byte offset for WebGL 2.
    /// Returns the number of instanced draw calls recorded.
    pub fn draw_row(&self, pass: &mut wgpu::RenderPass<'_>, row: usize) -> usize {
        let batches = &self.rows[row].batches;
        if !batches.is_empty() {
            pass.set_pipeline(&self.text.pipeline);
            self.text.draw_at_offset(
                pass,
                self.text.buffer.as_ref().unwrap(),
                batches,
                self.slots[row].start,
                INSTANCE_BYTES as wgpu::BufferAddress,
            );
        }
        batches.len()
    }

    /// Number of live instances across all row slots, excluding reserved space.
    pub fn instance_count(&self) -> usize {
        self.rows
            .iter()
            .map(|row| row.bytes.len() / INSTANCE_BYTES)
            .sum()
    }
}

/// Replaces the colour inside the current scissor with transparent black.
/// Attachment load/clear operations cannot be limited by a row scissor.
pub struct RowClear(wgpu::RenderPipeline);

impl RowClear {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Xiu console row clear"),
            source: wgpu::ShaderSource::Wgsl(include_str!("text_console.wgsl").into()),
        });
        Self(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Xiu console row clear"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("clear_vs"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("clear_fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: Default::default(),
                multisample: Default::default(),
                depth_stencil: None,
                multiview_mask: None,
                cache: None,
            }),
        )
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.0);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(feature = "display-list")]
pub(crate) use page::{PageInstances, PageQuad};

#[cfg(feature = "display-list")]
mod page {
    use super::*;

    // Two origin coordinates, two edge vectors, the atlas rectangle, tint and kind.
    const PAGE_INSTANCE_BYTES: usize = 15 * 4;

    pub(crate) struct PageQuad {
        pub origin: [f32; 2],
        /// Column-major matrix mapping unit-square corners to device offsets.
        pub matrix: [f32; 4],
        pub tint: [f32; 4],
        pub placement: Placement,
    }

    impl PageQuad {
        pub fn bounds(&self) -> [f32; 4] {
            let [a, b, c, d] = self.matrix;
            [
                self.origin[0] + a.min(0.) + c.min(0.),
                self.origin[1] + b.min(0.) + d.min(0.),
                a.abs() + c.abs(),
                b.abs() + d.abs(),
            ]
        }

        fn write_instance(&self, bytes: &mut Vec<u8>, size: (u32, u32), target: [u32; 2]) {
            let (sx, sy) = (2. / size.0 as f32, -2. / size.1 as f32);
            let [a, b, c, d] = self.matrix;
            let p = self.placement;
            for v in [
                (self.origin[0] - target[0] as f32) * sx - 1.,
                (self.origin[1] - target[1] as f32) * sy + 1.,
                a * sx,
                b * sy,
                c * sx,
                d * sy,
                p.origin[0] as f32,
                p.origin[1] as f32,
                f32::from(p.size[0]),
                f32::from(p.size[1]),
            ]
            .into_iter()
            .chain(self.tint)
            {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            let kind = if p.kind == Kind::Mask { 1u32 } else { 2 };
            bytes.extend_from_slice(&kind.to_le_bytes());
        }
    }

    /// The glyphs of one frame. Each frame has its own allocation, so recording another one in the
    /// same submit cannot replace the instance bytes or mask origin that an earlier pass refers to.
    pub(crate) struct PageInstances {
        buffer: Option<wgpu::Buffer>,
        bytes: Vec<u8>,
        /// By the pipeline, the mask and where the attachment is in it.
        clips: HashMap<(wgpu::RenderPipeline, wgpu::TextureView, [i32; 4]), wgpu::BindGroup>,
    }

    impl PageInstances {
        /// With room for so many glyphs.
        pub fn new(device: &wgpu::Device, count: usize) -> Self {
            Self {
                buffer: (count > 0).then(|| {
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("Xiu page text instances"),
                        size: (count * PAGE_INSTANCE_BYTES) as u64,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                }),
                bytes: Vec::with_capacity(count * PAGE_INSTANCE_BYTES),
                clips: HashMap::new(),
            }
        }

        /// Hands the glyphs over. Before the commands are submitted.
        pub fn upload(self, queue: &wgpu::Queue) {
            if let Some(buffer) = &self.buffer
                && !self.bytes.is_empty()
            {
                queue.write_buffer(buffer, 0, &self.bytes);
            }
        }
    }

    impl Text {
        pub(crate) fn new_page(
            device: &wgpu::Device,
            cache: &GlyphCache,
            format: wgpu::TextureFormat,
        ) -> Self {
            Self::with_shader(
                device,
                cache,
                format,
                concat!(
                    include_str!("text_page.wgsl"),
                    "fn sample_glyph(v: Vertex) -> vec4f ",
                    include_str!("text_colour.wgsl"),
                    include_str!("page_clip.wgsl"),
                ),
                Some(wgpu::VertexBufferLayout {
                    array_stride: PAGE_INSTANCE_BYTES as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0=>Float32x2, 1=>Float32x4, 2=>Float32x4, 3=>Float32x4, 4=>Uint32],
                }),
            )
        }

        /// Bytes in this allocation, including its immutable clip uniform.
        pub(crate) fn page_bytes(count: usize) -> usize {
            count.saturating_mul(PAGE_INSTANCE_BYTES).saturating_add(16)
        }

        /// Returns the number of draw calls.
        #[allow(clippy::too_many_arguments)]
        pub(crate) fn draw_page(
            &mut self,
            device: &wgpu::Device,
            cache: &GlyphCache,
            instances: &mut PageInstances,
            pass: &mut wgpu::RenderPass<'_>,
            size: (u32, u32),
            quads: &[PageQuad],
            target_origin: [u32; 2],
            mask: Option<(&wgpu::TextureView, [u32; 2])>,
        ) -> usize {
            let start = instances.bytes.len() as u64;
            let mut batches: Vec<Batch> = Vec::new();
            for (i, quad) in quads.iter().enumerate() {
                let binding = (quad.placement.kind, quad.placement.page);
                if let Some((last, range)) = batches.last_mut()
                    && *last == binding
                {
                    range.end += 1;
                } else {
                    self.bindings.entry(binding).or_insert_with(|| {
                        Self::bind(device, cache, &self.pipeline, binding.0, binding.1)
                    });
                    batches.push((binding, i as u32..i as u32 + 1));
                }
                quad.write_instance(&mut instances.bytes, size, target_origin);
            }
            let (view, offset) = if let Some((view, origin)) = mask {
                (
                    view,
                    [
                        target_origin[0] as i32 - origin[0] as i32,
                        target_origin[1] as i32 - origin[1] as i32,
                        1,
                        0,
                    ],
                )
            } else {
                (
                    cache
                        .view(device, Kind::Mask)
                        .expect("same renderer device"),
                    [0; 4],
                )
            };
            let key = (self.pipeline.clone(), view.clone(), offset);
            let clip = instances.clips.entry(key).or_insert_with(|| {
                let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Xiu glyph mask origin"),
                    contents: &offset.map(i32::to_le_bytes).concat(),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Xiu glyph coverage clip"),
                    layout: &self.pipeline.get_bind_group_layout(1),
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: uniform.as_entire_binding(),
                        },
                    ],
                })
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(1, &*clip, &[]);
            if let Some(buffer) = &instances.buffer {
                self.draw_at_offset(
                    pass,
                    buffer,
                    &batches,
                    start,
                    PAGE_INSTANCE_BYTES as wgpu::BufferAddress,
                );
            }
            batches.len()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(x: usize, y: usize, level: f32) -> Quad {
        Quad {
            rect: [x as f32, y as f32, 1., 1.],
            tint: [level, 0., 0., 1.],
            placement: None,
        }
    }

    #[test]
    fn row_uploads_touch_only_the_changed_slot_on_a_200_by_60_grid() {
        let size = (200, 60);
        let mut rows: Vec<_> = (0..60)
            .map(|y| RowInstances::new(size, (0..200).map(|x| solid(x, y, 0.)).collect()))
            .collect();
        for layer in [Layer::Back, Layer::Text, Layer::Front] {
            let all: Vec<_> = (0..60).map(|i| (i, 0..200 * INSTANCE_BYTES)).collect();
            let plan = row_upload_plan(layer, &[], &rows, &all);
            assert_eq!(plan.writes.len(), 60);
            let slots = plan.new_slots.unwrap();
            let i = 23;
            let offset = (i * 256 * INSTANCE_BYTES) as u64;
            assert_eq!(slots[i], offset..offset + (256 * INSTANCE_BYTES) as u64);
            rows[i] = RowInstances::new(size, (0..200).map(|x| solid(x, i, 1.)).collect());
            let plan = row_upload_plan(layer, &slots, &rows, &[(i, 0..200 * INSTANCE_BYTES)]);
            assert!(plan.new_slots.is_none());
            let [write] = plan.writes.as_slice() else {
                panic!("expected a single row write")
            };
            assert_eq!(
                (write.layer, write.offset, write.bytes.len()),
                (layer, offset, 200 * INSTANCE_BYTES)
            );
            assert_eq!(write.bytes, rows[i].bytes);
            assert!(row_upload_plan(layer, &slots, &rows, &[]).writes.is_empty());
        }
    }

    #[test]
    fn outgrowing_a_slot_uploads_only_the_new_instances() {
        let mut rows: Vec<_> = (0..3)
            .map(|y| RowInstances::new((4, 3), vec![solid(0, y, 1.)]))
            .collect();
        let slots = row_upload_plan(Layer::Text, &[], &rows, &[(1, 0..INSTANCE_BYTES)])
            .new_slots
            .unwrap();
        rows[1] = RowInstances::new((4, 3), (0..3).map(|x| solid(x, 1, 1.)).collect());
        let plan = row_upload_plan(
            Layer::Text,
            &slots,
            &rows,
            &[(1, INSTANCE_BYTES..3 * INSTANCE_BYTES)],
        );
        let stride = INSTANCE_BYTES as u64;
        let slots = plan.new_slots.unwrap();
        assert_eq!(
            slots,
            [0..stride, stride..5 * stride, 5 * stride..6 * stride]
        );
        let [write] = plan.writes.as_slice() else {
            panic!("expected only the new instances")
        };
        assert_eq!(write.offset, slots[1].start + stride);
        assert_eq!(write.bytes, &rows[1].bytes[INSTANCE_BYTES..]);
        rows[1] = RowInstances::default();
        let empty = row_upload_plan(Layer::Text, &slots, &rows, &[(1, 0..0)]);
        assert!(empty.new_slots.is_none() && empty.writes.is_empty());
    }

    #[test]
    fn a_console_row_draws_a_box_above_the_glyphs_before_it_and_below_those_after_it() {
        let mut glyph = solid(0, 0, 1.);
        glyph.placement = Some(Placement {
            kind: Kind::Mask,
            page: 0,
            origin: [5, 3],
            size: [1, 1],
            left: 0,
            top: 0,
        });
        let row = RowInstances::new((2, 1), vec![solid(0, 0, 0.), glyph, solid(1, 0, 1.), glyph]);
        let page = (Kind::Mask, 0);
        assert_eq!(row.batches, [(page, 0..2), (page, 2..4)]);
        let kinds: Vec<_> = row
            .bytes
            .as_chunks::<INSTANCE_BYTES>()
            .0
            .iter()
            .map(|q| u32::from_le_bytes(q[48..52].try_into().unwrap()))
            .collect();
        assert_eq!(kinds, [0, 1, 0, 1]);
    }

    #[test]
    fn ranged_gpu_buffer_contains_the_planned_bytes_after_edit_and_growth() {
        let Some(gpu) = crate::headless_device() else {
            return;
        };
        let device = &gpu.device;
        let queue = &gpu.queue;
        let cache = GlyphCache::new(device, queue, 5 * 64 * 64).unwrap();
        let mut text = RowText::new(device, &cache, wgpu::TextureFormat::Rgba8Unorm, Layer::Text);
        let size = (4, 3);
        let make_row = |n, y, value| (0..n).map(|x| solid(x, y, value)).collect::<Vec<_>>();
        let read_buffer = |text: &RowText| {
            let buffer = text.text.buffer.as_ref().unwrap();
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("read console row instances"),
                size: buffer.size(),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, buffer.size());
            queue.submit([encoder.finish()]);
            let (send, recv) = std::sync::mpsc::channel();
            staging.map_async(wgpu::MapMode::Read, .., move |r| send.send(r).unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            recv.recv().unwrap().unwrap();
            let bytes = staging.get_mapped_range(..).unwrap().to_vec();
            staging.unmap();
            bytes
        };
        text.upload_rows(
            device,
            queue,
            &cache,
            size,
            3,
            (0..3).map(|y| (y, make_row(1, y, 0.))),
        );
        for n in [1, 3] {
            let sent = text.upload_rows(device, queue, &cache, size, 3, [(1, make_row(n, 1, 1.))]);
            assert_eq!(sent, if n == 1 { 1 } else { 2 } * INSTANCE_BYTES);
            let actual = read_buffer(&text);
            for (i, slot) in text.slots.iter().enumerate().take(3) {
                let (count, value) = if i == 1 { (n, 1.) } else { (1, 0.) };
                let expected = terminal_batches(size, make_row(count, i, value)).0;
                let offset = slot.start as usize;
                assert_eq!(
                    &actual[offset..offset + expected.len()],
                    expected,
                    "row {i}, length {n}"
                );
            }
        }
    }
    #[test]
    fn interleaved_terminal_pages_draw_once_per_binding() {
        use Kind::{Colour, Mask};

        let glyph = |kind, page, x| Placement {
            kind,
            page,
            origin: [x, 0],
            size: [1, 1],
            left: 0,
            top: 0,
        };
        let placements = [
            None, // solid box underneath the glyphs
            Some(glyph(Mask, 2, 1)),
            Some(glyph(Mask, 1, 2)),
            Some(glyph(Colour, 0, 3)),
            Some(glyph(Mask, 0, 4)),
            Some(glyph(Mask, 2, 5)),
            Some(glyph(Mask, 0, 6)),
            Some(glyph(Mask, 1, 7)),
        ];
        let quad = |placement| Quad {
            placement,
            rect: [0., 0., 1., 1.],
            tint: [1.; 4],
        };
        let (bytes, batches) = terminal_batches((8, 1), placements.map(quad));
        assert_eq!(
            batches,
            [
                ((Mask, 0), 0..3),
                ((Mask, 1), 3..5),
                ((Mask, 2), 5..7),
                ((Colour, 0), 7..8),
            ]
        );
        // Each atlas x identifies the original quad; the solid box has x zero.
        let atlas_x: Vec<_> = bytes
            .as_chunks::<INSTANCE_BYTES>()
            .0
            .iter()
            .map(|instance| f32::from_le_bytes(instance[16..20].try_into().unwrap()) as u32)
            .collect();
        assert_eq!(atlas_x, [0, 4, 6, 2, 7, 1, 5, 3]);

        // Without a cursor or underline, input starts on page two. Page zero still draws first.
        let masks = placements
            .into_iter()
            .filter(|p| p.is_some_and(|p| p.kind == Mask));
        let (_, batches) = terminal_batches((8, 1), masks.map(quad));
        assert_eq!(
            batches,
            [((Mask, 0), 0..2), ((Mask, 1), 2..4), ((Mask, 2), 4..6)]
        );
    }
}

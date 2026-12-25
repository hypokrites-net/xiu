//! Damage is relative to the pixels in one persistent console, independent of its panel.

use crate::CellLook;
use crate::scene::{self, PanelUniform, Sampling};
use crate::viewport::{Row, RowCache, Viewport, matches_in};
use std::ops::Range;
use wgpu::util::DeviceExt;
use xiu_core::scene::{Camera, Pose};
use xiu_term::select::{Match, Selection};
use xiu_term::{CursorShape, Term};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Repaint {
    None,
    Rows(Vec<usize>),
    Scroll { up: usize, rows: Vec<usize> },
    All,
}

impl Repaint {
    pub(crate) fn rows(&self, count: usize) -> impl Iterator<Item = usize> + '_ {
        let all = if *self == Self::All { 0..count } else { 0..0 };
        let rows: &[usize] = match self {
            Self::Rows(rows) | Self::Scroll { rows, .. } => rows,
            _ => &[],
        };
        all.chain(rows.iter().copied())
    }

    pub(crate) fn scroll(&self) -> usize {
        match self {
            Self::Scroll { up, .. } => *up,
            _ => 0,
        }
    }
}

#[derive(Debug, PartialEq)]
struct SurfaceState {
    identity: u64,
    grid: (usize, usize),
    size: (u32, u32),
    scale: f64,
    screen_revision: u32,
    scroll_top: Option<u64>,
    history_epoch: u64,
    times: Option<u64>,
    palette: [[u8; 3]; 256],
    defaults: ([u8; 3], [u8; 3], [u8; 3]),
    explicit_background: bool,
    reverse: bool,
}

impl SurfaceState {
    fn new(term: &Term, look: CellLook, size: (u32, u32), scale: f64, view: Viewport) -> Self {
        Self {
            identity: look.identity,
            grid: (term.cols(), term.rows()),
            size,
            scale,
            screen_revision: if view.top.is_none() {
                term.screen_revision()
            } else {
                0
            },
            scroll_top: view.top,
            history_epoch: view.extras.history_epoch,
            times: view.extras.times,
            palette: std::array::from_fn(|i| term.palette(i as u8)),
            defaults: term.default_colors(),
            explicit_background: term.background_override().is_some(),
            reverse: term.modes().reverse,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Cursor {
    row: usize,
    ink: CursorInk,
}

#[derive(Debug, PartialEq, Eq)]
struct CursorInk {
    col: usize,
    shape: Option<CursorShape>,
    focused: bool,
    preedit: String,
}

impl Cursor {
    fn new(term: &Term, look: CellLook, view: Viewport) -> Self {
        let (shape, blinks) = term.cursor_style();
        let visible = look.shows_cursor(term, view.extras.focused, blinks);
        Self {
            row: view.cursor_row(term).unwrap_or(usize::MAX),
            ink: CursorInk {
                col: term.cursor().col,
                shape: visible.then_some(shape),
                focused: view.extras.focused,
                preedit: view.extras.preedit.to_owned(),
            },
        }
    }

    fn on_row(&self, row: usize) -> Option<&CursorInk> {
        (row == self.row && (self.ink.shape.is_some() || !self.ink.preedit.is_empty()))
            .then_some(&self.ink)
    }
}

#[derive(Debug)]
pub(crate) struct Painted {
    surface: SurfaceState,
    cursor: Cursor,
    first_line: u64,
    selection: Option<Selection>,
    matches: Vec<Match>,
    current_match: Option<Match>,
    arrivals: Vec<u64>,
    rows: Vec<u32>,
    screen_damage: u32,
    /// A history row is immutable. Keep a visual key only for the live suffix of
    /// a scrolled frame, where a line can subsequently migrate into history.
    live: Vec<u64>,
    new_output: bool,
}

impl Painted {
    pub(crate) fn cells_changed(
        &self,
        term: &Term,
        view: Viewport,
        row: usize,
        old: usize,
        source: impl FnOnce() -> u64,
    ) -> bool {
        if view.extras.times.is_some() && self.arrivals[old] != view.arrival(term, row) {
            return true;
        }
        if view.top.is_none() {
            return term.row(row).damage != self.rows[old];
        }
        let old_history = term.rows() - self.live.len();
        match (old.checked_sub(old_history), view.screen_row(row)) {
            (None, None) => false,
            (None, Some(_)) => true,
            (Some(old), Some(live))
                if old == live
                    && term.screen_damage() == self.screen_damage
                    && term.row(live).damage == self.rows[old] =>
            {
                false
            }
            (Some(old), _) => source() != self.live[old],
        }
    }

    #[cfg(test)]
    pub(crate) fn capture(term: &Term, look: CellLook, size: (u32, u32), scale: f64) -> Self {
        Self::capture_view(
            term,
            look,
            size,
            scale,
            Viewport::new(term, Default::default()),
        )
    }

    pub(crate) fn capture_view(
        term: &Term,
        look: CellLook,
        size: (u32, u32),
        scale: f64,
        view: Viewport,
    ) -> Self {
        Self {
            surface: SurfaceState::new(term, look, size, scale, view),
            cursor: Cursor::new(term, look, view),
            first_line: view.first_line,
            selection: term.selection().copied(),
            matches: matches_in(
                view.extras.matches,
                view.first_line,
                view.first_line + term.rows() as u64 - 1,
            )
            .to_vec(),
            current_match: view.extras.current_match,
            arrivals: if view.extras.times.is_some() {
                (0..term.rows()).map(|r| view.arrival(term, r)).collect()
            } else {
                Vec::new()
            },
            rows: (0..term.rows()).map(|r| term.row(r).damage).collect(),
            screen_damage: term.screen_damage(),
            live: if view.top.is_some() {
                (0..term.rows() - view.history_rows)
                    .map(|r| Row::screen(term, r).pixels_key(term))
                    .collect()
            } else {
                Vec::new()
            },
            new_output: view.top.is_some() && view.extras.new_output,
        }
    }
}

#[cfg(test)]
pub(crate) fn damage_plan(
    last: Option<&Painted>,
    term: &Term,
    look: CellLook,
    size: (u32, u32),
    scale: f64,
) -> Repaint {
    view_damage(
        last,
        term,
        look,
        size,
        scale,
        Viewport::new(term, Default::default()),
        &mut RowCache::default(),
    )
}

pub(crate) fn view_damage(
    last: Option<&Painted>,
    term: &Term,
    look: CellLook,
    size: (u32, u32),
    scale: f64,
    view: Viewport,
    cache: &mut RowCache,
) -> Repaint {
    let Some(last) = last else {
        return Repaint::All;
    };
    if last.surface != SurfaceState::new(term, look, size, scale, view) {
        return Repaint::All;
    }
    let up = if view.top.is_none() {
        // A live primary scroll preserves the absolute numbers of surviving lines.
        // A provisional grapheme can undo a scroll, in which case rebuild.
        let Some(up) = view.first_line.checked_sub(last.first_line) else {
            return Repaint::All;
        };
        if up >= term.rows() as u64 || (up == 0 && term.screen_damage() != last.screen_damage) {
            return Repaint::All;
        }
        up as usize
    } else {
        0
    };
    let cursor = Cursor::new(term, look, view);
    let mark = last.new_output != (view.top.is_some() && view.extras.new_output);
    // Selection changes no cells. Compare row spans even on immutable history,
    // leaving wide-cell expansion to the rows that actually need painting.
    let selection = term.selection();
    let rows: Vec<_> = (0..term.rows())
        .filter(|&r| {
            let old = r + up;
            if old >= term.rows()
                || cursor.on_row(r) != last.cursor.on_row(old)
                || mark && r + 1 == term.rows()
            {
                return true;
            }
            if !last.matches.is_empty() || !view.extras.matches.is_empty() {
                let line = view.first_line + r as u64;
                if matches_in(&last.matches, line, line)
                    != matches_in(view.extras.matches, line, line)
                    || (last.current_match != view.extras.current_match
                        && [last.current_match, view.extras.current_match]
                            .into_iter()
                            .flatten()
                            .any(|m| (m.start.line..=m.end.line).contains(&line)))
                {
                    return true;
                }
            }
            if last
                .selection
                .as_ref()
                .and_then(|s| s.columns(last.first_line + old as u64))
                != selection.and_then(|s| s.columns(view.first_line + r as u64))
            {
                return true;
            }
            last.cells_changed(term, view, r, old, || {
                cache.visible(term, look.identity, view, r).pixels_key(term)
            })
        })
        .collect();
    if up != 0 {
        Repaint::Scroll { up, rows }
    } else if rows.is_empty() {
        Repaint::None
    } else {
        Repaint::Rows(rows)
    }
}

pub(crate) fn row_band(row: usize, top: u32, cell_height: u32, height: u32) -> Range<u32> {
    let y = top.saturating_add((row as u32).saturating_mul(cell_height));
    y.min(height)..y.saturating_add(cell_height).min(height)
}

pub(crate) struct Console {
    pub(crate) texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    scroll: Option<wgpu::Texture>,
    flat: wgpu::BindGroup,
    filtered: wgpu::BindGroup,
    pub(crate) mips_valid: bool,
    mips: Vec<Mip>,
}

impl Console {
    pub(crate) fn scroll_up(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        top: u32,
        offset: u32,
        height: u32,
    ) {
        let scratch = self.scroll.get_or_insert_with(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("console scroll copy"),
                size: self.texture.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.texture.format(),
                usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        });
        let extent = wgpu::Extent3d {
            width: self.texture.width(),
            height,
            depth_or_array_layers: 1,
        };
        let console_at = |y| wgpu::TexelCopyTextureInfo {
            origin: wgpu::Origin3d { x: 0, y, z: 0 },
            ..self.texture.as_image_copy()
        };
        // The source and destination overlap, so the two copies use a separate texture.
        encoder.copy_texture_to_texture(console_at(top + offset), scratch.as_image_copy(), extent);
        encoder.copy_texture_to_texture(scratch.as_image_copy(), console_at(top), extent);
    }
}

struct Mip {
    target: wgpu::TextureView,
    source: wgpu::BindGroup,
}

pub(crate) struct PanelPass {
    pipeline: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    uniform: PanelUniform,
    downsample: wgpu::RenderPipeline,
    linear: wgpu::Sampler,
}

impl PanelPass {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let pipeline = |label, wgsl: &'static str, blend, depth_stencil| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(wgsl.into()),
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: None,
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
                depth_stencil,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        // Every flat camera has the same projection and visible axes.
        let camera = Camera::new((1, 1), Pose::FLAT).unwrap();
        let uniform = PanelUniform::new(&camera);
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("panel transform"),
            contents: &uniform.bytes(),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        Self {
            pipeline: pipeline(
                "console panel",
                scene::SHADER,
                Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                Some(scene::depth_state()),
            ),
            buffer,
            uniform,
            downsample: pipeline(
                "console downsample",
                include_str!("console.wgsl"),
                None,
                None,
            ),
            linear: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("console box average"),
                min_filter: wgpu::FilterMode::Linear,
                mag_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
        }
    }

    pub(crate) fn create_console(
        &self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        anisotropy: u16,
    ) -> Console {
        let sampling = Sampling::new(size, anisotropy);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("console pixels"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: sampling.levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let level = |base_mip_level| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let view = level(0);
        let bind = |view: &wgpu::TextureView, sampler: &wgpu::Sampler| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("panel pixels and transform"),
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            })
        };
        let flat = bind(&view, &device.create_sampler(&sampling.flat));
        let filtered = bind(
            &texture.create_view(&Default::default()),
            &device.create_sampler(&sampling.filtered),
        );
        let mut mips = Vec::new();
        for i in 1..texture.mip_level_count() {
            let previous = mips.last().map_or(&view, |m: &Mip| &m.target);
            let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("previous console mip"),
                layout: &self.downsample.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(previous),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.linear),
                    },
                ],
            });
            mips.push(Mip {
                target: level(i),
                source,
            });
        }
        Console {
            texture,
            view,
            scroll: None,
            flat,
            filtered,
            mips_valid: false,
            mips,
        }
    }

    /// The panel's transform, for a pass that draws the console in the panel's place.
    pub(crate) fn transform(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    pub(crate) fn update(&mut self, queue: &wgpu::Queue, camera: &Camera) -> bool {
        let mut wrote = false;
        self.uniform.update(camera, |bytes| {
            queue.write_buffer(&self.buffer, 0, bytes);
            wrote = true;
        });
        wrote
    }

    /// Each pass reads exactly the preceding level.
    pub(crate) fn encode_mips(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        console: &mut Console,
    ) -> usize {
        if console.mips_valid {
            return 0;
        }
        for mip in &console.mips {
            let attachment = wgpu::RenderPassColorAttachment {
                view: &mip.target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("downsample console mip"),
                color_attachments: &[Some(attachment)],
                ..Default::default()
            });
            pass.set_pipeline(&self.downsample);
            pass.set_bind_group(0, &mip.source, &[]);
            pass.draw(0..4, 0..1);
        }
        console.mips_valid = true;
        console.mips.len()
    }

    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, console: &Console, flat: bool) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(
            0,
            if flat {
                &console.flat
            } else {
                &console.filtered
            },
            &[],
        );
        pass.draw(0..4, 0..1);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod gpu;

#[cfg(test)]
mod mips;

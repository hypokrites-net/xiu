//! The text of a tab switched on and off as an old tube television does it. On: the electron
//! beam's dot stands in the middle for a moment; from it the picture opens, its width evenly and
//! its height by a constant factor in equal times, so its corners run along a curve like a
//! parabola until both fill the tab at the same moment; then it settles from a little too bright,
//! with scan lines and one brighter band running over it, to the clear picture. Off is exactly
//! the same backwards, down to the dot, and the dot goes out.
//!
//! What is lit is the picture's own light. While the lit area is a line, each of its columns
//! shows the light of that whole column of the picture, added up (in linear light, then bent by a
//! tone curve): bright, toward white, where the text is dense, faint where there is little, in
//! the colour of what is there, with a glow around it. The light is kept, so the lower the area
//! the brighter. As it grows, the picture itself comes through, and from a third of the height on
//! it is the picture alone, pressed into the area. Nothing is random and nothing is made up:
//! every unevenness comes from the pixels of the picture that is about to be shown (or, going
//! off, that is shown), so the same picture gives the same frames, and a text that changes is
//! followed with the next frame. Black stays black; an empty tab gives only the dim ground of
//! the line and the beam.
//!
//! What is drawn is a function of one number, the level (0 dark, 1 the clear picture:
//! `xiu_core::overlay::Tube` moves it), so any moment can be drawn, and turning round half-way
//! shows no jump. While it moves, the graphics card adds the columns up into one row and draws
//! the lit area from it in place of the panel's own pass ([`TubePass`]); at rest neither is
//! drawn, and nothing of it is made before the first switch.
//!
//! The beam is not steady while the circuits come up, nor while the supply falls away
//! (`xiu_core::overlay::Beam` reckons where they have it from the time and the number of the
//! switch; here it is drawn, in the same pass). The beam, and with it the dot, the line and the
//! picture, stands a little off its place; the line's ends and its height are a little past their
//! mark; with the high voltage under its mark the picture is a little too large and darker
//! ([`DARKER`]), the more so the more light it has; and the rows are shifted sideways by the wave
//! of the hunting oscillator and by the hum's bend, so the picture's edges are ragged for a
//! moment. A row is shifted by a share of the sweep, which is as far open as the line is long:
//! the dot alone has no rows, and only the beam's own place moves it. Where a shifted row leaves
//! the tab bare nothing is lit: the text is never read from outside its own picture. A steady
//! beam is drawn exactly as it was before there was any of this.
//!
//! Brightness. The light the effect adds is kept inside the usual limits for photosensitive
//! people (a flash is a change of a tenth of full relative luminance over a quarter of the view):
//! the beam's dot and its ring are a few pixels, the line is bright only while it is low, its
//! ground stays far under a tenth of full luminance ([`GROUND`]), and the picture is never more
//! than a little brighter than it is ([`GAIN`], [`BAND`]): by less than a tenth of full light
//! anywhere, and never white where it is not, so a tab with a light ground is not driven to
//! white. The mean brightness rises once and falls once over a switch. The shaking beam takes
//! light away (the picture under a low voltage is darker) and gives it back while the picture
//! still opens; all it adds is what the lit area gains while its ends and its height are past
//! their mark, under four thousandths of the tab's area.

use wgpu::util::DeviceExt;
use xiu_core::overlay::{Beam, HUNT_ROWS, Moment};

/// The level up to which only the beam's dot is there.
pub const BEAM: f64 = 0.11;
/// The level at which the lit area fills the tab.
pub const OPEN: f64 = 0.87;
/// The level from which the scan lines, the glow and the extra brightness fade.
pub const SETTLE: f64 = 0.75;

/// Half the lit area's width where it starts, at scale 1, in pixels.
pub const DOT_PX: f64 = 3.0;
/// Half the lit area's height where it starts (one line), at scale 1, in pixels.
pub const LINE_PX: f64 = 1.25;
/// How far the glow around the lit area reaches at scale 1 (where it has fallen to 1/e), in
/// pixels.
pub const HALO_PX: f64 = 6.0;
/// The reach of the beam's white core and of its softer ring at scale 1, in pixels.
pub const BEAM_CORE_PX: f64 = 2.5;
pub const BEAM_RING_PX: f64 = 6.0;
/// A scan line's height at scale 1, in pixels.
pub const PITCH_PX: f64 = 3.0;
/// How much brighter the picture is before it settles.
pub const GAIN: f64 = 1.3;
/// The dim ground of the line where the picture is black, as an sRGB level (a relative
/// luminance of 0.02); gone when the picture is open.
pub const GROUND: f64 = 0.16;
/// The shares of the tab's height between which the picture itself comes through the light of
/// its columns: under the first only the columns' light, from the second on only the picture.
pub const PICTURE_FROM: f64 = 0.05;
pub const PICTURE_BY: f64 = 1.0 / 3.0;
/// The share of the tab's height up to which the line is as bright as it gets (its densest
/// column near white); from there its light falls to the light kept, reached at [`PICTURE_BY`].
pub const LINE_BRIGHT: f64 = 0.03;
/// How much the scale of the pressed light is bent at most: with every row of the tab in one
/// pixel the mean light is shown at the power 1 less this.
pub const BEND: f64 = 0.65;
/// How deep the scan lines are before it settles.
pub const SCAN: f64 = 0.45;
/// How much brighter the band that runs over the picture makes it.
pub const BAND: f64 = 0.35;
/// How many times what the picture is too large, with the high voltage under its mark, it is
/// darker: too large by 0.6 % at the most, so darker by under a twentieth.
pub const DARKER: f64 = 8.0;

/// What one level looks like: the numbers the pass is given (`tube.wgsl` names each).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub half: (f64, f64),
    pub gain: f64,
    pub ground: f64,
    pub scan: f64,
    pub band: f64,
    pub band_gain: f64,
    pub glow: f64,
    pub beam: f64,
    /// How much of the lit area is there at all: at level 0 nothing.
    pub fade: f64,
    /// How much of the lit area is the picture itself, not only the light of its columns.
    pub picture: f64,
    /// The power the mean light of the rows pressed into one pixel is shown at: 1 for one row,
    /// less the more rows there are.
    pub bend: f64,
    /// How far the line's light has fallen from its brightest to the light kept.
    pub low: f64,
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Look {
    /// The look at `level` (0 dark, 1 the clear picture) on a panel of `size` pixels at `scale`.
    pub fn at(level: f64, size: (u32, u32), scale: f64) -> Look {
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let (w, h) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
        let dot = (DOT_PX * scale / w).min(0.5);
        let line = (LINE_PX * scale / h).min(0.5);
        let settled = (level - SETTLE) / (1.0 - SETTLE);
        let left = 1.0 - smooth(settled);
        let mut look = Look {
            half: (dot, line),
            gain: 1.0 + (GAIN - 1.0) * left,
            ground: GROUND,
            scan: SCAN * left,
            band: 0.02 + 1.13 * settled.clamp(0.0, 1.0),
            band_gain: BAND * left,
            glow: 1.0,
            beam: 1.0,
            fade: 1.0,
            picture: 0.0,
            bend: 1.0,
            low: 0.0,
        };
        if level <= BEAM {
            // the dot glows up, then stands alone
            look.beam = smooth(level / (0.6 * BEAM));
            look.fade = look.beam;
        } else if level < OPEN {
            // the width evenly, the height by the same factor in equal steps
            let t = (level - BEAM) / (OPEN - BEAM);
            look.half = (dot + (0.5 - dot) * t, line * (0.5 / line).powf(t));
            look.glow = (1.0 - t).powi(2);
            look.beam = (1.0 - t / 0.4).max(0.0).powi(2);
        } else {
            look.half = (0.5, 0.5);
            look.glow = 0.0;
            look.beam = 0.0;
        }
        look.ground = GROUND * look.glow;
        let share = 2.0 * look.half.1;
        look.picture = smooth((share - PICTURE_FROM) / (PICTURE_BY - PICTURE_FROM));
        look.bend = 1.0 + BEND * share.ln() / h.max(2.0).ln();
        // The line's light is kept while the lit area grows: over an area so many times that
        // of its brightest moment it is that many times weaker, less what the picture's own
        // light has come to (all of it at a third of the height). So all the light there is
        // only grows while it opens.
        let area = |share: f64| {
            let t = if line < 0.5 {
                ((share / (2.0 * line)).ln() / (0.5 / line).ln()).clamp(0.0, 1.0)
            } else {
                1.0
            };
            2.0 * (dot + (0.5 - dot) * t) * share
        };
        let (bright, by) = (area(LINE_BRIGHT), area(PICTURE_BY));
        look.low = if share <= LINE_BRIGHT {
            0.0
        } else if share >= PICTURE_BY || by <= bright {
            1.0
        } else {
            let lit = 4.0 * look.half.0 * look.half.1;
            ((1.0 - bright / lit) / (1.0 - bright / by)).clamp(0.0, 1.0)
        };
        look
    }

    /// Half the lit area's width and height as the pass is given them, as shares of the
    /// panel's: the line's ends and its height past their mark where the circuits have them,
    /// but never under half of what the lit area starts with (something of it is always there).
    pub fn lit_half(&self, beam: &Beam, size: (u32, u32), scale: f64) -> (f64, f64) {
        let (w, h) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
        let least = |px: f64, side: f64| 0.5 * (px * scale / side).min(0.5);
        (
            (self.half.0 + beam.past.0).max(least(DOT_PX, w)),
            (self.half.1 + beam.past.1).max(least(LINE_PX, h)),
        )
    }

    /// Whether the picture is drawn from the letters' shapes at this moment ([`crate::letters`]):
    /// while the picture itself is lit and is pressed, in its width or in its height. Open,
    /// it is the still picture, pixel for pixel.
    pub fn pressed(&self, beam: &Beam, size: (u32, u32), scale: f64) -> bool {
        let half = self.lit_half(beam, size, scale);
        self.picture > 0.0 && (half.0 < 0.5 || half.1 < 0.5)
    }

    /// How far the pressed picture is blended as light for a lit area of `half`: not at all
    /// open, all of it once a pixel stands for four (`tube.wgsl` reckons the same).
    pub fn even(half: (f64, f64)) -> f64 {
        ((0.25 / (half.0 * half.1) - 1.0) / 3.0).clamp(0.0, 1.0)
    }

    /// The pass's uniform, with the beam where the circuits have it: `dim` is how much of what
    /// is behind the lit area is covered, `linear` whether the target takes linear light.
    pub fn uniform(
        &self,
        beam: &Beam,
        size: (u32, u32),
        scale: f64,
        dim: f32,
        linear: bool,
    ) -> [f32; 32] {
        let (w, h) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
        let half = self.lit_half(beam, size, scale);
        // the beam off its place by shares of the smaller side
        let side = w.min(h);
        // The rows by shares of the sweep's width, and the sweep is as far open as the line is
        // long: all the tab's width when the picture is open. The dot alone has no rows, so
        // nothing moves it but the beam's own place.
        let dot = (DOT_PX * scale / w).min(0.5);
        let sweep = if dot < 0.5 {
            ((self.half.0 - dot) / (0.5 - dot)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let rows = sweep * w;
        [
            size.0 as f32,
            size.1 as f32,
            half.0 as f32,
            half.1 as f32,
            self.gain as f32,
            self.ground as f32,
            self.scan as f32,
            (PITCH_PX * scale) as f32,
            self.band as f32,
            self.band_gain as f32,
            self.glow as f32,
            (HALO_PX * scale) as f32,
            self.beam as f32,
            (BEAM_CORE_PX * scale) as f32,
            (BEAM_RING_PX * scale) as f32,
            dim,
            f32::from(u8::from(linear)),
            self.fade as f32,
            self.picture as f32,
            self.bend as f32,
            self.low as f32,
            DARKER as f32,
            HUNT_ROWS as f32,
            // whether the picture was drawn pressed from the letters' shapes: the pass says so
            0.,
            (beam.off.0 * side) as f32,
            (beam.off.1 * side) as f32,
            beam.swell.0 as f32,
            beam.swell.1 as f32,
            (beam.hunt.0 * rows) as f32,
            (beam.hunt.1 * rows) as f32,
            (beam.hum.0 * rows) as f32,
            (beam.hum.1 * rows) as f32,
        ]
    }
}

fn bytes(uniform: [f32; 32]) -> [u8; 128] {
    let mut bytes = [0; 128];
    for (word, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(uniform) {
        *word = value.to_le_bytes();
    }
    bytes
}

/// What the pass draws from, for one console: the row its columns are added up into, and both
/// passes' bindings.
struct Bound {
    row: wgpu::TextureView,
    columns: wgpu::BindGroup,
    lit: wgpu::BindGroup,
    /// The picture pressed from the letters' shapes that is bound; none: the stand-in is.
    pressed: Option<wgpu::TextureView>,
}

/// Where in the uniform the pass says that the pressed picture was drawn (`shapes` in
/// `tube.wgsl`).
const SHAPES: usize = 23;

/// The two passes: the picture's columns added up into one row, and the lit area drawn from it
/// (with the panel's own vertex stage and depth test, so a turned panel is switched as a flat
/// one); their numbers, and the console's pixels bound to them.
pub(crate) struct TubePass {
    columns: wgpu::RenderPipeline,
    lit: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    bound: Option<Bound>,
    linear: bool,
    /// One pixel that stands in for the pressed picture while there is none.
    no_shapes: wgpu::TextureView,
}

/// The row the columns are added up into: 8 bits on the bent scale of the shader.
const ROW: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

impl TubePass {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tube"),
            source: wgpu::ShaderSource::Wgsl(include_str!("tube.wgsl").into()),
        });
        let pipeline = |label, vertex, fragment, format, blend, depth_stencil| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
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
        Self {
            columns: pipeline("tube columns", "vs_columns", "fs_columns", ROW, None, None),
            lit: pipeline(
                "tube",
                "vs",
                "fs",
                format,
                Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                Some(crate::scene::depth_state()),
            ),
            buffer: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tube look"),
                contents: &[0; 128],
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            }),
            bound: None,
            linear: format.is_srgb(),
            no_shapes: device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("no letters pressed"),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default()),
        }
    }

    /// The console's pixels were made anew: they are bound again at the next draw.
    pub(crate) fn forget(&mut self) {
        self.bound = None;
    }

    /// Gives the passes this frame's look and the picture they are drawn from: `panel` is the
    /// panel's own transform, `picture` the console's pixels and how many columns they have,
    /// `pressed` the same picture drawn for this frame from the letters' shapes, where the
    /// lit area lies ([`crate::letters`]; none: the console's pixels are pressed together),
    /// `moment` the level and where the circuits have the beam.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        panel: &wgpu::Buffer,
        picture: (&wgpu::TextureView, u32),
        pressed: Option<&wgpu::TextureView>,
        moment: Moment,
        size: (u32, u32),
        scale: f64,
        dim: f32,
    ) {
        let look = Look::at(moment.level, size, scale);
        let mut uniform = look.uniform(&moment.beam, size, scale, dim, self.linear);
        uniform[SHAPES] = f32::from(u8::from(pressed.is_some()));
        queue.write_buffer(&self.buffer, 0, &bytes(uniform));
        if self
            .bound
            .as_ref()
            .is_some_and(|bound| bound.pressed.as_ref() == pressed)
        {
            return;
        }
        let row = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("tube columns"),
                size: wgpu::Extent3d {
                    width: picture.1.max(1),
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ROW,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let look = || self.buffer.as_entire_binding();
        let columns = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tube columns: picture and look"),
            layout: &self.columns.get_bind_group_layout(0),
            entries: &[
                entry(1, wgpu::BindingResource::TextureView(picture.0)),
                entry(2, look()),
            ],
        });
        let lit = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tube: picture, columns and look"),
            layout: &self.lit.get_bind_group_layout(0),
            entries: &[
                entry(0, panel.as_entire_binding()),
                entry(1, wgpu::BindingResource::TextureView(picture.0)),
                entry(2, look()),
                entry(3, wgpu::BindingResource::TextureView(&row)),
                entry(
                    4,
                    wgpu::BindingResource::TextureView(pressed.unwrap_or(&self.no_shapes)),
                ),
            ],
        });
        self.bound = Some(Bound {
            row,
            columns,
            lit,
            pressed: pressed.cloned(),
        });
    }

    /// Adds the picture's columns up into the row: its own pass, before the panel's.
    pub(crate) fn add_up(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(bound) = &self.bound else { return };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tube columns"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &bound.row,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.columns);
        pass.set_bind_group(0, &bound.columns, &[]);
        pass.draw(0..4, 0..1);
    }

    /// Draws the lit area in the panel's pass, in the panel's place.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(bound) = &self.bound else { return };
        pass.set_pipeline(&self.lit);
        pass.set_bind_group(0, &bound.lit, &[]);
        pass.draw(0..4, 0..1);
    }
}

#[cfg(test)]
mod tests;

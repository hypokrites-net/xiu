//! The tab's text as shapes, while it moves. At rest the text is the bitmaps of its letters on
//! whole pixels, and nothing here is made or drawn. While the text is switched on or off
//! ([`crate::tube`]) the same rows are kept a second time as letters that can be drawn at any
//! size: each from its outline where the font gives one ([`crate::glyphs::outline_for`]), from
//! its bitmap where not, and the boxes behind and over them as they are. From them the picture
//! is drawn pressed, as wide and as high as the lit area is in that frame, and the switch shows
//! it in place of the still picture pressed together: the letters are drawn for the size they
//! are seen at, not resized.
//!
//! The still text's soft edges are blended in the target's levels (where those are not light
//! already), a picture made smaller has to be blended as light. So the pressed picture starts
//! with the one, at the size of the still text, and comes to the other as it is pressed: no
//! letter changes its weight where the one picture takes over from the other.
//!
//! One outline is kept for each letter in use, of the size the terminal's text has, and no
//! bitmap for any other size. The outlines stay from one switch to the next; a new size of the
//! text, or a store three quarters full, starts them anew.

use std::collections::HashMap;

use xiu_draw::outline::{Ink, Letter, Letters, Light, Outlines, Shape};
use xiu_glyphs::{GlyphCache, Strike};

use crate::glyphs::{Face, GlyphSource, outline_for};

/// The pressed picture is colour times cover in 16 bits: the switch shows it brighter, and steps
/// of 8 bits would be seen, and be rounded another way by another graphics card. An old card
/// that cannot blend into those has 8 bits on the scale of sRGB, where dark colours keep theirs.
const PRESSED: [wgpu::TextureFormat; 2] = [
    wgpu::TextureFormat::Rgba16Float,
    wgpu::TextureFormat::Rgba8UnormSrgb,
];

/// Letters for a picture of the `first` format if the graphics card can blend into it, else of
/// the `second`, which every card can; and the format it is.
fn picture_in(
    device: &wgpu::Device,
    [first, second]: [wgpu::TextureFormat; 2],
    light: Light,
) -> (Letters, wgpu::TextureFormat) {
    let refused = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let letters = Letters::new(device, first, light);
    if pollster::block_on(refused.pop()).is_none() {
        (letters, first)
    } else {
        (Letters::new(device, second, light), second)
    }
}

struct Pressed {
    size: (u32, u32),
    view: wgpu::TextureView,
}

/// A row's letters: what lies behind the text, the text, and what lies over it.
type Row = [Vec<Letter>; 3];
type ByLetter = HashMap<Box<str>, Option<Shape>>;

pub(crate) struct Shapes {
    store: Outlines,
    /// The shape of each letter asked for, by its face and box: none for one without outline.
    found: HashMap<(Face, [u16; 2]), ByLetter>,
    strike: Option<Strike>,
    rows: Vec<Row>,
    picture: Letters,
    /// What the pressed picture is kept in.
    format: wgpu::TextureFormat,
    pressed: Option<Pressed>,
    /// Whether the picture given to the graphics card is the text as it was painted last.
    ready: bool,
    /// The atlas's count of glyphs put out when the picture was given: a bitmap in it may be
    /// another glyph's after that.
    evictions: u64,
}

impl Shapes {
    /// For a tab whose own picture is in light (`linear`), or in levels of sRGB.
    pub(crate) fn new(device: &wgpu::Device, linear: bool) -> Self {
        let light = if linear {
            Light::Decoded
        } else {
            Light::Squared
        };
        let (picture, format) = picture_in(device, PRESSED, light);
        Self {
            store: Outlines::new(device),
            found: HashMap::new(),
            strike: None,
            rows: Vec::new(),
            picture,
            format,
            pressed: None,
            ready: false,
            evictions: 0,
        }
    }

    /// Whether every row has to be given anew before the picture can be drawn: none was given
    /// since the text last came to rest, or the atlas has put a glyph out since.
    pub(crate) fn stale(&self, cache: &GlyphCache) -> bool {
        !self.ready || self.evictions != cache.evictions()
    }

    /// Before the rows of a frame are given: `all` when every row will be. Letters of another
    /// size of text have other outlines, and a store nearly full is emptied while every row is
    /// given anew.
    pub(crate) fn begin(&mut self, strike: Strike, rows: usize, all: bool) {
        let (used, most) = self.store.used();
        if self.strike != Some(strike) || (all && used > most / 4 * 3) {
            debug_assert!(
                all || self.strike.is_none(),
                "a new size repaints every row"
            );
            self.store.clear();
            self.found.clear();
            self.strike = Some(strike);
        }
        self.rows.resize_with(rows, Row::default);
    }

    /// The shape of `grapheme` in a box of `cell` pixels; none: it is drawn from its bitmap.
    pub(crate) fn shape(
        &mut self,
        source: &mut dyn GlyphSource,
        grapheme: &str,
        cell: [u16; 2],
        face: Face,
    ) -> Option<Shape> {
        let found = self.found.entry((face, cell)).or_default();
        if let Some(&shape) = found.get(grapheme) {
            return shape;
        }
        let shape = outline_for(source, grapheme, cell, face).and_then(|outline| {
            let mut shape = self.store.add(&outline)?;
            let [left, top, right, bottom] = outline.bounds()?;
            let [w, h] = cell.map(f32::from);
            const NEAR: f32 = 1.0 / 32.0;
            shape.joins =
                (left <= NEAR && right >= w - NEAR) || (top <= NEAR && bottom >= h - NEAR);
            Some(shape)
        });
        // a letter of more bytes than a cell's text has is asked for again, not kept
        if grapheme.len() <= 256 {
            found.insert(grapheme.into(), shape);
        }
        shape
    }

    pub(crate) fn set_row(&mut self, row: usize, letters: Row) {
        self.rows[row] = letters;
    }

    /// Gives the rows' letters to the graphics card, row by row, each from what lies behind to
    /// what lies over: `all` when every row was given in this frame. In a frame that gave only
    /// some, a glyph put out of the atlas may have been one of the others': then the picture is
    /// not drawn, and the next frame gives every row.
    pub(crate) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &GlyphCache,
        all: bool,
    ) {
        let letters = self.rows.iter().flatten().flatten().copied();
        self.picture
            .upload(device, queue, cache, &mut self.store, letters);
        if all {
            self.evictions = cache.evictions();
        }
        self.ready = self.evictions == cache.evictions();
    }

    /// Whether the picture can be drawn as it was given last.
    pub(crate) fn ready(&self) -> bool {
        self.ready
    }

    /// The text is at rest: its rows and the pressed picture are dropped (the outlines stay for
    /// the next switch). Whether there was such a picture: what is bound to it holds it still.
    pub(crate) fn rest(&mut self) -> bool {
        self.rows = Vec::new();
        self.ready = false;
        self.pressed.take().is_some()
    }

    /// Draws the picture pressed about its middle to `2 * half` of its width and height, in a
    /// texture as large as the still picture, `size` pixels: on a flat tab each of them lies
    /// where a steady beam lights it, pixel on pixel, and a panel in space has as many as it
    /// is sharp with. `even` is how far it is blended as light ([`crate::tube::Look::even`]).
    pub(crate) fn press(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        size: (u32, u32),
        half: (f64, f64),
        even: f64,
    ) -> &wgpu::TextureView {
        if self.pressed.as_ref().is_none_or(|p| p.size != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("letters pressed"),
                size: wgpu::Extent3d {
                    width: size.0.max(1),
                    height: size.1.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    // read back by the tests
                    | if cfg!(test) {
                        wgpu::TextureUsages::COPY_SRC
                    } else {
                        wgpu::TextureUsages::empty()
                    },
                view_formats: &[],
            });
            self.pressed = Some(Pressed {
                size,
                view: texture.create_view(&Default::default()),
            });
        }
        let plane = pressed_plane(size, half);
        let picture = (size.0 as f32, size.1 as f32);
        self.picture.show(queue, size, plane, picture, even as f32);
        let view = &self.pressed.as_ref().unwrap().view;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("letters pressed"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        self.picture.draw(&mut pass);
        view
    }

    /// How many letters the picture has, and how many texels of outlines are kept.
    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.picture.count(), self.store.used().0)
    }
}

/// Takes a point of a picture of `size` pixels to where it lies when the picture is pressed about
/// its middle to `2 * half` of its width and height.
fn pressed_plane(size: (u32, u32), half: (f64, f64)) -> [[f32; 3]; 3] {
    let axis =
        |size: u32, half: f64| ((2.0 * half) as f32, (f64::from(size) * (0.5 - half)) as f32);
    let ((kx, cx), (ky, cy)) = (axis(size.0, half.0), axis(size.1, half.1));
    [[kx, 0.0, cx], [0.0, ky, cy], [0.0, 0.0, 1.0]]
}

/// The letter a painted quad is while the text moves: `placement` is the bitmap the still text
/// draws there (none: a box), `shape` the letter's outline if it has one, `cell` the letter's
/// box in pixels (of a box, the row's height alone), and `half` which half of it a row of double
/// height shows. A box thinner than a quarter of the row is a line or a bar, which must not be
/// lost between two pixels; the others are grounds, which must join.
pub(crate) fn letter(
    rect: [f32; 4],
    tint: [f32; 4],
    placement: Option<xiu_glyphs::Placement>,
    shape: Option<Shape>,
    cell: [u16; 2],
    half: xiu_term::LineSize,
) -> Letter {
    let Some(placement) = placement else {
        let sides = [rect[2], rect[3]];
        let thin = sides.map(|side| side * 4.0 < f32::from(cell[1]));
        return Letter {
            rect,
            part: [0.0, 0.0, sides[0], sides[1]],
            tint,
            ink: if thin == [false; 2] {
                Ink::Solid
            } else {
                Ink::Stroke(thin)
            },
        };
    };
    match shape {
        Some(shape) => {
            let [w, h] = cell.map(f32::from);
            let upper = f32::from(cell[1] / 2);
            let part = match half {
                xiu_term::LineSize::DoubleTop => [0.0, 0.0, w, upper],
                xiu_term::LineSize::DoubleBottom => [0.0, upper, w, h - upper],
                _ => [0.0, 0.0, w, h],
            };
            Letter {
                rect,
                part,
                tint,
                ink: Ink::Shape(shape),
            }
        }
        // the placement is the half already
        None => Letter {
            rect,
            part: [
                0.0,
                0.0,
                f32::from(placement.size[0]),
                f32::from(placement.size[1]),
            ],
            tint,
            ink: Ink::Bitmap(placement),
        },
    }
}

#[cfg(test)]
pub(crate) mod tests;

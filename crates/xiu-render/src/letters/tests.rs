use super::*;
use crate::glyphs::{FontSource, Layered, MissingBoxes, bitmap_for, console_strike, key_for};
use crate::snapshot::read_pixels;
use xiu_core::grid::{CellSize, Console};
use xiu_draw::outline::{Outline, Path};
use xiu_draw::{HeadlessDevice, headless_device};
use xiu_glyphs::{GlyphKey, Placement, face_hash};
use xiu_term::LineSize;

const WHITE: [f32; 4] = [1.0; 4];

/// A font whose every letter is one peak with a hole: its bitmap is its outline filled, and it
/// says so or not.
pub(crate) struct Peaks {
    pub(crate) scale: f64,
    pub(crate) outlines: bool,
}

impl Peaks {
    pub(crate) fn source(outlines: bool) -> Box<dyn GlyphSource> {
        let peaks = Self {
            scale: 1.0,
            outlines,
        };
        Box::new(Layered::new(Some(peaks), MissingBoxes::new(1.0)))
    }
}

fn peak(w: u16, h: u16) -> Outline {
    let at = |x: f32, y: f32| [x * f32::from(w), y * f32::from(h)];
    let mut path = Path::new();
    path.move_to(at(0.08, 0.86));
    path.line_to(at(0.47, 0.11));
    path.line_to(at(0.93, 0.86));
    path.move_to(at(0.33, 0.71));
    path.line_to(at(0.67, 0.71));
    path.line_to(at(0.48, 0.38));
    path.finish()
}

impl FontSource for Peaks {
    fn cell(&self) -> CellSize {
        CellSize {
            width: (10.0 * self.scale).round() as u32,
            height: (20.0 * self.scale).round() as u32,
        }
    }
    fn set_scale(&mut self, scale: f64) {
        self.scale = scale;
    }
    fn grid_face(&self) -> ([u8; 32], u32) {
        (face_hash(b"peaks"), 0)
    }
    fn source(&mut self, _: &str) -> Option<[u8; 32]> {
        Some(face_hash(b"peaks"))
    }
    fn baseline(&self) -> i32 {
        self.cell().height as i32 - 4
    }
    fn draw(&mut self, _: &str, w: u16, h: u16) -> Option<Vec<u8>> {
        let outline = peak(w, h);
        let pixels = (0..h).flat_map(|y| (0..w).map(move |x| [f32::from(x), f32::from(y)]));
        Some(
            pixels
                .map(|[x, y]| (outline.cover([x, y], [x + 1.0, y + 1.0]) * 255.0).round() as u8)
                .collect(),
        )
    }
    fn outline_for(&mut self, _: &str, w: u16, h: u16, _: Face) -> Option<Outline> {
        self.outlines.then(|| peak(w, h))
    }
    fn describe(&self) -> String {
        "peaks".into()
    }
}

fn strike(source: &dyn GlyphSource, scale: f64) -> Strike {
    console_strike(source, scale, &Console::default())
}

fn placed(
    gpu: &HeadlessDevice,
    cache: &mut GlyphCache,
    source: &mut dyn GlyphSource,
    strike: Strike,
    grapheme: &str,
    cell: [u16; 2],
) -> Placement {
    let key = key_for(source, strike, grapheme, cell, Face::Regular);
    cache
        .get(&gpu.device, &key, &mut |k: &GlyphKey| {
            bitmap_for(source, grapheme, k, Face::Regular)
        })
        .unwrap()
}

/// The numbers of a pressed picture.
fn read_pressed(gpu: &HeadlessDevice, texture: &wgpu::Texture) -> Vec<[f32; 4]> {
    assert_eq!(texture.format(), wgpu::TextureFormat::Rgba16Float);
    let (w, h) = (texture.width(), texture.height());
    let bytes = read_pixels(&gpu.device, &gpu.queue, texture, w, h, gpu.backend).unwrap();
    // nothing in the picture is negative or without end
    let number = |pair: [u8; 2]| {
        let bits = u16::from_le_bytes(pair);
        let (power, part) = (i32::from(bits >> 10), f32::from(bits & 0x3ff) / 1024.0);
        if power == 0 {
            part * 2.0f32.powi(-14)
        } else {
            (1.0 + part) * 2.0f32.powi(power - 15)
        }
    };
    let pixels = bytes.as_chunks::<8>().0;
    pixels
        .iter()
        .map(|p| [0, 2, 4, 6].map(|i| number([p[i], p[i + 1]])))
        .collect()
}

#[test]
fn a_card_that_cannot_blend_into_the_first_format_gets_the_second() {
    use wgpu::TextureFormat as F;
    let Some(gpu) = headless_device() else { return };
    // a format of whole numbers is blended by no card
    for (formats, used) in [
        ([F::Rgba16Uint, F::Rgba8UnormSrgb], F::Rgba8UnormSrgb),
        ([F::Rgba16Float, F::Rgba8UnormSrgb], F::Rgba16Float),
    ] {
        let refused = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let (_, format) = picture_in(&gpu.device, formats, Light::Squared);
        assert_eq!(format, used);
        assert!(pollster::block_on(refused.pop()).is_none());
    }
}

#[test]
fn a_pressed_picture_lies_about_the_middle_of_the_tab() {
    let at = |plane: [[f32; 3]; 3], x: f32, y: f32| {
        [plane[0][0] * x + plane[0][2], plane[1][1] * y + plane[1][2]]
    };
    let whole = pressed_plane((800, 600), (0.5, 0.5));
    assert_eq!(whole, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    // 80 % of the width and a tenth of the height
    let plane = pressed_plane((800, 600), (0.4, 0.05));
    for (picture, tab) in [
        ([0.0, 0.0], [80.0, 270.0]),
        ([400.0, 300.0], [400.0, 300.0]),
        ([800.0, 600.0], [720.0, 330.0]),
    ] {
        let [x, y] = at(plane, picture[0], picture[1]);
        assert!(
            (x - tab[0]).abs() < 0.01 && (y - tab[1]).abs() < 0.01,
            "{picture:?}: {x} {y}"
        );
    }
}

#[test]
fn a_row_of_double_height_shows_half_of_the_shape_and_of_the_bitmap() {
    let Some(gpu) = headless_device() else { return };
    let mut store = Outlines::new(&gpu.device);
    let shape = store.add(&peak(10, 21));
    let rect = [5.0, 6.0, 20.0, 21.0];
    // a bitmap's placement is cut to its half before
    let placement = |origin, height| Placement {
        kind: xiu_glyphs::Kind::Mask,
        page: 0,
        origin: [3, origin],
        size: [10, height],
        left: 0,
        top: 0,
    };
    for (half, part, cut) in [
        (LineSize::Single, [0.0, 0.0, 10.0, 21.0], placement(4, 21)),
        (
            LineSize::DoubleTop,
            [0.0, 0.0, 10.0, 10.0],
            placement(4, 10),
        ),
        (
            LineSize::DoubleBottom,
            [0.0, 10.0, 10.0, 11.0],
            placement(14, 11),
        ),
    ] {
        let of = |shape| letter(rect, WHITE, Some(cut), shape, [10, 21], half);
        assert_eq!(
            (of(shape).part, of(shape).ink),
            (part, Ink::Shape(shape.unwrap()))
        );
        assert_eq!(of(None).part, [0.0, 0.0, 10.0, f32::from(cut.size[1])]);
        assert_eq!(of(None).ink, Ink::Bitmap(cut));
    }
}

#[test]
fn grounds_keep_hard_edges_and_lines_and_bars_get_smooth_ones() {
    for ([w, h], ink) in [
        ([200.0, 20.0], Ink::Solid),
        ([10.0, 20.0], Ink::Solid),
        // a line under letters, a bar for a cursor, a dot
        ([200.0, 1.0], Ink::Stroke([false, true])),
        ([2.0, 20.0], Ink::Stroke([true, false])),
        ([2.0, 2.0], Ink::Stroke([true, true])),
    ] {
        let rect = [5.0, 6.0, w, h];
        let made = letter(rect, WHITE, None, None, [0, 20], LineSize::Single);
        assert_eq!((made.rect, made.ink), (rect, ink));
        assert_eq!(made.part, [0.0, 0.0, w, h]);
    }
}

#[test]
fn a_letter_as_wide_or_as_high_as_its_box_joins_its_neighbour() {
    struct Bar([f32; 4]);
    impl GlyphSource for Bar {
        fn cell(&self) -> CellSize {
            unreachable!()
        }
        fn set_scale(&mut self, _: f64) {}
        fn rasterize(&mut self, _: &str, _: u16, _: u16) -> Vec<u8> {
            unreachable!()
        }
        fn describe(&self) -> String {
            "a bar".into()
        }
        fn outline_for(&mut self, _: &str, _: u16, _: u16, _: Face) -> Option<Outline> {
            let [left, top, right, bottom] = self.0;
            let mut path = Path::new();
            path.move_to([left, top]);
            path.line_to([right, top]);
            path.line_to([right, bottom]);
            path.line_to([left, bottom]);
            Some(path.finish())
        }
    }
    let Some(gpu) = headless_device() else { return };
    for (bounds, joins) in [
        ([0.0, 15.0, 10.0, 16.0], true),
        ([4.0, -1.0, 6.0, 21.0], true),
        ([0.0, 15.0, 9.0, 16.0], false),
        ([1.0, 2.0, 9.0, 16.0], false),
    ] {
        let mut shapes = Shapes::new(&gpu.device, false);
        let shape = shapes.shape(&mut Bar(bounds), "a", [10, 20], Face::Regular);
        assert_eq!(shape.unwrap().joins, joins, "{bounds:?}");
    }
}

/// What the still text's blending gives for a letter over a ground, on a target of levels.
#[test]
fn as_large_as_the_still_text_the_pressed_picture_is_blended_as_it_is() {
    let Some(gpu) = headless_device() else { return };
    let cell = [10u16, 20];
    let size = (10, 20);
    // light on dark, and dark on light: soft edges weigh the other way there
    for (ground, ink) in [(0.1f32, 0.9f32), (0.9, 0.1)] {
        for even in [0.0f64, 1.0] {
            let mut source = Peaks::source(true);
            let source = source.as_mut();
            let cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
            let mut shapes = Shapes::new(&gpu.device, false);
            shapes.begin(strike(source, 1.0), 1, true);
            let shape = shapes.shape(source, "a", cell, Face::Regular).unwrap();
            let rect = [0.0, 0.0, 10.0, 20.0];
            let of = |level: f32, ink| Letter {
                rect,
                part: rect,
                tint: [level, level, level, 1.0],
                ink,
            };
            let row = [
                vec![of(ground, Ink::Solid)],
                vec![of(ink, Ink::Shape(shape))],
                Vec::new(),
            ];
            shapes.set_row(0, row);
            shapes.upload(&gpu.device, &gpu.queue, &cache, true);
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let view = shapes.press(
                &gpu.device,
                &gpu.queue,
                &mut encoder,
                size,
                (0.5, 0.5),
                even,
            );
            let texture = view.texture().clone();
            gpu.queue.submit([encoder.finish()]);
            let peak = peak(10, 20);
            for (i, [got, ..]) in read_pressed(&gpu, &texture).into_iter().enumerate() {
                let (x, y) = ((i % 10) as f32, (i / 10) as f32);
                let cover = peak.cover([x, y], [x + 1.0, y + 1.0]);
                let blend = |a: f32, b: f32| a * (1.0 - cover) + b * cover;
                // written as levels, or as their squares
                let wanted = if even == 0.0 {
                    blend(ground, ink)
                } else {
                    blend(ground * ground, ink * ink)
                };
                assert!(
                    (got - wanted).abs() < 0.004,
                    "{ground} {even} ({x}, {y}): {got} for {wanted}"
                );
            }
        }
    }
}

/// A row of peaks pressed: the most any pixel's cover differs from the share of its box that
/// lies in the outlines, of 255.
fn pressed_off(gpu: &HeadlessDevice, outlines: bool, half: (f64, f64)) -> f32 {
    const COUNT: usize = 8;
    let cell = [10u16, 20];
    let size = (u32::from(cell[0]) * COUNT as u32, u32::from(cell[1]));
    let mut source = Peaks::source(outlines);
    let source = source.as_mut();
    let strike = strike(source, 1.0);
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut shapes = Shapes::new(&gpu.device, true);
    assert!(shapes.stale(&cache));
    shapes.begin(strike, 1, true);
    let shape = shapes.shape(source, "a", cell, Face::Regular);
    assert_eq!(shape.is_some(), outlines);
    let placement = placed(gpu, &mut cache, source, strike, "a", cell);
    let row = (0..COUNT)
        .map(|i| {
            let rect = [i as f32 * 10.0, 0.0, 10.0, 20.0];
            letter(rect, WHITE, Some(placement), shape, cell, LineSize::Single)
        })
        .collect();
    shapes.set_row(0, [Vec::new(), row, Vec::new()]);
    shapes.upload(&gpu.device, &gpu.queue, &cache, true);
    assert!(shapes.ready() && !shapes.stale(&cache));
    assert_eq!(shapes.counts().0, COUNT);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let view = shapes.press(&gpu.device, &gpu.queue, &mut encoder, size, half, 1.0);
    let texture = view.texture().clone();
    gpu.queue.submit([encoder.finish()]);
    let plane = pressed_plane(size, half);
    let peak = peak(cell[0], cell[1]);
    let mut most = 0.0f32;
    for (i, [.., got]) in read_pressed(gpu, &texture).into_iter().enumerate() {
        let (x, y) = ((i as u32 % size.0) as f32, (i as u32 / size.0) as f32);
        let back = |v: f32, k: f32, c: f32| (v - c) / k;
        let across = [x, x + 1.0].map(|v| back(v, plane[0][0], plane[0][2]));
        let down = [y, y + 1.0].map(|v| back(v, plane[1][1], plane[1][2]));
        let wanted: f32 = (0..COUNT)
            .map(|i| {
                let left = i as f32 * 10.0;
                peak.cover([across[0] - left, down[0]], [across[1] - left, down[1]])
            })
            .sum();
        most = most.max(((got - wanted) * 255.0).abs());
    }
    most
}

#[test]
fn the_pressed_letters_cover_what_their_outlines_do_and_not_what_a_resized_bitmap_does() {
    let Some(gpu) = headless_device() else { return };
    for half in [(0.5, 0.5), (0.47, 0.41), (0.37, 0.21)] {
        let shapes = pressed_off(&gpu, true, half);
        let bitmaps = pressed_off(&gpu, false, half);
        eprintln!("{half:?}: shapes off by {shapes} of 255, resized bitmaps by {bitmaps}");
        assert!(shapes <= 3.0, "{half:?}: {shapes}");
        if half != (0.5, 0.5) {
            assert!(bitmaps > 3.0 * shapes, "{half:?}: {bitmaps} {shapes}");
        }
    }
}

#[test]
fn a_glyph_put_out_of_the_atlas_makes_the_kept_letters_stale() {
    let Some(gpu) = headless_device() else { return };
    let mut source = Peaks::source(false);
    let source = source.as_mut();
    let strike = strike(source, 1.0);
    let mut cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 512 * 512).unwrap();
    let mut shapes = Shapes::new(&gpu.device, false);
    shapes.begin(strike, 1, true);
    shapes.upload(&gpu.device, &gpu.queue, &cache, true);
    assert!(!shapes.stale(&cache));
    let mut side = 100;
    while cache.evictions() == 0 {
        cache.begin_frame();
        placed(&gpu, &mut cache, source, strike, "a", [side, 100]);
        side += 1;
        assert!(side < 200, "no glyph was put out");
    }
    assert!(shapes.stale(&cache));
    // some rows given anew are not enough, all of them are
    shapes.upload(&gpu.device, &gpu.queue, &cache, false);
    assert!(!shapes.ready() && shapes.stale(&cache));
    shapes.upload(&gpu.device, &gpu.queue, &cache, true);
    assert!(shapes.ready() && !shapes.stale(&cache));
    // at rest nothing of the text is kept
    assert!(!shapes.rest(), "nothing was pressed");
    assert!(shapes.stale(&cache) && shapes.rows.is_empty());
}

#[test]
fn a_store_three_quarters_full_is_emptied_only_where_every_row_is_given_anew() {
    /// Letters of very many pieces.
    struct Combs;
    impl GlyphSource for Combs {
        fn cell(&self) -> CellSize {
            unreachable!()
        }
        fn set_scale(&mut self, _: f64) {}
        fn rasterize(&mut self, _: &str, _: u16, _: u16) -> Vec<u8> {
            unreachable!()
        }
        fn describe(&self) -> String {
            "combs".into()
        }
        fn outline_for(&mut self, _: &str, _: u16, _: u16, _: Face) -> Option<Outline> {
            let mut path = Path::new();
            path.move_to([0.0, 20.0]);
            for tooth in 0..20_000 {
                path.line_to([5.0, if tooth % 2 == 0 { 0.0 } else { 19.0 }]);
            }
            Some(path.finish())
        }
    }
    let Some(gpu) = headless_device() else { return };
    let strike = strike(Peaks::source(true).as_ref(), 1.0);
    let mut shapes = Shapes::new(&gpu.device, false);
    shapes.begin(strike, 1, true);
    let most = shapes.store.used().1;
    for letter in 0u32.. {
        let used = shapes.counts().1;
        shapes.begin(strike, 1, true);
        if used > most / 4 * 3 {
            break;
        }
        assert_eq!(shapes.counts().1, used, "there is room, and it is kept");
        let letter = char::from_u32(0x4e00 + letter).unwrap().to_string();
        let shape = shapes.shape(&mut Combs, &letter, [10, 20], Face::Regular);
        assert!(shape.is_some(), "{used} of {most}");
        // the rows that are not given anew still show what is in it
        let used = shapes.counts().1;
        shapes.begin(strike, 1, false);
        assert_eq!(shapes.counts().1, used);
    }
    assert_eq!(shapes.counts().1, 0);
    assert!(shapes.found.is_empty());
}

#[test]
fn the_signs_xiu_draws_itself_have_no_outline_though_the_font_has_one() {
    let mut source = Peaks::source(true);
    let mut has = |sign| outline_for(source.as_mut(), sign, [10, 20], Face::Regular).is_some();
    assert!(has("a"));
    for sign in ["─", "█", "\u{e0b0}"] {
        assert!(!has(sign), "{sign}");
    }
}

/// `text` in the system's font from the picture's top left: from bitmaps, and from outlines.
fn lettered(
    gpu: &HeadlessDevice,
    cache: &mut GlyphCache,
    shapes: &mut Shapes,
    source: &mut dyn GlyphSource,
    scale: f64,
    lines: &[String],
) -> [Vec<Letter>; 2] {
    let cell = [source.cell().width as u16, source.cell().height as u16];
    let strike = strike(source, scale);
    shapes.begin(strike, 0, true);
    let mut both: [Vec<Letter>; 2] = Default::default();
    for (row, line) in lines.iter().enumerate() {
        for (col, c) in line.chars().enumerate().filter(|(_, c)| *c != ' ') {
            let c = c.to_string();
            let placement = placed(gpu, cache, source, strike, &c, cell);
            let shape = shapes.shape(source, &c, cell, Face::Regular);
            let [w, h] = cell.map(f32::from);
            let rect = [col as f32 * w, row as f32 * h, w, h];
            for (letters, shape) in both.iter_mut().zip([None, shape]) {
                let tint = [0.92, 0.92, 0.92, 1.0];
                letters.push(letter(
                    rect,
                    tint,
                    Some(placement),
                    shape,
                    cell,
                    LineSize::Single,
                ));
            }
        }
    }
    both
}

fn target(gpu: &HeadlessDevice, size: (u32, u32)) -> wgpu::Texture {
    crate::snapshot::snapshot_texture(&gpu.device, crate::snapshot::FORMAT, size.0, size.1)
}

fn draw_on(gpu: &HeadlessDevice, picture: &Letters, view: &wgpu::TextureView, clear: bool) {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: if clear {
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                } else {
                    wgpu::LoadOp::Load
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    picture.draw(&mut pass);
    drop(pass);
    gpu.queue.submit([encoder.finish()]);
}

/// Turned by `degrees` and larger by `scale`, about the origin, then moved to `to`.
fn turned(degrees: f32, scale: f32, to: [f32; 2]) -> [[f32; 3]; 3] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [
        [scale * cos, -scale * sin, to[0]],
        [scale * sin, scale * cos, to[1]],
        [0.0, 0.0, 1.0],
    ]
}

/// For people to look at: with `XIU_LETTER_PICTURES` naming a folder, the same words in the
/// system's font at several sizes, stretched one way and turned are written there, from the
/// bitmaps resized (`letters-old.png`) and from the outlines (`letters-new.png`).
#[test]
fn pictures_of_letters() {
    let Some(folder) = std::env::var_os("XIU_LETTER_PICTURES") else {
        return;
    };
    let Some(gpu) = headless_device() else { return };
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut shapes = Shapes::new(&gpu.device, false);
    let mut source = crate::fonts::system_glyphs(1.0);
    let lines = ["Sharp at any size: Rag & 0123 {@}".to_string()];
    let both = lettered(&gpu, &mut cache, &mut shapes, &mut source, 1.0, &lines);
    let size = (1300, 700);
    let stretch =
        |x: f32, y: f32, to: [f32; 2]| [[x, 0.0, to[0]], [0.0, y, to[1]], [0.0, 0.0, 1.0]];
    let planes = [
        stretch(0.25, 0.25, [10.0, 8.0]),
        stretch(0.5, 0.5, [10.0, 20.0]),
        stretch(1.0, 1.0, [10.0, 38.0]),
        stretch(1.7, 1.7, [10.0, 64.0]),
        stretch(4.0, 4.0, [10.0, 104.0]),
        stretch(4.0, 1.0, [10.0, 194.0]),
        stretch(1.0, 4.0, [10.0, 224.0]),
        stretch(1.0, 0.4, [10.0, 312.0]),
        turned(15.0, 1.0, [640.0, 230.0]),
        turned(15.0, 3.0, [40.0, 340.0]),
    ];
    for (name, letters) in ["letters-old.png", "letters-new.png"].into_iter().zip(both) {
        let mut picture = Letters::new(&gpu.device, crate::snapshot::FORMAT, Light::Kept);
        picture.upload(&gpu.device, &gpu.queue, &cache, &mut shapes.store, letters);
        let texture = target(&gpu, size);
        let view = texture.create_view(&Default::default());
        for (i, plane) in planes.into_iter().enumerate() {
            picture.show(&gpu.queue, size, plane, (400.0, 30.0), 1.0);
            draw_on(&gpu, &picture, &view, i == 0);
        }
        let pixels = read_pixels(
            &gpu.device,
            &gpu.queue,
            &texture,
            size.0,
            size.1,
            gpu.backend,
        )
        .unwrap();
        let file = std::fs::File::create(std::path::Path::new(&folder).join(name)).unwrap();
        let mut png = png::Encoder::new(file, size.0, size.1);
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        let mut writer = png.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
    }
}

/// The time a frame of a window of 3840 by 2160 full of text takes under a matrix that changes
/// with every frame, from bitmaps and from outlines, and the memory of it: printed with
/// `XIU_LETTER_TIMES` set (a release build says what a user gets).
#[test]
fn times_of_a_full_window_of_letters() {
    const FRAMES: u32 = 200;
    if std::env::var_os("XIU_LETTER_TIMES").is_none() {
        return;
    }
    let Some(gpu) = headless_device() else { return };
    let size = (3840, 2160);
    for scale in [1.0, 2.0] {
        let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let mut shapes = Shapes::new(&gpu.device, false);
        let mut source = crate::fonts::system_glyphs(scale);
        let cell = GlyphSource::cell(&source);
        let (cols, rows) = (size.0 / cell.width, size.1 / cell.height);
        let lines: Vec<String> = (0..rows)
            .map(|row| {
                (0..cols)
                    .map(|col| char::from(b'!' + ((row * 7 + col) % 94) as u8))
                    .collect()
            })
            .collect();
        let both = lettered(&gpu, &mut cache, &mut shapes, &mut source, scale, &lines);
        let wait = || {
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .unwrap()
        };
        for (name, letters) in ["bitmaps", "outlines"].into_iter().zip(both) {
            for (how, turn, tall) in [("turned", 1.0, 1.0), ("pressed", 0.0, 0.5)] {
                // in what the switch keeps its picture in
                let format = PRESSED[0];
                let mut picture = Letters::new(&gpu.device, format, Light::Squared);
                let given = letters.iter().copied();
                picture.upload(&gpu.device, &gpu.queue, &cache, &mut shapes.store, given);
                let (w, h) = size;
                let texture = crate::snapshot::snapshot_texture(&gpu.device, format, w, h);
                let view = texture.create_view(&Default::default());
                let frames = |count: u32| {
                    for frame in 0..count {
                        let part = frame as f32 / FRAMES as f32;
                        let mut plane = turned(turn * (2.0 + 3.0 * part), 1.0, [0.0, 0.0]);
                        plane[1][1] *= tall + 0.4 * part * (1.0 - turn);
                        let picture_size = (size.0 as f32, size.1 as f32);
                        picture.show(&gpu.queue, size, plane, picture_size, 1.0);
                        draw_on(&gpu, &picture, &view, true);
                        // one after the other, as a window shows them
                        wait();
                    }
                };
                frames(20);
                let began = std::time::Instant::now();
                frames(FRAMES);
                let each = began.elapsed().as_secs_f64() * 1000.0 / f64::from(FRAMES);
                eprintln!(
                    "{:?}, {name}, {how}, at {scale}: {each:.3} ms a frame, {} letters",
                    gpu.backend,
                    picture.count()
                );
                eprintln!(
                    "  memory: outlines {} KiB ({} KiB in use), letters {} KiB",
                    shapes.store.bytes() / 1024,
                    shapes.store.used().0 * 16 / 1024,
                    picture.bytes() / 1024
                );
            }
        }
    }
}

/// What a field of distances made from the outlines would show instead, reckoned here: the most
/// and the mean a pixel is off from the outline's exact cover, with one and with four
/// samples for each pixel of the letter's box, over the system's font. Printed with
/// `XIU_LETTER_TIMES` set.
#[test]
fn distance_fields_against_the_exact_cover() {
    if std::env::var_os("XIU_LETTER_TIMES").is_none() {
        return;
    }
    let mut source = crate::fonts::system_glyphs(1.0);
    let cell = GlyphSource::cell(&source);
    let (w, h) = (cell.width as u16, cell.height as u16);
    for dense in [1usize, 2] {
        let (across, down) = (usize::from(w) * dense, usize::from(h) * dense);
        for scale in [0.5f32, 1.0, 1.7, 4.0] {
            let (mut most, mut sum, mut edge) = (0.0f32, 0.0f32, 0u32);
            for letter in ["R", "a", "g", "&", "@", "i", "k", "M", "8", "{"] {
                let outline = outline_for(&mut source, letter, [w, h], Face::Regular).unwrap();
                let field: Vec<f32> = (0..across * down)
                    .map(|i| {
                        let x = ((i % across) as f32 + 0.5) / dense as f32;
                        let y = ((i / across) as f32 + 0.5) / dense as f32;
                        let away = outline
                            .pieces()
                            .iter()
                            .map(|&[x0, y0, x1, y1]| {
                                let (dx, dy) = (x1 - x0, y1 - y0);
                                let t = ((x - x0) * dx + (y - y0) * dy) / (dx * dx + dy * dy);
                                let t = t.clamp(0.0, 1.0);
                                (x - x0 - t * dx).hypot(y - y0 - t * dy)
                            })
                            .fold(f32::MAX, f32::min);
                        if outline.inside(x, y) { away } else { -away }
                    })
                    .collect();
                let texel = |x: f32, y: f32| {
                    let x = (x.max(0.0) as usize).min(across - 1);
                    let y = (y.max(0.0) as usize).min(down - 1);
                    field[y * across + x]
                };
                let (wide, high) = (f32::from(w) * scale, f32::from(h) * scale);
                for i in 0..(wide as u32 * high as u32) {
                    let x = (i % wide as u32) as f32;
                    let y = (i / wide as u32) as f32;
                    let exact = outline.cover(
                        [x / scale, y / scale],
                        [(x + 1.0) / scale, (y + 1.0) / scale],
                    );
                    let u = (x + 0.5) / scale * dense as f32 - 0.5;
                    let v = (y + 0.5) / scale * dense as f32 - 0.5;
                    let (fu, fv) = (u - u.floor(), v - v.floor());
                    let (u, v) = (u.floor(), v.floor());
                    let above = texel(u, v) * (1.0 - fu) + texel(u + 1.0, v) * fu;
                    let below = texel(u, v + 1.0) * (1.0 - fu) + texel(u + 1.0, v + 1.0) * fu;
                    let shown = (0.5 + (above * (1.0 - fv) + below * fv) * scale).clamp(0.0, 1.0);
                    let off = (shown - exact).abs();
                    most = most.max(off);
                    if exact > 0.0 || shown > 0.0 {
                        sum += off;
                        edge += 1;
                    }
                }
            }
            eprintln!(
                "a field of {dense} by {dense} a pixel, drawn at {scale}: off by {most:.3} at \
                 the most, {:.4} in the mean of the inked pixels",
                sum / edge as f32
            );
        }
    }
}

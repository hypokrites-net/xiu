//! The shapes against a large picture averaged down: every pixel of the target is asked at 16 by
//! 16 points whether the point lies inside the outline, through the same matrix backwards, and
//! the share of them is what the pixel should show.
//!
//! The limits. A picture that is only stretched (any size, width and height each on its own) is
//! exact, so what is left is the reference's own grain, a 32nd of a pixel at an edge, and the
//! rounding to 8 bits: no pixel may be off by more than [`STRETCHED`]. Turned, slanted or in
//! perspective the pixel is taken as a box of its area, which is not its true shape: no pixel
//! may be off by more than [`TURNED`]. In both the mean over the picture is under [`MEAN`].

use super::*;
use crate::{HeadlessDevice, headless_device};
use xiu_glyphs::{Bitmap, Glyph, GlyphKey, RasterVersion, Strike};

/// The most one pixel may differ from the picture averaged down, of full cover.
const STRETCHED: f32 = 0.045;
const TURNED: f32 = 0.09;
/// The most the mean of all pixels may differ.
const MEAN: f32 = 0.0015;

/// A ring as an o has it, of curves with two control points: 24 by 32.
fn ring() -> Outline {
    let mut path = Path::new();
    let oval = |path: &mut Path, (rx, ry): (f32, f32), turn: f32| {
        let (cx, cy, k) = (12.0, 17.0, 0.552_284_8);
        let at = |x: f32, y: f32| [cx + rx * x, cy + ry * y * turn];
        path.move_to(at(1.0, 0.0));
        path.cubic_to(at(1.0, k), at(k, 1.0), at(0.0, 1.0));
        path.cubic_to(at(-k, 1.0), at(-1.0, k), at(-1.0, 0.0));
        path.cubic_to(at(-1.0, -k), at(-k, -1.0), at(0.0, -1.0));
        path.cubic_to(at(k, -1.0), at(1.0, -k), at(1.0, 0.0));
    };
    oval(&mut path, (8.0, 10.0), 1.0);
    oval(&mut path, (5.6, 7.4), -1.0);
    path.finish()
}

/// A peak with sharp corners and a hole, as an A has them.
fn peak() -> Outline {
    let mut path = Path::new();
    path.move_to([2.0, 29.0]);
    path.line_to([12.0, 3.0]);
    path.line_to([22.0, 29.0]);
    path.move_to([9.0, 23.0]);
    path.line_to([15.0, 23.0]);
    path.line_to([12.0, 14.0]);
    path.finish()
}

/// A cross of strokes one pixel thick, with one curved foot: one run.
fn cross() -> Outline {
    let mut path = Path::new();
    path.move_to([11.5, 5.0]);
    path.line_to([12.5, 5.0]);
    path.line_to([12.5, 16.5]);
    path.line_to([20.0, 16.5]);
    path.line_to([20.0, 17.5]);
    path.line_to([12.5, 17.5]);
    path.line_to([12.5, 27.0]);
    path.quad_to([12.5, 29.5], [16.0, 29.5]);
    path.line_to([16.0, 30.5]);
    path.quad_to([11.5, 30.5], [11.5, 27.0]);
    path.line_to([11.5, 17.5]);
    path.line_to([4.0, 17.5]);
    path.line_to([4.0, 16.5]);
    path.line_to([11.5, 16.5]);
    path.finish()
}

/// Two strokes that lie over each other, each a run of its own, as some fonts have them.
fn crossed() -> Outline {
    let mut path = Path::new();
    path.move_to([11.0, 5.0]);
    path.line_to([13.0, 5.0]);
    path.line_to([13.0, 27.0]);
    path.line_to([11.0, 27.0]);
    path.move_to([4.0, 16.0]);
    path.line_to([20.0, 16.0]);
    path.line_to([20.0, 18.0]);
    path.line_to([4.0, 18.0]);
    path.finish()
}

fn word() -> [Outline; 3] {
    [ring(), peak(), cross()]
}

const BOX: [f32; 2] = [24.0, 32.0];
const PICTURE: (f32, f32) = (72.0, 32.0);

fn target(device: &wgpu::Device, size: (u32, u32), format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("letters under test"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn read(gpu: &HeadlessDevice, texture: &wgpu::Texture) -> Vec<u8> {
    let (width, height) = (texture.width(), texture.height());
    let padded = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("letters read back"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |r| send.send(r).unwrap());
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    receive.recv().unwrap().unwrap();
    let mapped = buffer.get_mapped_range(..).unwrap();
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for row in mapped.chunks(padded as usize) {
        pixels.extend_from_slice(&row[..(width * 4) as usize]);
    }
    pixels
}

/// The picture drawn through `plane` on a target of `size`: RGBA, colour times cover.
fn drawn(
    gpu: &HeadlessDevice,
    cache: &GlyphCache,
    outlines: &mut Outlines,
    letters: &[Letter],
    size: (u32, u32),
    plane: [[f32; 3]; 3],
) -> Vec<u8> {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut picture = Letters::new(&gpu.device, format, Light::Kept);
    picture.upload(
        &gpu.device,
        &gpu.queue,
        cache,
        outlines,
        letters.iter().copied(),
    );
    shown(gpu, &picture, size, plane)
}

/// The picture given last, drawn through `plane` on a target of `size`.
fn shown(
    gpu: &HeadlessDevice,
    picture: &Letters,
    size: (u32, u32),
    plane: [[f32; 3]; 3],
) -> Vec<u8> {
    picture.show(&gpu.queue, size, plane, PICTURE, 1.0);
    let texture = target(&gpu.device, size, wgpu::TextureFormat::Rgba8Unorm);
    let view = texture.create_view(&Default::default());
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("letters under test"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        picture.draw(&mut pass);
    }
    gpu.queue.submit([encoder.finish()]);
    read(gpu, &texture)
}

/// Where the point of the target lies in the picture: `plane` backwards.
fn back(plane: [[f32; 3]; 3], x: f64, y: f64) -> (f64, f64) {
    let m = plane.map(|row| row.map(f64::from));
    let minor =
        |r0: usize, r1: usize, c0: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    // the adjugate: the inverse but for one factor, which the division takes away
    let inverse = [
        [minor(1, 2, 1, 2), -minor(0, 2, 1, 2), minor(0, 1, 1, 2)],
        [-minor(1, 2, 0, 2), minor(0, 2, 0, 2), -minor(0, 1, 0, 2)],
        [minor(1, 2, 0, 1), -minor(0, 2, 0, 1), minor(0, 1, 0, 1)],
    ];
    let at = |row: [f64; 3]| row[0] * x + row[1] * y + row[2];
    let w = at(inverse[2]);
    (at(inverse[0]) / w, at(inverse[1]) / w)
}

/// The word's three letters side by side, each in its own box.
fn boxes() -> [[f32; 4]; 3] {
    [0.0, 1.0, 2.0].map(|i| [i * BOX[0], 0.0, BOX[0], BOX[1]])
}

/// The large picture averaged down: for each pixel the share of 16 by 16 points inside a letter.
fn averaged(size: (u32, u32), plane: [[f32; 3]; 3]) -> Vec<f32> {
    const POINTS: usize = 16;
    let word = word();
    let mut cover = Vec::with_capacity((size.0 * size.1) as usize);
    for y in 0..size.1 {
        for x in 0..size.0 {
            let mut inside = 0;
            for j in 0..POINTS {
                for i in 0..POINTS {
                    let (px, py) = back(
                        plane,
                        f64::from(x) + (i as f64 + 0.5) / POINTS as f64,
                        f64::from(y) + (j as f64 + 0.5) / POINTS as f64,
                    );
                    let letter = (px / f64::from(BOX[0])).floor();
                    if (0.0..3.0).contains(&letter) && (0.0..f64::from(BOX[1])).contains(&py) {
                        let local = (px - letter * f64::from(BOX[0])) as f32;
                        inside += usize::from(word[letter as usize].inside(local, py as f32));
                    }
                }
            }
            cover.push(inside as f32 / (POINTS * POINTS) as f32);
        }
    }
    cover
}

fn shapes(outlines: &mut Outlines) -> Vec<Letter> {
    word()
        .iter()
        .zip(boxes())
        .map(|(outline, rect)| Letter {
            rect,
            part: [0.0, 0.0, BOX[0], BOX[1]],
            tint: [1.0; 4],
            ink: Ink::Shape(outlines.add(outline).unwrap()),
        })
        .collect()
}

/// The most and the mean the drawn picture's cover differs from the picture averaged down.
fn off(gpu: &HeadlessDevice, size: (u32, u32), plane: [[f32; 3]; 3]) -> (f32, f32) {
    let cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 64 * 64).unwrap();
    let mut outlines = Outlines::new(&gpu.device);
    let letters = shapes(&mut outlines);
    let pixels = drawn(gpu, &cache, &mut outlines, &letters, size, plane);
    let wanted = averaged(size, plane);
    let (mut most, mut sum) = (0.0f32, 0.0);
    for (pixel, wanted) in pixels.as_chunks::<4>().0.iter().zip(&wanted) {
        // white ink: every channel is the cover
        assert_eq!(pixel[0], pixel[3]);
        let d = (f32::from(pixel[3]) / 255.0 - wanted).abs();
        most = most.max(d);
        sum += d;
    }
    assert!(wanted.iter().sum::<f32>() > 4.0, "the picture has ink");
    (most, sum / wanted.len() as f32)
}

fn scaled(sx: f32, sy: f32) -> ((u32, u32), [[f32; 3]; 3]) {
    // not on whole pixels: 3.3 across and 2.7 down
    let size = (
        (PICTURE.0 * sx).ceil() as u32 + 8,
        (PICTURE.1 * sy).ceil() as u32 + 8,
    );
    (size, [[sx, 0.0, 3.3], [0.0, sy, 2.7], [0.0, 0.0, 1.0]])
}

#[test]
fn a_shape_at_every_size_is_the_large_picture_averaged_down() {
    let Some(gpu) = headless_device() else { return };
    for scale in [0.25, 0.5, 1.0, 1.7, 4.0] {
        let (size, plane) = scaled(scale, scale);
        let (most, mean) = off(&gpu, size, plane);
        eprintln!("{scale} times: off by {most:.4} at the most, {mean:.5} in the mean");
        assert!(
            most <= STRETCHED && mean <= MEAN,
            "{scale} times: {most} {mean}"
        );
    }
}

#[test]
fn a_shape_stretched_only_one_way_is_the_large_picture_averaged_down() {
    let Some(gpu) = headless_device() else { return };
    // wider only, and pressed in its height as the tube's switch presses it
    for (sx, sy) in [(1.7, 1.0), (1.0, 1.7), (0.9, 0.3), (2.5, 0.12)] {
        let (size, plane) = scaled(sx, sy);
        let (most, mean) = off(&gpu, size, plane);
        eprintln!("{sx} by {sy}: off by {most:.4} at the most, {mean:.5} in the mean");
        assert!(
            most <= STRETCHED && mean <= MEAN,
            "{sx} by {sy}: {most} {mean}"
        );
    }
}

#[test]
fn a_shape_turned_slanted_or_in_perspective_is_the_large_picture_averaged_down() {
    let Some(gpu) = headless_device() else { return };
    let size = (160, 120);
    let (sin, cos) = 15f32.to_radians().sin_cos();
    let s = 1.7;
    // about the picture's middle, which comes to the target's middle
    let turned = [
        [s * cos, -s * sin, 80.3 - s * (cos * 36.0 - sin * 16.0)],
        [s * sin, s * cos, 60.7 - s * (sin * 36.0 + cos * 16.0)],
        [0.0, 0.0, 1.0],
    ];
    let slanted = [[1.5, -0.45, 20.3], [0.0, 1.5, 30.7], [0.0, 0.0, 1.0]];
    // the right side further away than the left
    let perspective = [[1.9, 0.0, 6.3], [0.1, 1.9, 20.7], [0.004, 0.0, 1.0]];
    for (name, plane) in [
        ("turned by 15 degrees", turned),
        ("slanted", slanted),
        ("in perspective", perspective),
    ] {
        let (most, mean) = off(&gpu, size, plane);
        eprintln!("{name}: off by {most:.4} at the most, {mean:.5} in the mean");
        assert!(most <= TURNED && mean <= MEAN, "{name}: {most} {mean}");
    }
}

#[test]
fn at_its_own_size_and_place_a_shape_covers_each_pixel_as_its_outline_does() {
    let Some(gpu) = headless_device() else { return };
    let cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 64 * 64).unwrap();
    let mut outlines = Outlines::new(&gpu.device);
    let letters = shapes(&mut outlines);
    let size = (72, 32);
    let plane = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let pixels = drawn(&gpu, &cache, &mut outlines, &letters, size, plane);
    let word = word();
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = ((i % 72) as f32, (i / 72) as f32);
        let letter = (x / BOX[0]) as usize;
        let left = x - letter as f32 * BOX[0];
        let cover = word[letter].cover([left, y], [left + 1.0, y + 1.0]);
        let wanted = (cover * 255.0).round() as i32;
        assert!(
            (i32::from(pixel[3]) - wanted).abs() <= 1,
            "({x}, {y}): {} for {wanted}",
            pixel[3]
        );
    }
}

#[test]
fn the_cover_of_a_box_is_its_share_inside_the_outline() {
    let peak = peak();
    // all inside, all outside, and half of a box the left side runs through from corner to
    // corner (it climbs 2.6 for each 1 across)
    let near = |cover: f32, wanted: f32| (cover - wanted).abs() < 1e-5;
    assert!(near(peak.cover([11.0, 24.0], [13.0, 26.0]), 1.0));
    assert!(near(peak.cover([0.0, 0.0], [2.0, 2.0]), 0.0));
    let half = peak.cover([4.0, 21.2], [5.0, 23.8]);
    assert!(near(half, 0.5), "{half}");
    // the hole is not ink
    assert!(near(peak.cover([11.5, 20.0], [12.5, 21.0]), 0.0));
    assert!(peak.inside(12.0, 26.0) && !peak.inside(12.0, 20.0) && !peak.inside(1.0, 5.0));
    // Two strokes over each other are covered once where both are full. A box on the edge of
    // both takes the two shares added up, not what the two cover together (three quarters
    // here): so does the bitmap the font's own code draws of such a letter.
    let crossed = crossed();
    assert!(near(crossed.cover([11.0, 16.0], [13.0, 18.0]), 1.0));
    assert!(near(crossed.cover([10.0, 15.0], [12.0, 17.0]), 1.0));
    assert!(near(crossed.cover([9.0, 14.0], [12.0, 17.0]), 2.0 / 3.0));
    // the whole box: the peak's area less its hole, of 24 by 32
    let all = peak.cover([0.0, 0.0], [24.0, 32.0]);
    assert!(near(all, (260.0 - 27.0) / 768.0), "{all}");
}

#[test]
fn a_curve_is_cut_into_pieces_that_keep_within_the_tolerance() {
    let ring = ring();
    let [left, top, right, bottom] = ring.bounds().unwrap();
    assert_eq!([left, top, right, bottom], [4.0, 7.0, 20.0, 27.0]);
    // every run is closed: each piece starts where the one before ended, or a run starts
    let mut ends = 0;
    for pair in ring.pieces().windows(2) {
        ends += usize::from(pair[0][2..] != pair[1][..2]);
    }
    assert_eq!(ends, 1, "two runs");
    // the outer oval's pieces lie on it within the tolerance: an ellipse of 8 by 10 (the
    // curves themselves are within 0.003 of it)
    let mut outer = 0;
    for &[x0, y0, x1, y1] in ring.pieces() {
        let (mx, my) = ((x0 + x1) / 2.0 - 12.0, (y0 + y1) / 2.0 - 17.0);
        let radius = (mx / 8.0).hypot(my / 10.0);
        if radius > 0.9 {
            outer += 1;
            assert!((1.0 - radius) * 8.0 < TOLERANCE + 0.004, "{radius}");
        }
    }
    assert!((24..=64).contains(&outer), "{outer} pieces");
}

#[test]
fn an_outline_is_laid_in_bands_and_a_full_store_takes_no_more() {
    let Some(gpu) = headless_device() else { return };
    let mut outlines = Outlines::new(&gpu.device);
    assert_eq!(outlines.add(&Outline::default()), None, "no ink");
    let shape = outlines.add(&peak()).unwrap();
    // 26 pixels high: 13 bands of 2
    assert_eq!(
        (shape.start, shape.bands, shape.top, shape.band),
        (0, 13, 3.0, 2.0)
    );
    // the first band holds the two sides of the tip, each cut at the band's lower edge
    let [first, count, ..] = outlines.data[0];
    assert_eq!((first, count), (13.0, 2.0));
    for piece in &outlines.data[13..15] {
        assert!(
            piece[1].min(piece[3]) == 3.0 && piece[1].max(piece[3]) == 5.0,
            "{piece:?}"
        );
    }
    let (used, most) = outlines.used();
    assert!(used > 13 && most >= 1024 * 2048);
    outlines.most = used + 10;
    assert_eq!(outlines.add(&peak()), None, "full");
    assert_eq!(outlines.used().0, used);
    outlines.clear();
    assert_eq!(outlines.used().0, 0);
}

fn key(name: &str, cell: [u16; 2], kind: Kind) -> GlyphKey {
    GlyphKey {
        strike: Strike {
            raster_version: RasterVersion::Terminal(1),
            face_hash: [0; 32],
            face_index: 0,
            pixel_size_bits: 16f32.to_bits(),
            scale_bits: 1f64.to_bits(),
        },
        glyph: Glyph::Terminal {
            grapheme: name.into(),
            cell,
            source: [0; 32],
        },
        kind,
        subpixel_x: 0,
        subpixel_y: 0,
        variations: Box::default(),
        synthetic_bold: false,
        oblique_degrees_bits: 0,
    }
}

/// A bitmap of 8 by 8 with every fourth row full, and one with a rising pattern.
fn placed(gpu: &HeadlessDevice, cache: &mut GlyphCache, name: &str, pixels: Vec<u8>) -> Placement {
    cache
        .get(
            &gpu.device,
            &key(name, [8, 8], Kind::Mask),
            &mut |_: &GlyphKey| {
                Some(Bitmap {
                    width: 8,
                    height: 8,
                    left: 0,
                    top: 0,
                    pixels: pixels.clone().into(),
                })
            },
        )
        .unwrap()
}

#[test]
fn a_bitmap_is_its_texels_at_its_own_size_and_their_mean_when_smaller() {
    let Some(gpu) = headless_device() else { return };
    let mut cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 64 * 64).unwrap();
    let mut outlines = Outlines::new(&gpu.device);
    let rising: Vec<u8> = (0..64).map(|i| (i * 4) as u8).collect();
    let lines: Vec<u8> = (0..64)
        .map(|i| if (i / 8) % 4 == 1 { 255 } else { 0 })
        .collect();
    let letter = |placement, x: f32| Letter {
        rect: [x, 0.0, 8.0, 8.0],
        part: [0.0, 0.0, 8.0, 8.0],
        tint: [1.0; 4],
        ink: Ink::Bitmap(placement),
    };
    let letters = [
        letter(placed(&gpu, &mut cache, "rising", rising.clone()), 0.0),
        letter(placed(&gpu, &mut cache, "lines", lines), 8.0),
    ];
    let same = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let pixels = drawn(&gpu, &cache, &mut outlines, &letters, (16, 8), same);
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        if i % 16 < 8 {
            assert_eq!(pixel[3], rising[i / 16 * 8 + i % 16], "texel {i}");
        }
    }
    // A quarter of the size: each pixel is the mean of 4 by 4 texels, so the lines one texel
    // thick, one in every four rows, are an even quarter and none is lost.
    let quarter = [[0.25, 0.0, 0.0], [0.0, 0.25, 0.0], [0.0, 0.0, 1.0]];
    let pixels = drawn(&gpu, &cache, &mut outlines, &letters, (4, 2), quarter);
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i % 4, i / 4);
        let wanted = if x >= 2 {
            63.75
        } else {
            (0..16)
                .map(|t| f32::from(rising[(y * 4 + t / 4) * 8 + x * 4 + t % 4]))
                .sum::<f32>()
                / 16.0
        };
        assert!(
            (f32::from(pixel[3]) - wanted).abs() <= 1.0,
            "({x}, {y}): {}",
            pixel[3]
        );
    }
    // Twice the size: between two texels their blend, at a texel's middle the texel.
    let twice = [[2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 1.0]];
    let pixels = drawn(&gpu, &cache, &mut outlines, &letters, (32, 16), twice);
    let at = |x: usize, y: usize| f32::from(pixels[(y * 32 + x) * 4 + 3]);
    // pixels 4 and 5 lie a quarter to either side of the middle of texel 2 of the first row
    let (left, right) = (f32::from(rising[1]), f32::from(rising[3]));
    let own = f32::from(rising[2]);
    assert!(
        (at(4, 0) - (0.75 * own + 0.25 * left)).abs() <= 1.0,
        "{}",
        at(4, 0)
    );
    assert!(
        (at(5, 0) - (0.75 * own + 0.25 * right)).abs() <= 1.0,
        "{}",
        at(5, 0)
    );
}

#[test]
fn boxes_and_bitmaps_that_touch_join_without_a_gap_under_every_matrix() {
    let Some(gpu) = headless_device() else { return };
    let mut cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 64 * 64).unwrap();
    let mut outlines = Outlines::new(&gpu.device);
    let full = placed(&gpu, &mut cache, "full", vec![255; 64]);
    // four boxes of 8 by 8 in a square: two of one colour, two full bitmaps
    let letters: Vec<Letter> = [(0.0, 0.0), (8.0, 0.0), (0.0, 8.0), (8.0, 8.0)]
        .into_iter()
        .enumerate()
        .map(|(i, (x, y))| Letter {
            rect: [x, y, 8.0, 8.0],
            part: [0.0, 0.0, 8.0, 8.0],
            tint: [1.0; 4],
            ink: if i % 3 == 0 {
                Ink::Solid
            } else {
                Ink::Bitmap(full)
            },
        })
        .collect();
    let (sin, cos) = 15f32.to_radians().sin_cos();
    for (name, plane) in [
        (
            "larger by 1.7",
            [[1.7, 0.0, 10.3], [0.0, 1.7, 10.7], [0.0, 0.0, 1.0]],
        ),
        (
            "pressed",
            [[2.3, 0.0, 10.3], [0.0, 0.6, 20.7], [0.0, 0.0, 1.0]],
        ),
        (
            "turned",
            [
                [2.0 * cos, -2.0 * sin, 20.3],
                [2.0 * sin, 2.0 * cos, 8.7],
                [0.0, 0.0, 1.0],
            ],
        ),
        (
            "in perspective",
            [[2.0, 0.0, 10.3], [0.2, 2.0, 8.7], [0.01, 0.0, 1.0]],
        ),
    ] {
        let size = (64, 64);
        let pixels = drawn(&gpu, &cache, &mut outlines, &letters, size, plane);
        // every pixel that lies wholly inside the square of the four is covered in full
        let mut inside = 0;
        for y in 0..size.1 {
            for x in 0..size.0 {
                let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
                    .map(|(i, j)| back(plane, f64::from(x) + i, f64::from(y) + j));
                if corners
                    .iter()
                    .all(|&(px, py)| (0.0..16.0).contains(&px) && (0.0..16.0).contains(&py))
                {
                    inside += 1;
                    let pixel = &pixels[((y * size.0 + x) * 4) as usize..][..4];
                    assert_eq!(pixel, [255; 4], "{name}: a gap at ({x}, {y})");
                }
            }
        }
        assert!(inside > 100, "{name}: {inside} pixels inside");
    }
}

/// The cover of each pixel of the target's column `x`, 0 to 1.
fn column(pixels: &[u8], size: (u32, u32), x: u32) -> Vec<f32> {
    (0..size.1)
        .map(|y| f32::from(pixels[((y * size.0 + x) * 4 + 3) as usize]) / 255.0)
        .collect()
}

#[test]
fn a_line_thinner_than_a_pixel_is_as_faint_as_it_is_thin_and_never_lost() {
    let Some(gpu) = headless_device() else { return };
    let cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 64 * 64).unwrap();
    let mut outlines = Outlines::new(&gpu.device);
    // a line of one pixel under two cells, a run for each, pressed to a third of its height
    let line = |x: f32| Letter {
        rect: [x, 10.0, 12.0, 1.0],
        part: [0.0, 0.0, 12.0, 1.0],
        tint: [1.0; 4],
        ink: Ink::Stroke([false, true]),
    };
    let size = (40, 16);
    for step in 0..10 {
        let down = 2.0 + step as f32 * 0.1;
        let plane = [[1.3, 0.0, 2.2], [0.0, 0.3, down], [0.0, 0.0, 1.0]];
        let letters = [line(0.0), line(12.0)];
        let pixels = drawn(&gpu, &cache, &mut outlines, &letters, size, plane);
        // every column within it, the one where the two meet too
        for x in 3..33 {
            let light: f32 = column(&pixels, size, x).iter().sum();
            assert!((light - 0.3).abs() < 0.01, "{down} {x}: {light}");
        }
    }
}

#[test]
fn letters_whose_ink_runs_to_the_edges_of_their_boxes_join() {
    let Some(gpu) = headless_device() else { return };
    let cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 64 * 64).unwrap();
    let mut outlines = Outlines::new(&gpu.device);
    // a long dash as wide as its box
    let mut path = Path::new();
    path.move_to([0.0, 4.0]);
    path.line_to([10.0, 4.0]);
    path.line_to([10.0, 12.0]);
    path.line_to([0.0, 12.0]);
    let mut shape = outlines.add(&path.finish()).unwrap();
    shape.joins = true;
    let letters = [0.0, 10.0, 20.0].map(|x| Letter {
        rect: [x, 0.0, 10.0, 16.0],
        part: [0.0, 0.0, 10.0, 16.0],
        tint: [1.0; 4],
        ink: Ink::Shape(shape),
    });
    let size = (48, 24);
    for scale in [0.77, 1.0, 1.33] {
        let plane = [[scale, 0.0, 2.4], [0.0, 1.0, 3.0], [0.0, 0.0, 1.0]];
        let pixels = drawn(&gpu, &cache, &mut outlines, &letters, size, plane);
        for x in 3..(2.4 + 30.0 * scale) as u32 {
            let cover = column(&pixels, size, x);
            assert!(
                cover[7..15].iter().all(|&c| c == 1.0),
                "{scale} {x}: {cover:?}"
            );
        }
    }
}

/// A letter that fills its box of 10 by 16, which does not say that it joins.
fn block() -> Outline {
    let mut path = Path::new();
    path.move_to([0.0, 0.0]);
    path.line_to([10.0, 0.0]);
    path.line_to([10.0, 16.0]);
    path.line_to([0.0, 16.0]);
    path.finish()
}

fn block_at(shape: Shape) -> Letter {
    Letter {
        rect: [0.0, 0.0, 10.0, 16.0],
        part: [0.0, 0.0, 10.0, 16.0],
        tint: [1.0; 4],
        ink: Ink::Shape(shape),
    }
}

#[test]
fn a_letter_s_edge_is_smooth_where_it_is_the_edge_of_its_box() {
    let Some(gpu) = headless_device() else { return };
    let cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 64 * 64).unwrap();
    let mut outlines = Outlines::new(&gpu.device);
    let letters = [block_at(outlines.add(&block()).unwrap())];
    // from 3.7 to 13.7 across: 0.3 of pixel 3, whose middle lies outside, and 0.7 of pixel 13
    let plane = [[1.0, 0.0, 3.7], [0.0, 1.0, 2.0], [0.0, 0.0, 1.0]];
    let pixels = drawn(&gpu, &cache, &mut outlines, &letters, (24, 24), plane);
    for (x, wanted) in [
        (2, 0.0),
        (3, 0.3),
        (4, 1.0),
        (12, 1.0),
        (13, 0.7),
        (14, 0.0),
    ] {
        let cover = column(&pixels, (24, 24), x)[10];
        assert!((cover - wanted).abs() < 0.01, "{x}: {cover} for {wanted}");
    }
}

#[test]
fn letters_added_to_a_store_that_has_to_grow_are_drawn() {
    let Some(gpu) = headless_device() else { return };
    let cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 64 * 64).unwrap();
    let mut outlines = Outlines::new(&gpu.device);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut picture = Letters::new(&gpu.device, format, Light::Kept);
    let plane = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let mut inked = |outlines: &mut Outlines| {
        let letter = block_at(outlines.add(&block()).unwrap());
        picture.upload(&gpu.device, &gpu.queue, &cache, outlines, [letter]);
        let pixels = shown(&gpu, &picture, (10, 16), plane);
        assert!(pixels.iter().all(|&v| v == 255));
        outlines.bytes()
    };
    let small = inked(&mut outlines);
    while outlines.used().0 * TEXEL_BYTES as usize <= small {
        outlines.add(&ring()).unwrap();
    }
    assert!(inked(&mut outlines) > small, "it has grown");
}

#[test]
fn a_bitmap_in_colour_keeps_its_colours_and_its_clear_places() {
    let Some(gpu) = headless_device() else { return };
    let mut cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 64 * 64).unwrap();
    let mut outlines = Outlines::new(&gpu.device);
    // straight colour, half clear, and below it nothing at all
    let texels: Vec<u8> = (0..64)
        .flat_map(|i| {
            if i < 32 {
                [200, 100, 50, 128]
            } else {
                [255, 255, 255, 0]
            }
        })
        .collect();
    let placement = cache
        .get(
            &gpu.device,
            &key("colour", [8, 8], Kind::Colour),
            &mut |_: &GlyphKey| {
                Some(Bitmap {
                    width: 8,
                    height: 8,
                    left: 0,
                    top: 0,
                    pixels: texels.clone().into(),
                })
            },
        )
        .unwrap();
    let letters = [Letter {
        rect: [0.0, 0.0, 8.0, 8.0],
        part: [0.0, 0.0, 8.0, 8.0],
        // an emoji takes no tint
        tint: [0.0, 0.0, 0.0, 1.0],
        ink: Ink::Bitmap(placement),
    }];
    let plane = [[0.5, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 1.0]];
    let pixels = drawn(&gpu, &cache, &mut outlines, &letters, (4, 4), plane);
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let wanted = if i < 8 { [100, 50, 25, 128] } else { [0; 4] };
        for (a, b) in pixel.iter().zip(wanted) {
            assert!(a.abs_diff(b) <= 1, "{i}: {pixel:?} for {wanted:?}");
        }
    }
}

#[test]
fn a_run_of_letters_goes_on_while_they_agree_on_their_pages() {
    let Some(gpu) = headless_device() else { return };
    let cache = GlyphCache::new(&gpu.device, &gpu.queue, 5 * 64 * 64).unwrap();
    let mut outlines = Outlines::new(&gpu.device);
    let shape = outlines.add(&peak()).unwrap();
    let bitmap = |kind, page| {
        Ink::Bitmap(Placement {
            kind,
            page,
            origin: [0, 0],
            size: [1, 1],
            left: 0,
            top: 0,
        })
    };
    let letter = |ink| Letter {
        rect: [0.0, 0.0, 1.0, 1.0],
        part: [0.0, 0.0, 1.0, 1.0],
        tint: [1.0; 4],
        ink,
    };
    let mut picture = Letters::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm, Light::Kept);
    // boxes and shapes need no page and stay in the run; a second page of coverage starts one
    picture.upload(
        &gpu.device,
        &gpu.queue,
        &cache,
        &mut outlines,
        [
            Ink::Solid,
            Ink::Shape(shape),
            bitmap(Kind::Mask, 0),
            bitmap(Kind::Colour, 0),
            Ink::Shape(shape),
            bitmap(Kind::Mask, 0),
        ]
        .map(letter),
    );
    assert_eq!(picture.batches, [((0, 0), 0..6)]);
    assert_eq!(picture.count(), 6);
    assert_eq!(picture.bytes(), 6 * INSTANCE_BYTES);
}

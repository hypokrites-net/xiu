/* SPDX-License-Identifier: BSD-3-Clause */
use std::{fs::File, io::BufReader, path::Path};
use xiu_draw::Rgba8Image;

pub const CHANNEL_TOLERANCE: u8 = 2;

pub fn compare(
    page: &str,
    scale: &str,
    expected: &Rgba8Image,
    actual: &Rgba8Image,
) -> Result<(), String> {
    if (expected.width, expected.height) != (actual.width, actual.height) {
        return Err(format!(
            "{page} at {scale}x: entire image size differs: expected {}x{}, got {}x{}",
            expected.width, expected.height, actual.width, actual.height
        ));
    }
    let length = expected.width as usize * expected.height as usize * 4;
    if expected.pixels.len() != length || actual.pixels.len() != length {
        return Err(format!(
            "{page} at {scale}x: invalid RGBA buffer for entire image"
        ));
    }
    let (mut left, mut top, mut right, mut bottom) = (actual.width, actual.height, 0, 0);
    let (mut count, mut max_delta) = (0, 0);
    let (expected_pixels, _) = expected.pixels.as_chunks::<4>();
    let (actual_pixels, _) = actual.pixels.as_chunks::<4>();
    for (i, (want, got)) in expected_pixels.iter().zip(actual_pixels).enumerate() {
        let delta = want
            .iter()
            .zip(got)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        max_delta = max_delta.max(delta);
        if delta > CHANNEL_TOLERANCE {
            let (x, y) = (i as u32 % actual.width, i as u32 / actual.width);
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
            count += 1;
        }
    }
    if count == 0 {
        if max_delta != 0 {
            eprintln!(
                "{page} at {scale}x: maximum channel delta {max_delta} (limit {CHANNEL_TOLERANCE})"
            );
        }
        return Ok(());
    }
    Err(format!(
        "{page} at {scale}x: {count} pixels differ in ({left},{top})..=({right},{bottom}); maximum channel delta {max_delta}, limit {CHANNEL_TOLERANCE}"
    ))
}

pub fn read_png(path: &Path) -> Result<Rgba8Image, String> {
    let mut reader =
        png::Decoder::new(BufReader::new(File::open(path).map_err(|e| e.to_string())?))
            .read_info()
            .map_err(|e| e.to_string())?;
    let mut pixels = vec![0; reader.output_buffer_size().ok_or("oversized PNG")?];
    let info = reader.next_frame(&mut pixels).map_err(|e| e.to_string())?;
    if (info.bit_depth, info.color_type) != (png::BitDepth::Eight, png::ColorType::Rgba) {
        return Err("expected RGBA8 PNG".into());
    }
    pixels.truncate(info.buffer_size());
    Ok(Rgba8Image {
        width: info.width,
        height: info.height,
        pixels,
    })
}

pub fn write_png(path: &Path, image: &Rgba8Image) {
    let mut encoder = png::Encoder::new(File::create(path).unwrap(), image.width, image.height);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&image.pixels).unwrap();
    writer.finish().unwrap();
}

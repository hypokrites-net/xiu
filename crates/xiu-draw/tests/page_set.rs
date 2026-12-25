// SPDX-License-Identifier: BSD-3-Clause
#![cfg(feature = "display-list")]

#[path = "page_set/pictures.rs"]
mod pictures;

use pictures::{CHANNEL_TOLERANCE, compare, read_png, write_png};
use xiu_draw::Rgba8Image;

fn blank() -> Rgba8Image {
    Rgba8Image {
        width: 8,
        height: 8,
        pixels: vec![255; 8 * 8 * 4],
    }
}

fn ink(image: &mut Rgba8Image, x: usize, y: usize, value: u8) {
    let start = (y * image.width as usize + x) * 4;
    image.pixels[start..start + 3].fill(value);
}

fn square(x: usize, y: usize) -> Rgba8Image {
    let mut image = blank();
    for row in y..y + 2 {
        for col in x..x + 2 {
            ink(&mut image, col, row, 0);
        }
    }
    image
}

#[test]
fn moved_box_reports_the_union_of_old_and_new_ink() {
    let diff = compare("border", "1.5", &square(1, 2), &square(2, 2)).unwrap_err();
    assert!(
        diff.contains("border at 1.5x: 4 pixels differ in (1,2)..=(3,3)"),
        "{diff}"
    );
}

#[test]
fn one_channel_one_step_over_tolerance_fails() {
    let expected = blank();
    let mut actual = blank();
    actual.pixels[1] -= CHANNEL_TOLERANCE;
    assert!(compare("colour", "2", &expected, &actual).is_ok());
    actual.pixels[1] -= 1;
    assert!(compare("colour", "2", &expected, &actual).is_err());
}

#[test]
fn missing_glyph_fails() {
    let expected = square(1, 1);
    assert!(compare("text", "1", &expected, &blank()).is_err());
}

#[test]
fn stale_png_fails_at_comparison() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("page-set-stale.png");
    let old = square(1, 2);
    write_png(&path, &old);
    let saved = read_png(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(compare("background", "2", &saved, &old).is_ok());
    let mut current = square(1, 2);
    ink(&mut current, 6, 6, 32);
    assert!(compare("background", "2", &saved, &current).is_err());
}

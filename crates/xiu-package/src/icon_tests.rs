use crate::icon::*;

/// The pixel at a place given in 256ths of the side.
fn at(size: u32, pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = (y * size / 256 * size + x * size / 256) as usize * 4;
    pixels[i..i + 4].try_into().unwrap()
}

fn sizes() -> impl Iterator<Item = u32> {
    WINDOWS.into_iter().chain(LINUX)
}

fn blue([r, g, b, _]: [u8; 4]) -> bool {
    b > 150 && b > g && g > r && b - r > 90
}

fn read_png(bytes: &[u8]) -> (u32, Vec<u8>) {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut data).unwrap();
    assert_eq!(
        (info.color_type, info.width),
        (png::ColorType::Rgba, info.height)
    );
    (info.width, data)
}

#[test]
fn every_size_has_the_ground_the_white_strokes_and_the_blue_one() {
    for size in sizes() {
        let data = pixels(size);
        assert_eq!(data.len(), (size * size * 4) as usize);
        for (x, y) in [(0, 0), (255, 0), (0, 255), (255, 255)] {
            assert_eq!(at(size, &data, x, y)[3], 0, "{size}");
        }
        // the ground: whole, dark, and darker below
        let (above, below) = (at(size, &data, 128, 20), at(size, &data, 88, 232));
        assert_eq!((above[3], below[3]), (255, 255), "{size}");
        assert!(
            above[..3].iter().all(|c| (24..60).contains(c)),
            "{size}: {above:?}"
        );
        assert!(below[..3].iter().all(|c| *c < 20), "{size}: {below:?}");
        // the upright of the person, and the last stroke at the lower right
        let upright = (0..256).any(|x| at(size, &data, x, 160) == [244, 245, 248, 255]);
        assert!(upright, "{size}");
        let last = (150..220).any(|y| blue(at(size, &data, 184, y)));
        let elsewhere = (0..140).any(|y| (0..256).any(|x| blue(at(size, &data, x, y))));
        assert_eq!((last, elsewhere), (true, false), "{size}");
    }
}

#[test]
fn the_large_sizes_have_a_glow_and_a_light_edge() {
    // how much bluer the ground is just below the last stroke than far from it
    let glow = |size: u32| {
        let data = pixels(size);
        let end = (0..256).rfind(|y| blue(at(size, &data, 184, *y))).unwrap();
        let y = end + 8.max(512 / size);
        let (near, far) = (at(size, &data, 184, y), at(size, &data, 24, y));
        i32::from(near[2]) - i32::from(far[2])
    };
    // the smallest ones have other strokes
    for size in sizes().filter(|n| *n > 24) {
        let data = pixels(size);
        assert_eq!(glow(size) > 30, size > 48, "{size}: {}", glow(size));
        let (edge, inside) = (at(size, &data, 128, 9), at(size, &data, 128, 16));
        assert_eq!(
            edge[0] > inside[0] + 8,
            size > 48,
            "{size}: {edge:?} {inside:?}"
        );
    }
    // it is as wide at every size
    assert!(
        (glow(128) - glow(256)).abs() < 20,
        "{} {}",
        glow(128),
        glow(256)
    );
}

#[test]
fn the_smallest_sizes_keep_the_character_legible() {
    const WHITE: [u8; 4] = [244, 245, 248, 255];
    for size in [16, 20, 22, 24] {
        let data = pixels(size);
        let pixel = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * size + x) * 4) as usize;
            data[i..i + 4].try_into().unwrap()
        };
        // the two uprights are whole columns with nothing grey beside them, and dark between them
        let row: Vec<[u8; 4]> = (0..size * 29 / 64)
            .map(|x| pixel(x, size * 21 / 32))
            .collect();
        let light: Vec<usize> = (0..row.len()).filter(|x| row[*x] == WHITE).collect();
        let dark = row.iter().filter(|p| p[0] < 40).count();
        assert_eq!(light.len() + dark, row.len(), "{size}: {row:?}");
        let gaps = light.windows(2).filter(|x| x[1] - x[0] > 1).count();
        assert_eq!((gaps, light.len() >= 3), (1, true), "{size}: {row:?}");
        // the ground goes to the edge, the character nearly fills it, and the last stroke can be seen
        assert_eq!(pixel(size / 2, 0)[3], 255, "{size}");
        let white = |y: &u32| (0..size).any(|x| pixel(x, *y)[0] > 200);
        let rows = (0..size).filter(white).count() as u32;
        assert!(rows * 4 >= size * 3, "{size}: {rows}");
        let blues = (0..size * size).filter(|i| blue(pixel(i % size, i / size)));
        assert!(blues.count() as u32 * 25 >= size * size, "{size}");
    }
}

#[test]
fn a_png_has_the_pixels() {
    for size in sizes() {
        assert_eq!(read_png(&png(size)), (size, pixels(size)));
    }
}

fn number(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

/// The side and the pixels of an image in an icon.
fn read_image(bytes: &[u8]) -> (u32, Vec<u8>) {
    if bytes.starts_with(b"\x89PNG") {
        return read_png(bytes);
    }
    let side = number(bytes, 4);
    // twice the height, one plane of 32 bits, not packed
    assert_eq!((number(bytes, 0), number(bytes, 8)), (40, side * 2));
    assert_eq!((number(bytes, 12), number(bytes, 16)), (1 | 32 << 16, 0));
    let (colours, mask) = bytes[40..].split_at(side * side * 4);
    assert_eq!(mask, vec![0; side.div_ceil(32) * 4 * side]);
    let rows = colours.chunks(side * 4).rev();
    let pixels = rows.flat_map(|row| row.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    (side as u32, pixels.collect())
}

/// Reads the list of an icon: side, length, and what says where each image is.
fn read_list(bytes: &[u8], place: usize) -> Vec<(u32, usize, usize)> {
    let count = usize::from(bytes[4]);
    assert_eq!(bytes[..6], [0, 0, 1, 0, WINDOWS.len() as u8, 0]);
    let entries = bytes[6..].chunks(12 + place).take(count);
    entries
        .map(|e| {
            assert_eq!((e[0], &e[2..8]), (e[1], &[0, 0, 1, 0, 32, 0][..]));
            let side = if e[0] == 0 { 256 } else { u32::from(e[0]) };
            let wide = [&e[12..], &[0; 4]].concat();
            (side, number(e, 8), number(&wide, 0))
        })
        .collect()
}

#[test]
fn the_icon_file_of_windows_has_every_size() {
    let bytes = ico();
    let mut end = 6 + 16 * WINDOWS.len();
    let entries = read_list(&bytes, 4);
    assert_eq!(entries.iter().map(|e| e.0).collect::<Vec<_>>(), WINDOWS);
    for (side, length, start) in entries {
        assert_eq!(start, end);
        end += length;
        assert_eq!(read_image(&bytes[start..end]), (side, pixels(side)));
    }
    assert_eq!(end, bytes.len());
}

#[test]
fn the_resource_for_the_linker_is_the_same_icon() {
    let bytes = resource();
    let (mut at, mut found) = (0, Vec::new());
    while at < bytes.len() {
        let length = number(&bytes, at);
        assert_eq!(number(&bytes, at + 4), 32);
        // kind and number, each after the sign that it is one and not a name
        let [kind, name] = [8, 12].map(|i| {
            assert_eq!(number(&bytes, at + i) & 0xffff, 0xffff);
            number(&bytes, at + i) >> 16
        });
        found.push((kind, name, &bytes[at + 32..at + 32 + length]));
        at = (at + 32 + length).next_multiple_of(4);
    }
    assert_eq!(at, bytes.len());
    assert_eq!(found[0], (0, 0, &[][..]));
    let (kind, name, list) = found.pop().unwrap();
    assert_eq!((kind, name), (14, 1));
    let entries = read_list(list, 2);
    assert_eq!(entries.len(), found.len() - 1);
    for ((side, length, number), size) in entries.into_iter().zip(WINDOWS) {
        let image = found[1..].iter().find(|f| f.1 == number).unwrap();
        assert_eq!((side, image.0, image.2.len()), (size, 3, length));
        assert_eq!(read_image(image.2), (size, pixels(size)));
    }
}

#[test]
fn a_number_in_the_svg_may_be_below_zero() {
    let numbers = [(-105, 100), (-1, 100), (5, 2), (7, 7)].map(|(v, parts)| decimal(v, parts));
    assert_eq!(numbers, ["-1.05", "-0.01", "2.50", "1.00"]);
}

/// Drawn by the renderer of the pages, which knows nothing of this drawing.
#[test]
fn the_svg_shows_the_same_drawing() {
    let drawn = lhtml_image::BuiltinDecoder::default()
        .decode_at(svg().as_bytes(), 256, 256, "")
        .unwrap();
    let ours = pixels(256);
    assert_eq!((drawn.width, drawn.height), (256, 256));
    let (mut sum, mut far) = (0, 0);
    for (a, b) in drawn.pixels.chunks(4).zip(ours.chunks(4)) {
        // what is not covered has no colour
        let seen = |p: &[u8]| [0, 1, 2, 3].map(|i| i32::from(p[i]) * i32::from(p[3]) / 255);
        let (a, b) = (seen(a), seen(b));
        let most = (0..4).map(|i| (a[i] - b[i]).abs()).max().unwrap();
        sum += most;
        far += i32::from(most > 40);
    }
    assert!(sum < 256 * 256, "{sum}");
    assert!(far < 100, "{far}");
}

/// `cargo run -p xiu-package -- icon OUT` writes it again, as `icon_path(256, ..)`.
#[test]
fn the_picture_in_the_readme_is_the_icon() {
    let picture = include_bytes!("../../../docs/liminal-xiu.png");
    assert_eq!(read_png(picture), (256, pixels(256)));
}

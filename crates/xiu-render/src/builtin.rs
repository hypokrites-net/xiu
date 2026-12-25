//! Cell-exact masks. The four arm weights below follow the Unicode Box Drawing chart.
//! Block Elements and Braille Patterns use their fractions and dot numbers directly.
//! The private-use separator assignments follow the [Powerline Extra Symbols names].
//!
//! [Powerline Extra Symbols names]: https://github.com/ryanoasis/nerd-fonts/blob/master/bin/scripts/lib/i_ple.sh

use std::ops::Range;

pub(crate) fn character(grapheme: &str) -> Option<char> {
    // Every supported scalar occupies three UTF-8 bytes.
    if grapheme.len() != 3 {
        return None;
    }
    grapheme.chars().next().filter(|&ch| supported(ch))
}

fn supported(ch: char) -> bool {
    matches!(ch, '\u{2500}'..='\u{259f}' | '\u{2800}'..='\u{28ff}' | '\u{e0b0}'..='\u{e0bf}')
}

// Left, right, up, down. 0 absent, 1 light, 2 heavy, 3 double.
// Curves have light arms at their ends. Diagonals have no orthogonal arms.
#[rustfmt::skip]
const ARMS: [[u8; 4]; 128] = [
    [1, 1, 0, 0], [2, 2, 0, 0], [0, 0, 1, 1], [0, 0, 2, 2], // 2500 ─━│┃
    [1, 1, 0, 0], [2, 2, 0, 0], [0, 0, 1, 1], [0, 0, 2, 2], // 2504 ┄┅┆┇
    [1, 1, 0, 0], [2, 2, 0, 0], [0, 0, 1, 1], [0, 0, 2, 2], // 2508 ┈┉┊┋
    [0, 1, 0, 1], [0, 2, 0, 1], [0, 1, 0, 2], [0, 2, 0, 2], // 250C ┌┍┎┏
    [1, 0, 0, 1], [2, 0, 0, 1], [1, 0, 0, 2], [2, 0, 0, 2], // 2510 ┐┑┒┓
    [0, 1, 1, 0], [0, 2, 1, 0], [0, 1, 2, 0], [0, 2, 2, 0], // 2514 └┕┖┗
    [1, 0, 1, 0], [2, 0, 1, 0], [1, 0, 2, 0], [2, 0, 2, 0], // 2518 ┘┙┚┛
    [0, 1, 1, 1], [0, 2, 1, 1], [0, 1, 2, 1], [0, 1, 1, 2], // 251C ├┝┞┟
    [0, 1, 2, 2], [0, 2, 2, 1], [0, 2, 1, 2], [0, 2, 2, 2], // 2520 ┠┡┢┣
    [1, 0, 1, 1], [2, 0, 1, 1], [1, 0, 2, 1], [1, 0, 1, 2], // 2524 ┤┥┦┧
    [1, 0, 2, 2], [2, 0, 2, 1], [2, 0, 1, 2], [2, 0, 2, 2], // 2528 ┨┩┪┫
    [1, 1, 0, 1], [2, 1, 0, 1], [1, 2, 0, 1], [2, 2, 0, 1], // 252C ┬┭┮┯
    [1, 1, 0, 2], [2, 1, 0, 2], [1, 2, 0, 2], [2, 2, 0, 2], // 2530 ┰┱┲┳
    [1, 1, 1, 0], [2, 1, 1, 0], [1, 2, 1, 0], [2, 2, 1, 0], // 2534 ┴┵┶┷
    [1, 1, 2, 0], [2, 1, 2, 0], [1, 2, 2, 0], [2, 2, 2, 0], // 2538 ┸┹┺┻
    [1, 1, 1, 1], [2, 1, 1, 1], [1, 2, 1, 1], [2, 2, 1, 1], // 253C ┼┽┾┿
    [1, 1, 2, 1], [1, 1, 1, 2], [1, 1, 2, 2], [2, 1, 2, 1], // 2540 ╀╁╂╃
    [1, 2, 2, 1], [2, 1, 1, 2], [1, 2, 1, 2], [2, 2, 2, 1], // 2544 ╄╅╆╇
    [2, 2, 1, 2], [2, 1, 2, 2], [1, 2, 2, 2], [2, 2, 2, 2], // 2548 ╈╉╊╋
    [1, 1, 0, 0], [2, 2, 0, 0], [0, 0, 1, 1], [0, 0, 2, 2], // 254C ╌╍╎╏
    [3, 3, 0, 0], [0, 0, 3, 3], [0, 3, 0, 1], [0, 1, 0, 3], // 2550 ═║╒╓
    [0, 3, 0, 3], [3, 0, 0, 1], [1, 0, 0, 3], [3, 0, 0, 3], // 2554 ╔╕╖╗
    [0, 3, 1, 0], [0, 1, 3, 0], [0, 3, 3, 0], [3, 0, 1, 0], // 2558 ╘╙╚╛
    [1, 0, 3, 0], [3, 0, 3, 0], [0, 3, 1, 1], [0, 1, 3, 3], // 255C ╜╝╞╟
    [0, 3, 3, 3], [3, 0, 1, 1], [1, 0, 3, 3], [3, 0, 3, 3], // 2560 ╠╡╢╣
    [3, 3, 0, 1], [1, 1, 0, 3], [3, 3, 0, 3], [3, 3, 1, 0], // 2564 ╤╥╦╧
    [1, 1, 3, 0], [3, 3, 3, 0], [3, 3, 1, 1], [1, 1, 3, 3], // 2568 ╨╩╪╫
    [3, 3, 3, 3], [0, 1, 0, 1], [1, 0, 0, 1], [1, 0, 1, 0], // 256C ╬╭╮╯
    [0, 1, 1, 0], [0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0], // 2570 ╰╱╲╳
    [1, 0, 0, 0], [0, 0, 1, 0], [0, 1, 0, 0], [0, 0, 0, 1], // 2574 ╴╵╶╷
    [2, 0, 0, 0], [0, 0, 2, 0], [0, 2, 0, 0], [0, 0, 0, 2], // 2578 ╸╹╺╻
    [1, 2, 0, 0], [0, 0, 1, 2], [2, 1, 0, 0], [0, 0, 2, 1], // 257C ╼╽╾╿
];

struct Mask {
    width: i32,
    height: i32,
    pixels: Vec<u8>,
}

impl Mask {
    fn rect(&mut self, x: Range<i32>, y: Range<i32>) {
        let x = x.start.clamp(0, self.width)..x.end.clamp(0, self.width);
        for row in y.start.max(0)..y.end.min(self.height) {
            let base = row as usize * self.width as usize;
            self.pixels[base + x.start as usize..base + x.end as usize].fill(255);
        }
    }

    fn sample(&mut self, inside: impl Fn(f64, f64) -> bool) {
        // Sample the centres of a fixed 4 by 4 grid inside each physical pixel.
        for (i, pixel) in self.pixels.iter_mut().enumerate() {
            let x = (i % self.width as usize) as f64;
            let y = (i / self.width as usize) as f64;
            let mut hits = 0;
            for dy in 0..4 {
                for dx in 0..4 {
                    hits += u16::from(inside(
                        x + (dx as f64 + 0.5) / 4.,
                        y + (dy as f64 + 0.5) / 4.,
                    ));
                }
            }
            *pixel = ((hits * 255 + 8) / 16) as u8;
        }
    }
}

fn band(size: i32, thickness: i32) -> Range<i32> {
    let start = (size - thickness).div_euclid(2);
    start..start + thickness
}

fn draw_axis(mask: &mut Mask, along: [u8; 2], across: [u8; 2], t: i32, vertical: bool) {
    let (length, breadth) = if vertical {
        (mask.height, mask.width)
    } else {
        (mask.width, mask.height)
    };
    for (direction, weight) in along.into_iter().enumerate() {
        if weight == 0 {
            continue;
        }
        let double = weight == 3;
        let stroke = if weight == 2 { 2 * t } else { t };
        let centre_band = band(breadth, stroke);
        let join_weight = across[0].max(across[1]);
        let rails: &[i32] = if double { &[-1, 1] } else { &[0] };
        for &rail in rails {
            let stripe = centre_band.start + rail * t..centre_band.end + rail * t;
            // A continuing rail (its opposite arm is present) runs straight
            // through the centre band. A rail that ends here mitres: the nearest
            // rail at an inside corner, the furthest at an outside corner (╔).
            let join = if join_weight == 0 {
                let centre = (length + 1) / 2;
                centre..centre
            } else {
                let width = if join_weight == 2 { 2 * t } else { t };
                let mut join = band(length, width);
                if join_weight == 3 {
                    let toward_double =
                        (rail < 0 && across[0] == 3) || (rail > 0 && across[1] == 3);
                    let near = toward_double || (rail == 0 && across == [3, 3]);
                    let step = if along[1 - direction] != 0 {
                        0
                    } else if near {
                        t
                    } else {
                        -t
                    };
                    let offset = if direction == 1 { step } else { -step };
                    join = join.start + offset..join.end + offset;
                }
                join
            };
            let arm = if direction == 0 {
                0..join.end
            } else {
                join.start..length
            };
            if vertical {
                mask.rect(stripe, arm);
            } else {
                mask.rect(arm, stripe);
            }
        }
    }
}

fn dashed(mask: &mut Mask, code: u32, t: i32) {
    let count = match code {
        0x2504..=0x2507 => 3,
        0x2508..=0x250b => 4,
        _ => 2,
    };
    let width = if code & 1 == 0 { t } else { 2 * t };
    let vertical = code & 2 != 0;
    let (length, breadth) = if vertical {
        (mask.height, mask.width)
    } else {
        (mask.width, mask.height)
    };
    let stroke = band(breadth, width);
    let intervals = 2 * count - 1;
    for dash in 0..count {
        let cut = |i| (i * length + intervals / 2) / intervals;
        let ink = cut(2 * dash)..cut(2 * dash + 1);
        if vertical {
            mask.rect(stroke.clone(), ink);
        } else {
            mask.rect(ink, stroke.clone());
        }
    }
}

fn arc(mask: &mut Mask, arms: [u8; 4], t: i32) {
    let half = f64::from(t) / 2.;
    let cx = f64::from(band(mask.width, t).start) + half;
    let cy = f64::from(band(mask.height, t).start) + half;
    let radius = f64::from(mask.width.min(mask.height)) * 0.25;
    mask.sample(|x, y| {
        let u = if arms[1] == 1 { x - cx } else { cx - x };
        let v = if arms[3] == 1 { y - cy } else { cy - y };
        if u >= radius {
            v.abs() <= half
        } else if v >= radius {
            u.abs() <= half
        } else {
            ((u - radius).hypot(v - radius) - radius).abs() <= half
        }
    });
}

fn diagonal(mask: &mut Mask, code: u32, t: i32) {
    let (w, h) = (f64::from(mask.width), f64::from(mask.height));
    let limit = f64::from(t) * 0.5 * w.hypot(h);
    mask.sample(|x, y| {
        (code != 0x2571 && (x * h - y * w).abs() <= limit)
            || (code != 0x2572 && ((w - x) * h - y * w).abs() <= limit)
    });
}

fn blocks(mask: &mut Mask, code: u32) {
    let (w, h) = (mask.width, mask.height);
    // Use the same rounded boundary from either side, including at odd sizes.
    let cut = |size: i32, eighths: i32| (size * eighths + 4) / 8;
    let (cx, cy) = (cut(w, 4), cut(h, 4));
    match code {
        0x2580 => mask.rect(0..w, 0..cy),
        0x2581..=0x2588 => mask.rect(0..w, cut(h, (0x2588 - code) as i32)..h),
        0x2589..=0x258f => mask.rect(0..cut(w, (0x2590 - code) as i32), 0..h),
        0x2590 => mask.rect(cx..w, 0..h),
        0x2591..=0x2593 => mask.pixels.fill([64, 128, 191][(code - 0x2591) as usize]),
        0x2594 => mask.rect(0..w, 0..cut(h, 1)),
        0x2595 => mask.rect(cut(w, 7)..w, 0..h),
        _ => {
            // Quadrant bits in reading order, top left through bottom right.
            let bits = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14][(code - 0x2596) as usize];
            for (bit, (x, y)) in [
                (0..cx, 0..cy),
                (cx..w, 0..cy),
                (0..cx, cy..h),
                (cx..w, cy..h),
            ]
            .into_iter()
            .enumerate()
            {
                if bits & (1 << bit) != 0 {
                    mask.rect(x, y);
                }
            }
        }
    }
}

fn braille(mask: &mut Mask, dots: u32) {
    // Each dot sits within its own tile with at least a one-pixel outer margin.
    for (row, bits) in [[0, 3], [1, 4], [2, 5], [6, 7]].into_iter().enumerate() {
        for (col, bit) in bits.into_iter().enumerate() {
            if dots & (1 << bit) == 0 {
                continue;
            }
            let inset = |size: i32, index: usize, tiles: i32| {
                let start = size * index as i32 / tiles;
                let end = size * (index as i32 + 1) / tiles;
                let pad = ((end - start) / 4).max(1);
                // A two-pixel tile can still show one dot with one pixel to spare.
                let lo = (start + pad).min(end - 1).clamp(1, (size - 2).max(1));
                let hi = (end - pad).max(lo + 1).min(end).min(size - 1);
                lo..hi.max(lo)
            };
            mask.rect(inset(mask.width, col, 2), inset(mask.height, row, 4));
        }
    }
}

fn powerline(mask: &mut Mask, code: u32, t: i32) {
    let (w, h) = (f64::from(mask.width), f64::from(mask.height));
    let outline = code & 1 != 0;
    let stroke = f64::from(t);
    mask.sample(|x, y| {
        let x = if code & 2 != 0 { w - x } else { x };
        if code < 0xe0b4 {
            let edge = 1. + (w - 1.) * (1. - (2. * y / h - 1.).abs());
            x <= edge && (!outline || edge - x <= stroke * (2. * (w - 1.) / h).hypot(1.))
        } else if code < 0xe0b8 {
            // A half-ellipse stretches to the full height at any cell aspect ratio.
            let dy = (y - h / 2.).abs();
            let radius = (w - 1.).max(0.5);
            let x = (x - 1.).max(0.);
            let inside = (x / radius).powi(2) + (dy / (h / 2.)).powi(2) <= 1.;
            inside
                && (!outline
                    || radius <= stroke
                    || h / 2. <= stroke
                    || (x / (radius - stroke)).powi(2) + (dy / (h / 2. - stroke)).powi(2) >= 1.)
        } else {
            let y = if code >= 0xe0bc { h - y } else { y };
            let distance = y * (w - 1.) - (x - 0.5) * h;
            if outline {
                distance.abs() <= stroke * 0.5 * (w - 1.).hypot(h)
            } else {
                x <= 1. || distance >= 0.
            }
        }
    });
}

pub(crate) fn coverage(ch: char, width_px: u16, height_px: u16, scale: f64) -> Option<Vec<u8>> {
    if !supported(ch) {
        return None;
    }
    let mut mask = Mask {
        width: width_px.into(),
        height: height_px.into(),
        pixels: vec![0; usize::from(width_px) * usize::from(height_px)],
    };
    let code = ch as u32;
    let t = scale.max(1.).round().min(f64::from(u16::MAX)) as i32;
    match code {
        0x2504..=0x250b | 0x254c..=0x254f => dashed(&mut mask, code, t),
        0x256d..=0x2570 => arc(&mut mask, ARMS[(code - 0x2500) as usize], t),
        0x2571..=0x2573 => diagonal(&mut mask, code, t),
        0x2500..=0x257f => {
            let [left, right, up, down] = ARMS[(code - 0x2500) as usize];
            draw_axis(&mut mask, [left, right], [up, down], t, false);
            draw_axis(&mut mask, [up, down], [left, right], t, true);
        }
        0x2580..=0x259f => blocks(&mut mask, code),
        0x2800..=0x28ff => braille(&mut mask, code - 0x2800),
        _ => powerline(&mut mask, code, t),
    }
    Some(mask.pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactly_the_four_ranges_are_builtin() {
        for ch in (0..=0x10ffff).filter_map(char::from_u32) {
            let expected = (0x2500..=0x257f).contains(&(ch as u32))
                || (0x2580..=0x259f).contains(&(ch as u32))
                || (0x2800..=0x28ff).contains(&(ch as u32))
                || (0xe0b0..=0xe0bf).contains(&(ch as u32));
            assert_eq!(coverage(ch, 3, 4, 1.).is_some(), expected, "{ch:?}");
            if expected {
                assert!(coverage(ch, 0, 0, 1.).unwrap().is_empty());
            }
        }
    }

    #[test]
    fn every_matching_arm_meets_at_the_cell_boundary() {
        // For each side and weight compare against the same straight stroke.
        // Transitivity checks every adjacent pair, including arcs and dashes.
        for (w, h) in [(11, 19), (12, 20), (11, 20), (12, 19)] {
            for scale in [1., 1.25, 1.5, 2.] {
                let w = w as usize;
                let h = h as usize;
                let render = |ch| coverage(ch, w as u16, h as u16, scale).unwrap();
                let horizontal = [' ', '─', '━', '═'].map(|ch| {
                    let mask = if ch == ' ' {
                        vec![0; w * h]
                    } else {
                        render(ch)
                    };
                    (0..h).map(|y| mask[y * w]).collect::<Vec<_>>()
                });
                let vertical = [' ', '│', '┃', '║'].map(|ch| {
                    if ch == ' ' {
                        vec![0; w]
                    } else {
                        render(ch)[..w].to_vec()
                    }
                });
                for (i, [left, right, up, down]) in ARMS.into_iter().enumerate() {
                    if (0x71..=0x73).contains(&i) {
                        continue; // Diagonals terminate at the corners.
                    }
                    let ch = char::from_u32(0x2500 + i as u32).unwrap();
                    let mask = render(ch);
                    for (x, arm) in [(0, left), (w - 1, right)] {
                        assert_eq!(
                            (0..h).map(|y| mask[y * w + x]).collect::<Vec<_>>(),
                            horizontal[arm as usize],
                            "{ch} col {x} at {w}x{h}@{scale}"
                        );
                    }
                    for (y, arm) in [(0, up), (h - 1, down)] {
                        assert_eq!(
                            &mask[y * w..(y + 1) * w],
                            vertical[arm as usize],
                            "{ch} row {y}"
                        );
                    }
                }
                let t = scale.round() as usize;
                assert_eq!(horizontal[1].iter().filter(|&&p| p != 0).count(), t);
                assert_eq!(horizontal[2].iter().filter(|&&p| p != 0).count(), 2 * t);
                let ink = horizontal[3]
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &p)| (p != 0).then_some(i))
                    .collect::<Vec<_>>();
                assert_eq!(ink.len(), 2 * t);
                assert_eq!(ink[t] - ink[t - 1] - 1, t);
            }
        }
    }

    #[test]
    fn junctions_dashes_halves_and_diagonals_have_their_named_geometry() {
        let render = |ch| coverage(ch, 21, 21, 1.).unwrap();
        let corner = render('╔');
        let at = |x: usize, y: usize| corner[21 * y + x];
        // Outer corner, the gap round its bend and the inner corner.
        assert_eq!([at(9, 9), at(10, 10), at(11, 11)], [255, 0, 255]);
        assert_eq!(
            [at(10, 9), at(9, 10), at(11, 10), at(10, 11)],
            [255, 255, 0, 0]
        );
        let tee = render('╦');
        assert!(tee[9 * 21..10 * 21].iter().all(|&p| p == 255));
        // Both horizontal strokes of ╦ stay continuous through the centre.
        assert_eq!(tee[11 * 21 + 10], 255);
        // ╬: each double rail crosses the centre band. (10, 10) is the gap between the rails.
        let cross = render('╬');
        let px = |img: &[u8], x: usize, y: usize| img[21 * y + x];
        assert_eq!(
            [
                px(&cross, 10, 9),
                px(&cross, 10, 11),
                px(&cross, 9, 10),
                px(&cross, 11, 10),
                px(&cross, 10, 10),
            ],
            [255, 255, 255, 255, 0]
        );
        // ╠: the inner vertical stem is continuous through the centre.
        assert_eq!(px(&render('╠'), 11, 10), 255);
        for (ch, n) in [('╌', 2), ('┄', 3), ('┈', 4)] {
            let img = render(ch);
            assert_eq!(
                img[10 * 21..11 * 21]
                    .split(|&p| p == 0)
                    .filter(|s| !s.is_empty())
                    .count(),
                n
            );
        }
        for (ch, n) in [('╎', 2), ('┆', 3), ('┊', 4)] {
            let img = render(ch);
            let col: Vec<_> = (0..21).map(|y| img[y * 21 + 10]).collect();
            assert_eq!(col.split(|&p| p == 0).filter(|s| !s.is_empty()).count(), n);
        }
        let half = render('╴');
        assert!(half[10 * 21..10 * 21 + 11].iter().all(|&p| p == 255));
        assert!(half[10 * 21 + 11..11 * 21].iter().all(|&p| p == 0));
        for (ch, ends) in [('╱', [20, 420]), ('╲', [0, 440]), ('╳', [20, 440])] {
            let img = render(ch);
            assert!(ends.iter().all(|&i| img[i] > 0));
            assert!(img.iter().any(|&p| (1..=254).contains(&p)));
        }
        let arc = render('╭');
        assert_eq!(arc[10 * 21 + 10], 0);
        assert!(arc.iter().any(|&p| (1..255).contains(&p)));
    }

    #[test]
    fn blocks_partition_all_sizes_and_shades_are_uniform() {
        for (w, h) in (1..=33).map(|h| (34 - h, h)) {
            let render = |ch| coverage(ch, w, h, 1.).unwrap();
            for (a, b) in [
                ('▀', '▄'),
                ('▌', '▐'),
                ('▔', '▇'),
                ('▉', '▕'),
                ('▚', '▞'),
                ('▛', '▗'),
                ('▙', '▝'),
                ('▜', '▖'),
                ('▟', '▘'),
            ] {
                for (p, q) in render(a).into_iter().zip(render(b)) {
                    assert_eq!(u16::from(p) + u16::from(q), 255, "{a} {b} at {w}x{h}");
                }
            }
            for eighths in 1..=8 {
                let ch = char::from_u32(0x2580 + eighths).unwrap();
                let cut = (u32::from(h) * (8 - eighths) + 4) / 8;
                for (y, row) in render(ch).chunks(usize::from(w)).enumerate() {
                    assert!(
                        row.iter()
                            .all(|&p| p == if y < cut as usize { 0 } else { 255 })
                    );
                }
            }
            for (ch, ink) in [('░', 64), ('▒', 128), ('▓', 191)] {
                assert_eq!(render(ch), vec![ink; usize::from(w) * usize::from(h)]);
            }
        }
    }

    #[test]
    fn braille_bits_draw_their_dot_and_leave_a_border_and_gaps() {
        let centers = [
            (2, 2),
            (2, 6),
            (2, 10),
            (6, 2),
            (6, 6),
            (6, 10),
            (2, 14),
            (6, 14),
        ];
        for bits in 0..256 {
            let img = coverage(char::from_u32(0x2800 + bits).unwrap(), 8, 16, 1.).unwrap();
            for (i, (x, y)) in centers.into_iter().enumerate() {
                assert_eq!(img[y * 8 + x], if bits & (1 << i) != 0 { 255 } else { 0 });
            }
            for (i, p) in img.into_iter().enumerate() {
                if [0, 3, 4, 7].contains(&(i % 8)) || (i / 8) % 4 == 0 || (i / 8) % 4 == 3 {
                    assert_eq!(p, 0);
                }
            }
        }
    }

    #[test]
    fn separators_fill_the_height_and_have_their_orientation() {
        for (w, h) in [(10, 21), (15, 31), (5, 5), (3, 55)] {
            let render = |i: u32| {
                coverage(char::from_u32(0xe0b0 + i).unwrap(), w as u16, h as u16, 1.).unwrap()
            };
            for i in 0..16 {
                let img = render(i);
                assert!(img[..w].iter().any(|&p| p != 0), "top {i}");
                assert!(img[(h - 1) * w..].iter().any(|&p| p != 0), "bottom {i}");
                assert!(img.iter().any(|&p| (1..255).contains(&p)));
                let mirror = render(i ^ 2);
                for (a, b) in img.chunks(w).zip(mirror.chunks(w)) {
                    assert!(a.iter().eq(b.iter().rev()), "mirror {i}");
                }
            }
            for i in [0, 4] {
                let solid = render(i);
                let outline = render(i + 1);
                assert!(solid.chunks(w).all(|row| row[0] == 255));
                assert_eq!(outline[h / 2 * w], 0);
                assert!(outline[h / 2 * w + w - 1] > 0);
            }
            assert_eq!(render(8)[(h - 1) * w], 255);
            assert_eq!(render(8)[w - 1], 0);
            assert_eq!(render(12)[0], 255);
            assert_eq!(render(12)[h * w - 1], 0);
        }
    }
}

//! GIF87a/89a first image on a transparent logical screen.
use super::*;

fn take<'a>(data: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, tail) = data.split_at_checked(n)?;
    *data = tail;
    Some(head)
}

fn palette<'a>(data: &mut &'a [u8], flags: u8) -> Option<&'a [u8]> {
    take(data, if flags & 128 == 0 { 0 } else { 6 << (flags & 7) })
}

fn block<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = take(data, 1)?[0];
    take(data, n.into())
}

// Store dictionary entries as ranges of previously emitted indices.
// Copy one index at a time for the overlapping (next code) case.
fn indices(data: &mut &[u8], count: usize) -> Option<Vec<u8>> {
    let min = take(data, 1)?[0];
    if !(2..=8).contains(&min) {
        return None;
    }
    let clear = 1usize << min;
    let mut table = [(0usize, 0usize); 4096];
    let mut out = Vec::with_capacity(count);
    let (mut next, mut width, mut prev) = (clear + 2, min + 1, None);
    let (mut bits, mut have) = (0usize, 0);
    let mut chunk: &[u8] = &[];
    while out.len() < count {
        while have < width {
            if chunk.is_empty() {
                let Some((&n, rest)) = data.split_first() else {
                    return (!out.is_empty()).then_some(out);
                };
                if n == 0 || rest.is_empty() {
                    return (!out.is_empty()).then_some(out);
                }
                (chunk, *data) = rest.split_at(usize::from(n).min(rest.len()));
            }
            bits |= usize::from(take(&mut chunk, 1)?[0]) << have;
            have += 8;
        }
        let code = bits & ((1 << width) - 1);
        bits >>= width;
        have -= width;
        if code == clear {
            (next, width, prev) = (clear + 2, min + 1, None);
            continue;
        }
        let start = out.len();
        if code < clear {
            out.push(code as u8);
        } else {
            if code == clear + 1 {
                return Some(out);
            }
            if code > next {
                return None;
            }
            let (offset, len) = if code == next {
                (prev?, start - prev? + 1)
            } else {
                table[code]
            };
            if len > count - start {
                return None;
            }
            for i in offset..offset + len {
                out.push(*out.get(i)?);
            }
        }
        if let Some(offset) = prev
            && next < 4096
        {
            table[next] = (offset, start - offset + 1);
            next += 1;
            if next == 1 << width && width < 12 {
                width += 1;
            }
        }
        prev = Some(start);
    }
    Some(out)
}

pub(super) fn decode_limited(bytes: &[u8], limit: u64) -> Option<DecodedImage> {
    let IntrinsicSize { width, height } = intrinsic_size(bytes)?;
    let mut data = bytes.get(13..)?;
    let global = palette(&mut data, bytes[10])?;
    let mut transparent = None;
    loop {
        match take(&mut data, 1)?[0] {
            0x21 => {
                let label = take(&mut data, 1)?[0];
                if label == 0xf9 {
                    let control = block(&mut data)?;
                    if control.len() != 4 {
                        return None;
                    }
                    transparent = (control[0] & 1 != 0).then_some(control[3]);
                }
                while !block(&mut data)?.is_empty() {}
            }
            0x2c => break,
            _ => return None,
        }
    }
    let desc = take(&mut data, 9)?;
    let (x, y, w, h) = (le16(desc, 0)?, le16(desc, 2)?, le16(desc, 4)?, le16(desc, 6)?);
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > limit {
        return None;
    }
    let local = palette(&mut data, desc[8])?;
    let colors = if local.is_empty() { global } else { local };
    let codes = indices(&mut data, usize::try_from(w * h).ok()?)?;
    let mut pixels = vec![0; usize::try_from(width * height).ok()?.checked_mul(4)?];
    let passes: &[(u32, usize)] = if desc[8] & 64 == 0 {
        &[(0, 1)]
    } else {
        &[(0, 8), (4, 8), (2, 4), (1, 2)]
    };
    let mut src = codes.into_iter();
    'passes: for &(first, step) in passes {
        for row in (first..h).step_by(step) {
            for col in 0..w {
                let Some(index) = src.next() else { break 'passes };
                if col + x >= width || row + y >= height || Some(index) == transparent {
                    continue;
                }
                let i = usize::from(index) * 3;
                let dst = (((row + y) * width + col + x) as usize) * 4;
                pixels[dst..dst + 3].copy_from_slice(colors.get(i..i + 3).unwrap_or(&[0; 3]));
                pixels[dst + 3] = 255;
            }
        }
    }
    Some(DecodedImage { width, height, pixels })
}

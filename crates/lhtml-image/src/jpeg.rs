//! Eight-bit Huffman JPEG (sequential and progressive, grey or YCbCr).
//! Coefficients stay in scan order through successive approximation.
//! Reject unsupported markers, restart intervals and oversized workspaces.
use super::*;

const ZZ: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21,
    28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54,
    47, 55, 62, 63,
];

struct Bits<'a> {
    data: &'a [u8],
    byte: u8,
    left: u8,
}

impl Bits<'_> {
    fn read(&mut self, n: u8) -> Option<i32> {
        let mut value = 0;
        for _ in 0..n {
            if self.left == 0 {
                self.byte = *self.data.first()?;
                self.data = &self.data[1..];
                if self.byte == 255 {
                    self.data = self.data.strip_prefix(&[0])?;
                }
                self.left = 8;
            }
            self.left -= 1;
            value = value * 2 + i32::from((self.byte >> self.left) & 1);
        }
        Some(value)
    }

    fn signed(&mut self, n: u8) -> Option<i32> {
        if n > 11 {
            return None;
        }
        let v = self.read(n)?;
        Some(if n > 0 && v < 1 << (n - 1) { v + 1 - (1 << n) } else { v })
    }

    // Canonical codes grouped by bit length, followed by the symbols.
    fn symbol(&mut self, table: &[u8]) -> Option<u8> {
        let (counts, values) = table.split_at_checked(16)?;
        let mut base = 0;
        let mut code = 0;
        for &count in counts {
            code = code * 2 + self.read(1)?;
            if code < i32::from(count) {
                return values.get(base + code as usize).copied();
            }
            code -= i32::from(count);
            base += usize::from(count);
        }
        None
    }
}

struct Scan<'a> {
    dc: &'a [u8],
    ac: &'a [u8],
    start: usize,
    end: usize,
    refine: bool,
    shift: u8,
    predictor: i32,
    eob: usize,
}

impl Scan<'_> {
    fn block(&mut self, bits: &mut Bits<'_>, block: &mut [i16; 64]) -> Option<()> {
        let unit = 1i16 << self.shift;
        if self.start == 0 {
            if self.refine {
                block[0] |= bits.read(1)? as i16 * unit;
            } else {
                let size = bits.symbol(self.dc)?;
                self.predictor = self.predictor.checked_add(bits.signed(size)?)?;
                block[0] = self.predictor.checked_mul(i32::from(unit))?.try_into().ok()?;
            }
            if self.end == 0 {
                return Some(());
            }
        }
        let mut k = self.start.max(1);
        while k <= self.end {
            let mut run = 0;
            let mut new = None;
            if self.eob == 0 {
                let rs = bits.symbol(self.ac)?;
                run = rs >> 4;
                let size = rs & 15;
                if size != 0 {
                    if self.refine && size != 1 {
                        return None;
                    }
                    new = Some((bits.signed(size)? << self.shift).try_into().ok()?);
                } else if run == 15 {
                    run = 16;
                } else {
                    self.eob = (1 << run) + bits.read(run)? as usize;
                }
            }
            // A refinement run counts only zero coefficients. Each nonzero
            // coefficient we cross takes its own correction bit, even in EOB.
            while k <= self.end {
                let c = &mut block[k];
                if self.refine && *c != 0 {
                    if bits.read(1)? != 0 && *c & unit == 0 {
                        *c = c.checked_add(if *c > 0 { unit } else { -unit })?;
                    }
                } else if self.eob == 0 {
                    if run == 0 {
                        break;
                    }
                    run -= 1;
                    if run == 0 && new.is_none() {
                        k += 1;
                        break;
                    }
                }
                k += 1;
            }
            if self.eob != 0 {
                self.eob -= 1;
                break;
            }
            if run != 0 {
                return None;
            }
            if let Some(value) = new {
                if k > self.end {
                    return None;
                }
                block[k] = value;
                k += 1;
            }
        }
        Some(())
    }
}

struct Plane {
    id: u8,
    h: usize,
    v: usize,
    stride: usize,
    quant: usize,
    blocks: Vec<[i16; 64]>,
    started: bool,
}

// Separable inverse DCT. Reuse the coefficient storage for decoded samples.
fn reconstruct(plane: &mut Plane, quant: &[u8]) -> Option<()> {
    if quant.len() != 64 || !plane.started {
        return None;
    }
    let mut basis = [[0f32; 8]; 8];
    for (x, row) in basis.iter_mut().enumerate() {
        for (k, f) in row.iter_mut().enumerate() {
            *f = if k == 0 {
                std::f32::consts::FRAC_1_SQRT_2 * 0.5
            } else {
                (((2 * x + 1) * k) as f32 * std::f32::consts::PI / 16.).cos() * 0.5
            };
        }
    }
    for block in &mut plane.blocks {
        let mut tmp = [[0.; 8]; 8];
        for (i, &pos) in ZZ.iter().enumerate() {
            if block[i] == 0 {
                continue;
            }
            let coeff = f32::from(block[i]) * f32::from(quant[i]);
            for (x, row) in basis.iter().enumerate() {
                tmp[pos / 8][x] += coeff * row[pos % 8];
            }
        }
        for (y, row) in basis.iter().enumerate() {
            for x in 0..8 {
                let mut sum = 128.;
                for k in 0..8 {
                    sum += row[k] * tmp[k][x];
                }
                block[y * 8 + x] = sum.round().clamp(0., 255.) as i16;
            }
        }
    }
    Some(())
}

pub(super) fn decode(bytes: &[u8], limit: u64) -> Option<DecodedImage> {
    let mut data = bytes.strip_prefix(&[255, 216])?;
    let mut tables: [&[u8]; 20] = [&[]; 20];
    let mut quant: [&[u8]; 4] = [&[]; 4];
    let mut planes = Vec::new();
    let (mut w, mut h, mut max_h, mut max_v) = (0usize, 0usize, 1usize, 1usize);
    let mut scans = 0;
    let mut progressive = false;
    loop {
        data = data.strip_prefix(&[255])?;
        while data.first() == Some(&255) {
            data = &data[1..];
        }
        let marker = *data.first()?;
        if marker == 217 {
            break;
        }
        let size = be16(data, 1)? as usize;
        let mut seg = data.get(3..1 + size)?;
        data = &data[1 + size..];
        match marker {
            0xe0..=0xef | 0xfe => (),
            0xdb => {
                while !seg.is_empty() {
                    *quant.get_mut(seg[0] as usize)? = seg.get(1..65)?;
                    seg = &seg[65..];
                }
            }
            0xc4 => {
                while !seg.is_empty() {
                    let n: usize = seg.get(1..17)?.iter().map(|&v| usize::from(v)).sum();
                    if n > 256 {
                        return None;
                    }
                    *tables.get_mut(seg[0] as usize)? = seg.get(1..17 + n)?;
                    seg = &seg[17 + n..];
                }
            }
            0xc0 | 0xc2 => {
                if !planes.is_empty()
                    || *seg.first()? != 8
                    || !matches!(seg.get(5)?, 1 | 3)
                    || seg.len() != 6 + 3 * usize::from(seg[5])
                {
                    return None;
                }
                progressive = marker == 0xc2;
                w = be16(seg, 3)? as usize;
                h = be16(seg, 1)? as usize;
                if w == 0 || h == 0 || (w * h) as u64 > limit {
                    return None;
                }
                for c in seg[6..].as_chunks::<3>().0 {
                    let (sx, sy) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
                    if !(1..=4).contains(&sx) || !(1..=4).contains(&sy) {
                        return None;
                    }
                    max_h = max_h.max(sx);
                    max_v = max_v.max(sy);
                    planes.push(Plane {
                        id: c[0],
                        h: sx,
                        v: sy,
                        quant: c[2] as usize,
                        stride: 0,
                        blocks: Vec::new(),
                        started: false,
                    });
                }
                let mut remaining = 1usize << 19; // 64 MiB of coefficients
                for p in &mut planes {
                    p.stride = w.div_ceil(8 * max_h) * p.h;
                    let n = p.stride * h.div_ceil(8 * max_v) * p.v;
                    remaining = remaining.checked_sub(n)?;
                    p.blocks.resize(n, [0; 64]);
                }
            }
            0xda => {
                scans += 1;
                let n = usize::from(*seg.first()?);
                if scans > 64 || n == 0 || n > planes.len() || seg.len() != 4 + 2 * n {
                    return None;
                }
                let tail = &seg[1 + 2 * n..];
                let (start, end, hi, shift) = (tail[0] as usize, tail[1] as usize, tail[2] >> 4, tail[2] & 15);
                if end > 63
                    || start > end
                    || shift > 13
                    || (hi != 0 && hi != shift + 1)
                    || (progressive && ((start == 0 && end != 0) || (start != 0 && n != 1)))
                    || (!progressive && tail != [0, 63, 0])
                {
                    return None;
                }
                let mut components = Vec::new();
                let (mut cols, mut rows) = (w.div_ceil(8 * max_h), h.div_ceil(8 * max_v));
                for pair in seg[1..1 + 2 * n].as_chunks::<2>().0 {
                    let i = planes.iter().position(|p| p.id == pair[0])?;
                    let p = &mut planes[i];
                    if start == 0 && hi == 0 {
                        p.started = true;
                    }
                    if !p.started {
                        return None;
                    }
                    if n == 1 {
                        cols = (w * p.h).div_ceil(8 * max_h);
                        rows = (h * p.v).div_ceil(8 * max_v);
                    }
                    let scan = Scan {
                        dc: tables.get((pair[1] >> 4) as usize)?,
                        ac: tables.get(16 + (pair[1] & 15) as usize)?,
                        start,
                        end,
                        refine: hi != 0,
                        shift,
                        predictor: 0,
                        eob: 0,
                    };
                    components.push((i, scan));
                }
                let mut bits = Bits { data, byte: 0, left: 0 };
                for y in 0..rows {
                    for x in 0..cols {
                        for (i, scan) in &mut components {
                            let p = &mut planes[*i];
                            let (dx, dy) = if n == 1 { (1, 1) } else { (p.h, p.v) };
                            for v in 0..dy {
                                for u in 0..dx {
                                    let index = (y * dy + v) * p.stride + x * dx + u;
                                    scan.block(&mut bits, p.blocks.get_mut(index)?)?;
                                }
                            }
                        }
                    }
                }
                data = bits.data;
            }
            _ => return None,
        }
    }
    if planes.is_empty() {
        return None;
    }
    for p in &mut planes {
        reconstruct(p, quant.get(p.quant)?)?;
    }
    let mut pixels = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let sample = |p: &Plane| {
                let (u, v) = (x * p.h / max_h, y * p.v / max_v);
                f32::from(p.blocks[v / 8 * p.stride + u / 8][v % 8 * 8 + u % 8])
            };
            let l = sample(&planes[0]);
            let (cb, cr) = if planes.len() == 3 {
                (sample(&planes[1]) - 128., sample(&planes[2]) - 128.)
            } else {
                (0., 0.)
            };
            pixels.extend([
                (l + 1.402 * cr).round() as u8,
                (l - 0.344136 * cb - 0.714136 * cr).round() as u8,
                (l + 1.772 * cb).round() as u8,
                255,
            ]);
        }
    }
    Some(DecodedImage {
        width: w as u32,
        height: h as u32,
        pixels,
    })
}

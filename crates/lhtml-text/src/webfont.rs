//! Web font files to plain sfnt data: WOFF 1.0 (zlib), WOFF2 (Brotli and the glyf, loca and
//! hmtx transforms) and TrueType/OpenType as they are. A file that breaks the container's
//! rules is refused whole, as the WOFF specifications ask of user agents, so the page falls
//! back to its next family.

use std::io::Read;

/// The most a decoded font may hold.
pub const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;

// OpenType, sfnt offset table: searchRange and rangeShift are u16 byte
// counts in a directory of 16-byte records.
const MAX_TABLES: usize = u16::MAX as usize / 16;

/// Why a font file was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontDecodeError(pub &'static str);

impl std::fmt::Display for FontDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for FontDecodeError {}

type Result<T> = std::result::Result<T, FontDecodeError>;

fn bad<T>(why: &'static str) -> Result<T> {
    Err(FontDecodeError(why))
}

/// The sfnt (TrueType/OpenType) bytes of a web font file: unwrapped WOFF or WOFF2, or the
/// bytes as they are for a TrueType, OpenType or collection file.
pub fn decode_font(data: &[u8]) -> Result<Vec<u8>> {
    match data.get(..4) {
        Some(b"wOFF") => decode_woff(data),
        Some(b"wOF2") => decode_woff2(data),
        Some(b"\0\x01\0\0" | b"OTTO" | b"true" | b"ttcf") => {
            if data.len() < 12 {
                return bad("truncated");
            }
            if data.len() > MAX_FONT_BYTES {
                return bad("font too large");
            }
            // A collection lists face offsets, a standalone sfnt lists table records.
            let (count, stride) = if data.starts_with(b"ttcf") {
                (u32_at(data, 8)? as usize, 4)
            } else {
                (usize::from(u16_at(data, 4)?), 16)
            };
            if count == 0 || count > (data.len() - 12) / stride {
                return bad("bad directory");
            }
            Ok(data.to_vec())
        }
        _ => bad("not a font file"),
    }
}

fn u16_at(d: &[u8], at: usize) -> Result<u16> {
    d.get(at..at + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .ok_or(FontDecodeError("truncated"))
}

fn u32_at(d: &[u8], at: usize) -> Result<u32> {
    d.get(at..at + 4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or(FontDecodeError("truncated"))
}

fn pad4(n: usize) -> usize {
    (n + 3) & !3
}

fn checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    for chunk in data.chunks(4) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum = sum.wrapping_add(u32::from_be_bytes(word));
    }
    sum
}

/// An sfnt file from its tables (sorted here by tag), with checksums and the head table's
/// adjustment filled in.
pub(crate) fn build_sfnt(flavor: u32, tables: Vec<([u8; 4], Vec<u8>)>) -> Result<Vec<u8>> {
    build_sfnt_bounded(flavor, tables, MAX_FONT_BYTES)
}

fn build_sfnt_bounded(flavor: u32, mut tables: Vec<([u8; 4], Vec<u8>)>, limit: usize) -> Result<Vec<u8>> {
    tables.sort_by_key(|t| t.0);
    if tables.windows(2).any(|w| w[0].0 == w[1].0) {
        return bad("duplicate table");
    }
    let n = tables.len();
    if n == 0 {
        return bad("empty directory");
    }
    if n > MAX_TABLES {
        return bad("too many tables");
    }
    let n16 = n as u16;
    let mut size = 12 + 16 * n;
    for (_, data) in &tables {
        size += pad4(data.len());
    }
    if size > limit {
        return bad("font too large");
    }
    let mut out = Vec::with_capacity(size);
    let power = 15 - n16.leading_zeros() as u16;
    let search = (1u16 << power) * 16;
    out.extend_from_slice(&flavor.to_be_bytes());
    out.extend_from_slice(&n16.to_be_bytes());
    out.extend_from_slice(&search.to_be_bytes());
    out.extend_from_slice(&power.to_be_bytes());
    out.extend_from_slice(&(n16 * 16 - search).to_be_bytes());
    let mut offset = 12 + 16 * n;
    let mut head_at = None;
    for (tag, data) in &tables {
        out.extend_from_slice(tag);
        let mut sum_data = data.clone();
        if tag == b"head" && sum_data.len() >= 12 {
            sum_data[8..12].fill(0);
        }
        out.extend_from_slice(&checksum(&sum_data).to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        if tag == b"head" && data.len() >= 12 {
            head_at = Some(offset);
        }
        offset += pad4(data.len());
    }
    for (tag, data) in &tables {
        let start = out.len();
        out.extend_from_slice(data);
        if tag == b"head" && data.len() >= 12 {
            out[start + 8..start + 12].fill(0);
        }
        out.resize(pad4(out.len()), 0);
    }
    if let Some(at) = head_at
        && out.len() >= at + 12
    {
        let adjust = 0xB1B0_AFBAu32.wrapping_sub(checksum(&out));
        out[at + 8..at + 12].copy_from_slice(&adjust.to_be_bytes());
    }
    Ok(out)
}

/// Checks the metadata and private blocks that may follow the font data, each starting on
/// the next 4-byte boundary, and that nothing else follows.
fn check_blocks(data: &[u8], mut end: usize, blocks: [(usize, usize); 2], padded_last: bool) -> Result<()> {
    let mut any = false;
    for (offset, length) in blocks {
        if offset == 0 && length == 0 {
            continue;
        }
        // The font data ends after the header, so pad4(end) is both nonzero and aligned.
        if length == 0 || offset > data.len() || offset != pad4(end) {
            return bad("misplaced block");
        }
        if data[end..offset].iter().any(|&b| b != 0) {
            return bad("non-zero padding");
        }
        end = offset.checked_add(length).ok_or(FontDecodeError("block overflow"))?;
        if end > data.len() {
            return bad("block past the end");
        }
        any = true;
    }
    // The last block is not padded; the font data may be, when nothing follows it.
    let tail = if any || !padded_last {
        end
    } else {
        pad4(end).min(data.len())
    };
    if tail != data.len() || data[end..].iter().any(|&b| b != 0) {
        return bad("extraneous data");
    }
    Ok(())
}

fn inflate(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let out = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, expected)
        .map_err(|_| FontDecodeError("bad zlib data"))?;
    if out.len() != expected {
        return bad("bad decompressed length");
    }
    Ok(out)
}

/// WOFF 1.0 (W3C Recommendation, 2012).
pub fn decode_woff(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() < 44 || &data[..4] != b"wOFF" {
        return bad("not WOFF");
    }
    let flavor = u32_at(data, 4)?;
    if u32_at(data, 8)? as usize != data.len() {
        return bad("length mismatch");
    }
    let count = usize::from(u16_at(data, 12)?);
    if !(1..=MAX_TABLES).contains(&count) || u16_at(data, 14)? != 0 {
        return bad("bad header");
    }
    let total_sfnt = u32_at(data, 16)? as usize;
    let meta = (u32_at(data, 24)? as usize, u32_at(data, 28)? as usize);
    let meta_orig = u32_at(data, 32)? as usize;
    let private = (u32_at(data, 36)? as usize, u32_at(data, 40)? as usize);
    let dir_end = 44 + 20 * count;
    if dir_end > data.len() {
        return bad("truncated directory");
    }
    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        let at = 44 + 20 * i;
        let tag: [u8; 4] = data[at..at + 4].try_into().unwrap();
        let offset = u32_at(data, at + 4)? as usize;
        let comp = u32_at(data, at + 8)? as usize;
        let orig = u32_at(data, at + 12)? as usize;
        if !offset.is_multiple_of(4)
            || comp > orig
            || comp == 0
            || offset.checked_add(comp).is_none_or(|e| e > data.len())
        {
            return bad("bad table entry");
        }
        if orig > MAX_FONT_BYTES {
            return bad("table too large");
        }
        entries.push((tag, offset, comp, orig));
    }
    // the tables' data follows the directory in some order, each padded to 4 bytes, no gaps
    let mut by_offset: Vec<_> = entries.iter().collect();
    by_offset.sort_by_key(|e| e.1);
    let mut end = dir_end;
    for e in &by_offset {
        if e.1 != pad4(end) || data[end..e.1].iter().any(|&b| b != 0) {
            return bad("table data out of place");
        }
        end = e.1 + e.2;
    }
    let sfnt_size = entries
        .iter()
        .try_fold(12 + 16 * count, |size, e| size.checked_add(pad4(e.3)));
    if total_sfnt > MAX_FONT_BYTES || Some(total_sfnt) != sfnt_size {
        return bad("bad totalSfntSize");
    }
    // WOFF §7. Check the block's bounds, but ignore invalid metadata.
    // The sfnt does not use it, so there is no need to inflate it.
    if meta.1 > 0 {
        if meta_orig > MAX_FONT_BYTES || meta.0.checked_add(meta.1).is_none_or(|end| end > data.len()) {
            return bad("bad metadata");
        }
    } else if meta.0 != 0 || meta_orig != 0 {
        return bad("bad metadata");
    }
    check_blocks(data, end, [meta, private], true)?;
    let mut tables = Vec::with_capacity(count);
    for (tag, offset, comp, orig) in entries {
        let raw = &data[offset..offset + comp];
        tables.push((
            tag,
            if comp == orig {
                raw.to_vec()
            } else {
                inflate(raw, orig)?
            },
        ));
    }
    build_sfnt(flavor, tables)
}

const KNOWN_TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm", b"glyf", b"loca",
    b"prep", b"CFF ", b"VORG", b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH", b"PCLT", b"VDMX", b"vhea",
    b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC", b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL",
    b"SVG ", b"sbix", b"acnt", b"avar", b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar",
    b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat",
    b"Gloc", b"Feat", b"Sill",
];

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Cursor { data, pos: 0 }
    }
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(FontDecodeError("overflow"))?;
        let out = self
            .data
            .get(self.pos..end)
            .ok_or(FontDecodeError("truncated stream"))?;
        self.pos = end;
        Ok(out)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        let b = self.bytes(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.bytes(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    /// UIntBase128: at most five bytes, no leading zero byte, no overflow.
    fn base128(&mut self) -> Result<u32> {
        let mut value = 0u32;
        for i in 0..5 {
            let byte = self.u8()?;
            if i == 0 && byte == 0x80 {
                return bad("leading zero in UIntBase128");
            }
            if value & 0xFE00_0000 != 0 {
                return bad("UIntBase128 overflow");
            }
            value = (value << 7) | u32::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        bad("UIntBase128 too long")
    }
    /// 255UInt16.
    fn u255(&mut self) -> Result<u16> {
        Ok(match self.u8()? {
            253 => self.u16()?,
            255 => u16::from(self.u8()?) + 253,
            254 => u16::from(self.u8()?) + 506,
            code => u16::from(code),
        })
    }
}

struct Woff2Table {
    tag: [u8; 4],
    transformed: bool,
    orig: usize,
    length: usize,
}

// Grow with actual output. Vec's usual doubling can overshoot the limit even
// when the bytes being appended fit, e.g. after a large composite glyph.
fn reserve_output(out: &mut Vec<u8>, end: usize, limit: usize) {
    if end > out.capacity() {
        out.reserve_exact(end.next_power_of_two().min(limit) - out.len());
    }
}

// Read at most one byte past the declared output to distinguish excess data from EOF.
fn brotli(data: &[u8], expected: usize) -> impl Read + '_ {
    brotli_decompressor::Decompressor::new(data, 4096).take(expected as u64 + 1)
}

/// WOFF2 (W3C Recommendation, 2024).
pub fn decode_woff2(data: &[u8]) -> Result<Vec<u8>> {
    decode_woff2_bounded(data, MAX_FONT_BYTES)
}

fn decode_woff2_bounded(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    if data.len() < 48 || &data[..4] != b"wOF2" {
        return bad("not WOFF2");
    }
    let flavor = u32_at(data, 4)?;
    if u32_at(data, 8)? as usize != data.len() {
        return bad("length mismatch");
    }
    let count = usize::from(u16_at(data, 12)?);
    // WOFF2 decoders must ignore the reserved header word (section 3).
    if !(1..=MAX_TABLES).contains(&count) {
        return bad("bad header");
    }
    let compressed_size = u32_at(data, 20)? as usize;
    let meta = (u32_at(data, 28)? as usize, u32_at(data, 32)? as usize);
    let meta_orig = u32_at(data, 36)? as usize;
    let private = (u32_at(data, 40)? as usize, u32_at(data, 44)? as usize);
    if flavor == u32::from_be_bytes(*b"ttcf") {
        return bad("WOFF2 collections are not supported");
    }
    let mut cursor = Cursor::new(data);
    cursor.pos = 48;
    let mut tables = Vec::new();
    let mut tags = std::collections::BTreeSet::new();
    let mut total = 0usize;
    for _ in 0..count {
        let flags = cursor.u8()?;
        // WOFF2 §4.1 permits spelling out a known tag. Resolve it before
        // checking uniqueness and interpreting the transform bits.
        let tag = match flags & 0x3f {
            63 => cursor.bytes(4)?.try_into().unwrap(),
            i => *KNOWN_TAGS[usize::from(i)],
        };
        if !tags.insert(tag) {
            return bad("duplicate table");
        }
        // WOFF2 §5.5 allows intervening tables in a single font.
        if &tag == b"glyf" && tags.contains(b"loca") {
            return bad("loca before glyf");
        }
        let version = flags >> 6;
        let orig = cursor.base128()? as usize;
        let glyf_or_loca = &tag == b"glyf" || &tag == b"loca";
        let transformed = if glyf_or_loca { version == 0 } else { version != 0 };
        if transformed && !(glyf_or_loca && version == 0 || &tag == b"hmtx" && version == 1) {
            return bad("unknown transform");
        }
        if glyf_or_loca && version != 0 && version != 3 {
            return bad("unknown transform");
        }
        let length = if transformed { cursor.base128()? as usize } else { orig };
        if &tag == b"loca" && transformed && length != 0 {
            return bad("loca transform length");
        }
        // WOFF2 5.1: origLength of a transformed glyf is a hint for the reconstructed
        // size. A decoder must not refuse the font when it is wrong. loca's origLength
        // is checked against the rebuilt table below (section 5.3).
        if length > limit - total {
            return bad("table too large");
        }
        total += length;
        tables.push(Woff2Table {
            tag,
            transformed,
            orig,
            length,
        });
    }
    let glyf = tables.iter().find(|t| &t.tag == b"glyf").map(|t| t.transformed);
    let loca = tables.iter().find(|t| &t.tag == b"loca").map(|t| t.transformed);
    if glyf != loca {
        return bad("glyf and loca must both be present and transformed alike");
    }
    if tables.iter().any(|t| &t.tag == b"hmtx" && t.transformed) && glyf != Some(true) {
        return bad("hmtx transform needs a transformed glyf");
    }
    let stream_start = cursor.pos;
    let stream_end = stream_start
        .checked_add(compressed_size)
        .filter(|&e| e <= data.len())
        .ok_or(FontDecodeError("compressed data past the end"))?;
    // Probe one byte beyond the declared length in scratch storage only.
    let mut stream = Vec::new();
    let mut reader = brotli(&data[stream_start..stream_end], total);
    let mut buf = [0; 8192];
    loop {
        let n = reader.read(&mut buf).map_err(|_| FontDecodeError("bad Brotli data"))?;
        if n == 0 {
            break;
        }
        let end = stream.len() + n;
        if end > total {
            return bad("bad decompressed length");
        }
        reserve_output(&mut stream, end, total);
        stream.extend_from_slice(&buf[..n]);
    }
    drop(reader); // Release the Brotli window before reconstructing glyf.
    if stream.len() < total {
        return bad("bad decompressed length");
    }
    if meta_orig > limit || (meta.1 == 0) != (meta_orig == 0) {
        return bad("bad metadata");
    }
    // WOFF2 §6 inherits WOFF's rule to ignore invalid metadata contents.
    check_blocks(data, stream_end, [meta, private], true)?;
    let mut raw = Vec::with_capacity(count);
    let mut at = 0;
    for t in &tables {
        raw.push(&stream[at..at + t.length]);
        at += t.length;
    }
    let find = |tag: &[u8; 4]| tables.iter().position(|t| &t.tag == tag);
    let mut out: Vec<([u8; 4], Vec<u8>)> = Vec::with_capacity(count);
    let mut x_mins = None;
    if glyf == Some(true) {
        let gi = find(b"glyf").unwrap();
        let li = find(b"loca").unwrap();
        let (glyf_data, loca_data, mins) = reconstruct_glyf(raw[gi], limit)?;
        if loca_data.len() != tables[li].orig {
            return bad("loca length mismatch");
        }
        out.push((*b"glyf", glyf_data));
        out.push((*b"loca", loca_data));
        x_mins = Some(mins);
    }
    for (i, t) in tables.iter().enumerate() {
        if &t.tag == b"glyf" && t.transformed || &t.tag == b"loca" && t.transformed {
            continue;
        }
        let table = if &t.tag == b"hmtx" && t.transformed {
            let hhea = find(b"hhea").map(|i| raw[i]).ok_or(FontDecodeError("no hhea"))?;
            let maxp = find(b"maxp").map(|i| raw[i]).ok_or(FontDecodeError("no maxp"))?;
            let metrics = usize::from(u16_at(hhea, 34)?);
            let glyphs = usize::from(u16_at(maxp, 4)?);
            reconstruct_hmtx(raw[i], metrics, glyphs, x_mins.as_deref().unwrap_or(&[]))?
        } else {
            raw[i].to_vec()
        };
        out.push((t.tag, table));
    }
    build_sfnt_bounded(flavor, out, limit)
}

/// One decoded triplet: (dx, dy, bytes used).
fn triplet(flag: u8, d: &[u8]) -> Result<(i32, i32)> {
    let sign = |f: u8, base: i32| if f & 1 != 0 { base } else { -base };
    let b = |i: usize| {
        d.get(i)
            .map(|&v| i32::from(v))
            .ok_or(FontDecodeError("truncated glyph stream"))
    };
    let f = i32::from(flag);
    Ok(if flag < 10 {
        (0, sign(flag, ((f & 14) << 7) + b(0)?))
    } else if flag < 20 {
        (sign(flag, (((f - 10) & 14) << 7) + b(0)?), 0)
    } else if flag < 84 {
        let (b0, b1) = (f - 20, b(0)?);
        (
            sign(flag, 1 + (b0 & 0x30) + (b1 >> 4)),
            sign(flag >> 1, 1 + ((b0 & 0x0c) << 2) + (b1 & 0x0f)),
        )
    } else if flag < 120 {
        let b0 = f - 84;
        (
            sign(flag, 1 + ((b0 / 12) << 8) + b(0)?),
            sign(flag >> 1, 1 + (((b0 % 12) >> 2) << 8) + b(1)?),
        )
    } else if flag < 124 {
        let b2 = b(1)?;
        (
            sign(flag, (b(0)? << 4) + (b2 >> 4)),
            sign(flag >> 1, ((b2 & 0x0f) << 8) + b(2)?),
        )
    } else {
        (sign(flag, (b(0)? << 8) + b(1)?), sign(flag >> 1, (b(2)? << 8) + b(3)?))
    })
}

fn triplet_len(flag: u8) -> usize {
    match flag {
        0..=83 => 1,
        84..=119 => 2,
        120..=123 => 3,
        _ => 4,
    }
}

// Check the whole glyph including padding before copying any part of it.
fn append_glyph(glyf: &mut Vec<u8>, parts: &[&[u8]], limit: usize) -> Result<()> {
    let end = pad4(glyf.len() + parts.iter().map(|p| p.len()).sum::<usize>());
    if end > limit {
        return bad("glyf too large");
    }
    reserve_output(glyf, end, limit);
    for part in parts {
        glyf.extend_from_slice(part);
    }
    glyf.resize(end, 0);
    Ok(())
}

/// The transformed glyf table (WOFF2 5.1) back to glyf and loca; also each glyph's xMin.
fn reconstruct_glyf(data: &[u8], limit: usize) -> Result<(Vec<u8>, Vec<u8>, Vec<i16>)> {
    let mut header = Cursor::new(data);
    if header.u16()? != 0 {
        return bad("glyf reserved");
    }
    let options = header.u16()?;
    let glyphs = usize::from(header.u16()?);
    let index_format = header.u16()?;
    if index_format > 1 {
        return bad("bad indexFormat");
    }
    let mut sizes = [0usize; 7];
    for s in &mut sizes {
        *s = header.u32()? as usize;
    }
    let mut at = header.pos;
    let mut streams = Vec::with_capacity(7);
    for s in sizes {
        let end = at
            .checked_add(s)
            .filter(|&e| e <= data.len())
            .ok_or(FontDecodeError("glyf stream"))?;
        streams.push(Cursor::new(&data[at..end]));
        at = end;
    }
    let overlap = if options & 1 != 0 {
        let n = glyphs.div_ceil(8);
        let bits = data.get(at..at + n).ok_or(FontDecodeError("overlap bitmap"))?;
        at += n;
        Some(bits)
    } else {
        None
    };
    if at != data.len() {
        return bad("glyf transform length");
    }
    let [
        mut contours,
        mut points,
        mut flags,
        mut glyph_stream,
        mut composite,
        mut bbox,
        mut instructions,
    ]: [Cursor; 7] = streams.try_into().ok().unwrap();
    let bitmap_len = 4 * glyphs.div_ceil(32);
    // WOFF2 §5.1 has exactly one Int16 per glyph in nContourStream.
    // Validate that backing data before reserving any per-glyph storage.
    if contours.data.len() != glyphs * 2 {
        return bad("bad contour stream length");
    }
    let bbox_bitmap = bbox.bytes(bitmap_len)?;
    let has_bbox = |g: usize| bbox_bitmap[g >> 3] & (0x80 >> (g & 7)) != 0;
    let mut glyf = Vec::new();
    let mut simple = Vec::new();
    let mut loca = Vec::with_capacity(glyphs + 1);
    let mut x_mins = vec![0i16; glyphs];
    for g in 0..glyphs {
        loca.push(glyf.len());
        let n = contours.i16()?;
        if n == 0 {
            if has_bbox(g) {
                return bad("bbox on an empty glyph");
            }
            continue;
        } else if n == -1 {
            if !has_bbox(g) {
                return bad("composite without bbox");
            }
            let bb = bbox.bytes(8)?;
            x_mins[g] = i16::from_be_bytes([bb[0], bb[1]]);
            let begin = composite.pos;
            let mut instructions_wanted = false;
            loop {
                let f = composite.u16()?;
                composite.bytes(2)?;
                composite.bytes(if f & 1 != 0 { 4 } else { 2 })?;
                composite.bytes(if f & 8 != 0 {
                    2
                } else if f & 0x40 != 0 {
                    4
                } else if f & 0x80 != 0 {
                    8
                } else {
                    0
                })?;
                instructions_wanted |= f & 0x100 != 0;
                if f & 0x20 == 0 {
                    break;
                }
            }
            let code = if instructions_wanted {
                let len = glyph_stream.u255()?;
                instructions.bytes(usize::from(len))?
            } else {
                &[]
            };
            let length = (code.len() as u16).to_be_bytes();
            let components = &composite.data[begin..composite.pos];
            let size = if instructions_wanted { &length[..] } else { &[] };
            append_glyph(&mut glyf, &[&n.to_be_bytes(), bb, components, size, code], limit)?;
        } else if n > 0 {
            let mut ends = Vec::new();
            let mut total = 0usize;
            for _ in 0..n {
                let count = usize::from(points.u255()?);
                total += count;
                if count == 0 || total > 0xffff {
                    return bad("bad point count");
                }
                ends.push(total - 1);
            }
            let mut coords = Vec::new();
            let (mut x, mut y) = (0i32, 0i32);
            for _ in 0..total {
                let flag = flags.u8()?;
                let len = triplet_len(flag & 0x7f);
                let (dx, dy) = triplet(flag & 0x7f, glyph_stream.bytes(len)?)?;
                x += dx;
                y += dy;
                if !(-32768..=32767).contains(&x) || !(-32768..=32767).contains(&y) {
                    return bad("coordinate overflow");
                }
                coords.push((x as i16, y as i16, flag & 0x80 == 0));
            }
            let instruction_len = glyph_stream.u255()?;
            let code = instructions.bytes(usize::from(instruction_len))?;
            // §5.1: infer simple bounds from every point, including
            // off-curve controls. Composite bounds must be supplied.
            let (x_min, y_min, x_max, y_max) = if has_bbox(g) {
                let mut b = Cursor::new(bbox.bytes(8)?);
                (b.i16()?, b.i16()?, b.i16()?, b.i16()?)
            } else {
                coords.iter().fold((i16::MAX, i16::MAX, i16::MIN, i16::MIN), |a, p| {
                    (a.0.min(p.0), a.1.min(p.1), a.2.max(p.0), a.3.max(p.1))
                })
            };
            x_mins[g] = x_min;
            simple.clear();
            simple.extend_from_slice(&n.to_be_bytes());
            for v in [x_min, y_min, x_max, y_max] {
                simple.extend_from_slice(&v.to_be_bytes());
            }
            for e in ends {
                simple.extend_from_slice(&(e as u16).to_be_bytes());
            }
            simple.extend_from_slice(&instruction_len.to_be_bytes());
            simple.extend_from_slice(code);
            let overlapping = overlap.is_some_and(|bits| bits[g >> 3] & (0x80 >> (g & 7)) != 0);
            let (mut px, mut py) = (0i32, 0i32);
            let mut xs = Vec::new();
            let mut ys = Vec::new();
            for (i, &(x, y, on)) in coords.iter().enumerate() {
                let mut f = u8::from(on);
                if i == 0 && overlapping {
                    f |= 0x40;
                }
                let dx = i32::from(x) - px;
                let dy = i32::from(y) - py;
                if dx == 0 {
                    f |= 0x10;
                } else if dx.abs() < 256 {
                    f |= 0x02 | if dx > 0 { 0x10 } else { 0 };
                    xs.push(dx.unsigned_abs() as u8);
                } else {
                    xs.extend_from_slice(&(dx as i16).to_be_bytes());
                }
                if dy == 0 {
                    f |= 0x20;
                } else if dy.abs() < 256 {
                    f |= 0x04 | if dy > 0 { 0x20 } else { 0 };
                    ys.push(dy.unsigned_abs() as u8);
                } else {
                    ys.extend_from_slice(&(dy as i16).to_be_bytes());
                }
                simple.push(f);
                px = i32::from(x);
                py = i32::from(y);
            }
            append_glyph(&mut glyf, &[&simple, &xs, &ys], limit)?;
        } else {
            return bad("bad contour count");
        }
    }
    if [points, flags, glyph_stream, composite, bbox, instructions]
        .iter()
        .any(|c| c.pos != c.data.len())
    {
        return bad("unused glyf stream data");
    }
    loca.push(glyf.len());
    let mut loca_bytes = Vec::with_capacity(loca.len() * 4);
    for offset in loca {
        if index_format == 0 {
            let half = u16::try_from(offset / 2).map_err(|_| FontDecodeError("short loca overflow"))?;
            loca_bytes.extend_from_slice(&half.to_be_bytes());
        } else {
            loca_bytes.extend_from_slice(&(offset as u32).to_be_bytes());
        }
    }
    Ok((glyf, loca_bytes, x_mins))
}

/// The transformed hmtx table (WOFF2 5.4).
fn reconstruct_hmtx(data: &[u8], metrics: usize, glyphs: usize, x_mins: &[i16]) -> Result<Vec<u8>> {
    let mut c = Cursor::new(data);
    let flags = c.u8()?;
    if flags & 0xfc != 0 || flags & 3 == 0 || metrics == 0 || metrics > glyphs || x_mins.len() != glyphs {
        return bad("bad hmtx transform");
    }
    let mut advances = Vec::with_capacity(metrics);
    for _ in 0..metrics {
        advances.push(c.u16()?);
    }
    let mut out = Vec::with_capacity(4 * metrics + 2 * (glyphs - metrics));
    for (i, advance) in advances.iter().enumerate() {
        let lsb = if flags & 1 != 0 { x_mins[i] } else { c.i16()? };
        out.extend_from_slice(&advance.to_be_bytes());
        out.extend_from_slice(&lsb.to_be_bytes());
    }
    for x_min in &x_mins[metrics..] {
        let lsb = if flags & 2 != 0 { *x_min } else { c.i16()? };
        out.extend_from_slice(&lsb.to_be_bytes());
    }
    if c.pos != data.len() {
        return bad("hmtx transform length");
    }
    Ok(out)
}

/// A small, valid TrueType font made here, for tests across the workspace (no font file is
/// shipped): the printable ASCII characters all map to one box glyph `advance` units wide
/// (1000 to the em, ascent 800, descent 200, x-height 500), named `family`.
#[doc(hidden)]
pub fn sample_font(family: &str, advance: u16) -> Vec<u8> {
    fn be(out: &mut Vec<u8>, values: &[i32], width: usize) {
        for v in values {
            out.extend_from_slice(&v.to_be_bytes()[4 - width..]);
        }
    }
    let adv = i32::from(advance);
    let mut head = Vec::new();
    be(&mut head, &[0x0001_0000, 0x0001_0000, 0, 0x5F0F_3CF5], 4);
    be(&mut head, &[0x000B, 1000], 2);
    head.extend_from_slice(&[0; 16]);
    be(&mut head, &[0, 0, adv, 700, 0, 8, 2, 0, 0], 2);
    let mut hhea = Vec::new();
    be(&mut hhea, &[0x0001_0000], 4);
    be(
        &mut hhea,
        &[800, -200, 0, adv.max(500), 0, 0, adv, 1, 0, 0, 0, 0, 0, 0, 0, 2],
        2,
    );
    let mut maxp = Vec::new();
    be(&mut maxp, &[0x0001_0000], 4);
    be(&mut maxp, &[2, 4, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0], 2);
    let mut hmtx = Vec::new();
    be(&mut hmtx, &[500, 0, adv, 0], 2);
    let mut glyf = Vec::new();
    be(&mut glyf, &[1, 0, 0, adv, 700, 3, 0], 2);
    glyf.extend_from_slice(&[1; 4]);
    be(&mut glyf, &[0, 0, adv, 0, 0, 700, 0, -700], 2);
    let mut loca = Vec::new();
    be(&mut loca, &[0, 0, glyf.len() as i32 / 2], 2);
    let mut cmap = Vec::new();
    be(&mut cmap, &[0, 1, 3, 1], 2);
    be(&mut cmap, &[12], 4);
    // format 4: U+0020..U+007E through the glyph id array (all glyph 1), then the end segment
    be(
        &mut cmap,
        &[4, 32 + 95 * 2, 0, 4, 4, 1, 0, 0x7e, 0xffff, 0, 0x20, 0xffff, 0, 1, 4, 0],
        2,
    );
    be(&mut cmap, &[1; 95], 2);
    let mut name = Vec::new();
    let strings: Vec<(i32, Vec<u8>)> = [
        (1, family.to_string()),
        (2, "Regular".into()),
        (4, family.into()),
        (6, family.replace(' ', "")),
    ]
    .into_iter()
    .map(|(id, text)| (id, text.encode_utf16().flat_map(u16::to_be_bytes).collect()))
    .collect();
    be(&mut name, &[0, strings.len() as i32, 6 + 12 * strings.len() as i32], 2);
    let mut offset = 0;
    for (id, text) in &strings {
        be(&mut name, &[3, 1, 0x409, *id, text.len() as i32, offset], 2);
        offset += text.len() as i32;
    }
    for (_, text) in &strings {
        name.extend_from_slice(text);
    }
    let mut os2 = Vec::new();
    be(&mut os2, &[4, adv, 400, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 50, 300, 0], 2);
    os2.extend_from_slice(&[0; 10 + 16]);
    os2.extend_from_slice(b"TEST");
    be(&mut os2, &[0x40, 0x20, 0x7e, 800, -200, 0, 800, 200], 2);
    be(&mut os2, &[0, 0], 4);
    be(&mut os2, &[500, 700, 0, 0x20, 0], 2);
    let mut post = Vec::new();
    be(&mut post, &[0x0003_0000, 0], 4);
    be(&mut post, &[-100, 50], 2);
    be(&mut post, &[0, 0, 0, 0, 0], 4);
    build_sfnt(
        0x0001_0000,
        vec![
            (*b"head", head),
            (*b"hhea", hhea),
            (*b"maxp", maxp),
            (*b"hmtx", hmtx),
            (*b"glyf", glyf),
            (*b"loca", loca),
            (*b"cmap", cmap),
            (*b"name", name),
            (*b"OS/2", os2),
            (*b"post", post),
        ],
    )
    .expect("a valid table set")
}

/// [`sample_font`] with a Serbian language system: `a` and Cyrillic `б` map to the box
/// (glyph 1, 600 units wide), and the GSUB `locl` feature of the `cyrl` script's `SRB `
/// language system swaps it for glyph 2 (900 units wide, no outline). Latin and Cyrillic's
/// default language system have no features. For tests of script and language shaping.
#[doc(hidden)]
pub fn sample_locl_font(family: &str) -> Vec<u8> {
    let mut gsub = Vec::new();
    // header: version 1.0, ScriptList at 10, FeatureList at 42, LookupList at 56
    be(&mut gsub, &[1, 0, 10, 42, 56]);
    // ScriptList: cyrl -> Script at 8 (DefaultLangSys at 10, SRB at 16)
    gsub.extend_from_slice(&[0, 1]);
    gsub.extend_from_slice(b"cyrl");
    be(&mut gsub, &[8, 10, 1]);
    gsub.extend_from_slice(b"SRB ");
    be(&mut gsub, &[16, 0, 0xffff, 0, 0, 0xffff, 1, 0]);
    sample_gsub_font(family, 0x431, gsub, b"locl")
}

/// [`sample_font`] with a joining letter: `a` and Arabic beh map to the box (glyph 1, 600
/// units wide), and beh's initial form (the GSUB `init` feature of the `arab` script) is
/// glyph 2 (900 units wide, no outline). For tests of joining.
#[doc(hidden)]
pub fn sample_joining_font(family: &str) -> Vec<u8> {
    let mut gsub = Vec::new();
    // header: version 1.0, ScriptList at 10, FeatureList at 30, LookupList at 44
    be(&mut gsub, &[1, 0, 10, 30, 44]);
    // ScriptList: arab -> Script at 8, its DefaultLangSys at 4 with one feature
    gsub.extend_from_slice(&[0, 1]);
    gsub.extend_from_slice(b"arab");
    be(&mut gsub, &[8, 4, 0, 0, 0xffff, 1, 0]);
    sample_gsub_font(family, 0x628, gsub, b"init")
}

/// [`sample_font`] with a ligature: `a` maps to the box (glyph 1, 600 units wide), and the
/// GSUB `feature` of the `latn` script joins two of them into glyph 2 (900 units wide, no
/// outline). For tests of ligatures.
#[doc(hidden)]
pub fn sample_ligature_font(family: &str, feature: &[u8; 4]) -> Vec<u8> {
    let mut gsub = Vec::new();
    // header: version 1.0, ScriptList at 10, FeatureList at 30, LookupList at 44
    be(&mut gsub, &[1, 0, 10, 30, 44]);
    // ScriptList: latn -> Script at 8, its DefaultLangSys at 4 with one feature
    gsub.extend_from_slice(&[0, 1]);
    gsub.extend_from_slice(b"latn");
    be(&mut gsub, &[8, 4, 0, 0, 0xffff, 1, 0]);
    // LookupList: one ligature substitution of glyphs 1 1 by glyph 2
    let join = [1, 4, 4, 0, 1, 8, 1, 8, 1, 14, 1, 1, 1, 1, 4, 2, 2, 1];
    sample_gsub_with_lookups(family, 0x62, gsub, feature, &join)
}

/// [`sample_font`] with one variation axis, `THCK` from 0 to 1000 (default 0). Its MVAR
/// table makes the underline up to 200 units thicker than the default instance's 50.
#[doc(hidden)]
pub fn sample_underline_axis_font(family: &str) -> Vec<u8> {
    let mut fvar = Vec::new();
    // version 1.0, axes at 16, one axis record of 20 bytes, no instances
    be(&mut fvar, &[1, 0, 16, 2, 1, 20, 0, 8]);
    fvar.extend_from_slice(b"THCK");
    // minimum, default and maximum as 16.16, no flags, the family name as the axis's
    be(&mut fvar, &[0, 0, 0, 0, 1000, 0, 0, 1]);
    let mut mvar = Vec::new();
    // version 1.0, one record of 8 bytes, the variation store at 20
    be(&mut mvar, &[1, 0, 0, 8, 1, 20]);
    mvar.extend_from_slice(b"unds");
    be(&mut mvar, &[0, 0]);
    // the store: its regions at 12, one data block at 22
    be(&mut mvar, &[1, 0, 12, 1, 0, 22]);
    // one axis, one region: 0, 1 and 1 as 2.14
    be(&mut mvar, &[1, 1, 0, 0x4000, 0x4000]);
    // one item of one 16-bit delta for region 0
    be(&mut mvar, &[1, 1, 1, 0, 200]);
    let mut tables = sample_tables_of(family);
    tables.push((*b"fvar", fvar));
    tables.push((*b"MVAR", mvar));
    build_sfnt(0x0001_0000, tables).expect("a valid table set")
}

/// A two-layer glyph using CPAL followed by the foreground, for tests.
#[doc(hidden)]
pub fn sample_color_font() -> Vec<u8> {
    let mut tables = sample_tables_of("Layers");
    let words = |nums: &[u16]| nums.iter().flat_map(|v| v.to_be_bytes()).collect();
    tables.push((*b"COLR", words(&[0, 1, 0, 14, 0, 20, 2, 1, 0, 2, 1, 0, 1, 0xffff])));
    tables.push((
        *b"CPAL",
        words(&[
            1, 2, 3, 4, 0, 30, 0, 1, 2, 0, 46, 0, 0, 0, 0, 0, 0x00ff, 0x00ff, 0x0080, 0xff00, 0x00ff, 0, 0xffff, 0, 0,
            0, 1, 0, 3,
        ]),
    ));
    build_sfnt(0x10000, tables).unwrap()
}

/// The tables of a [`sample_font`] 600 units wide.
pub(crate) fn sample_tables_of(family: &str) -> Vec<([u8; 4], Vec<u8>)> {
    let base = sample_font(family, 600);
    let count = usize::from(u16::from_be_bytes([base[4], base[5]]));
    (0..count)
        .map(|i| {
            let r = &base[12 + 16 * i..28 + 16 * i];
            let offset = u32::from_be_bytes([r[8], r[9], r[10], r[11]]) as usize;
            let len = u32::from_be_bytes([r[12], r[13], r[14], r[15]]) as usize;
            ([r[0], r[1], r[2], r[3]], base[offset..offset + len].to_vec())
        })
        .collect()
}

fn be(out: &mut Vec<u8>, values: &[i32]) {
    for v in values {
        out.extend_from_slice(&v.to_be_bytes()[2..]);
    }
}

/// A LookupList of one single substitution (format 2) of glyph 1 by glyph 2.
const SWAP: [i32; 13] = [1, 4, 1, 0, 1, 8, 2, 8, 1, 2, 1, 1, 1];

/// [`sample_font`] with `a` and `letter` on glyph 1 and an empty glyph 2 that `feature`
/// substitutes through its LookupList.
pub(crate) fn sample_gsub_font(family: &str, letter: i32, gsub: Vec<u8>, feature: &[u8; 4]) -> Vec<u8> {
    sample_gsub_with_lookups(family, letter, gsub, feature, &SWAP)
}

fn sample_gsub_with_lookups(
    family: &str,
    letter: i32,
    mut gsub: Vec<u8>,
    feature: &[u8; 4],
    lookups: &[i32],
) -> Vec<u8> {
    let mut tables = sample_tables_of(family);
    for (tag, data) in &mut tables {
        match &*tag {
            b"maxp" => data[4..6].copy_from_slice(&3u16.to_be_bytes()),
            b"hhea" => {
                let n = data.len();
                data[n - 2..].copy_from_slice(&3u16.to_be_bytes());
            }
            b"hmtx" => {
                data.clear();
                be(data, &[500, 0, 600, 0, 900, 0]);
            }
            b"loca" => {
                let end = data[4..6].to_vec();
                data.extend_from_slice(&end);
            }
            b"cmap" => {
                data.clear();
                be(data, &[0, 1, 3, 1, 0, 12]);
                // format 4: 'a' and the letter each to glyph 1 by idDelta, then the end segment
                be(
                    data,
                    &[4, 40, 0, 6, 4, 1, 2, 0x61, letter, 0xffff, 0, 0x61, letter, 0xffff],
                );
                be(data, &[(1 - 0x61) & 0xffff, (1 - letter) & 0xffff, 1, 0, 0, 0]);
            }
            _ => {}
        }
    }
    // FeatureList: the feature -> lookup 0
    gsub.extend_from_slice(&[0, 1]);
    gsub.extend_from_slice(feature);
    be(&mut gsub, &[8, 0, 1, 0]);
    be(&mut gsub, lookups);
    tables.push((*b"GSUB", gsub));
    build_sfnt(0x0001_0000, tables).expect("a valid table set")
}

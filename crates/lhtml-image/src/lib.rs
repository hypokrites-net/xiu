//! Images for the page renderer: an image resource's format, its intrinsic size, and its pixels.
//!
//! # What this crate owns
//!
//! - Recognising a format from the bytes ([`sniff`]: the WHATWG MIME Sniffing standard's
//!   image patterns), since a server's or a file's stated type is often wrong.
//! - Intrinsic sizes read without drawing pixels ([`intrinsic_size`]): layout
//!   needs an image's size long before anything draws it.
//! - Decoding to straight-alpha RGBA8 behind the [`ImageDecoder`] trait, with
//!   [`BuiltinDecoder`] behind it, under a pixel limit. [`BuiltinDecoder::decode_at`]
//!   can also use an [`outside`] decoder for other formats.
//!
//! # What it must not do
//!
//! - Fetch: bytes come through `lhtml-resource`, which the engine asks.
//! - Draw the page or colour-manage (SVG is decoded at its concrete viewport): the display list names an image and
//!   where it goes; Xiu draws it.
//! - Execute active content or animate images.

#![deny(unsafe_code)]

mod gif;
mod jpeg;
pub mod outside;
pub mod svg;

use std::fmt;
use std::io::Cursor;

/// An image format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Ico,
    Avif,
    Heic,
    Svg,
}

impl ImageFormat {
    pub fn media_type(self) -> &'static str {
        match self {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Gif => "image/gif",
            ImageFormat::Webp => "image/webp",
            ImageFormat::Bmp => "image/bmp",
            ImageFormat::Ico => "image/x-icon",
            ImageFormat::Avif => "image/avif",
            ImageFormat::Heic => "image/heic",
            ImageFormat::Svg => "image/svg+xml",
        }
    }

    /// The format a media type names (parameters ignored, ASCII case-insensitive).
    pub fn from_media_type(media_type: &str) -> Option<ImageFormat> {
        let essence = media_type.split(';').next()?.trim().to_ascii_lowercase();
        Some(match essence.as_str() {
            "image/png" | "image/apng" => ImageFormat::Png,
            "image/jpeg" | "image/jpg" | "image/pjpeg" => ImageFormat::Jpeg,
            "image/gif" => ImageFormat::Gif,
            "image/webp" => ImageFormat::Webp,
            "image/bmp" | "image/x-bmp" => ImageFormat::Bmp,
            "image/x-icon" | "image/vnd.microsoft.icon" => ImageFormat::Ico,
            "image/avif" => ImageFormat::Avif,
            "image/heic" | "image/heif" | "image/heic-sequence" | "image/heif-sequence" => ImageFormat::Heic,
            "image/svg+xml" => ImageFormat::Svg,
            _ => return None,
        })
    }
}

/// The format the bytes are, by the WHATWG MIME Sniffing standard's image type pattern
/// table (section 6.1), with AVIF and HEIF by their `ftyp` brands and SVG by its root element.
pub fn sniff(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImageFormat::Png);
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageFormat::Gif);
    }
    if bytes.len() >= 14 && bytes.starts_with(b"RIFF") && &bytes[8..14] == b"WEBPVP" {
        return Some(ImageFormat::Webp);
    }
    if bytes.starts_with(b"BM") {
        return Some(ImageFormat::Bmp);
    }
    // A 256-byte ftyp box would otherwise look like an ICO header.
    if bytes.get(4..8) == Some(b"ftyp")
        && let Some(format) = ftyp(bytes)
    {
        return Some(format);
    }
    if bytes.starts_with(b"\x00\x00\x01\x00") || bytes.starts_with(b"\x00\x00\x02\x00") {
        return Some(ImageFormat::Ico);
    }
    let head = &bytes[..bytes.len().min(8192)];
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.starts_with("<svg")
        || ((text.starts_with("<?") || text.starts_with("<!--") || text.starts_with("<!DOCTYPE"))
            && text.contains("<svg"))
    {
        return Some(ImageFormat::Svg);
    }
    None
}

fn ftyp(bytes: &[u8]) -> Option<ImageFormat> {
    // The box size includes its header. A short prefix can still identify the major brand.
    let (start, end) = match be32(bytes, 0)? {
        0 => (8, bytes.len()),
        1 => (
            16,
            usize::try_from(u64::from_be_bytes(bytes.get(8..16)?.try_into().ok()?)).ok()?,
        ),
        size => (8, size as usize),
    };
    let brands = bytes.get(start..end.min(bytes.len()))?;
    let mut heif = false;
    for (index, brand) in brands.as_chunks::<4>().0.iter().enumerate() {
        if index == 1 {
            continue; // minor version, not a compatible brand
        }
        match brand {
            // AVIF files often also declare the generic HEIF brand mif1.
            b"avif" | b"avis" | b"MA1A" | b"MA1B" => return Some(ImageFormat::Avif),
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"hevm" | b"hevs" | b"mif1" | b"msf1"
            | b"mif2" | b"heif" => heif = true,
            _ => {}
        }
    }
    heif.then_some(ImageFormat::Heic)
}

/// An image's natural size in image pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IntrinsicSize {
    pub width: u32,
    pub height: u32,
}

/// CSS Images constraint sizing. Without a natural ratio both constraints
/// use the entire area. Keep the limiting axis exact to avoid clipping seams.
pub fn constrained_size((w, h): (f32, f32), ratio: Option<f32>, cover: bool) -> (f32, f32) {
    let Some(r) = ratio.filter(|r| r.is_finite() && *r > 0.) else {
        return (w, h);
    };
    if (w > h * r) != cover { (h * r, h) } else { (w, w / r) }
}

fn be16(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?)))
}

fn le16(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?)))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le24(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 3)?;
    Some(u32::from(s[0]) | (u32::from(s[1]) << 8) | (u32::from(s[2]) << 16))
}

/// Layout needs a natural size before it can request pixels. Ask a system decoder
/// for first-frame metadata when we have no header reader for the format.
pub fn intrinsic_size(bytes: &[u8]) -> Option<IntrinsicSize> {
    let format = sniff(bytes)?;
    match format {
        ImageFormat::Ico | ImageFormat::Avif | ImageFormat::Heic => outside::system().intrinsic_size(format, bytes),
        // A VP8X canvas with EXIF may be rotated by the decoder. Keep the
        // header size when there is no system reader for this WebP.
        ImageFormat::Webp
            if bytes.get(12..16) == Some(b"VP8X") && bytes.get(20).is_some_and(|flags| flags & 8 != 0) =>
        {
            outside::system()
                .intrinsic_size(format, bytes)
                .or_else(|| header_size(format, bytes))
        }
        _ => header_size(format, bytes),
    }
}

fn header_size(format: ImageFormat, bytes: &[u8]) -> Option<IntrinsicSize> {
    let (width, height) = match format {
        // IHDR is the first chunk
        ImageFormat::Png => (be32(bytes, 16)?, be32(bytes, 20)?),
        // the logical screen descriptor
        ImageFormat::Gif => (le16(bytes, 6)?, le16(bytes, 8)?),
        ImageFormat::Jpeg => jpeg_size(bytes)?,
        ImageFormat::Webp => webp_size(bytes)?,
        ImageFormat::Bmp => {
            let w = i32::from_le_bytes(bytes.get(18..22)?.try_into().ok()?);
            let h = i32::from_le_bytes(bytes.get(22..26)?.try_into().ok()?);
            (w.unsigned_abs(), h.unsigned_abs())
        }
        ImageFormat::Svg => {
            let size = svg::natural_size(bytes, None).ok()?;
            (size.width?.round() as u32, size.height?.round() as u32)
        }
        ImageFormat::Ico | ImageFormat::Avif | ImageFormat::Heic => return None,
    };
    (width > 0 && height > 0).then_some(IntrinsicSize { width, height })
}

/// Read the primary TIFF orientation from JPEG APP1 or early PNG metadata.
/// The engine calls this for all image formats, before decoding pixels.
pub fn jpeg_orientation(bytes: &[u8]) -> Option<u8> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return png_orientation(bytes);
    }
    let mut data = bytes.strip_prefix(b"\xff\xd8")?;
    loop {
        data = data.strip_prefix(&[0xff])?;
        while data.first() == Some(&0xff) {
            data = &data[1..];
        }
        let (&marker, rest) = data.split_first()?;
        if matches!(marker, 0xda | 0xd9) {
            return None;
        }
        let length = be16(rest, 0)? as usize;
        let segment = rest.get(2..length)?;
        if marker == 0xe1
            && let Some(tiff) = segment.strip_prefix(b"Exif\0\0")
            && let Some(orientation) = tiff_orientation(tiff)
        {
            return Some(orientation);
        }
        data = &rest[length..];
    }
}

fn png_orientation(bytes: &[u8]) -> Option<u8> {
    // read_info stops at the first IDAT. Later EXIF must not change layout.
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_limits(png::Limits { bytes: 1024 * 1024 });
    let reader = decoder.read_info().ok()?;
    let info = reader.info();
    if let Some(tiff) = &info.exif_metadata {
        return tiff_orientation(tiff);
    }

    // Older encoders wrote a hex dump of the APP1 payload as compressed text.
    // Bound both inflation and the advertised length before allocating.
    let mut chunk = info
        .compressed_latin1_text
        .iter()
        .find(|chunk| chunk.keyword == "Raw profile type exif")?
        .clone();
    chunk.decompress_text_with_limit(256 * 1024).ok()?;
    let text = chunk.get_text().ok()?;
    let mut fields = text.split_ascii_whitespace();
    if !fields.next()?.eq_ignore_ascii_case("exif") {
        return None;
    }
    let len = fields.next()?.parse::<u16>().ok()? as usize;
    let mut digits = fields.flat_map(str::bytes);
    let mut profile = Vec::with_capacity(len);
    for _ in 0..len {
        let hi = char::from(digits.next()?).to_digit(16)?;
        let lo = char::from(digits.next()?).to_digit(16)?;
        profile.push((hi * 16 + lo) as u8);
    }
    if digits.next().is_some() {
        return None;
    }
    tiff_orientation(profile.strip_prefix(b"Exif\0\0")?)
}

fn tiff_orientation(tiff: &[u8]) -> Option<u8> {
    let word = match tiff.get(..4)? {
        b"II*\0" => u16::from_le_bytes,
        b"MM\0*" => u16::from_be_bytes,
        _ => return None,
    };
    let dword = if tiff[0] == b'I' {
        u32::from_le_bytes
    } else {
        u32::from_be_bytes
    };
    let start = dword(tiff.get(4..8)?.try_into().ok()?);
    let dir = tiff.get(start as usize..)?;
    let count = word(dir.get(..2)?.try_into().ok()?);
    for tag in dir[2..].as_chunks::<12>().0.iter().take(count as usize) {
        if word([tag[0], tag[1]]) == 0x112 && word([tag[2], tag[3]]) == 3 && dword(tag[4..8].try_into().ok()?) == 1 {
            let orientation = word([tag[8], tag[9]]);
            return (1..=8).contains(&orientation).then_some(orientation as u8);
        }
    }
    None
}

/// The size in the first start-of-frame marker.
fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xff {
            return None;
        }
        let marker = b[i + 1];
        if marker == 0xff {
            i += 1;
            continue;
        }
        let length = be16(b, i + 2)? as usize;
        // SOF0 to SOF15, without DHT (C4), JPG (C8) and DAC (CC)
        if (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            return Some((be16(b, i + 7)?, be16(b, i + 5)?));
        }
        i += 2 + length;
    }
    None
}

fn webp_size(b: &[u8]) -> Option<(u32, u32)> {
    match b.get(12..16)? {
        b"VP8X" => Some((le24(b, 24)? + 1, le24(b, 27)? + 1)),
        b"VP8L" => {
            let bits = u32::from_le_bytes(b.get(21..25)?.try_into().ok()?);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8 " => Some((le16(b, 26)? & 0x3fff, le16(b, 28)? & 0x3fff)),
        _ => None,
    }
}

/// Decoded pixels: straight-alpha RGBA8, row after row, no padding.
#[derive(Clone, PartialEq, Eq)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl fmt::Debug for DecodedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecodedImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("pixels", &format_args!("{} bytes", self.pixels.len()))
            .finish()
    }
}

/// Why an image did not decode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The bytes are no image format this crate recognises.
    Unrecognised,
    /// A format recognised but not decoded (yet).
    Unsupported(ImageFormat),
    /// More pixels than the decoder's limit.
    TooLarge {
        width: u32,
        height: u32,
    },
    Svg(String),
    /// Broken data.
    Invalid(String),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Unrecognised => f.write_str("not an image format recognised"),
            DecodeError::Unsupported(format) => write!(f, "{} is not decoded yet", format.media_type()),
            DecodeError::TooLarge { width, height } => write!(f, "{width}x{height} is over the pixel limit"),
            DecodeError::Svg(feature) => write!(f, "unsupported:svg-{feature}"),
            DecodeError::Invalid(why) => write!(f, "broken image data: {why}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// What decodes images.
pub trait ImageDecoder {
    fn decode(&self, bytes: &[u8]) -> Result<DecodedImage, DecodeError>;
}

/// PNG, GIF (first frame only), JPEG and static SVG.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuiltinDecoder {
    /// The most pixels one image may have (4096 x 4096 by default: 64 MiB decoded).
    pub max_pixels: u64,
}

impl Default for BuiltinDecoder {
    fn default() -> Self {
        BuiltinDecoder {
            max_pixels: 4096 * 4096,
        }
    }
}

impl BuiltinDecoder {
    /// Resolve SVG at the descriptor viewport. Bitmap formats retain their stored pixels.
    pub fn decode_at(&self, bytes: &[u8], width: u32, height: u32, url: &str) -> Result<DecodedImage, DecodeError> {
        self.decode_at_with(bytes, width, height, url, outside::system)
    }

    /// Supply a registry lazily so even discovery is skipped for built-in formats.
    pub fn decode_at_with<'a>(
        &self,
        bytes: &[u8],
        width: u32,
        height: u32,
        url: &str,
        registry: impl FnOnce() -> &'a outside::Registry,
    ) -> Result<DecodedImage, DecodeError> {
        if sniff(bytes) == Some(ImageFormat::Svg) {
            // An inline SVG drawn past its viewport: `width` x `height` is the whole raster.
            let fragment = url.split_once('#').map(|(_, s)| s);
            let (fragment, viewport, overflow) = match fragment.and_then(svg::parse_overflow_fragment) {
                Some(o @ [left, top, right, bottom]) => {
                    let inner = |size: u32, a: u32, b: u32| size.checked_sub(a)?.checked_sub(b).filter(|v| *v > 0);
                    let (Some(w), Some(h)) = (inner(width, left, right), inner(height, top, bottom)) else {
                        return Err(DecodeError::Svg("overflow".into()));
                    };
                    (None, (w, h), o)
                }
                None => (fragment, (width, height), [0; 4]),
            };
            svg::render(bytes, fragment, Some(viewport), overflow, self.max_pixels).map_err(|e| {
                if matches!(e, DecodeError::TooLarge { .. }) {
                    DecodeError::Svg("pixel-limit".into())
                } else {
                    e
                }
            })
        } else {
            match self.decode(bytes) {
                Err(DecodeError::Unsupported(format)) => registry()
                    .decode(format, bytes, IntrinsicSize { width, height }, self.max_pixels)
                    .ok_or(DecodeError::Unsupported(format)),
                result => result,
            }
        }
    }
}
impl ImageDecoder for BuiltinDecoder {
    fn decode(&self, bytes: &[u8]) -> Result<DecodedImage, DecodeError> {
        let format = sniff(bytes).ok_or(DecodeError::Unrecognised)?;
        if format == ImageFormat::Svg {
            return svg::render(bytes, None, None, [0; 4], self.max_pixels);
        }
        if let Some(size) = header_size(format, bytes)
            && u64::from(size.width) * u64::from(size.height) > self.max_pixels
        {
            return Err(DecodeError::TooLarge {
                width: size.width,
                height: size.height,
            });
        }
        match format {
            ImageFormat::Png => decode_png(bytes),
            ImageFormat::Gif => gif::decode_limited(bytes, self.max_pixels)
                .ok_or_else(|| DecodeError::Invalid("invalid GIF frame".into())),
            ImageFormat::Jpeg => jpeg::decode(bytes, self.max_pixels)
                .ok_or_else(|| DecodeError::Invalid("invalid or unsupported JPEG scan".into())),
            _ => Err(DecodeError::Unsupported(format)),
        }
    }
}

fn decode_png(bytes: &[u8]) -> Result<DecodedImage, DecodeError> {
    let invalid = |e: png::DecodingError| DecodeError::Invalid(e.to_string());
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(invalid)?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| DecodeError::Invalid("the frame does not fit in memory".to_string()))?;
    let mut buffer = vec![0; size];
    let frame = reader.next_frame(&mut buffer).map_err(invalid)?;
    let (width, height) = (frame.width as usize, frame.height as usize);
    let mut pixels = Vec::with_capacity(width * height * 4);
    for row in buffer.chunks(frame.line_size).take(height) {
        match frame.color_type {
            png::ColorType::Rgba => pixels.extend_from_slice(&row[..width * 4]),
            png::ColorType::Rgb => {
                for p in row[..width * 3].chunks(3) {
                    pixels.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for p in row[..width * 2].chunks(2) {
                    pixels.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
                }
            }
            png::ColorType::Grayscale => {
                for &g in &row[..width] {
                    pixels.extend_from_slice(&[g, g, g, 255]);
                }
            }
            png::ColorType::Indexed => {
                return Err(DecodeError::Invalid("a palette was left unexpanded".to_string()));
            }
        }
    }
    Ok(DecodedImage {
        width: frame.width,
        height: frame.height,
        pixels,
    })
}

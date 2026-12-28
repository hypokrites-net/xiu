//! WIC through in-process COM. Nothing here loads a file by name or asks
//! Windows to install a codec. The only stream is the worker's memory.

use super::{DecodedImage, Decoder, ImageFormat, IntrinsicSize, rgba_len};
use windows::Media::Core::{CodecCategory, CodecKind, CodecQuery};
use windows::Media::MediaProperties::MediaEncodingSubtypes;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear, PropVariantToUInt16};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::{GUID, w};

pub(super) struct Wic;

// Every call runs on a fresh worker. Balance even a repeated initialization,
// after all the worker's COM references have been released.
struct Apartment;
impl Apartment {
    fn enter() -> Option<Self> {
        // SAFETY: initialize COM and WinRT on the calling worker only.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED).ok()? };
        Some(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: one successful RoInitialize on this thread.
        unsafe { RoUninitialize() }
    }
}

fn container(format: ImageFormat) -> Option<GUID> {
    Some(match format {
        ImageFormat::Bmp => GUID_ContainerFormatBmp,
        ImageFormat::Ico => GUID_ContainerFormatIco,
        ImageFormat::Webp => GUID_ContainerFormatWebp,
        ImageFormat::Avif | ImageFormat::Heic => GUID_ContainerFormatHeif,
        _ => return None,
    })
}

fn factory() -> Option<IWICImagingFactory> {
    // SAFETY: the worker has entered COM. Request only the in-process WIC factory.
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() }
}

fn decoder(factory: &IWICImagingFactory, format: ImageFormat) -> Option<IWICBitmapDecoder> {
    // SAFETY: pass a live GUID and no vendor preference. Restrict decoding
    // to the sniffed container even if other codecs accept the same bytes.
    unsafe { factory.CreateDecoder(&container(format)?, std::ptr::null()).ok() }
}

fn available(factory: &IWICImagingFactory, format: ImageFormat) -> Option<bool> {
    let decoder = decoder(factory, format)?;
    let mut extensions = [0; 512];
    let mut len = 0;
    // SAFETY: WIC receives the capacity of this buffer and a live out parameter.
    unsafe {
        decoder
            .GetDecoderInfo()
            .ok()?
            .GetFileExtensions(&mut extensions, &mut len)
            .ok()?
    };
    let extensions = String::from_utf16(extensions.get(..len as usize)?).ok()?;
    let has = |suffix| {
        extensions
            .trim_end_matches('\0')
            .split(',')
            .any(|s| s.trim().eq_ignore_ascii_case(suffix))
    };
    // The same HEIF handler can advertise both extensions without the
    // corresponding compression codecs. Ask Windows about each separately.
    let subtype = match format {
        ImageFormat::Bmp => return Some(has(".bmp")),
        ImageFormat::Ico => return Some(has(".ico")),
        ImageFormat::Webp => return Some(has(".webp")),
        ImageFormat::Avif if has(".avif") => MediaEncodingSubtypes::Av1().ok()?,
        ImageFormat::Heic if has(".heic") || has(".heif") => MediaEncodingSubtypes::Hevc().ok()?,
        _ => return None,
    };
    let codecs = CodecQuery::new()
        .ok()?
        .FindAllAsync(CodecKind::Video, CodecCategory::Decoder, &subtype)
        .ok()?;
    Some(codecs.join().ok()?.Size().ok()? > 0)
}

impl Decoder for Wic {
    fn formats(&self) -> Vec<ImageFormat> {
        let Some(_apartment) = Apartment::enter() else {
            return Vec::new();
        };
        let Some(factory) = factory() else { return Vec::new() };
        use ImageFormat::*;
        [Bmp, Ico, Webp, Avif, Heic]
            .into_iter()
            .filter(|&format| available(&factory, format) == Some(true))
            .collect()
    }

    fn intrinsic_size(&self, format: ImageFormat, bytes: &[u8]) -> Option<IntrinsicSize> {
        with_frame(format, bytes, |_, frame, orientation| {
            let mut size = dimensions(frame)?;
            if orientation >= 5 {
                std::mem::swap(&mut size.width, &mut size.height);
            }
            Some(size)
        })
    }

    fn decode(
        &self,
        format: ImageFormat,
        bytes: &[u8],
        _wanted: IntrinsicSize,
        max_pixels: u64,
    ) -> Option<DecodedImage> {
        // Like the built-in bitmap readers, retain the natural resolution.
        with_frame(format, bytes, |factory, frame, orientation| {
            pixels(factory, frame, orientation, max_pixels)
        })
    }
}

fn with_frame<T>(
    format: ImageFormat,
    bytes: &[u8],
    read: impl FnOnce(&IWICImagingFactory, &IWICBitmapFrameDecode, u16) -> Option<T>,
) -> Option<T> {
    let _apartment = Apartment::enter()?;
    let factory = factory()?;
    u32::try_from(bytes.len()).ok()?;
    // WIC can reorder ICO entries (even two icons of the same size).
    // Expose only the first directory entry, keeping its absolute data offset.
    let mut icon = Vec::new();
    let bytes = if format == ImageFormat::Ico && crate::le16(bytes, 4)? > 1 {
        icon.try_reserve_exact(bytes.len()).ok()?;
        icon.extend_from_slice(bytes);
        icon[4..6].copy_from_slice(&1u16.to_le_bytes());
        &icon
    } else {
        bytes
    };
    // SAFETY: the immutable input outlives the read-only stream, decoder,
    // frame and all derived sources. No interface escapes this worker.
    unsafe {
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = decoder(&factory, format)?;
        decoder.Initialize(&stream, WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        read(&factory, &frame, orientation(&frame).unwrap_or(1))
    }
}

fn orientation(frame: &IWICBitmapFrameDecode) -> Option<u16> {
    // SAFETY: WIC owns the reader. Every initialized PROPVARIANT is
    // cleared on this thread even if it is not an unsigned short.
    unsafe {
        let reader = frame.GetMetadataQueryReader().ok()?;
        for name in [
            w!("/heif/Orientation"),
            w!("/heif/{ushort=1}"),
            w!("/ifd/{ushort=274}"),
            w!("/app1/ifd/{ushort=274}"),
            w!("/EXIF/ifd/{ushort=274}"),
        ] {
            let mut value = PROPVARIANT::default();
            let number = reader
                .GetMetadataByName(name, &mut value)
                .and_then(|()| PropVariantToUInt16(&value))
                .ok();
            let _ = PropVariantClear(&mut value);
            if let Some(n @ 1..=8) = number {
                return Some(n);
            }
        }
    }
    None
}

fn dimensions(source: &IWICBitmapSource) -> Option<IntrinsicSize> {
    let (mut width, mut height) = (0, 0);
    // SAFETY: both output pointers are live, distinct u32s.
    unsafe { source.GetSize(&mut width, &mut height).ok()? };
    Some(IntrinsicSize { width, height })
}

fn pixels(
    factory: &IWICImagingFactory,
    frame: &IWICBitmapFrameDecode,
    orientation: u16,
    max_pixels: u64,
) -> Option<DecodedImage> {
    let len = rgba_len(dimensions(frame)?, max_pixels)?;
    u32::try_from(len).ok()?; // WIC's buffer size and stride are UINTs.
    // SAFETY: COM references and the backing stream are live for the entire
    // conversion. CopyPixels receives a checked, tightly packed RGBA buffer.
    unsafe {
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                frame,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None,
                0.,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let source: IWICBitmapSource = if orientation == 1 {
            converter.into()
        } else {
            let transform = match orientation {
                2 => WICBitmapTransformFlipHorizontal,
                3 => WICBitmapTransformRotate180,
                4 => WICBitmapTransformFlipVertical,
                // WIC flips the input before rotating it clockwise.
                5 => WICBitmapTransformOptions(WICBitmapTransformRotate90.0 | WICBitmapTransformFlipVertical.0),
                6 => WICBitmapTransformRotate90,
                7 => WICBitmapTransformOptions(WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0),
                8 => WICBitmapTransformRotate270,
                _ => return None,
            };
            let rotator = factory.CreateBitmapFlipRotator().ok()?;
            rotator.Initialize(&converter, transform).ok()?;
            rotator.into()
        };
        let size = dimensions(&source)?;
        if rgba_len(size, max_pixels)? != len {
            return None;
        }
        let IntrinsicSize { width, height } = size;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(len).ok()?;
        pixels.resize(len, 0);
        source
            .CopyPixels(std::ptr::null(), width.checked_mul(4)?, &mut pixels)
            .ok()?;
        Some(DecodedImage { width, height, pixels })
    }
}

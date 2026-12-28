//! Decoders supplied by the host. Only owned bytes and plain results cross the
//! worker boundary. In particular, COM objects stay on the thread that made them.

use super::{BuiltinDecoder, DecodedImage, ImageFormat, IntrinsicSize};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, mpsc};
use std::time::{Duration, Instant};

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;

/// A refusal is `None`. The requested size is a hint, not permission to exceed
/// `max_pixels`. Return the first frame, oriented, as straight RGBA8.
pub trait Decoder: Send + Sync + 'static {
    fn formats(&self) -> Vec<ImageFormat>;

    /// Needed for layout if the crate has no header reader for this format.
    fn intrinsic_size(&self, _format: ImageFormat, _bytes: &[u8]) -> Option<IntrinsicSize> {
        None
    }

    fn decode(&self, format: ImageFormat, bytes: &[u8], wanted: IntrinsicSize, max_pixels: u64)
    -> Option<DecodedImage>;
}

/// The first decoder registered for a format handles it.
pub struct Registry {
    entries: Vec<(ImageFormat, Arc<dyn Decoder>)>,
    active: Arc<AtomicUsize>,
    timeout: Duration,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            active: Arc::default(),
            timeout: Duration::from_secs(2),
        }
    }
}

/// Discover system decoders once, on first use.
pub fn system() -> &'static Registry {
    #[cfg(windows)]
    static SYSTEM: LazyLock<Registry> = LazyLock::new(|| {
        let mut registry = Registry::default();
        registry.register(windows::Wic);
        registry
    });
    #[cfg(not(windows))]
    static SYSTEM: LazyLock<Registry> = LazyLock::new(Registry::default);
    &SYSTEM
}

fn rgba_len(size: IntrinsicSize, max_pixels: u64) -> Option<usize> {
    let pixels = u64::from(size.width) * u64::from(size.height);
    if pixels == 0 || pixels > max_pixels {
        return None;
    }
    usize::try_from(pixels).ok()?.checked_mul(4)
}

impl Registry {
    pub fn register(&mut self, decoder: impl Decoder) {
        let decoder = Arc::new(decoder);
        let probe = decoder.clone();
        if let Some(formats) = self.run(&[], move |_| Some(probe.formats())) {
            for format in formats {
                if !self.supports(format) {
                    self.entries.push((format, decoder.clone()));
                }
            }
        }
    }

    pub fn supports(&self, format: ImageFormat) -> bool {
        self.entries.iter().any(|(kind, _)| *kind == format)
    }

    fn decoder(&self, format: ImageFormat) -> Option<Arc<dyn Decoder>> {
        let (_, decoder) = self.entries.iter().find(|(kind, _)| *kind == format)?;
        Some(decoder.clone())
    }

    pub fn intrinsic_size(&self, format: ImageFormat, bytes: &[u8]) -> Option<IntrinsicSize> {
        let decoder = self.decoder(format)?;
        let size = self.run(bytes, move |data| decoder.intrinsic_size(format, data))?;
        rgba_len(size, BuiltinDecoder::default().max_pixels)?;
        Some(size)
    }

    pub(super) fn decode(
        &self,
        format: ImageFormat,
        bytes: &[u8],
        wanted: IntrinsicSize,
        max_pixels: u64,
    ) -> Option<DecodedImage> {
        let decoder = self.decoder(format)?;
        let image = self.run(bytes, move |data| decoder.decode(format, data, wanted, max_pixels))?;
        let size = IntrinsicSize {
            width: image.width,
            height: image.height,
        };
        (image.pixels.len() == rgba_len(size, max_pixels)?).then_some(image)
    }

    fn run<T: Send + 'static>(
        &self,
        bytes: &[u8],
        work: impl FnOnce(&[u8]) -> Option<T> + Send + 'static,
    ) -> Option<T> {
        // Match the resource provider's per-file cap, including for direct callers.
        const MAX_INPUT: usize = 64 * 1024 * 1024;
        const MAX_WORKERS: usize = 4;
        if bytes.len() > MAX_INPUT {
            return None;
        }
        let start = Instant::now();
        // A timeout stops the wait, not the native call. Keep its slot occupied
        // until the thread actually exits, including on a Rust panic.
        struct Slot(Arc<AtomicUsize>);
        impl Drop for Slot {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }
        let busy = self.active.fetch_add(1, Ordering::Relaxed);
        let slot = Slot(self.active.clone());
        if busy >= MAX_WORKERS {
            return None;
        }
        let mut data = Vec::new();
        data.try_reserve_exact(bytes.len()).ok()?;
        data.extend_from_slice(bytes);
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .spawn(move || {
                // Unwinding drops the only sender. Disconnection, spawn failure
                // and a late reply are all refusals.
                let reply = work(&data);
                drop(slot);
                let _ = tx.send(reply);
            })
            .ok()?;
        let reply = rx.recv_timeout(self.timeout.checked_sub(start.elapsed())?).ok()??;
        (start.elapsed() <= self.timeout).then_some(reply)
    }
}

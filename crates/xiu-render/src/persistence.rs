//! Read the bounded native warm pack while the GPU initializes.
use crate::glyphs::GlyphSource;
use std::{io, thread};
use xiu_glyphs::{
    Glyph, GlyphCache, Strike,
    disk::{DiskStore, WarmPack},
};

type ReadResult = io::Result<(DiskStore, io::Result<WarmPack>)>;
pub(crate) struct Preload {
    reader: io::Result<thread::JoinHandle<ReadResult>>,
    strikes: Vec<Strike>,
}

impl Preload {
    pub(crate) fn snapshot(strike: Strike, base: Option<std::path::PathBuf>) -> Option<Self> {
        base.map(|dir| Self::read(strike, move || DiskStore::open(&dir)))
    }

    pub(crate) fn start(strike: Strike) -> Self {
        Self::read(strike, DiskStore::from_environment)
    }

    pub(crate) fn read(
        strike: Strike,
        open: impl FnOnce() -> io::Result<DiskStore> + Send + 'static,
    ) -> Self {
        Self {
            strikes: vec![strike],
            reader: thread::Builder::new()
                .name("Xiu glyph preload".into())
                .spawn(move || {
                    let store = open()?;
                    let warm = store.read_pack();
                    Ok((store, warm))
                }),
        }
    }

    // Wait for the actual surface size before choosing the page strikes. The
    // pack reader can overlap both device creation and the first layout.
    #[cfg(feature = "page")]
    pub(crate) fn with_page(
        mut self,
        page: Option<&mut crate::page::Page>,
        size: (u32, u32),
        scale: f64,
        format: wgpu::TextureFormat,
    ) -> Self {
        if let Some(page) = page {
            self.strikes
                .extend(page.preload_strikes(size, scale, format));
        }
        self
    }

    pub(crate) fn finish(
        self,
        device: &wgpu::Device,
        cache: &mut GlyphCache,
        source: &mut dyn GlyphSource,
    ) {
        if let Err(e) = self.install(device, cache, source) {
            log::warn!("glyph cache startup: {e}");
        }
    }

    fn install(
        self,
        device: &wgpu::Device,
        cache: &mut GlyphCache,
        source: &mut dyn GlyphSource,
    ) -> io::Result<()> {
        let (store, warm) = self
            .reader?
            .join()
            .map_err(|_| io::Error::other("preload worker panicked"))??;
        match warm {
            Ok(pack) => {
                let mut warm = pack.select(&self.strikes);
                warm.retain(|key| match &key.glyph {
                    // Only page strikes resolved by this document's rasterizer
                    // survived selection, including the file hash and face index.
                    Glyph::Font(_) => true,
                    Glyph::Terminal {
                        grapheme,
                        source: face,
                        ..
                    } => {
                        !grapheme.is_empty()
                            && source.kind(grapheme) == key.kind
                            && source.source(grapheme) == *face
                    }
                });
                match warm.upload(device, cache) {
                    Ok(r) => log::info!(
                        "glyph preload: {} uploaded, {} full, read {:?}, upload {:?}",
                        r.loaded,
                        r.full,
                        r.read_time,
                        r.upload_time
                    ),
                    Err(e) => log::warn!("glyph preload upload: {e:?}"),
                }
            }
            Err(e) => log::warn!("glyph preload read: {e}"),
        }
        cache.enable_persistence(store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_opens_disk_only_with_an_explicit_cache_root() {
        let strike = crate::glyphs::strike(&crate::glyphs::MissingBoxes::new(1.), 1.);
        assert!(Preload::snapshot(strike, None).is_none());
        let base = std::env::temp_dir().join(format!("xiu-snapshot-opt-in-{}", std::process::id()));
        let preload = Preload::snapshot(strike, Some(base.clone())).unwrap();
        let (store, warm) = preload.reader.unwrap().join().unwrap().unwrap();
        assert!(warm.is_ok());
        drop(store);
        assert!(base.join("xiu").is_dir());
        std::fs::remove_dir_all(base).unwrap();
    }
}

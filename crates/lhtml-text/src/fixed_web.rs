//! The fixed text system's web fonts: a document's loaded `@font-face` faces shaped, measured
//! and drawn from their real data (through the cosmic implementation, holding only those
//! faces), while every other family keeps the fixed squares. Their ids sit above
//! [`WEB_BASE`], so they never meet the fixed faces' small ids.

use crate::{FaceInfo, FontId, FontMetrics, FontQuery, GlyphImage, ShapeRequest, ShapedRun, WebFont};

/// The first id of a web face in the fixed system's face table.
pub(crate) const WEB_BASE: u32 = 1 << 30;

pub(crate) fn is_web(font: FontId) -> bool {
    font.0 >= WEB_BASE
}

#[cfg(feature = "cosmic")]
mod imp {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{CosmicTextSystem, Family, FontSynthesis, FontVariation, GlyphRasterizer, TextSystem, fingerprint};

    /// One font file's own text system: shaping names faces by family, so no other file's
    /// faces may share its database.
    type Inner = Arc<Mutex<CosmicTextSystem>>;

    #[derive(Clone, Default)]
    pub(crate) struct WebLayer {
        /// Shared by clones: their face tables only grow, so ids stay meaningful in each.
        files: Vec<Inner>,
        /// Each file's face table, with the ids moved above [`WEB_BASE`].
        infos: Vec<Vec<FaceInfo>>,
        loaded: HashMap<[u8; 32], Option<FontId>>,
        /// The document's faces, each with its file's first face.
        active: Vec<(WebFont, FontId)>,
        coverage: HashMap<(u32, char), bool>,
    }

    impl std::fmt::Debug for WebLayer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("WebLayer")
                .field("active", &self.active.len())
                .field("files", &self.files.len())
                .finish_non_exhaustive()
        }
    }

    /// Ids: the file's slot in the high bits, its own face id in the low 16.
    const SLOT: u32 = 1 << 16;

    fn split(font: FontId) -> (usize, FontId) {
        let id = font.0 - WEB_BASE;
        ((id / SLOT) as usize, FontId(id % SLOT))
    }

    fn join(slot: usize, font: FontId) -> Option<FontId> {
        (font.0 < SLOT).then(|| FontId(WEB_BASE + slot as u32 * SLOT + font.0))
    }

    impl WebLayer {
        fn with<R>(&mut self, slot: usize, f: impl FnOnce(&mut CosmicTextSystem) -> R) -> Option<R> {
            let inner = self.files.get(slot)?.clone();
            let mut inner = inner.lock().unwrap_or_else(|e| e.into_inner());
            let result = f(&mut inner);
            // copy the faces the call added
            let infos = &mut self.infos[slot];
            while let Some(info) = inner.face(FontId(infos.len() as u32)) {
                let mut info = info.clone();
                info.id = join(slot, info.id).unwrap_or(FontId(u32::MAX));
                infos.push(info);
            }
            Some(result)
        }

        /// Runs `f` on the file of an id of ours, with the file's own id; the result's ids are
        /// ours again.
        fn on(
            &mut self,
            font: FontId,
            f: impl FnOnce(&mut CosmicTextSystem, FontId) -> Option<FontId>,
        ) -> Option<FontId> {
            let (slot, inner) = split(font);
            self.with(slot, |system| f(system, inner))
                .flatten()
                .and_then(|id| join(slot, id))
        }

        pub(crate) fn set(&mut self, fonts: &[WebFont]) {
            if self.active.len() == fonts.len() && self.active.iter().zip(fonts).all(|((a, _), b)| a.same(b)) {
                return;
            }
            self.active.clear();
            for font in fonts {
                let key = fingerprint(&font.data);
                let base = match self.loaded.get(&key) {
                    Some(base) => *base,
                    None => {
                        let data = font.data.as_ref().clone();
                        let slot = self.files.len();
                        self.files.push(Arc::new(Mutex::new(CosmicTextSystem::with_fonts([]))));
                        self.infos.push(Vec::new());
                        let base = self
                            .with(slot, |inner| inner.add_font_data(data).first().copied())
                            .flatten()
                            .and_then(|id| join(slot, id));
                        self.loaded.insert(key, base);
                        base
                    }
                };
                if let Some(base) = base {
                    self.active.push((font.clone(), base));
                }
            }
        }

        pub(crate) fn is_active(&self) -> bool {
            !self.active.is_empty()
        }

        /// Whether the document loaded a face for this CSS family.
        pub(crate) fn has_family(&self, name: &str) -> bool {
            self.active.iter().any(|(f, _)| f.family.eq_ignore_ascii_case(name))
        }

        fn instance_for(&mut self, font: &WebFont, base: FontId, query: &FontQuery) -> Option<FontId> {
            // the descriptors stand for the face: synthesize only past what they claim
            let synthesis = FontSynthesis::for_request(query.weight, query.style, font.weight.1, font.style);
            self.on(base, |inner, id| inner.web_instance(id, query, synthesis))
        }

        /// The document's face for a CSS family name nearest the query, among those whose
        /// range takes in a space.
        pub(crate) fn family_match(&mut self, name: &str, query: &FontQuery) -> Option<FontId> {
            let best = self
                .active
                .iter()
                // the first available font is one whose unicode-range takes in U+0020
                // (CSS Fonts 4 §5.2): what a line's metrics and `ex` come from
                .filter(|(f, _)| f.family.eq_ignore_ascii_case(name) && f.in_range(' '))
                .min_by_key(|(f, _)| f.distance(query))
                .cloned()?;
            self.instance_for(&best.0, best.1, query)
        }

        fn covers(&mut self, base: FontId, c: char) -> bool {
            if let Some(&known) = self.coverage.get(&(base.0, c)) {
                return known;
            }
            let (slot, id) = split(base);
            let found = self.with(slot, |inner| inner.has_glyph(id, c)).unwrap_or(false);
            self.coverage.insert((base.0, c), found);
            found
        }

        /// The nearest face of a CSS family whose `unicode-range` and character map both take
        /// in `c`.
        pub(crate) fn char_font(&mut self, name: &str, query: &FontQuery, c: char) -> Option<FontId> {
            let mut candidates: Vec<(WebFont, FontId)> = self
                .active
                .iter()
                .filter(|(f, _)| f.family.eq_ignore_ascii_case(name) && f.in_range(c))
                .cloned()
                .collect();
            candidates.sort_by_key(|(f, _)| f.distance(query));
            for (font, base) in candidates {
                if self.covers(base, c) {
                    return self.instance_for(&font, base, query);
                }
            }
            None
        }

        /// Shapes text all drawn from one web face.
        pub(crate) fn shape(&mut self, font: FontId, request: &ShapeRequest<'_>) -> ShapedRun {
            let Some(info) = self.face(font).cloned() else {
                return ShapedRun::default();
            };
            let query = FontQuery {
                families: vec![Family::Named(info.family.clone())],
                ..request.font.clone()
            };
            let (slot, _) = split(font);
            let Some(mut run) = self.with(slot, |inner| {
                inner.shape(&ShapeRequest {
                    font: &query,
                    ..*request
                })
            }) else {
                return ShapedRun::default();
            };
            for glyph in &mut run.glyphs {
                glyph.font = join(slot, glyph.font).unwrap_or(font);
            }
            run
        }

        /// A loaded file's face without coordinates or synthesis, as a display list's font table
        /// names it before it asks for an instance. The document itself may use only instances.
        pub(crate) fn by_fingerprint(&mut self, fingerprint: &[u8; 32], face_index: u32) -> Option<FontId> {
            let face = self
                .infos
                .iter()
                .flatten()
                .find(|info| info.fingerprint == *fingerprint && info.face_index == face_index)?
                .id;
            self.instance(face, &[], FontSynthesis::default())
        }

        pub(crate) fn face(&self, font: FontId) -> Option<&FaceInfo> {
            let (slot, id) = split(font);
            self.infos.get(slot)?.get(id.0 as usize)
        }

        pub(crate) fn metrics(&mut self, font: FontId) -> Option<FontMetrics> {
            let (slot, id) = split(font);
            self.with(slot, |inner| inner.metrics(id)).flatten()
        }

        pub(crate) fn ink_extent(&mut self, font: FontId, glyph: u32) -> Option<(f32, f32)> {
            let (slot, id) = split(font);
            self.with(slot, |inner| inner.ink_extent(id, glyph)).flatten()
        }

        pub(crate) fn instance(
            &mut self,
            font: FontId,
            variations: &[FontVariation],
            synthesis: FontSynthesis,
        ) -> Option<FontId> {
            self.on(font, |inner, id| inner.instance(id, variations, synthesis))
        }

        pub(crate) fn rasterize(
            &mut self,
            font: FontId,
            glyph: u32,
            size: f32,
            subpixel: (f32, f32),
        ) -> Option<GlyphImage> {
            let (slot, id) = split(font);
            self.with(slot, |inner| inner.rasterize(id, glyph, size, subpixel))
                .flatten()
        }
    }
}

#[cfg(not(feature = "cosmic"))]
mod imp {
    use super::*;
    use crate::{FontSynthesis, FontVariation};

    /// Without the cosmic implementation there is nothing to read font data with: web fonts
    /// keep the fixed squares.
    #[derive(Clone, Debug, Default)]
    pub(crate) struct WebLayer;

    impl WebLayer {
        pub(crate) fn set(&mut self, _: &[WebFont]) {}
        pub(crate) fn is_active(&self) -> bool {
            false
        }
        pub(crate) fn has_family(&self, _: &str) -> bool {
            false
        }
        pub(crate) fn family_match(&mut self, _: &str, _: &FontQuery) -> Option<FontId> {
            None
        }
        pub(crate) fn char_font(&mut self, _: &str, _: &FontQuery, _: char) -> Option<FontId> {
            None
        }
        pub(crate) fn shape(&mut self, _: FontId, _: &ShapeRequest<'_>) -> ShapedRun {
            ShapedRun::default()
        }
        pub(crate) fn by_fingerprint(&mut self, _: &[u8; 32], _: u32) -> Option<FontId> {
            None
        }
        pub(crate) fn face(&self, _: FontId) -> Option<&FaceInfo> {
            None
        }
        pub(crate) fn metrics(&mut self, _: FontId) -> Option<FontMetrics> {
            None
        }
        pub(crate) fn ink_extent(&mut self, _: FontId, _: u32) -> Option<(f32, f32)> {
            None
        }
        pub(crate) fn instance(&mut self, _: FontId, _: &[FontVariation], _: FontSynthesis) -> Option<FontId> {
            None
        }
        pub(crate) fn rasterize(&mut self, _: FontId, _: u32, _: f32, _: (f32, f32)) -> Option<GlyphImage> {
            None
        }
    }
}

pub(crate) use imp::WebLayer;

//! OpenType COLR v0 layers and CPAL v0/v1. Keep the indexed representation:
//! both base glyphs and palettes may share overlapping ranges.
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct ColorFont {
    pub family: Option<Arc<str>>,
    tables: Arc<Tables>,
}

#[derive(Debug, PartialEq)]
struct Tables {
    bases: Vec<(u16, u16, u16)>,
    layers: Vec<(u16, u16)>,
    outlines: Vec<u16>,
    starts: Vec<u16>,
    entries: u16,
    colors: Vec<[u8; 4]>,
    light: usize,
    dark: usize,
}

impl ColorFont {
    #[cfg(feature = "cosmic")]
    pub(crate) fn read(data: &[u8], index: u32) -> Option<Self> {
        use cosmic_text::skrifa::{FontRef, raw::TableProvider};
        let face = FontRef::from_index(data, index).ok()?;
        let colr = face.colr().ok()?;
        if colr.version() != 0 {
            return None;
        }
        let cpal = face.cpal().ok()?;
        let layers: Vec<_> = colr
            .layer_records()?
            .ok()?
            .iter()
            .map(|r| (r.glyph_id().to_u16(), r.palette_index()))
            .collect();
        let mut outlines: Vec<_> = layers.iter().map(|r| r.0).collect();
        outlines.sort_unstable();
        outlines.dedup();
        // CSS Fonts 4, font-palette: first palette marked usable on
        // that background, or palette zero if there is no such entry.
        let first = |flag: u32| {
            cpal.palette_types_array()
                .and_then(Result::ok)
                .and_then(|types| types.iter().position(|t| t.get().bits() & flag != 0))
                .unwrap_or(0)
        };
        let tables = Tables {
            bases: colr
                .base_glyph_records()?
                .ok()?
                .iter()
                .map(|r| (r.glyph_id().to_u16(), r.first_layer_index(), r.num_layers()))
                .collect(),
            layers,
            outlines,
            starts: cpal.color_record_indices().iter().map(|n| n.get()).collect(),
            entries: cpal.num_palette_entries(),
            colors: cpal
                .color_records_array()?
                .ok()?
                .iter()
                .map(|c| [c.red(), c.green(), c.blue(), c.alpha()])
                .collect(),
            light: first(1),
            dark: first(2),
        };
        Some(Self {
            family: None,
            tables: Arc::new(tables),
        })
    }

    #[cfg(feature = "cosmic")]
    pub(crate) fn is_layer(&self, glyph: u16) -> bool {
        self.tables.outlines.binary_search(&glyph).is_ok()
    }

    /// Outline glyph and palette entry pairs, in paint order. 0xffff
    /// denotes the foreground color, which is known only at paint time.
    pub fn layers(&self, glyph: u32) -> Option<&[(u16, u16)]> {
        let t = &self.tables;
        let i = t
            .bases
            .binary_search_by_key(&u16::try_from(glyph).ok()?, |r| r.0)
            .ok()?;
        let (_, start, len) = t.bases[i];
        let start = usize::from(start);
        t.layers.get(start..start + usize::from(len)).filter(|l| !l.is_empty())
    }

    pub fn background_palette(&self, dark: bool) -> usize {
        if dark { self.tables.dark } else { self.tables.light }
    }

    pub fn palette(&self, index: usize) -> &[[u8; 4]] {
        let t = &self.tables;
        let colors = |i| {
            let start = usize::from(*t.starts.get(i)?);
            t.colors.get(start..start + usize::from(t.entries))
        };
        colors(index).or_else(|| colors(0)).unwrap_or_default()
    }
}

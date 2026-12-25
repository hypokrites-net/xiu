use super::*;
pub(super) fn key(id: u32) -> GlyphKey {
    GlyphKey {
        strike: Strike {
            raster_version: RasterVersion::Page(crate::PAGE_RASTER_VERSION),
            face_hash: face_hash(b"fixture face"),
            face_index: 0,
            pixel_size_bits: 16f32.to_bits(),
            scale_bits: 1f64.to_bits(),
        },
        glyph: Glyph::Font(id),
        subpixel_x: 0,
        subpixel_y: 0,
        variations: Box::default(),
        synthetic_bold: false,
        oblique_degrees_bits: 0,
        kind: Kind::Mask,
    }
}

#[test]
fn sha256_and_every_raster_input_distinguish_keys() {
    let hash: String = face_hash(b"abc")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        hash,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let page = key(0x1_0000);
    assert_eq!(page, key(0x1_0000));
    let terminal = GlyphKey {
        strike: Strike {
            raster_version: RasterVersion::Terminal(1),
            ..page.strike
        },
        glyph: Glyph::Terminal {
            source: [0; 32],
            grapheme: "a".into(),
            cell: [8, 16],
        },
        ..page.clone()
    };
    let mut unique = std::collections::HashSet::new();
    for k in [
        page.clone(),
        key(0),
        terminal.clone(),
        GlyphKey {
            glyph: Glyph::Terminal {
                source: [0; 32],
                grapheme: "a".into(),
                cell: [9, 16],
            },
            ..terminal.clone()
        },
        GlyphKey {
            glyph: Glyph::Terminal {
                source: [0; 32],
                grapheme: "a\u{301}".into(),
                cell: [8, 16],
            },
            ..terminal
        },
        GlyphKey {
            variations: vec![1024].into(),
            ..page.clone()
        },
        GlyphKey {
            synthetic_bold: true,
            ..page.clone()
        },
        GlyphKey {
            oblique_degrees_bits: 12f32.to_bits(),
            ..page.clone()
        },
        GlyphKey {
            subpixel_x: 1,
            ..page.clone()
        },
        GlyphKey {
            subpixel_y: 1,
            ..page.clone()
        },
        GlyphKey {
            kind: Kind::Colour,
            ..page.clone()
        },
        GlyphKey {
            strike: Strike {
                face_index: 1,
                ..page.strike
            },
            ..page.clone()
        },
        GlyphKey {
            strike: Strike {
                face_hash: face_hash(b"changed"),
                ..page.strike
            },
            ..page.clone()
        },
        GlyphKey {
            strike: Strike {
                scale_bits: 1.5f64.to_bits(),
                ..page.strike
            },
            ..page.clone()
        },
        GlyphKey {
            strike: Strike {
                pixel_size_bits: 17f32.to_bits(),
                ..page.strike
            },
            ..page.clone()
        },
    ] {
        assert!(k.valid() && unique.insert(k));
    }
}

#[test]
fn reject_inconsistent_bitmaps_and_unbounded_metadata() {
    let mut k = key(1);
    let b = Bitmap {
        width: 3,
        height: 2,
        left: 0,
        top: 1,
        pixels: vec![0; 6].into(),
    };
    assert!(b.valid(&k));
    k.kind = Kind::Colour;
    assert!(!b.valid(&k));
    k.kind = Kind::Mask;
    k.strike.raster_version = RasterVersion::Terminal(1);
    k.glyph = Glyph::Terminal {
        source: [0; 32],
        grapheme: "a".into(),
        cell: [2, 3],
    };
    assert!(!b.valid(&k));
    k.variations = vec![1; 65].into();
    assert!(!k.valid());
    k.variations = Box::default();
    k.glyph = Glyph::Terminal {
        source: [0; 32],
        grapheme: "a".repeat(257).into(),
        cell: [2, 3],
    };
    assert!(!k.valid());
}

pub(super) fn record(id: u32, count: u32, w: u16, h: u16) -> std::sync::Arc<crate::atlas::Record> {
    std::sync::Arc::new(crate::atlas::Record {
        key: key(id).into(),
        pending: count.into(),
        bitmap: Bitmap {
            width: w,
            height: h,
            left: -1,
            top: 3,
            pixels: vec![id as u8; usize::from(w) * usize::from(h)].into(),
        },
    })
}

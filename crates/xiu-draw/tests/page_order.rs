#![cfg(feature = "display-list")]

use lhtml_display_list::{
    Color, DisplayItem, DisplayList, Fingerprint, FontDescriptor, FontIndex, FontSource, Glyph,
    Point, Rect, Size, TextRun,
};
use xiu_draw::{Drawer, PageGlyph, PageRasterizer, headless_device};
use xiu_glyphs::{Bitmap, GlyphCache, GlyphKey, Kind};

struct TwoColours(usize);

impl PageRasterizer for TwoColours {
    fn rasterize(&mut self, face: &FontDescriptor, key: &GlyphKey) -> PageGlyph {
        assert_eq!(key.strike.face_hash, face.fingerprint.0);
        assert_eq!(key.strike.face_index, 2);
        assert_eq!(key.strike.pixel_size_bits, 12f32.to_bits());
        assert_eq!(key.strike.scale_bits, 1f64.to_bits());
        assert_eq!(key.subpixel_x, 2);
        assert_eq!(key.subpixel_y, 0);
        self.0 += 1;
        let (width, rgba) = match key.glyph {
            xiu_glyphs::Glyph::Font(1) => (512, [255, 0, 0, 255]),
            xiu_glyphs::Glyph::Font(2) => (512, [0, 255, 0, 255]),
            xiu_glyphs::Glyph::Font(3) => (513, [0, 0, 255, 255]),
            _ => panic!("unexpected glyph"),
        };
        // A single bitmap fills the page region. The second pinned glyph must grow page 1.
        PageGlyph::Bitmap(
            Kind::Colour,
            Bitmap {
                width,
                height: 256,
                left: 0,
                top: 0,
                pixels: rgba.repeat(usize::from(width) * 256).into(),
            },
        )
    }
}

fn page_order_list() -> DisplayList {
    let mut list = DisplayList::new(Size {
        width: 20.,
        height: 12.,
    });
    list.fonts.push(FontDescriptor {
        family: "Page order".into(),
        postscript_name: "PageOrder".into(),
        weight: 400,
        style: Default::default(),
        stretch: 100.,
        face_index: 2,
        fingerprint: Fingerprint::of(b"page order fixture"),
        source: FontSource::Data,
        variations: Vec::new(),
        synthesis: Default::default(),
    });
    list.items.push(DisplayItem::Text(TextRun {
        font: FontIndex(0),
        size: 12.,
        // Colour atlas samples ignore even the run's alpha.
        color: Color::TRANSPARENT,
        origin: Point { x: 0.625, y: 0.51 },
        glyphs: [(1, 0.), (2, 4.), (1, 8.)]
            .map(|(id, x)| Glyph { id, x, y: 0. })
            .into(),
        text: "aba".into(),
        clusters: vec![0, 1, 2],
    }));
    list
}

#[test]
fn overlapping_page_glyphs_preserve_display_order_and_reuse_colour_hits() {
    let Some(gpu) = headless_device() else { return };
    let list = page_order_list();
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let mut colours = TwoColours(0);
    for misses in [2, 0] {
        let (image, report) = drawer
            .render_offscreen(&list, 1., &mut cache, &mut colours, &mut ())
            .unwrap();
        for (i, &pixel) in image.pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % 20, i / 20);
            let expected = if y == 0 {
                [255; 4]
            } else if (4..8).contains(&x) {
                [0, 255, 0, 255]
            } else {
                [255, 0, 0, 255]
            };
            assert_eq!(pixel, expected, "page order at ({x},{y})");
        }
        assert_eq!(colours.0, 2);
        assert_eq!(report.atlas_misses, misses);
        assert_eq!(report.batches, 3);
        assert_eq!(report.skipped, Default::default());
    }
}

#[test]
fn oversized_physical_strikes_skip_the_rasterizer() {
    struct Calls(usize);
    impl PageRasterizer for Calls {
        fn rasterize(&mut self, _: &FontDescriptor, _: &GlyphKey) -> PageGlyph {
            self.0 += 1;
            PageGlyph::Empty
        }
    }

    let Some(gpu) = headless_device() else { return };
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    for (size, scale, expected_calls) in [
        (128., 2., 3),
        (128.125, 2., 0),
        (lhtml_display_list::MAX_TEXT_SIZE, 1., 0),
    ] {
        let mut list = page_order_list();
        let DisplayItem::Text(run) = &mut list.items[0] else {
            unreachable!()
        };
        run.size = size;
        let mut calls = Calls(0);
        let (_, report) = drawer
            .render_offscreen(&list, scale, &mut cache, &mut calls, &mut ())
            .unwrap();
        assert_eq!(calls.0, expected_calls, "size={size} scale={scale}");
        assert_eq!(report.skipped.glyph_too_large, 3 - expected_calls);
    }
}

#[test]
fn page_atlas_full_and_oversized_bitmap_have_distinct_reports() {
    let Some(gpu) = headless_device() else { return };
    let mut list = page_order_list();
    let DisplayItem::Text(run) = &mut list.items[0] else {
        unreachable!()
    };
    run.glyphs.push(Glyph {
        id: 3,
        x: 0.,
        y: 0.,
    });
    run.clusters.push(3);
    run.text.push('c');
    let mut cache =
        GlyphCache::new(&gpu.device, &gpu.queue, xiu_glyphs::DEFAULT_GPU_BYTES).unwrap();
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let (image, report) = drawer
        .render_offscreen(&list, 1., &mut cache, &mut TwoColours(0), &mut ())
        .unwrap();
    assert_eq!(report.skipped.atlas_full, 1);
    assert_eq!(report.skipped.glyph_too_large, 1);
    assert_eq!(report.atlas_misses, 3);
    assert_eq!(&image.pixels[(20 + 6) * 4..(20 + 7) * 4], &[255, 0, 0, 255]);
}

#[test]
fn page_glyph_mask_follows_the_cropped_layers_origin() {
    let Some(gpu) = headless_device() else { return };
    let mut list = page_order_list();
    let Some(DisplayItem::Text(mut run)) = list.items.pop() else {
        unreachable!()
    };
    run.glyphs.truncate(1);
    run.clusters.truncate(1);
    list.items = vec![
        DisplayItem::PushClip {
            rect: Rect::new(4.5, 2., 9., 8.),
            radii: None,
        },
        DisplayItem::PushStackingContext {
            z_index: 0,
            opacity: 0.5,
        },
        DisplayItem::Text(run),
        DisplayItem::PopStackingContext,
        DisplayItem::PopClip,
    ];
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let (image, report) = drawer
        .render_offscreen(&list, 1., &mut cache, &mut TwoColours(0), &mut ())
        .unwrap();
    assert_eq!(report.layers, 1);
    assert_eq!(report.skipped, Default::default());
    for (x, expected) in [
        (3, 255u8),
        (4, 191),
        (5, 127),
        (12, 127),
        (13, 191),
        (14, 255),
    ] {
        let i = (5 * 20 + x) * 4;
        let rgba = &image.pixels[i..i + 4];
        assert_eq!([rgba[0], rgba[2], rgba[3]], [255, rgba[1], 255]);
        assert!(rgba[1].abs_diff(expected) <= 1, "clip at x={x}: {rgba:?}");
    }
}

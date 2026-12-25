#![cfg(feature = "display-list")]

use lhtml_display_list::{
    Color, DisplayItem as Item, DisplayList, FontDescriptor, FontIndex, FontSource, Glyph, Point,
    Size, TextRun,
};
use xiu_draw::{
    Bitmap, Drawer, GlyphCache, GlyphKey, Kind, PageGlyph, PageRasterizer, headless_device,
};

fn scene(matrix: [f32; 6]) -> DisplayList {
    let mut list = DisplayList::new(Size {
        width: 32.,
        height: 32.,
    });
    list.fonts = DisplayList::from_bytes(include_bytes!("fixtures/hello.lhdl"))
        .unwrap()
        .fonts;
    list.items = vec![
        Item::PushTransform { matrix },
        Item::Text(TextRun {
            font: FontIndex(0),
            size: 10.,
            color: Color::BLACK,
            origin: Point { x: 4., y: 2. },
            glyphs: vec![Glyph {
                id: u32::from('A'),
                x: 2.,
                y: 1.,
            }],
            text: "A".into(),
            clusters: vec![0],
        }),
        Item::PopTransform,
    ];
    list
}

#[test]
fn quarter_turn_rotates_fixed_ink_about_the_glyph_baseline() {
    let Some(gpu) = headless_device() else { return };
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    // (6,3) maps to (16,16). The 8 px ascent points right after a quarter turn.
    let list = scene([0., 1., -1., 0., 19., 10.]);
    let (image, report) = drawer
        .render_offscreen(&list, 1., &mut cache, &mut (), &mut ())
        .unwrap();
    assert_eq!(report.skipped, Default::default());
    for (i, &pixel) in image.pixels.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i % 32, i / 32);
        let expected = if (14..24).contains(&x) && (16..26).contains(&y) {
            [0, 0, 0, 255]
        } else {
            [255; 4]
        };
        assert_eq!(pixel, expected, "quarter turn at ({x},{y})");
    }
}

#[test]
fn scaled_rotation_preserves_colour_texels_in_a_cropped_layer() {
    struct Stripes;
    impl PageRasterizer for Stripes {
        fn rasterize(&mut self, _: &FontDescriptor, key: &GlyphKey) -> PageGlyph {
            assert_eq!(f32::from_bits(key.strike.pixel_size_bits), 20.);
            PageGlyph::Bitmap(
                Kind::Colour,
                Bitmap {
                    width: 3,
                    height: 2,
                    left: -1,
                    top: 2,
                    pixels: [255, 0, 0, 255]
                        .repeat(3)
                        .into_iter()
                        .chain([0, 0, 255, 255].repeat(3))
                        .collect(),
                },
            )
        }
    }
    let Some(gpu) = headless_device() else { return };
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let mut list = scene([0., 2., -2., 0., 22., 4.]);
    list.fonts[0].source = FontSource::Local;
    list.items.insert(
        0,
        Item::PushStackingContext {
            z_index: 0,
            opacity: 0.5,
        },
    );
    list.items.push(Item::PopStackingContext);
    let (image, report) = drawer
        .render_offscreen(&list, 1., &mut cache, &mut Stripes, &mut ())
        .unwrap();
    assert_eq!(report.skipped, Default::default());
    assert_eq!(report.layers, 1);
    // The rasterizer has already applied the 2x scale. The two rows become
    // columns, from right to left, around the transformed baseline (16,16).
    for (i, &pixel) in image.pixels.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i % 32, i / 32);
        let expected = match (x, y) {
            (16, 15..=17) => [127, 127, 255, 255],
            (17, 15..=17) => [255, 127, 127, 255],
            _ => [255; 4],
        };
        assert!(
            pixel
                .into_iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 1),
            "colour at ({x},{y}): {pixel:?}, expected {expected:?}"
        );
    }
}

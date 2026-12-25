#![cfg(feature = "display-list")]

mod support;
use lhtml_display_list::{
    BorderStyle, Color, DisplayItem as Item, DisplayList, FillRule, FontIndex, Glyph,
    ImageDescriptor, ImageIndex, ImageRendering, Point, Radii, Rect, Sides, Size, TextRun,
    polygon_coverage,
};
use support::{fixture, fixtures, golden, read_png};
use xiu_draw::{
    DrawError, DrawReport, Drawer, ImageSource, Rgba8Image, Skipped, Target, headless_device,
};
use xiu_glyphs::GlyphCache;

const WHITE: [u8; 4] = [255, 255, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

fn size(width: f32, height: f32) -> Size {
    Size { width, height }
}
fn list(width: f32, height: f32, items: Vec<Item>) -> DisplayList {
    let mut list = DisplayList::new(size(width, height));
    list.items = items;
    list
}
fn rect(x: f32, y: f32, w: f32, h: f32, color: Color) -> Item {
    Item::Rect {
        rect: Rect::new(x, y, w, h),
        color,
        radii: None,
    }
}
fn layer(opacity: f32) -> Item {
    Item::PushStackingContext {
        z_index: 0,
        opacity,
    }
}

fn pixel(img: &Rgba8Image, x: u32, y: u32) -> [u8; 4] {
    assert!(x < img.width && y < img.height);
    let i = ((y * img.width + x) * 4) as usize;
    img.pixels[i..i + 4].try_into().unwrap()
}
fn probe(img: &Rgba8Image, x: u32, y: u32, expected: [u8; 4], tolerance: u8) {
    let got = pixel(img, x, y);
    if got
        .iter()
        .zip(expected)
        .any(|(a, b)| a.abs_diff(b) > tolerance)
    {
        support::probe_failure(img, x, y, expected);
        panic!("pixel ({x},{y}) was {got:?}, expected {expected:?} within {tolerance}");
    }
}

fn scene(
    name: &str,
    list: DisplayList,
    source: &mut dyn ImageSource,
    probes: impl FnOnce(&Rgba8Image, &DrawReport),
) {
    let Some(gpu) = headless_device() else { return };
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let (im, report) = drawer
        .render_offscreen(&list, 1., &mut cache, &mut (), source)
        .unwrap();
    assert_eq!(report.skipped, Skipped::default(), "{name} skips");
    assert!(report.draws > 0);
    probes(&im, &report);
    golden(&gpu, name, &list, &im, matches!(name, "hello" | "table"));
}

#[test]
fn half_pixel_rects_use_top_left_coverage() {
    let l = list(
        4.,
        4.,
        vec![
            rect(0.25, 0., 0.5, 2., Color::BLACK),
            rect(0.5, 2., 0.5, 2., Color::BLACK),
        ],
    );
    scene("half-pixel", l, &mut (), |im, _| {
        for y in 0..4 {
            probe(im, 0, y, BLACK, 0);
            probe(im, 1, y, WHITE, 0);
        }
    });
}

#[test]
fn rounded_rect_scales_unequal_ellipses_and_antialiases() {
    let r = Radii {
        top_left: size(12., 8.),
        top_right: size(12., 8.),
        bottom_left: size(2., 8.),
        bottom_right: size(8., 12.),
    };
    let l = list(
        12.,
        12.,
        vec![Item::Rect {
            rect: Rect::new(0., 0., 12., 12.),
            radii: Some(r),
            color: Color::BLACK,
        }],
    );
    scene("rounded-rect", l, &mut (), |im, _| {
        probe(im, 0, 0, WHITE, 0);
        // Inside the scaled 6 x 4 ellipse, outside the original 12 x 8 ellipse.
        probe(im, 2, 1, BLACK, 0);
        probe(im, 5, 2, BLACK, 0);
        probe(im, 1, 9, BLACK, 0);
        let edge = pixel(im, 3, 0);
        if edge[0] == 0 || edge[0] == 255 {
            support::probe_failure(im, 3, 0, [128, 128, 128, 255]);
        }
        assert!(
            edge[0] > 0 && edge[0] < 255 && edge[0] == edge[1] && edge[0] == edge[2],
            "elliptical edge at (3,0) was {edge:?}"
        );
    });
}

// The offscreen tests exercise the real pair of passes. Check their ordering at the
// surface entry point as well, without opening a window in a test.
#[test]
fn window_frame_draws_the_page_after_the_terminal_and_before_presenting() {
    let src = include_str!("../../xiu-render/src/lib.rs");
    let draw = src
        .split_once("    fn draw(")
        .unwrap()
        .1
        .split_once("\n    }")
        .unwrap()
        .0;
    assert_eq!(draw.matches("begin_frame(").count(), 1);
    let mut rest = draw;
    for call in [
        "self.glyph_cache.begin_frame(",
        "self.painter.paint(",
        "page.draw(",
        "self.queue.present(",
    ] {
        rest = rest.split_once(call).expect(call).1;
    }
}

#[test]
fn unequal_mitred_sides_cover_their_shared_diagonal_once() {
    let half = Color::rgba(0, 0, 0, 128);
    let blue = Color::rgba(0, 0, 255, 255);
    let r = Radii {
        top_left: size(8., 8.),
        ..Radii::default()
    };
    let l = list(
        18.,
        16.,
        vec![Item::Border {
            rect: Rect::new(1., 1., 16., 14.),
            widths: Sides {
                top: 3.,
                right: 4.,
                bottom: 2.,
                left: 3.,
            },
            styles: Sides::all(BorderStyle::Solid),
            colors: Sides {
                top: half,
                right: blue,
                bottom: Color::BLACK,
                left: half,
            },
            radii: Some(r),
        }],
    );
    scene("mitred-border", l, &mut (), |im, _| {
        for p in 1..4 {
            probe(im, p, p, [127, 127, 127, 255], 1);
        }
        probe(im, 8, 13, BLACK, 0);
        probe(im, 13, 8, [0, 0, 255, 255], 0);
        probe(im, 12, 8, WHITE, 0);
        probe(im, 0, 1, WHITE, 0);
    });
}

#[test]
fn oversized_border_sides_cover_the_box_exactly_once() {
    let Some(gpu) = headless_device() else { return };
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let black = Sides::all(Color::rgba(0, 0, 0, 128));
    let mut mixed = black;
    mixed.top = Color::rgba(255, 0, 0, 128);
    for (widths, colors) in [
        (Sides::all(8.), black),
        (Sides::all(8.), mixed),
        (Sides::all(14.), mixed),
    ] {
        let l = list(
            12.,
            12.,
            vec![Item::Border {
                rect: Rect::new(1., 1., 10., 10.),
                widths,
                styles: Sides::all(BorderStyle::Solid),
                colors,
                radii: None,
            }],
        );
        let (im, _) = drawer
            .render_offscreen(&l, 1., &mut cache, &mut (), &mut ())
            .unwrap();
        // Both colours have zero green. A second blend would drop 127 to 63.
        for y in 0..12 {
            for x in 0..12 {
                if (1..11).contains(&x) && (1..11).contains(&y) {
                    let green = pixel(&im, x, y)[1];
                    assert!(green.abs_diff(127) <= 1, "green at ({x},{y}) was {green}");
                } else {
                    probe(&im, x, y, WHITE, 0);
                }
            }
        }
    }
}

#[test]
fn equal_colour_rounded_ring_uses_each_side_width() {
    let mut styles = Sides::all(BorderStyle::Solid);
    styles.right = BorderStyle::Dashed;
    let radii = Radii {
        top_left: size(6., 6.),
        top_right: size(6., 4.),
        bottom_right: size(5., 6.),
        bottom_left: size(5., 4.),
    };
    let l = list(
        20.,
        18.,
        vec![Item::Border {
            rect: Rect::new(1., 1., 18., 16.),
            widths: Sides {
                top: 2.,
                right: 4.,
                bottom: 3.,
                left: 2.,
            },
            styles,
            colors: Sides::all(Color::BLACK),
            radii: Some(radii),
        }],
    );
    scene("rounded-border", l, &mut (), |im, _| {
        probe(im, 1, 1, WHITE, 0);
        probe(im, 9, 1, BLACK, 0);
        probe(im, 15, 8, BLACK, 0);
        probe(im, 14, 8, WHITE, 0);
        probe(im, 9, 14, BLACK, 0);
        probe(im, 9, 13, WHITE, 0);
    });
}

#[test]
fn clips_intersect_and_stay_in_the_space_where_pushed() {
    let rad = Radii {
        top_left: size(4., 4.),
        bottom_right: size(4., 4.),
        ..Radii::default()
    };
    let l = list(
        16.,
        16.,
        vec![
            Item::PushClip {
                rect: Rect::new(2., 3.5, 8., 12.),
                radii: None,
            },
            Item::PushTransform {
                matrix: [0., 1., -1., 0., 12., 2.],
            },
            Item::PushClip {
                rect: Rect::new(0., 0., 10., 8.),
                radii: Some(rad),
            },
            Item::PushTransform {
                matrix: [1., 0., 0., 1., 6., 0.],
            },
            rect(-10., -10., 32., 32., Color::BLACK),
            Item::PopTransform,
            Item::PopClip,
            Item::PopTransform,
            Item::PopClip,
        ],
    );
    scene("nested-clips", l, &mut (), |im, _| {
        probe(im, 5, 5, BLACK, 0);
        probe(im, 10, 6, WHITE, 0);
        probe(im, 3, 6, WHITE, 0);
        probe(im, 5, 3, [127, 127, 127, 255], 1);
        probe(im, 5, 2, WHITE, 0);
        probe(im, 4, 11, WHITE, 0);
    });
}

#[test]
fn nested_opacity_composites_inside_parent_in_srgb_space() {
    let l = list(
        12.,
        10.,
        vec![
            layer(0.5),
            rect(2., 2., 8., 6., Color::BLACK),
            layer(0.5),
            rect(4., 4., 4., 3., Color::WHITE),
            Item::PopStackingContext,
            Item::PopStackingContext,
        ],
    );
    scene("nested-opacity", l, &mut (), |im, report| {
        assert_eq!(report.layers, 2);
        probe(im, 1, 5, WHITE, 0);
        probe(im, 2, 3, [127, 127, 127, 255], 1);
        probe(im, 5, 5, [191, 191, 191, 255], 1);
    });
}

fn polygon(points: &[(f32, f32)], rule: FillRule) -> Item {
    Item::PushPolygonClip {
        points: points.iter().map(|&(x, y)| Point { x, y }).collect(),
        rule,
        frame: None,
    }
}

/// A star in one line: its middle is in it by one rule and not by the other.
const STAR: [(f32, f32); 5] = [(20., 1.), (32., 37.), (1., 14.5), (39., 14.5), (8., 37.)];

#[test]
fn a_polygon_covers_a_group_as_the_display_list_says() {
    let Some(gpu) = headless_device() else { return };
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    // Turned by a quarter and moved, at a scale that is no whole number.
    let (matrix, scale) = ([0., 1., -1., 0., 43., 2.5], 1.5);
    for rule in [FillRule::NonZero, FillRule::EvenOdd] {
        let items = vec![
            Item::PushTransform { matrix },
            polygon(&STAR, rule),
            // The seam of two halves must not be seen, nor an edge twice as dark.
            rect(-9., -9., 29., 99., Color::BLACK),
            rect(20., -9., 99., 99., Color::BLACK),
            rect(-9., -9., 199., 199., Color::BLACK),
            Item::PopPolygonClip,
            Item::PopTransform,
        ];
        let (im, report) = drawer
            .render_offscreen(&list(44., 44., items), scale, &mut cache, &mut (), &mut ())
            .unwrap();
        assert_eq!((im.width, im.height, report.layers), (66, 66, 1));
        let place = |(x, y): (f32, f32)| [(43. - y) * scale, (x + 2.5) * scale].map(f64::from);
        let covered = polygon_coverage(&STAR.map(place), rule, 66, 66);
        assert!(covered.contains(&0) && covered.contains(&255));
        for (i, covered) in covered.iter().enumerate() {
            let left = 255 - covered;
            let (x, y) = (i as u32 % 66, i as u32 / 66);
            probe(&im, x, y, [left, left, left, 255], 1);
        }
        let middle = if rule == FillRule::NonZero {
            BLACK
        } else {
            WHITE
        };
        probe(&im, 33, 33, middle, 0);
    }
}

#[test]
fn polygons_nest_with_opacity_and_an_empty_one_hides_its_group() {
    let Some(gpu) = headless_device() else { return };
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut render = |items| {
        drawer
            .render_offscreen(&list(16., 16., items), 1., &mut cache, &mut (), &mut ())
            .unwrap()
    };
    let left = [(0., 0.), (8., 0.), (8., 16.), (0., 16.)];
    let top = [(0., 0.), (16., 0.), (16., 8.), (0., 8.)];
    let (im, report) = render(vec![
        layer(0.5),
        polygon(&left, FillRule::NonZero),
        rect(0., 0., 16., 16., Color::BLACK),
        layer(0.5),
        polygon(&top, FillRule::NonZero),
        rect(0., 0., 16., 16., Color::WHITE),
        Item::PopPolygonClip,
        Item::PopStackingContext,
        Item::PopPolygonClip,
        Item::PopStackingContext,
        rect(15., 15., 1., 1., Color::BLACK),
    ]);
    assert_eq!(report.layers, 4);
    probe(&im, 4, 4, [191, 191, 191, 255], 1);
    probe(&im, 4, 12, [127, 127, 127, 255], 1);
    probe(&im, 12, 4, WHITE, 0);
    probe(&im, 12, 12, WHITE, 0);
    probe(&im, 15, 15, BLACK, 0);
    let line = [(2., 2.), (9., 9.)];
    let outside = [(-9., -9.), (-1., -9.), (-1., -1.)];
    for points in [&[][..], &line, &outside] {
        let (im, _) = render(vec![
            polygon(points, FillRule::NonZero),
            rect(0., 0., 16., 16., Color::BLACK),
            Item::PopPolygonClip,
            rect(15., 15., 1., 1., Color::BLACK),
        ]);
        let white = im.pixels.iter().filter(|v| **v == 255).count();
        assert_eq!(white, 16 * 16 * 4 - 3, "{points:?}");
    }
}

#[test]
fn polygons_that_take_too_long_are_refused() {
    let Some(gpu) = headless_device() else { return };
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut render = |groups, [w, h]: [f32; 2]| {
        let group = [
            polygon(&[(0., 0.), (w, 0.), (0., h)], FillRule::NonZero),
            rect(0., 0., 1920., 1080., Color::BLACK),
            Item::PopPolygonClip,
        ];
        let items = std::iter::repeat_n(&group, groups).flatten().cloned();
        let list = list(1920., 1080., items.collect());
        drawer.render_offscreen(&list, 1., &mut cache, &mut (), &mut ())
    };
    assert!(render(2, [1920., 1080.]).is_ok());
    // a small one costs little, whatever it cuts
    assert!(render(40, [20., 20.]).is_ok());
    let refused = render(40, [1920., 1080.]).unwrap_err();
    assert!(
        matches!(refused, DrawError::Budget("polygon clips")),
        "{refused}"
    );
}

fn image_scene(rendering: ImageRendering) -> DisplayList {
    let mut l = list(
        15.,
        15.,
        vec![Item::Image {
            image: ImageIndex(0),
            rect: Rect::new(1.125, 1.125, 13., 13.),
            rendering,
        }],
    );
    // The descriptor is deliberately larger than the actual source bitmap.
    l.images.push(ImageDescriptor {
        url: "test.png".into(),
        media_type: None,
        width: 17,
        height: 33,
        fingerprint: None,
    });
    l
}
fn gradient(_: ImageIndex) -> Option<Rgba8Image> {
    Some(Rgba8Image {
        width: 2,
        height: 2,
        pixels: vec![
            0, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 255, 255, 0, 255,
        ],
    })
}

#[test]
fn pixelated_and_crisp_edges_sample_nearest() {
    for (name, rendering) in [
        ("pixelated", ImageRendering::Pixelated),
        ("crisp-edges", ImageRendering::CrispEdges),
    ] {
        scene(name, image_scene(rendering), &mut gradient, |im, _| {
            probe(im, 7, 7, BLACK, 0);
            probe(im, 8, 6, [255, 0, 0, 255], 0);
            probe(im, 6, 8, [0, 255, 0, 255], 0);
            probe(im, 13, 13, [255, 255, 0, 255], 0);
            probe(im, 14, 8, WHITE, 0);
        });
    }
}

#[test]
fn smooth_image_filters_premultiplied_texels_and_clamps_edges() {
    scene(
        "bilinear",
        image_scene(ImageRendering::Smooth),
        &mut gradient,
        |im, _| {
            probe(im, 7, 7, [123, 123, 0, 255], 1);
            probe(im, 1, 1, BLACK, 0);
            probe(im, 13, 13, [255, 255, 0, 255], 0);
            probe(im, 0, 7, WHITE, 0);
        },
    );
    scene(
        "premultiplied",
        image_scene(ImageRendering::Auto),
        &mut |_| {
            Some(Rgba8Image {
                width: 2,
                height: 2,
                pixels: vec![255, 0, 0, 255, 0, 0, 255, 0, 255, 0, 0, 255, 0, 0, 255, 0],
            })
        },
        |im, _| {
            probe(im, 7, 7, [255, 123, 123, 255], 1);
            probe(im, 13, 13, WHITE, 0);
        },
    );
}

#[test]
fn fixed_glyphs_round_the_baseline_and_multiply_tint_alpha() {
    let mut l = list(12., 10., vec![]);
    l.fonts = fixture("hello").fonts;
    let text = "A \u{200b}\u{0001}A";
    l.push(Item::Text(TextRun {
        font: FontIndex(0),
        size: 4.,
        color: Color::rgba(0, 0, 255, 128),
        origin: Point { x: 1.75, y: 4.75 },
        glyphs: text
            .chars()
            .zip([0., 4., 5., 6., 7.])
            .map(|(c, x)| Glyph {
                id: c as u32,
                x,
                y: 0.,
            })
            .collect(),
        text: text.into(),
        clusters: text.char_indices().map(|(i, _)| i as u32).collect(),
    }));
    scene("fixed-glyphs", l, &mut (), |im, _| {
        let blue = [127, 127, 255, 255];
        probe(im, 1, 1, WHITE, 0);
        probe(im, 1, 2, blue, 1);
        probe(im, 4, 5, blue, 1);
        probe(im, 4, 6, WHITE, 0);
        probe(im, 5, 3, WHITE, 0);
        probe(im, 7, 3, WHITE, 0);
        probe(im, 8, 3, blue, 1);
    });
}

#[test]
fn hello_and_table_match_the_tiny_skia_oracles() {
    for name in ["hello", "table"] {
        scene(
            name,
            fixture(name),
            &mut |index| {
                assert_eq!(index, ImageIndex(0));
                Some(read_png(&fixtures().join("marker.png")))
            },
            |_, report| assert!(report.atlas_misses > 0),
        );
    }
}

#[test]
fn invalid_layers_and_oversize_offscreen_are_typed_errors() {
    let Some(gpu) = headless_device() else { return };
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut l = list(8193., 1., vec![rect(8192., 0., 1., 1., Color::BLACK)]);
    let mut render = |l: &DisplayList| drawer.render_offscreen(l, 1., &mut cache, &mut (), &mut ());
    let (wide, _) = render(&l).unwrap();
    probe(&wide, 8191, 0, WHITE, 0);
    probe(&wide, 8192, 0, BLACK, 0);
    l.size = size(8192., 4097.);
    assert!(matches!(render(&l), Err(DrawError::TargetTooLarge)));
    l.items = vec![layer(0.5); 33];
    l.items.extend(vec![Item::PopStackingContext; 33]);
    let expected = l.validate().unwrap_err();
    assert!(matches!(render(&l),Err(DrawError::InvalidList(e)) if e==expected));
}

#[test]
fn every_item_uses_a_viewport_and_reports_unavailable_resources() {
    let Some(gpu) = headless_device() else { return };
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let l = fixture("every-item");
    let (whole, full_report) = drawer
        .render_offscreen(&l, 1., &mut cache, &mut (), &mut ())
        .unwrap();
    assert_eq!((whole.width, whole.height), (800, 12000));
    assert_eq!(whole.pixels.len(), 800 * 12000 * 4);
    // The translucent canvas over white extends through the final short tile.
    probe(&whole, 799, 11999, [143, 159, 175, 255], 1);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("every item viewport"),
        size: wgpu::Extent3d {
            width: 800,
            height: 600,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    cache.begin_frame();
    let report = drawer
        .draw(
            &l,
            1.,
            &mut cache,
            &mut (),
            &mut (),
            Target {
                encoder: &mut encoder,
                view: &view,
                format,
                size: [800, 600],
                rect: None,
                origin: [0., 0.],
                underlay: Some(Color::WHITE),
            },
        )
        .unwrap();
    gpu.queue.submit([encoder.finish()]);
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    assert_eq!(
        report.skipped,
        Skipped {
            missing_face: 2,
            missing_image: 4,
            glyph_too_large: 2,
            ..Default::default()
        }
    );
    assert_eq!(full_report.skipped, report.skipped);
    // Request just the viewport for the reference, independent of the device's
    // tile size. Use the complete list, including items outside that viewport.
    let mut visible = l;
    visible.size = visible.viewport;
    let (viewport, viewport_report) = drawer
        .render_offscreen(&visible, 1., &mut cache, &mut (), &mut ())
        .unwrap();
    assert_eq!((viewport.width, viewport.height), (800, 600));
    assert_eq!(viewport_report.skipped, report.skipped);
    golden(&gpu, "every-item", &visible, &viewport, false);
}

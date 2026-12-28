//! A frame of a large page takes short ways: an index, shared passes and draw calls, clips that are not looked at. The
//! picture is compared with the one of a drawer that takes none of them.
use super::*;
use crate::page_text::PageGlyph;
use lhtml_display_list::{
    BorderStyle, DisplayItem, FillRule, Fingerprint, FontDescriptor, FontIndex, FontSource, Glyph,
    ImageDescriptor, Point, Radii, Rect, Sides, Size, TextRun,
};
use xiu_glyphs::{Bitmap, GlyphKey};

/// Letters that are blocks of several sizes, some of them faint.
struct Blocks;

impl PageRasterizer for Blocks {
    fn normalized_variations(&mut self, _: &FontDescriptor) -> Option<Box<[i16]>> {
        Some(Box::default())
    }

    fn rasterize(&mut self, _: &FontDescriptor, key: &GlyphKey) -> PageGlyph {
        let xiu_glyphs::Glyph::Font(id) = key.glyph else {
            return PageGlyph::Empty;
        };
        let height = (f32::from_bits(key.strike.pixel_size_bits) as u16).clamp(1, 60);
        let width = height / 2 + id as u16 % 5;
        PageGlyph::Bitmap(
            Kind::Mask,
            Bitmap {
                width,
                height,
                left: id as i32 % 3 - 1,
                top: i32::from(height) - 2,
                pixels: vec![90 + 40 * (id % 4) as u8; usize::from(width * height)].into(),
            },
        )
    }
}

/// Pictures by their number, with names or without. Counts how often each is asked for.
struct Pictures {
    named: bool,
    asked: Vec<usize>,
}

impl ImageSource for Pictures {
    fn image(&mut self, index: ImageIndex) -> Option<Rgba8Image> {
        let i = index.0 as usize;
        self.asked.resize(self.asked.len().max(i + 1), 0);
        self.asked[i] += 1;
        Some(Rgba8Image {
            width: 3,
            height: 2,
            pixels: (0..6)
                .flat_map(|n| [40 * n, 30 * i as u8, 200, 255 - 20 * n])
                .collect(),
        })
    }

    fn name(&self, index: ImageIndex) -> Option<u64> {
        self.named.then_some(u64::from(index.0))
    }
}

fn pictures(named: bool) -> Pictures {
    Pictures {
        named,
        asked: Vec::new(),
    }
}

fn radii(r: f32) -> Option<Radii> {
    let corner = |width, height| Size { width, height };
    Some(Radii {
        top_left: corner(r, r),
        top_right: corner(r * 1.5, r),
        bottom_right: corner(r, r / 2.),
        bottom_left: corner(0., 0.),
    })
}

fn rect(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    color: Color,
    radii: Option<Radii>,
) -> DisplayItem {
    DisplayItem::Rect {
        rect: Rect::new(x, y, width, height),
        color,
        radii,
    }
}

fn clip(x: f32, y: f32, width: f32, height: f32, radii: Option<Radii>) -> DisplayItem {
    DisplayItem::PushClip {
        rect: Rect::new(x, y, width, height),
        radii,
    }
}

const WIDTH: f32 = 160.;
const HEIGHT: f32 = 100.;
const SECTION: f32 = 60.;
const SECTIONS: usize = 60;

fn list(height: f32) -> DisplayList {
    let mut list = DisplayList::new(Size {
        width: WIDTH,
        height,
    });
    list.viewport = Size {
        width: WIDTH,
        height: HEIGHT,
    };
    list
}

/// All kinds of groups, in one another and side by side, at places between the pixels.
fn large_page() -> DisplayList {
    let mut list = list(SECTION * SECTIONS as f32);
    list.fonts.push(FontDescriptor {
        family: "Blocks".into(),
        postscript_name: "Blocks".into(),
        weight: 400,
        style: Default::default(),
        stretch: 100.,
        face_index: 0,
        fingerprint: Fingerprint::of(b"blocks"),
        source: FontSource::Data,
        variations: Vec::new(),
        synthesis: Default::default(),
    });
    for i in 0..3 {
        list.images.push(ImageDescriptor {
            url: format!("picture-{i}"),
            media_type: None,
            width: 3,
            height: 2,
            fingerprint: None,
        });
    }
    let text = |x, y, size, n: usize| {
        DisplayItem::Text(TextRun {
            font: FontIndex(0),
            size,
            color: Color::rgba(20, 60, 10, 220),
            origin: Point { x, y },
            glyphs: (0..6)
                .map(|g| Glyph {
                    id: (n + g) as u32 % 9,
                    x: g as f32 * size * 0.7,
                    y: 0.,
                })
                .collect(),
            text: "blocks".into(),
            clusters: (0..6).collect(),
        })
    };
    let group = |opacity| DisplayItem::PushStackingContext {
        z_index: 0,
        opacity,
    };
    let items = &mut list.items;
    // It stays below the upper edge of the window for half of the page.
    items.extend([
        DisplayItem::PushSticky {
            frame: None,
            rect: Rect::new(120., 70., 30., 12.),
            insets: Sides {
                top: Some(3.),
                right: None,
                bottom: None,
                left: None,
            },
            bounds: Rect::new(100., 60., 60., SECTION * SECTIONS as f32 / 2.),
        },
        rect(120., 70., 30., 12., Color::rgba(200, 0, 80, 160), radii(4.)),
        text(122., 80., 8., 1),
        DisplayItem::PopSticky,
    ]);
    for n in 0..SECTIONS {
        // A part of a pixel that differs from section to section.
        let part = (n * 7 % 16) as f32 / 16.;
        let top = n as f32 * SECTION + part;
        let shade = Color::rgba((n * 37) as u8, (n * 91) as u8, (n * 53) as u8, 200);
        items.push(rect(0., top, WIDTH, SECTION - 1., shade, None));
        // Cards side by side. What is in them ends at each distance from the edge.
        for card in 0..5 {
            let x = 4. + 30. * card as f32 + part;
            let edge = card as f32 * 0.75;
            items.extend([
                clip(x, top + 3., 26., 20., radii(6.)),
                rect(
                    x + edge,
                    top + 3. + edge,
                    26. - 2. * edge,
                    20. - 2. * edge,
                    Color::rgba(250, 250, 60, 230),
                    None,
                ),
                text(x + 1., top + 20., 9., n + card),
                clip(x + 3., top + 6.5, 30., 9., radii(3.)),
                // Up to the edge of the card, which cuts it as well.
                rect(
                    x,
                    top + 8.,
                    30.,
                    9.,
                    Color::rgba(0, 80, 250, 120),
                    radii(2.),
                ),
                DisplayItem::PopClip,
                DisplayItem::PopClip,
            ]);
        }
        // Letters that are in the window while the line that they stand on is still below it.
        if n % 2 == 0 {
            items.push(text(20., top + 56., 26., n));
        }
        // Many small boxes after one another.
        for bar in 0..12 {
            let x = 4. + 5. * bar as f32;
            let height = 2. + (bar * n % 9) as f32;
            items.push(rect(x, top + 38. - height, 4., height, Color::BLACK, None));
        }
        items.extend([
            group([0.55, 0., 0.3][n % 3]),
            rect(
                70.,
                top + 26.,
                40.,
                10.,
                Color::rgba(255, 0, 0, 255),
                radii(3.),
            ),
            DisplayItem::Image {
                image: ImageIndex(n as u32 % 3),
                rect: Rect::new(80.5, top + 28., 33., 17.),
                rendering: Default::default(),
            },
            group(0.7),
            clip(90., top + 24., 30., 12.25, radii(5.)),
            text(85., top + 34., 11., n),
            DisplayItem::PopClip,
            DisplayItem::PopStackingContext,
            DisplayItem::PopStackingContext,
            DisplayItem::PushTransform {
                matrix: [0.8, 0.3, -0.25, 0.9, 125., top + 24.],
            },
            clip(0., 0., 26., 18., radii(4.)),
            rect(-5., 2., 40., 9., Color::rgba(0, 150, 0, 255), None),
            text(1., 14., 10., n),
            DisplayItem::PopClip,
            DisplayItem::PopTransform,
            // Its soft edge reaches far beyond its two sharp corners, and there the clip is still open for some pixels.
            clip(84., top + 1., 59.5, 40., radii(3.)),
            DisplayItem::PushTransform {
                matrix: [1., 0., 3.5, 1., 90., top + 25.],
            },
            rect(
                0.,
                0.,
                20.,
                9.,
                Color::BLACK,
                radii(2.).map(|r| Radii {
                    top_left: Size::default(),
                    bottom_right: Size::default(),
                    ..r
                }),
            ),
            DisplayItem::PopTransform,
            DisplayItem::PopClip,
            DisplayItem::PushPolygonClip {
                points: vec![
                    Point {
                        x: 8.,
                        y: top + 40.,
                    },
                    Point {
                        x: 60.,
                        y: top + 44.,
                    },
                    Point {
                        x: 30.,
                        y: top + 58.,
                    },
                ],
                rule: FillRule::NonZero,
                frame: None,
            },
            rect(0., top + 39., 70., 20., Color::rgba(90, 0, 160, 210), None),
            DisplayItem::PopPolygonClip,
            DisplayItem::PushScrollFrame {
                id: n as u32,
                clip: Rect::new(70., top + 46., 80., 11.),
                content: Size {
                    width: 80.,
                    height: 40.,
                },
                offset: Point { x: 0., y: 6. },
            },
            text(72., top + 49., 8., n),
            text(72., top + 58., 8., n + 1),
            DisplayItem::PopScrollFrame,
            DisplayItem::Border {
                rect: Rect::new(68., top + 44.5, 84., 14.),
                widths: Sides {
                    top: 1.,
                    right: 2.,
                    bottom: 1.5,
                    left: 3.,
                },
                styles: [BorderStyle::Solid, BorderStyle::Dashed][n % 2].into_sides(),
                colors: Sides {
                    top: Color::BLACK,
                    right: Color::WHITE,
                    bottom: shade,
                    left: Color::BLACK,
                },
                radii: radii(4.).filter(|_| n % 4 > 1),
            },
        ]);
    }
    items.extend([
        DisplayItem::PushFixed {
            rect: Rect::new(10., 84., 60., 12.),
        },
        rect(10., 84., 60., 12., Color::rgba(10, 10, 10, 180), radii(5.)),
        text(14., 93., 8., 3),
        DisplayItem::PopFixed,
    ]);
    list
}

trait IntoSides: Sized + Copy {
    fn into_sides(self) -> Sides<Self> {
        Sides {
            top: self,
            right: self,
            bottom: self,
            left: self,
        }
    }
}
impl IntoSides for BorderStyle {}

/// A drawer with all it needs, and a surface of the size of the window.
struct Shown {
    drawer: Drawer,
    cache: GlyphCache,
    images: Pictures,
    surface: wgpu::Texture,
}

impl Shown {
    fn new(gpu: &crate::HeadlessDevice, scale: f32, plain: bool) -> Self {
        let size = [WIDTH, HEIGHT].map(|side| (side * scale) as u32);
        let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
        drawer.plain = plain;
        Self {
            drawer,
            cache: GlyphCache::for_renderer(&gpu.device, &gpu.queue),
            images: pictures(!plain),
            surface: texture(
                &gpu.device,
                "a window",
                size,
                PAGE_FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            ),
        }
    }

    fn frame(
        &mut self,
        list: &DisplayList,
        index: Option<&Index>,
        scale: f32,
        scroll: f32,
    ) -> (Vec<u8>, DrawReport) {
        let size = [self.surface.width(), self.surface.height()];
        let mut encoder = self
            .drawer
            .device
            .create_command_encoder(&Default::default());
        self.cache.begin_frame();
        let report = self
            .drawer
            .draw_near(
                list,
                index,
                scale,
                &mut self.cache,
                &mut Blocks,
                &mut self.images,
                Target {
                    encoder: &mut encoder,
                    view: &self.surface.create_view(&Default::default()),
                    format: PAGE_FORMAT,
                    size,
                    rect: Some([0, 0, size[0], size[1]]),
                    origin: [0., scroll],
                    underlay: Some(Color::WHITE),
                },
            )
            .unwrap();
        let pixels = self.drawer.read_pixels(encoder, &self.surface).unwrap();
        (pixels, report)
    }
}

/// Where two pictures first differ.
fn same(a: &[u8], b: &[u8], width: u32, what: &str) {
    if let Some(i) = a.iter().zip(b).position(|(a, b)| a != b) {
        let (pixel, place) = (i as u32 / 4, i / 4 * 4);
        panic!(
            "{what}: pixel ({}, {}) is {:?} and not {:?}",
            pixel % width,
            pixel / width,
            &a[place..place + 4],
            &b[place..place + 4],
        );
    }
}

/// An index that leaves out too much, or a clip taken for one that changes nothing, would lose a part of the page only
/// at some places. So the window goes to 40 of them, most between two pixels.
#[test]
fn a_large_page_is_the_same_to_the_pixel_with_and_without_the_short_ways() {
    let Some(gpu) = crate::headless_device() else {
        return;
    };
    let list = large_page();
    for scale in [1., 1.5] {
        let index = Index::new(&list, scale).unwrap();
        let [mut plain, mut whole, mut near] =
            [true, false, false].map(|plain| Shown::new(&gpu, scale, plain));
        let width = plain.surface.width();
        for place in 0..40 {
            let scroll = (list.size.height - HEIGHT) * place as f32 / 39.;
            let expected = plain.frame(&list, None, scale, scroll).0;
            assert!(expected.as_chunks::<4>().0.iter().any(|p| *p != [255; 4]));
            let all = whole.frame(&list, None, scale, scroll).0;
            let some = near.frame(&list, Some(&index), scale, scroll).0;
            same(&all, &expected, width, &format!("{scroll} at {scale}"));
            let what = format!("{scroll} at {scale} with the index");
            same(&some, &expected, width, &what);
        }
    }
}

/// These are what the engine makes of real markup, with combinations that a made-up list does not have.
#[test]
fn the_pages_of_the_page_set_are_the_same_with_the_index() {
    let Some(gpu) = crate::headless_device() else {
        return;
    };
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pages");
    let [mut plain, mut near] = [true, false].map(|plain| Shown::new(&gpu, 1., plain));
    let width = plain.surface.width();
    let mut pages = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|end| end != "json") {
            continue;
        }
        pages += 1;
        let list = DisplayList::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap();
        // The pictures of one page are not those of the next.
        near.drawer.pictures = Default::default();
        let index = Index::new(&list, 1.).unwrap();
        let end = (list.size.height - HEIGHT).max(0.);
        for scroll in [0., end * 0.4 + 0.3, end] {
            let expected = plain.frame(&list, None, 1., scroll).0;
            let actual = near.frame(&list, Some(&index), 1., scroll).0;
            same(
                &actual,
                &expected,
                width,
                &format!("{} at {scroll}", path.file_name().unwrap().display()),
            );
        }
    }
    assert!(pages >= 40, "{pages}");
}

/// The time of a frame must not grow with the page. What is looked at and what is drawn are what a window shows.
#[test]
fn what_lies_outside_the_window_costs_nothing() {
    let list = large_page();
    let index = Index::new(&list, 1.).unwrap();
    let viewport = Bounds::full([WIDTH as u32, HEIGHT as u32]);
    let sections = (list.size.height / SECTION) as usize;
    let of_a_section = list.items.len() / sections;
    for place in 0..40 {
        let origin = [0., (list.size.height - HEIGHT) * place as f32 / 39.];
        let root = crate::geometry::Affine::root(1., origin, [0; 2]);
        let count = |index| index::Walk::new(&list, index, root, origin, viewport).count();
        assert!(count(None) > 40 * of_a_section);
        // A letter can be as large as a page of the atlas, so those of some more sections are looked at.
        let near = count(Some(&index));
        assert!(
            near < 14 * of_a_section,
            "{near} at {origin:?}, {of_a_section}"
        );
    }
}

/// To upload the pictures of a large page took two thirds of each frame.
#[test]
fn a_picture_is_uploaded_once_however_many_frames_show_it() {
    let Some(gpu) = crate::headless_device() else {
        return;
    };
    let list = large_page();
    let mut shown = Shown::new(&gpu, 1., false);
    for place in 0..10 {
        shown.frame(&list, None, 1., 100. * place as f32);
    }
    assert_eq!(shown.images.asked, [1; 3]);
    // Without a name nobody can say that it is still the same picture.
    let mut shown = Shown::new(&gpu, 1., false);
    shown.images = pictures(false);
    for place in 0..10 {
        shown.frame(&list, None, 1., 100. * place as f32);
    }
    assert_eq!(shown.images.asked, [10; 3]);
}

/// A pass for each round card, and one more for its mask, made some frames take longer than the screen gives them.
#[test]
fn round_cards_side_by_side_share_passes_and_small_boxes_share_draws() {
    let Some(gpu) = crate::headless_device() else {
        return;
    };
    let mut list = list(HEIGHT);
    let card = |list: &mut DisplayList, x: f32, y: f32| {
        list.items.extend([
            clip(x, y, 14., 14., radii(4.)),
            rect(x, y, 14., 14., Color::BLACK, None),
            DisplayItem::PopClip,
        ]);
    };
    for n in 0..60 {
        card(&mut list, (n % 10 * 16) as f32, (n / 10 * 16) as f32);
    }
    let mut shown = Shown::new(&gpu, 1., false);
    let report = shown.frame(&list, None, 1., 0.).1;
    assert_eq!(report.passes, 2, "one for the masks and one for the page");
    // Cards that overlap cannot have their masks in one texture.
    card(&mut list, 8., 8.);
    let report = shown.frame(&list, None, 1., 0.).1;
    assert_eq!(report.passes, 4);

    list.items.clear();
    for n in 0..640 {
        let (x, y) = (n % 80 * 2, n / 80 * 2);
        list.items
            .push(rect(x as f32, y as f32, 1., 1., Color::BLACK, None));
    }
    let report = shown.frame(&list, None, 1., 0.).1;
    assert!(report.draws <= 12, "{}", report.draws);
}

/// The surfaces of masks and layers are as large as the window. They may not stay for a page that needs none.
#[test]
fn surfaces_are_used_again_and_go_when_no_frame_needs_them() {
    let Some(gpu) = crate::headless_device() else {
        return;
    };
    let mut shown = Shown::new(&gpu, 1., false);
    let page = large_page();
    shown.frame(&page, None, 1., 0.);
    let first = shown.drawer.surfaces.clone();
    assert!(!first.is_empty());
    shown.frame(&page, None, 1., 0.);
    assert_eq!(first.len(), shown.drawer.surfaces.len());
    assert!(first.iter().all(|s| shown.drawer.surfaces.contains(s)));
    shown.frame(&list(HEIGHT), None, 1., 0.);
    assert!(shown.drawer.surfaces.is_empty());
}

use std::path::Path;
use std::sync::{Arc, Mutex};

use super::*;
use crate::glyphs::{MissingBoxes, bitmap, strike, terminal_key};
use crate::page::{ImageSource, Page, PageRasterizer, PageSource};
use lhtml_display_list::DisplayList;
use xiu_core::shell::{LineKind, ViewRow};
use xiu_draw::headless_device;
use xiu_glyphs::{CacheError, GlyphCache, GlyphKey};

#[derive(Default)]
struct Calls {
    layouts: Vec<([f32; 2], f32)>,
    scrolls: Vec<[f32; 2]>,
}

struct Hello {
    list: DisplayList,
    raster: (),
    images: (),
    calls: Arc<Mutex<Calls>>,
}

impl Hello {
    fn load() -> Self {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../xiu-draw/tests/fixtures/hello.lhdl");
        Self {
            list: DisplayList::from_bytes(&std::fs::read(path).unwrap()).unwrap(),
            raster: (),
            images: (),
            calls: Default::default(),
        }
    }
}

impl PageSource for Hello {
    fn layout(&mut self, viewport: [f32; 2], scale: f32) -> Result<(), String> {
        self.calls.lock().unwrap().layouts.push((viewport, scale));
        Ok(())
    }

    fn document_size(&self) -> [f32; 2] {
        [self.list.size.width, self.list.size.height]
    }

    fn set_scroll(&mut self, origin: [f32; 2]) {
        self.calls.lock().unwrap().scrolls.push(origin);
    }

    fn parts(&mut self) -> (&DisplayList, &mut dyn PageRasterizer, &mut dyn ImageSource) {
        (&self.list, &mut self.raster, &mut self.images)
    }
}

const SIZE: (u32, u32) = (320, 280);

fn pixel(bytes: &[u8], x: u32, y: u32) -> &[u8] {
    let offset = ((y * SIZE.0 + x) * 4) as usize;
    &bytes[offset..offset + 4]
}

#[test]
fn terminal_pins_and_symbol_pixels_survive_the_page_submit() {
    let Some(gpu) = headless_device() else { return };
    let (device, queue) = (&gpu.device, &gpu.queue);
    // One 64x64 mask page with independent 64x32 terminal and document halves.
    let mut cache = GlyphCache::new(device, queue, 5 * 64 * 64).unwrap();
    let mut face = MissingBoxes::new(1.);
    let cell = face.cell();
    let key_for = |glyph: &str, wh| terminal_key(strike(&face, 1.), glyph, wh, face.grid_face().0);
    let keys =
        ["a", "b", "c", "d", "e", "f"].map(|g| key_for(g, [cell.width as u16, cell.height as u16]));
    let whole_terminal_region = key_for("large", [64, 32]);
    let mut painter = Painter::new(
        device,
        queue,
        &cache,
        FORMAT,
        Box::new(MissingBoxes::new(1.)),
        1.,
    );
    let texture = snapshot_texture(device, FORMAT, SIZE.0, SIZE.1);
    let target = texture.create_view(&Default::default());
    let chrome = Chrome::at_start(false);
    let shell = View {
        rows: vec![ViewRow {
            text: "abcdef".into(),
            kind: LineKind::Output,
        }],
        cursor: None,
        underlines: vec![],
    };
    cache.begin_frame();
    painter.paint(
        device, queue, &mut cache, &target, SIZE, &shell, None, chrome,
    );
    let pixels = || read_pixels(device, queue, &texture, SIZE.0, SIZE.1, gpu.backend).unwrap();
    let original = pixels();
    let top = painter.margins().top;
    let terminal_probe = (
        painter.margins().left + cell.width / 6,
        top + cell.height / 5,
    );
    assert_eq!(
        pixel(&original, terminal_probe.0, terminal_probe.1),
        [196, 196, 196, 255]
    );

    let mut page = Page::new(Box::new(Hello::load()), 0., device, queue);
    // Reserve one text row too, so both consumers' glyphs can be probed in one texture.
    let below_row = top + cell.height;
    let report = page
        .draw(
            device,
            queue,
            &mut cache,
            &target,
            FORMAT,
            SIZE,
            (below_row, 0),
            1.,
            false,
        )
        .unwrap();
    let both = pixels();
    let band = (SIZE.0 * top * 4) as usize;
    assert!(both[..band] == original[..band], "page overwrote chrome");
    assert_eq!(
        pixel(&both, terminal_probe.0, terminal_probe.1),
        [196, 196, 196, 255]
    );
    assert_eq!(
        pixel(&both, 18, below_row + 65),
        [51, 102, 204, 255],
        "blue H from hello"
    );
    assert!(report.skipped.atlas_full > 0, "{report:?}");
    // A page miss cannot evict a terminal key even in a later frame (separate halves).
    // Force pressure in the terminal half *before* looking anything up and re-pinning it.
    assert_eq!(
        cache.get(device, &whole_terminal_region, &mut |k: &GlyphKey| bitmap(
            &mut face, "large", k
        )),
        Err(CacheError::Full),
        "terminal pins must still be live"
    );
    for key in &keys {
        assert!(cache.lookup(device, key).unwrap().is_some(), "{key:?}");
    }
    // Use the production margin and compare every symbol pixel to the original frame.
    page.draw(
        device,
        queue,
        &mut cache,
        &target,
        FORMAT,
        SIZE,
        (top, 0),
        1.,
        false,
    )
    .unwrap();
    let normal = pixels();
    assert!(normal[..band] == original[..band], "page overwrote chrome");
    assert_eq!(pixel(&normal, 18, top + 65), [51, 102, 204, 255]);
}

/// The row of tabs at the bottom: the page ends above it, in what it is laid out for and in what it draws.
#[test]
fn a_page_ends_where_the_row_of_tabs_begins() {
    let Some(gpu) = headless_device() else { return };
    let (device, queue) = (&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(device, queue);
    let texture = snapshot_texture(device, FORMAT, SIZE.0, SIZE.1);
    let target = texture.create_view(&Default::default());
    let mut draw = |room| {
        let hello = Hello::load();
        let calls = hello.calls.clone();
        let mut page = Page::new(Box::new(hello), 0., device, queue);
        // The window's own ground, which is not the page's.
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::RED),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        queue.submit([encoder.finish()]);
        cache.begin_frame();
        page.draw(
            device, queue, &mut cache, &target, FORMAT, SIZE, room, 1., false,
        )
        .unwrap();
        let layouts = calls.lock().unwrap().layouts.clone();
        let pixels = read_pixels(device, queue, &texture, SIZE.0, SIZE.1, gpu.backend).unwrap();
        (layouts, pixels)
    };
    let red = [255, 0, 0, 255];
    let height = SIZE.1 as f32;
    for (top, bottom) in [(35, 0), (35, 14), (49, 0)] {
        let (layouts, pixels) = draw((top, bottom));
        let room = height - (top + bottom) as f32;
        assert_eq!(layouts, [([SIZE.0 as f32, room], 1.)]);
        for x in [0, SIZE.0 / 2, SIZE.0 - 1] {
            for y in (0..top).chain(SIZE.1 - bottom..SIZE.1) {
                assert_eq!(pixel(&pixels, x, y), red, "{x},{y}");
            }
            for y in [top, SIZE.1 - bottom - 1] {
                assert_ne!(pixel(&pixels, x, y), red, "{x},{y}");
            }
        }
    }
}

#[test]
fn overlay_and_srgb_leave_the_painters_frame_intact() {
    let Some(gpu) = headless_device() else { return };
    let (device, queue) = (&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(device, queue);
    let hello = Hello::load();
    let calls = Arc::clone(&hello.calls);
    let mut page = Page::new(Box::new(hello), 0., device, queue);
    for (overlay, format) in [(true, FORMAT), (false, wgpu::TextureFormat::Rgba8UnormSrgb)] {
        let texture = snapshot_texture(device, format, SIZE.0, SIZE.1);
        let target = texture.create_view(&Default::default());
        let mut painter = Painter::new(
            device,
            queue,
            &cache,
            format,
            Box::new(MissingBoxes::new(1.)),
            1.,
        );
        cache.begin_frame();
        painter.paint(
            device,
            queue,
            &mut cache,
            &target,
            SIZE,
            &View {
                rows: vec![],
                cursor: None,
                underlines: vec![],
            },
            None,
            Chrome::at_start(overlay),
        );
        let pixels = || read_pixels(device, queue, &texture, SIZE.0, SIZE.1, gpu.backend).unwrap();
        let original = pixels();
        assert!(
            page.draw(
                device,
                queue,
                &mut cache,
                &target,
                format,
                SIZE,
                painter.page_room(),
                1.,
                overlay
            )
            .is_none()
        );
        assert!(pixels() == original, "{format:?}, overlay {overlay}");
        assert!(
            calls.lock().unwrap().layouts.is_empty(),
            "skipped page should not lay out"
        );
    }
}

/// A page whose session ends while its glyphs are made, or while it scrolls.
struct Ending {
    page: Hello,
    while_scrolling: bool,
    failed: bool,
}

impl PageSource for Ending {
    fn failed(&self) -> bool {
        self.failed
    }

    fn layout(&mut self, viewport: [f32; 2], scale: f32) -> Result<(), String> {
        self.page.layout(viewport, scale)
    }

    fn document_size(&self) -> [f32; 2] {
        self.page.document_size()
    }

    fn set_scroll(&mut self, origin: [f32; 2]) {
        self.failed |= self.while_scrolling;
        self.page.set_scroll(origin);
    }

    fn parts(&mut self) -> (&DisplayList, &mut dyn PageRasterizer, &mut dyn ImageSource) {
        assert!(!self.failed, "a page that ended must not be drawn");
        self.failed = true;
        self.page.parts()
    }
}

#[test]
fn a_page_that_ends_during_a_frame_leaves_the_frame_as_it_was() {
    let Some(gpu) = headless_device() else { return };
    let (device, queue) = (&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(device, queue);
    for while_scrolling in [true, false] {
        let source = Ending {
            page: Hello::load(),
            while_scrolling,
            failed: false,
        };
        let mut page = Page::new(Box::new(source), 0., device, queue);
        let texture = snapshot_texture(device, FORMAT, SIZE.0, SIZE.1);
        let target = texture.create_view(&Default::default());
        let pixels = || read_pixels(device, queue, &texture, SIZE.0, SIZE.1, gpu.backend).unwrap();
        let original = pixels();
        cache.begin_frame();
        let report = page.draw(
            device,
            queue,
            &mut cache,
            &target,
            FORMAT,
            SIZE,
            (20, 0),
            1.,
            false,
        );
        assert!(report.is_none());
        assert!(page.failed());
        assert!(pixels() == original, "scrolling {while_scrolling}");
    }
}

#[test]
fn viewport_changes_relayout_and_clamp_the_css_origin() {
    let Some(gpu) = headless_device() else { return };
    let (device, queue) = (&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(device, queue);
    let hello = Hello::load();
    let calls = Arc::clone(&hello.calls);
    let mut page = Page::new(Box::new(hello), 999., device, queue);
    for (size, scale) in [
        ((120, 100), 1.),
        ((120, 100), 1.),
        ((160, 200), 1.),
        ((160, 200), 2.),
    ] {
        let texture = snapshot_texture(device, FORMAT, size.0, size.1);
        let target = texture.create_view(&Default::default());
        cache.begin_frame();
        page.draw(
            device,
            queue,
            &mut cache,
            &target,
            FORMAT,
            size,
            (20, 0),
            scale,
            false,
        )
        .unwrap();
    }
    let calls = calls.lock().unwrap();
    assert_eq!(
        calls.layouts,
        [([120., 80.], 1.), ([160., 180.], 1.), ([80., 90.], 2.)]
    );
    assert_eq!(calls.scrolls, [[0., 160.], [0., 60.], [0., 60.]]);
}

#[test]
fn second_launch_preloads_transformed_page_strikes_alongside_the_terminal() {
    use crate::persistence::Preload;
    use lhtml_display_list::DisplayItem;

    let Some(gpu) = headless_device() else { return };
    let (device, queue) = (&gpu.device, &gpu.queue);
    let base = std::env::temp_dir().join(format!(
        "xiu-page-preload-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let texture = snapshot_texture(device, FORMAT, SIZE.0, SIZE.1);
    let target = texture.create_view(&Default::default());
    let scale = 1.25;
    let top = xiu_core::grid::margins(scale).top;
    let launch = |warm: bool| {
        let mut source = Hello::load();
        source.list.items.insert(
            0,
            DisplayItem::PushTransform {
                matrix: [0.75, 0., 0., 0.75, 0., 0.],
            },
        );
        source.list.items.push(DisplayItem::PopTransform);
        let calls = source.calls.clone();
        let mut page = Page::new(Box::new(source), 0., device, queue);
        let mut cache = GlyphCache::for_renderer(device, queue);
        let mut face = MissingBoxes::new(scale);
        let terminal = strike(&face, scale);
        let cell = face.cell();
        let key = terminal_key(
            terminal,
            "x",
            [cell.width as u16, cell.height as u16],
            face.source("x"),
        );
        Preload::snapshot(terminal, Some(base.clone()))
            .unwrap()
            .with_page(Some(&mut page), SIZE, scale, FORMAT)
            .finish(device, &mut cache, &mut face);
        cache.begin_frame();
        assert_eq!(cache.lookup(device, &key).unwrap().is_some(), warm);
        cache
            .get(device, &key, &mut |k: &GlyphKey| bitmap(&mut face, "x", k))
            .unwrap();
        let report = page
            .draw(
                device,
                queue,
                &mut cache,
                &target,
                FORMAT,
                SIZE,
                (top, 0),
                scale as f32,
                false,
            )
            .unwrap();
        assert_eq!(report.skipped.missing_face, 0);
        assert_eq!(report.skipped.atlas_full, 0);
        assert_eq!(calls.lock().unwrap().layouts.len(), 1);
        cache.finish_persistence().unwrap();
        let pixels = read_pixels(device, queue, &texture, SIZE.0, SIZE.1, gpu.backend).unwrap();
        (report.atlas_misses, pixels)
    };
    let (cold, before) = launch(false);
    assert!(cold > 0);
    let (warm, after) = launch(true);
    assert_eq!(warm, 0, "preloaded page glyphs missed on the second launch");
    assert!(before == after, "warm page pixels changed");
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn page_preload_requires_the_resolved_face() {
    use lhtml_display_list::FontSource;
    let mut list = Hello::load().list;
    let strikes = xiu_draw::page_strikes(&list, 1., &mut ()).unwrap();
    assert!(!strikes.is_empty());
    for face in &mut list.fonts {
        face.fingerprint.0[0] ^= 1;
    }
    assert!(
        xiu_draw::page_strikes(&list, 1., &mut ())
            .unwrap()
            .is_empty()
    );
    for face in &mut list.fonts {
        face.fingerprint.0[0] ^= 1;
        face.source = FontSource::Local;
    }
    // The digest alone is insufficient if the local font cannot be mapped.
    assert!(
        xiu_draw::page_strikes(&list, 1., &mut ())
            .unwrap()
            .is_empty()
    );
}

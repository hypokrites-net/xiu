use super::*;
use wgpu::util::DeviceExt;
use xiu_draw::headless_device;
use xiu_glyphs::{disk::DiskStore, *};

fn draw(
    backend: RenderBackend,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    cache: &GlyphCache,
    places: [Placement; 2],
) -> Vec<u8> {
    let shader = device.create_shader_module(wgpu::include_wgsl!("cached_glyphs.wgsl"));
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("glyph cache snapshot"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 8,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0=>Uint32x2],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(FORMAT.into())],
        }),
        primitive: Default::default(),
        multisample: Default::default(),
        depth_stencil: None,
        multiview_mask: None,
        cache: None,
    });
    let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(
                    cache.view(device, Kind::Mask).unwrap(),
                ),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(
                    cache.view(device, Kind::Colour).unwrap(),
                ),
            },
        ],
    });
    let coords: Vec<_> = places
        .iter()
        .flat_map(|p| p.origin)
        .flat_map(u32::to_le_bytes)
        .collect();
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &coords,
        usage: wgpu::BufferUsages::VERTEX,
    });
    let target = snapshot_texture(device, FORMAT, 32, 8);
    let view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bindings, &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..6, 0..2);
    }
    queue.submit([encoder.finish()]);
    read_pixels(device, queue, &target, 32, 8, backend).unwrap()
}

#[test]
fn clipped_version_four_masks_are_cold_in_memory_and_on_disk() {
    use crate::glyphs::{MissingBoxes, strike, terminal_key};
    let (device, queue) = wgpu::Device::noop(&Default::default());
    let device = std::sync::Arc::new(device);
    let current = strike(&MissingBoxes::new(1.), 1.);
    let old = Strike {
        raster_version: RasterVersion::Terminal(4),
        ..current
    };
    let key = |strike| terminal_key(strike, "→", [8, 16], [1; 32]);
    let base = std::env::temp_dir().join(format!(
        "xiu-clipped-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let store = DiskStore::open(&base).unwrap();
    let mut cache = GlyphCache::new(&device, &queue, 5 * 64 * 64).unwrap();
    cache
        .enable_persistence(DiskStore::open(&base).unwrap())
        .unwrap();
    cache
        .get(&device, &key(old), &mut |_: &GlyphKey| {
            Some(Bitmap {
                width: 8,
                height: 16,
                left: 0,
                top: 0,
                pixels: vec![255; 128].into(),
            })
        })
        .unwrap();
    cache.finish_persistence().unwrap();
    let mut warm = GlyphCache::new(&device, &queue, 5 * 64 * 64).unwrap();
    let loaded = |strike, cache: &mut GlyphCache| {
        store
            .load(&[strike])
            .unwrap()
            .upload(&device, cache)
            .unwrap()
            .loaded
    };
    let restored = loaded(old, &mut warm);
    let stale = loaded(current, &mut warm);
    drop(store);
    std::fs::remove_dir_all(base).unwrap();
    assert_eq!((restored, stale), (1, 0));
    for cache in [&mut cache, &mut warm] {
        assert!(cache.lookup(&device, &key(current)).unwrap().is_none());
    }
}

#[test]
fn cached_quads_survive_eviction_and_warm_start() {
    let Some(HeadlessDevice {
        backend,
        adapter,
        device,
        queue,
        ..
    }) = headless_device()
    else {
        return;
    };
    let base = std::env::temp_dir().join(format!(
        "xiu-gpu-glyphs-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let store = DiskStore::open(&base).unwrap();
    let mut cache = GlyphCache::new(&device, &queue, 5 * 16 * 16).unwrap();
    cache
        .enable_persistence(DiskStore::open(&base).unwrap())
        .unwrap();
    let terminal = GlyphKey {
        strike: Strike {
            raster_version: RasterVersion::Terminal(crate::glyphs::TERMINAL_RASTER_VERSION),
            face_hash: face_hash(b"snapshot"),
            face_index: 0,
            pixel_size_bits: 16f32.to_bits(),
            scale_bits: 1f64.to_bits(),
        },
        glyph: Glyph::Terminal {
            source: [0; 32],
            grapheme: "$".into(),
            cell: [16, 8],
        },
        kind: Kind::Mask,
        subpixel_x: 0,
        subpixel_y: 0,
        synthetic_bold: false,
        oblique_degrees_bits: 0,
        variations: Box::default(),
    };
    let page = GlyphKey {
        strike: Strike {
            raster_version: RasterVersion::Page(xiu_glyphs::PAGE_RASTER_VERSION),
            ..terminal.strike
        },
        glyph: Glyph::Font(1),
        kind: Kind::Colour,
        ..terminal.clone()
    };
    let next = GlyphKey {
        glyph: Glyph::Font(2),
        ..page.clone()
    };
    let mut raster = |key: &GlyphKey| {
        let pixels: Vec<_> = match key.glyph {
            Glyph::Terminal { .. } => (0..128).collect(),
            Glyph::Font(id) => (0..128).flat_map(|i| [id as u8, i, 50, 180]).collect(),
        };
        Some(Bitmap {
            width: 16,
            height: 8,
            left: -2,
            top: 6,
            pixels: pixels.into(),
        })
    };
    let mut miss = |_: &GlyphKey| -> Option<Bitmap> { panic!("unexpected rasterization") };
    let oversized = GlyphKey {
        glyph: Glyph::Terminal {
            source: [0; 32],
            grapheme: "A".into(),
            cell: [16, 9],
        },
        ..terminal.clone()
    };
    assert_eq!(
        cache.get(&device, &oversized, &mut miss),
        Err(CacheError::Full)
    );
    let mask = cache.get(&device, &terminal, &mut raster).unwrap();
    let first = cache.get(&device, &page, &mut raster).unwrap();
    assert_eq!(
        cache.get(&device, &next, &mut raster),
        Err(CacheError::Full)
    );
    let check = |image: Vec<u8>, id: u8| {
        for y in 0..8 {
            for x in 0..32 {
                let i = (y * 16 + x % 16) as u8;
                assert_eq!(
                    image[(y * 32 + x) * 4..][..4],
                    if x < 16 {
                        [255, 255, 255, i]
                    } else {
                        [id, i, 50, 180]
                    }
                );
            }
        }
    };
    check(draw(backend, &device, &queue, &cache, [mask, first]), 1);
    cache.begin_frame();
    let second = cache.get(&device, &next, &mut raster).unwrap();
    assert_eq!(second.origin, first.origin);
    let mask = cache.get(&device, &terminal, &mut miss).unwrap();
    check(draw(backend, &device, &queue, &cache, [mask, second]), 2);
    drop(cache); // normal exit flushes on the persistence thread
    let warm = store.load(&[terminal.strike, page.strike]).unwrap();
    let mut cold = GlyphCache::new(&device, &queue, 5 * 16 * 16).unwrap();
    let report = warm.upload(&device, &mut cold).unwrap();
    assert_eq!((report.loaded, report.full), (2, 0));
    cold.begin_frame();
    let mask = cold.get(&device, &terminal, &mut miss).unwrap();
    let colour = cold.get(&device, &next, &mut miss).unwrap();
    assert_eq!((colour.left, colour.top), (-2, 6));
    check(draw(backend, &device, &queue, &cold, [mask, colour]), 2);
    let other = HeadlessDevice::for_backend(backend).unwrap();
    assert_eq!(
        cold.get(&other.device, &terminal, &mut miss),
        Err(CacheError::WrongDevice)
    );
    eprintln!(
        "{backend} on {}: 2 glyphs read in {:?}, upload queued in {:?}",
        adapter.name, report.read_time, report.upload_time
    );
    drop(cold);
    measure_full_preload(&device, &queue, &base.join("bulk"), terminal);
    drop(store);
    std::fs::remove_dir_all(base).unwrap();
}

fn measure_full_preload(
    device: &std::sync::Arc<wgpu::Device>,
    queue: &wgpu::Queue,
    base: &std::path::Path,
    mut key: GlyphKey,
) {
    let store = DiskStore::open(base).unwrap();
    let mut cache = GlyphCache::new(device, queue, DEFAULT_GPU_BYTES).unwrap();
    let mut raster = |k: &GlyphKey| {
        Some(Bitmap {
            width: 32,
            height: 32,
            left: 0,
            top: 24,
            pixels: vec![210; 32 * 32 * if k.kind == Kind::Mask { 1 } else { 4 }].into(),
        })
    };
    let terminal = key.strike;
    let page = Strike {
        raster_version: RasterVersion::Page(xiu_glyphs::PAGE_RASTER_VERSION),
        ..terminal
    };
    for id in 0..64 {
        key.strike = terminal;
        key.kind = Kind::Mask;
        key.glyph = Glyph::Terminal {
            source: [0; 32],
            grapheme: char::from_u32(32 + id).unwrap().to_string().into(),
            cell: [32, 32],
        };
        cache.get(device, &key, &mut raster).unwrap();
        key.kind = Kind::Colour;
        key.strike = page;
        key.glyph = Glyph::Font(id);
        cache.get(device, &key, &mut raster).unwrap();
    }
    cache
        .enable_persistence(DiskStore::open(base).unwrap())
        .unwrap();
    cache.finish_persistence().unwrap();
    drop(cache);
    let warm = store.load(&[terminal, page]).unwrap();
    let mut cache = GlyphCache::new(device, queue, DEFAULT_GPU_BYTES).unwrap();
    let start = Instant::now();
    let report = warm.upload(device, &mut cache).unwrap();
    assert_eq!((report.loaded, report.full), (128, 0));
    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    eprintln!(
        "128 mixed 32x32 glyphs: read {:?}, upload queued {:?}, upload through GPU completion {:?}",
        report.read_time,
        report.upload_time,
        start.elapsed()
    );
}

#[test]
fn prompt_reuses_preloaded_cells_across_page_churn_and_scale_changes() {
    use crate::glyphs::{GlyphSource, MissingBoxes, strike};
    use std::{cell::Cell, rc::Rc};
    use xiu_core::{
        grid::CellSize,
        shell::{LineKind, ViewRow},
    };

    struct Counted {
        boxes: MissingBoxes,
        calls: Rc<Cell<usize>>,
    }
    impl GlyphSource for Counted {
        fn cell(&self) -> CellSize {
            self.boxes.cell()
        }
        fn set_scale(&mut self, scale: f64) {
            self.boxes.set_scale(scale);
        }
        fn rasterize(&mut self, g: &str, w: u16, h: u16) -> Vec<u8> {
            self.calls.set(self.calls.get() + 1);
            self.boxes.rasterize(g, w, h)
        }
        fn kind(&self, g: &str) -> Kind {
            if g == "$" { Kind::Colour } else { Kind::Mask }
        }
        fn draw_bitmap(&mut self, g: &str, w: u16, h: u16) -> Bitmap {
            let mask = self.rasterize(g, w, h);
            let pixels = if self.kind(g) == Kind::Colour {
                mask.into_iter().flat_map(|a| [32, 128, 192, a]).collect()
            } else {
                mask
            };
            Bitmap {
                width: w,
                height: h,
                left: 0,
                top: 0,
                pixels: pixels.into(),
            }
        }
        fn describe(&self) -> String {
            "counting procedural prompt".into()
        }
    }
    let Some(HeadlessDevice {
        backend,
        device,
        queue,
        ..
    }) = headless_device()
    else {
        return;
    };
    let calls = Rc::new(Cell::new(0));
    let source = || {
        Box::new(Counted {
            boxes: MissingBoxes::new(1.),
            calls: calls.clone(),
        })
    };
    let prompt_strike = strike(source().as_ref(), 1.);
    let base = std::env::temp_dir().join(format!(
        "xiu-prompt-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let (w, h) = (224, 128);
    let texture = |format| snapshot_texture(&device, format, w, h);
    let target = texture(FORMAT);
    let target_view = target.create_view(&Default::default());
    let view = View {
        rows: vec![ViewRow {
            text: "$x\u{e0b0}".into(),
            kind: LineKind::Input,
        }],
        cursor: None,
        underlines: Vec::new(),
    };
    let frame = |p: &mut Painter, c: &mut GlyphCache| {
        c.begin_frame();
        p.paint(
            &device,
            &queue,
            c,
            &target_view,
            (w, h),
            &view,
            None,
            Chrome::at_start(true),
        )
    };
    let cache = || GlyphCache::new(&device, &queue, 5 * 128 * 128).unwrap();
    // Eleven distinct cells exceed this single page. Keep the leading cells.
    let mut limited = GlyphCache::new(&device, &queue, 5 * 48 * 48).unwrap();
    let mut partial = Painter::new(&device, &queue, &limited, FORMAT, source(), 1.);
    let dense = View {
        rows: vec![ViewRow {
            text: "abcdefghijk".into(),
            kind: LineKind::Input,
        }],
        ..view.clone()
    };
    let mut partial_frame = || {
        limited.begin_frame();
        partial.paint(
            &device,
            &queue,
            &mut limited,
            &target_view,
            (w, h),
            &dense,
            None,
            Chrome::at_start(true),
        )
    };
    assert!(partial_frame());
    let first_calls = calls.get();
    assert!(first_calls > 1);
    assert!(!partial_frame());
    assert_eq!(calls.get(), first_calls);
    let pixels = read_pixels(&device, &queue, &target, w, h, backend).unwrap();
    assert!(pixels.as_chunks::<4>().0.contains(&[236, 236, 236, 255]));
    let (x, y) = xiu_core::grid::cell_origin(0, 10, partial.cell(), partial.margins());
    for row in y..y + partial.cell().height {
        let start = ((row * w + x) * 4) as usize;
        let end = start + partial.cell().width as usize * 4;
        assert!(
            pixels[start..end]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0, 0, 0, 255])
        );
    }
    calls.set(0);

    let mut cold = cache();
    cold.enable_persistence(DiskStore::open(&base).unwrap())
        .unwrap();
    let mut painter = Painter::new(&device, &queue, &cold, FORMAT, source(), 1.);
    assert!(frame(&mut painter, &mut cold));
    let pixels = read_pixels(&device, &queue, &target, w, h, backend).unwrap();
    assert!(pixels.as_chunks::<4>().0.contains(&[236, 236, 236, 255]));
    assert!(pixels.as_chunks::<4>().0.contains(&[32, 128, 192, 255]));
    assert_eq!(calls.get(), 2);
    let long = "a".to_owned() + &"\u{301}".repeat(200);
    let repeated = View {
        rows: vec![ViewRow {
            text: long.repeat(16),
            kind: LineKind::Input,
        }],
        ..view.clone()
    };
    for _ in 0..3 {
        cold.begin_frame();
        painter.paint(
            &device,
            &queue,
            &mut cold,
            &target_view,
            (w, h),
            &repeated,
            None,
            Chrome::at_start(true),
        );
    }
    assert_eq!(calls.get(), 3, "the long grapheme uses a resident bitmap");
    cold.finish_persistence().unwrap();
    let pack_dir = if cfg!(windows) {
        "xiu/cache/glyphs"
    } else {
        "xiu/glyphs"
    };
    let pack = std::fs::read(base.join(pack_dir).join("warm.pack")).unwrap();
    let label = br#""grapheme":"""#;
    assert!(!pack.windows(label.len()).any(|bytes| bytes == label));
    drop(painter);
    drop(cold);

    // Force both prompt glyphs onto an overflow page. Compare every rendered
    // pixel with the page-zero reference, including the following reused frame.
    let mut growing = GlyphCache::for_renderer(&device, &queue);
    let overflow_source = Counted {
        boxes: MissingBoxes::new(1.),
        calls: Rc::default(),
    };
    let mut overflow = Painter::new(
        &device,
        &queue,
        &growing,
        FORMAT,
        Box::new(overflow_source),
        1.,
    );
    growing.begin_frame();
    for kind in [Kind::Mask, Kind::Colour] {
        let mut key = crate::glyphs::terminal_key(prompt_strike, "blocker", [512, 256], [0; 32]);
        key.kind = kind;
        growing
            .get(&device, &key, &mut |_: &GlyphKey| {
                Some(Bitmap {
                    width: 512,
                    height: 256,
                    left: 0,
                    top: 0,
                    pixels: vec![0; 512 * 256 * if kind == Kind::Mask { 1 } else { 4 }].into(),
                })
            })
            .unwrap();
    }
    assert!(overflow.paint(
        &device,
        &queue,
        &mut growing,
        &target_view,
        (w, h),
        &view,
        None,
        Chrome::at_start(true)
    ));
    assert_eq!(
        read_pixels(&device, &queue, &target, w, h, backend).unwrap(),
        pixels
    );
    assert!(!frame(&mut overflow, &mut growing));
    assert_eq!(
        read_pixels(&device, &queue, &target, w, h, backend).unwrap(),
        pixels
    );

    let dir = base.clone();
    let preload = crate::persistence::Preload::read(prompt_strike, move || DiskStore::open(&dir));
    let mut warm = cache();
    let mut warm_source = source();
    preload.finish(&device, &mut warm, warm_source.as_mut());
    let mut painter = Painter::new(&device, &queue, &warm, FORMAT, warm_source, 1.);
    assert!(frame(&mut painter, &mut warm));
    assert_eq!(calls.get(), 3, "warm first frame must not rasterize");
    let mut page = GlyphKey {
        strike: Strike {
            raster_version: RasterVersion::Page(PAGE_RASTER_VERSION),
            ..prompt_strike
        },
        glyph: Glyph::Font(0),
        kind: Kind::Mask,
        subpixel_x: 0,
        subpixel_y: 0,
        synthetic_bold: false,
        variations: Box::default(),
        oblique_degrees_bits: 0,
    };
    for id in 0..100 {
        warm.begin_frame();
        page.glyph = Glyph::Font(id);
        warm.get(&device, &page, &mut |_: &GlyphKey| {
            Some(Bitmap {
                width: 128,
                height: 64,
                left: 0,
                top: 0,
                pixels: vec![0; 128 * 64].into(),
            })
        })
        .unwrap();
    }
    assert!(!frame(&mut painter, &mut warm));
    assert_eq!(
        read_pixels(&device, &queue, &target, w, h, backend).unwrap(),
        pixels
    );
    painter.set_scale(1.5);
    assert!(frame(&mut painter, &mut warm));
    assert_eq!(calls.get(), 5);
    painter.set_scale(1.);
    assert!(frame(&mut painter, &mut warm));
    assert_eq!(calls.get(), 5, "the original strike survived the zoom");
    assert_eq!(
        read_pixels(&device, &queue, &target, w, h, backend).unwrap(),
        pixels
    );
    let srgb = wgpu::TextureFormat::Rgba8UnormSrgb;
    let target = texture(srgb);
    let mut painter = Painter::new(&device, &queue, &warm, srgb, source(), 1.);
    warm.begin_frame();
    painter.paint(
        &device,
        &queue,
        &mut warm,
        &target.create_view(&Default::default()),
        (w, h),
        &view,
        None,
        Chrome::at_start(true),
    );
    let encoded = read_pixels(&device, &queue, &target, w, h, backend).unwrap();
    for rgb in [[236, 236, 236, 255], [32, 128, 192, 255]] {
        assert!(
            encoded.as_chunks::<4>().0.contains(&rgb),
            "sRGB target encoded {rgb:?}"
        );
    }
    assert_eq!(calls.get(), 5);
    warm.finish_persistence().unwrap();
    std::fs::remove_dir_all(base).unwrap();
}

//! Exercises the production preparation, retained raster and composition.
use super::{
    BLACK, TestConsole, advance_at, cell_origin, compare::pending_reference, headless_device,
    known_grid, pixel, term,
};
use crate::paint::TestPath;
use crate::scene::{self, PostPass};
use crate::snapshot::{FORMAT, read_level, turned_scene};
use xiu_core::scene::{Chord, Input, Pose};
use xiu_draw::HeadlessDevice;
use xiu_term::Term;

const BUDGET: usize = 5 * 512 * 512;
const RED: [u8; 4] = [255, 95, 87, 255];

#[test]
fn scene_flat_reset_restores_every_texel_and_the_direct_pixel_oracle() {
    let Some(gpu) = headless_device() else { return };
    let t = known_grid();
    for scale in [1., 1.5, 2.] {
        let mut frame = TestConsole::new(&gpu, &t, scale, BUDGET);
        frame.full_frame(&gpu, &t, Default::default());
        let flat = frame.pixels(&gpu, false);
        let ink = frame.pixels(&gpu, true);
        let mut oracle = TestConsole::new(&gpu, &t, scale, BUDGET);
        oracle.painter.path = TestPath::Direct;
        oracle.paint(&gpu, &t);
        let direct = oracle.pixels(&gpu, false);
        for (i, (actual, expected)) in flat.iter().zip(direct).enumerate() {
            let edge = (1..255).contains(&ink[(i / 4) * 4 + 3]);
            assert!(
                actual.abs_diff(expected) <= u8::from(edge),
                "direct channel {i} at scale {scale}"
            );
        }
        let mut controls = turned_scene();
        frame.painter.set_scene(controls.pose(), true);
        frame.full_frame(&gpu, &t, Default::default());
        assert_ne!(frame.painter.console_texture().width(), frame.size.0);
        assert!(frame.pixels(&gpu, false) != flat);
        assert!(controls.input(Input::Digit0, Chord::CtrlShift, false));
        frame.painter.set_scene(controls.pose(), false);
        frame.full_frame(&gpu, &t, Default::default());
        assert_eq!(frame.painter.recorded.mip_passes, 0);
        assert!(
            ink == frame.pixels(&gpu, true),
            "reset changed the native console at {scale}"
        );
        let reset = frame.pixels(&gpu, false);
        assert!(flat == reset, "reset changed the frame at {scale}");
        let centre = (14. * scale) as u32;
        assert_eq!(pixel(&reset, frame.size.0, centre, centre), RED);
        if scale == 1. {
            pending_reference(&gpu, "scene-flat-reset", frame.size, &reset);
        }
    }
}

fn labelled() -> Term {
    let mut grid = term(24, 10);
    grid.advance(b"\x1b[?25l");
    for row in 0..10 {
        let line = format!("\x1b[48;2;28;86;138m          R{row}\x1b[48;2;157;66;32m            ");
        advance_at(&mut grid, row, &line);
    }
    grid
}

fn mip(gpu: &HeadlessDevice, frame: &TestConsole) -> Vec<u8> {
    let t = frame.painter.console_texture();
    read_level(
        &gpu.device,
        &gpu.queue,
        t,
        (t.width() / 2, t.height() / 2),
        1,
        gpu.backend,
    )
    .unwrap()
}

// Probe a rasterized pixel centre, then send that very point to the inverse.
fn sample(frame: &TestConsole, pixels: &[u8], row: usize, col: usize) -> [u8; 4] {
    let (camera, grid) = frame.painter.recorded.presented.unwrap();
    let (x, y) = cell_origin(row, col, grid.cell, grid.margins);
    let (u, v) = (
        f64::from(x + grid.cell.width / 2) / f64::from(frame.size.0),
        f64::from(y + grid.cell.height / 2) / f64::from(frame.size.1),
    );
    let (x, y) = camera.project((u, v)).unwrap();
    let point = (x.floor() + 0.5, y.floor() + 0.5);
    assert_eq!(camera.cell_at(point, grid), Some((row, col)), "{point:?}");
    pixel(pixels, frame.size.0, x as u32, y as u32)
}

const LEFT: [u8; 4] = [28, 86, 138, 255];
const RIGHT: [u8; 4] = [157, 66, 32, 255];

#[test]
fn scene_turned_back_refreshes_stale_mips_once_without_reuploading_rows() {
    let Some(gpu) = headless_device() else { return };
    let mut grid = labelled();
    let mut frame = TestConsole::new(&gpu, &grid, 1., BUDGET);
    frame.paint(&gpu, &grid);
    let mut controls = turned_scene();
    frame.painter.set_scene(controls.pose(), false);
    frame.paint(&gpu, &grid);
    let before = mip(&gpu, &frame);
    frame.painter.set_scene(Pose::FLAT, false);
    advance_at(&mut grid, 5, "\x1b[48;2;11;180;40m         ");
    frame.paint(&gpu, &grid);
    assert_eq!(frame.painter.recorded.mip_passes, 0);
    assert!(
        frame.painter.recorded.row_uploads > 0
            && frame.painter.recorded.row_uploads < grid.rows() * 3
    );
    let native = frame.pixels(&gpu, true);
    frame.painter.set_scene(controls.pose(), false);
    frame.full_frame(&gpu, &grid, Default::default());
    assert_eq!(
        frame.painter.recorded.mip_passes,
        frame.size.0.ilog2() as usize
    );
    assert!(
        before != mip(&gpu, &frame),
        "stale first mip after a flat edit"
    );
    let image = frame.pixels(&gpu, false);
    for (row, col, expected) in [
        (2, 0, LEFT),
        (5, 4, [11, 180, 40, 255]),
        (7, 20, RIGHT),
        (1, 23, RIGHT),
    ] {
        assert_eq!(sample(&frame, &image, row, col), expected);
    }
    let (camera, grid_layout) = frame.painter.recorded.presented.unwrap();
    assert_eq!(camera.cell_at((3., 90.), grid_layout), None);
    assert_eq!(pixel(&image, frame.size.0, 3, 90), BLACK);
    assert_eq!(pixel(&image, frame.size.0, 14, 14), RED);
    frame.painter.force_nearest = true;
    frame.full_frame(&gpu, &grid, Default::default());
    assert!(
        frame.pixels(&gpu, false) != image,
        "turning still uses nearest"
    );
    frame.painter.force_nearest = false;
    pending_reference(&gpu, "scene-turned-back", frame.size, &image);
    for lines in [-1., -2., 0.5] {
        controls.input(Input::Wheel(lines), Chord::Ctrl, false);
        frame.painter.set_scene(controls.pose(), false);
        frame.paint(&gpu, &grid);
        let r = &frame.painter.recorded;
        assert_eq!(
            (
                r.row_uploads,
                r.lookups,
                r.symbol_uploads,
                r.mip_passes,
                r.uniform_writes
            ),
            (0, 0, 0, 0, 1)
        );
        assert!(native == frame.pixels(&gpu, true));
    }
    frame.paint(&gpu, &grid);
    assert_eq!(frame.painter.recorded.uniform_writes, 0);
}

#[test]
fn scene_near_refresh_scales_ink_and_partial_row_scissors_without_moving_hits() {
    let Some(gpu) = headless_device() else { return };
    let mut grid = labelled();
    let mut frame = TestConsole::new(&gpu, &grid, 1., BUDGET);
    frame.paint(&gpu, &grid);
    let mut controls = turned_scene();
    controls.input(Input::Wheel(8.), Chord::Ctrl, false);
    frame.painter.set_scene(controls.pose(), false);
    frame.paint(&gpu, &grid);
    assert_eq!(frame.painter.console_texture().width(), frame.size.0);
    frame.painter.set_scene(controls.pose(), true);
    frame.paint(&gpu, &grid);
    let (camera, layout) = frame.painter.recorded.presented.unwrap();
    let (w, h) = scene::raster_size(&camera, gpu.device.limits().max_texture_dimension_2d).unwrap();
    assert!(w > frame.size.0 && h > frame.size.1);
    assert_eq!((layout.cols, layout.rows), (24, 10));
    assert_eq!(layout.cell, frame.painter.cell());
    let texture = frame.painter.console_texture();
    assert_eq!((texture.width(), texture.height()), (w, h));
    assert_eq!(scene::raster_size(&camera, 128), Some((128, 128)));
    let ratio =
        (f64::from(w) / f64::from(frame.size.0)).max(f64::from(h) / f64::from(frame.size.1));
    assert_eq!(
        frame.painter.recorded.glyph_size,
        Some([(10. * ratio).ceil() as u16, (14. * ratio).ceil() as u16])
    );
    let image = frame.pixels(&gpu, false);
    assert_eq!(sample(&frame, &image, 4, 7), LEFT);
    assert_eq!(sample(&frame, &image, 4, 16), RIGHT);
    // The R in R4 spans x=141..154, y=165..190. Its 13x25 quad
    // must sample the full 19x26 mask. A cropped UV reads background here.
    assert_eq!((w, h), (335, 328));
    assert_eq!(
        pixel(&frame.pixels(&gpu, true), w, 147, 184),
        [196, 196, 196, 255]
    );
    pending_reference(&gpu, "scene-near-refresh", frame.size, &image);

    // The old line was opaque. Every edge of the scissored clear must
    // coincide with the unchanged neighbouring rows at fractional ratios.
    advance_at(&mut grid, 4, "\x1b[0m\x1b[2K");
    frame.paint(&gpu, &grid);
    assert!(frame.painter.recorded.mip_passes > 0);
    assert!(frame.painter.recorded.row_uploads < grid.rows() * 3);
    let mut fresh = TestConsole::new(&gpu, &grid, 1., BUDGET);
    fresh.painter.set_scene(controls.pose(), true);
    fresh.paint(&gpu, &grid);
    let partial = frame.pixels(&gpu, true);
    let complete = fresh.pixels(&gpu, true);
    for (i, (a, b)) in partial
        .as_chunks::<4>()
        .0
        .iter()
        .zip(complete.as_chunks::<4>().0)
        .enumerate()
    {
        assert_eq!(
            a,
            b,
            "partial repaint at ({},{})",
            i as u32 % w,
            i as u32 / w
        );
    }
    assert!(
        fresh.pixels(&gpu, false) == frame.pixels(&gpu, false),
        "stale filtered pixels"
    );
}

#[test]
fn scene_resize_keeps_the_presented_grid_until_the_terminal_catches_up() {
    use crate::snapshot::snapshot_texture;
    let Some(gpu) = headless_device() else { return };
    let mut t = labelled();
    let mut frame = TestConsole::new(&gpu, &t, 1., BUDGET);
    frame.painter.set_scene(turned_scene().pose(), true);
    frame.paint(&gpu, &t);
    let old = frame.painter.console_texture().clone();
    frame.size = (312, 209);
    frame.target = snapshot_texture(&gpu.device, FORMAT, 312, 209);
    frame.paint(&gpu, &t);
    let (camera, grid) = frame.painter.submitted.unwrap();
    assert_eq!((grid.cols, grid.rows), (24, 10));
    assert_eq!(frame.painter.grid(frame.size), (30, 12));
    let new = frame.painter.console_texture();
    assert_ne!(&old, new);
    assert_eq!(
        Some((new.width(), new.height())),
        scene::raster_size(&camera, u32::MAX)
    );
    let point = camera.project((271. / 312., 55. / 209.)).unwrap();
    assert_eq!(camera.cell_at(point, grid), None);
    t.resize(30, 12);
    frame.paint(&gpu, &t);
    let (camera, grid) = frame.painter.submitted.unwrap();
    assert_eq!(camera.cell_at(point, grid), Some((1, 26)));
}

// A second quad at the panel centre's depth cuts across the turned grid.
fn depth_probe(gpu: &HeadlessDevice) -> wgpu::RenderPipeline {
    let shader = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("overlap probe"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
        @vertex fn vs(@builtin(vertex_index) i:u32) -> @builtin(position) vec4f {
            let uv = vec2f(f32(i & 1u), f32(i >> 1u));
            return vec4f(2. * uv - 1., (10. / 9.95) * (1. - 0.05 / 1.5), 1.);
        }
        @fragment fn fs() -> @location(0) vec4f { return vec4f(0., 1., 1., 1.); }
        "#
                .into(),
            ),
        });
    gpu.device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("overlap probe"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(FORMAT.into())],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: Some(scene::depth_state()),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
}

// Snapshot targets have COPY_SRC, unlike a normal swap chain.
struct Capture(wgpu::Texture);
impl PostPass for Capture {
    fn record(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        encoder.copy_texture_to_texture(
            target.texture().as_image_copy(),
            self.0.as_image_copy(),
            self.0.size(),
        );
    }
}

#[test]
fn scene_depth_chrome_occludes_the_far_edge_and_draws_symbols_after_the_hook() {
    let Some(gpu) = headless_device() else { return };
    let grid = labelled();
    let mut frame = TestConsole::new(&gpu, &grid, 1., BUDGET);
    let copy = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("post-pass inspection"),
        size: frame.target.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    frame.painter.depth_probe = Some(depth_probe(&gpu));
    frame
        .painter
        .set_post_pass(Some(Box::new(Capture(copy.clone()))));
    frame.painter.set_scene(turned_scene().pose(), true);
    frame.full_frame(&gpu, &grid, Default::default());
    let panel = read_level(&gpu.device, &gpu.queue, &copy, frame.size, 0, gpu.backend).unwrap();
    let image = frame.pixels(&gpu, false);
    let cyan = [0, 255, 255, 255];
    for rgba in [&panel, &image] {
        assert_eq!(sample(&frame, rgba, 4, 4), cyan);
        assert_eq!(sample(&frame, rgba, 4, 19), RIGHT);
    }
    assert_eq!(pixel(&panel, frame.size.0, 14, 14), cyan);
    assert_eq!(pixel(&image, frame.size.0, 14, 14), RED);
    pending_reference(&gpu, "scene-depth-chrome", frame.size, &image);
}

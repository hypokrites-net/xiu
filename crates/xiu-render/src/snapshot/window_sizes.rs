//! A window that is pulled through every shape, down to one that has no room for its row of tabs or for a single cell,
//! while its text is switched on and off over a see-through ground. No frame may panic or be refused.
use super::snapshot_texture;
use crate::{CellLook, Errors, Glass, Place, TabBars, TabLabel, TermExtras, Widgets, fonts};
use xiu_core::controls::{Chrome, RowAt};
use xiu_core::overlay::{Beam, Moment};
use xiu_glyphs::{GlyphCache, SharedDevice};
use xiu_term::{Config, Term};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const WIDTHS: [u32; 10] = [706, 1, 41, 9, 1200, 2, 120, 33, 706, 260];
const HEIGHTS: [u32; 8] = [1784, 1, 40, 13, 900, 2, 1784, 75];

/// How many frames were drawn.
fn pulled(device: &SharedDevice, queue: &wgpu::Queue, scale: f64) -> usize {
    let errors = Errors::watch(device);
    let mut cache = GlyphCache::for_renderer(device, queue);
    let glyphs = Box::new(fonts::system_glyphs(scale));
    let mut painter = super::Painter::new(device, queue, &cache, FORMAT, glyphs, scale);
    painter.set_tab_bars(true);
    let mut term = Term::new(Config {
        cols: 80,
        rows: 24,
        ..Config::default()
    });
    // A program with a ground of its own that it says again for each cell, wide letters, and one that is composed.
    let line = "\x1b[48;2;40;42;54m \u{4fee} e\u{301} \u{2500}\u{2588} text \x1b[7mturned\x1b[27m ";
    term.advance(format!("\x1b]11;#282a36\x1b\\{}", line.repeat(60)).as_bytes());
    let many: Vec<TabLabel<'_>> = (1..=40)
        .map(|id| TabLabel {
            id,
            title: "a shell with a long name",
            url: "",
            state: if id % 3 == 0 { "asks" } else { "running" },
            place: [Place::Here, Place::Remote, Place::RemoteNamed][id as usize % 3],
        })
        .collect();
    let menu = xiu_core::menu::window_menu();
    let mut frames = 0;
    for (i, height) in HEIGHTS.into_iter().enumerate() {
        for (j, width) in WIDTHS.into_iter().enumerate() {
            let size = (width, height);
            let texture = snapshot_texture(device, FORMAT, width, height);
            let target = texture.create_view(&Default::default());
            painter.set_row_at(if j % 2 == 0 {
                RowAt::Bottom
            } else {
                RowAt::Top
            });
            painter.set_glass(Glass::new([30, 100, 65][i % 3], j % 2 == 0, true));
            if j % 3 != 0 {
                // Otherwise the program has not heard of the new size yet.
                let (cols, rows) = painter.grid(size);
                term.resize(cols.max(1), rows.max(1));
            }
            let levels = [None, Some(0.), Some(0.02), Some(0.4), Some(0.97), None];
            for (k, level) in levels.into_iter().enumerate() {
                painter.set_tube(level.map(|level| Moment {
                    level,
                    beam: Beam::at(k % 2 == 0, level, frames as u64),
                }));
                cache.begin_frame();
                let look = CellLook {
                    identity: 1,
                    ..CellLook::LINE_SHELL
                };
                let extras = TermExtras::default();
                let prepared =
                    painter.prepare_viewport(device, queue, &mut cache, size, &term, look, &extras);
                let chrome = Chrome::at_start(true);
                painter.paint_prepared(device, queue, &target, size, prepared, None, chrome);
                let layout = crate::menu_layout(&menu, size, painter.cell(), scale);
                let widgets = Widgets {
                    tabs: Some(TabBars {
                        tabs: &many[..[0, 1, 40][k % 3]],
                        active: [0, 1, 40][k % 3],
                        news: true,
                        address: (k == 4).then_some("ssh://somebody@a-computer.example"),
                        message: Some("a message that is longer than a narrow window"),
                        ..Default::default()
                    }),
                    menu: (k == 5).then_some((&menu, &layout)),
                    title: Some("a title that is longer than a narrow window"),
                    find: (k == 3).then_some("Find: a word"),
                    sign: Some("Opacity 30 %"),
                    frames: Some(" 60 fps  4.1 ms"),
                    flash: k == 1,
                    ..Default::default()
                };
                painter.paint_widgets(device, queue, &mut cache, &target, size, widgets);
                frames += 1;
                if let Some(error) = errors.take() {
                    panic!("{size:?} at {scale}, {level:?}: {error}");
                }
            }
        }
    }
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    assert!(errors.take().is_none());
    frames
}

#[test]
fn a_window_of_any_size_is_drawn_without_an_error() {
    let (device, queue) = wgpu::Device::noop(&Default::default());
    let device = SharedDevice::new(device);
    for scale in [1., 1.25, 2.] {
        let frames = pulled(&device, &queue, scale);
        assert_eq!(frames, WIDTHS.len() * HEIGHTS.len() * 6);
    }
}

#[test]
fn a_real_device_draws_a_window_of_any_size_without_an_error() {
    let Some(gpu) = xiu_draw::headless_device() else {
        return;
    };
    let frames = pulled(&gpu.device, &gpu.queue, 1.25);
    println!("{frames} frames");
}

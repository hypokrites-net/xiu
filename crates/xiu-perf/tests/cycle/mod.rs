//! Tabs opened, filled past their limits, resized and closed over one renderer, without a window: the workload of
//! the memory test and of the `memory` example, which measures the process.
//!
//! The renderer is the app's own (system fonts, painter and glyph atlas) on wgpu's no-op device, so what a graphics
//! driver holds is not in here. The atlas counter says what its textures would take.
use std::sync::Arc;
use xiu_core::controls::Chrome;
use xiu_glyphs::{AtlasMemory, GlyphCache, SharedDevice};
use xiu_render::paint::{PaintInput, Painter};
use xiu_render::{CellLook, fonts};
use xiu_term::scrollback::{Budget, ROWS_MAX};
use xiu_term::{Config, MAX_COLS, Memory, Term};

const SIZE: (u32, u32) = (1600, 900);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const ROWS: usize = 40;

/// One window's tabs and their limits.
#[derive(Clone, Copy)]
pub struct Limits {
    pub tabs: usize,
    /// Lines of each wide kind. Prompts are always enough to replace every row.
    pub lines: usize,
    pub tab_bytes: usize,
    pub shared_bytes: usize,
}

/// What the owners count at one moment.
#[derive(Clone, Copy, Debug, Default)]
pub struct Level {
    /// Every tab's parts added up.
    pub tabs: Memory,
    /// What the shared limit goes by.
    pub shared: usize,
    pub atlas: AtlasMemory,
}

impl Level {
    pub fn main_memory(&self) -> usize {
        let t = self.tabs;
        t.history + t.history_index + t.cells + t.clusters + t.links + self.atlas.bitmaps
    }
}

pub struct Window {
    device: SharedDevice,
    queue: wgpu::Queue,
    cache: GlyphCache,
    painter: Painter,
    target: wgpu::TextureView,
}

impl Window {
    pub fn open() -> Self {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let device = Arc::new(device);
        let cache = GlyphCache::for_renderer(&device, &queue);
        let glyphs = Box::new(fonts::system_glyphs(1.));
        let painter = Painter::new(&device, &queue, &cache, FORMAT, glyphs, 1.);
        let target = device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: SIZE.0,
                    height: SIZE.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Window {
            device,
            queue,
            cache,
            painter,
            target,
        }
    }

    pub fn atlas(&self) -> AtlasMemory {
        self.cache.memory()
    }

    fn paint(&mut self, term: &Term) {
        self.cache.begin_frame();
        self.painter.paint(
            &self.device,
            &self.queue,
            &mut self.cache,
            &self.target,
            SIZE,
            PaintInput::Term(term, CellLook::LINE_SHELL),
            None,
            Chrome::at_start(true),
        );
        // the staging buffers of finished uploads go back here
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the no-op device finishes");
    }

    /// One session: `see` is given what is held after every step, the last time with every tab closed. Each `cycle`
    /// draws other characters than the last, so a cache that never lets go shows as growth.
    pub fn session(&mut self, cycle: usize, limits: Limits, mut see: impl FnMut(&str, Level)) {
        let shared = Budget::new(limits.shared_bytes);
        let mut tabs: Vec<Term> = Vec::new();
        for _ in 0..limits.tabs {
            tabs.push(Term::new(Config {
                cols: MAX_COLS,
                rows: ROWS,
                scrollback_bytes: limits.tab_bytes,
                budget: Some(shared.clone()),
                ..Default::default()
            }));
        }
        let mut step = |window: &Window, tabs: &mut [Term], name: &str| {
            // as the window does between frames: a busy tab can put a quiet one over the shared limit
            tabs.iter_mut().for_each(Term::apply_budget);
            let mut level = Level {
                shared: shared.total(),
                atlas: window.atlas(),
                ..Default::default()
            };
            for m in tabs.iter().map(Term::memory) {
                level.tabs.history += m.history;
                level.tabs.history_index += m.history_index;
                level.tabs.cells += m.cells;
                level.tabs.clusters += m.clusters;
                level.tabs.links += m.links;
            }
            see(name, level);
        };
        step(self, &mut tabs, "open");
        for (name, line) in lines(cycle) {
            for i in 0..tabs.len() {
                // a read of a pty is at most 64 KiB
                let per_read = (64 << 10) / line.len();
                let read = line.repeat(per_read);
                let lines = if name == "prompts" {
                    ROWS_MAX + ROWS
                } else {
                    limits.lines
                };
                for _ in 0..lines.div_ceil(per_read) {
                    tabs[i].advance(read.as_bytes());
                }
                step(self, &mut tabs, name);
            }
        }
        for (cols, name) in [(20, "narrow"), (160, "wide"), (MAX_COLS, "widest")] {
            for i in 0..tabs.len() {
                tabs[i].resize(cols, ROWS);
                step(self, &mut tabs, name);
            }
        }
        for i in 0..tabs.len() {
            tabs[i].resize(160, ROWS);
            for frame in 0..4 {
                let text = glyphs(cycle * limits.tabs * 4 + i * 4 + frame);
                tabs[i].advance(text.as_bytes());
                self.paint(&tabs[i]);
            }
            step(self, &mut tabs, "glyphs");
        }
        // read from top to bottom, as a search does: every row at the last width
        for i in 0..tabs.len() {
            assert_eq!(
                tabs[i].scrollback().iter().count(),
                tabs[i].scrollback().len()
            );
            step(self, &mut tabs, "read");
        }
        while tabs.pop().is_some() {
            step(self, &mut tabs, "close");
        }
    }
}

/// Lines that hold much, then ones that hold little in the places the first had.
fn lines(cycle: usize) -> [(&'static str, String); 5] {
    let wide = char::from_u32(0x4e00 + (cycle * 97 % 20_000) as u32).unwrap();
    let styled: String = (0..60).map(|i| format!("\x1b[3{}mab", i % 8)).collect();
    [
        ("plain", format!("{}\r\n", "x".repeat(MAX_COLS))),
        ("styled", format!("{styled}\x1b[m\r\n")),
        (
            "clusters",
            format!("{}\r\n", "e\u{301}\u{302}".repeat(MAX_COLS / 2)),
        ),
        ("cjk", format!("{}\r\n", wide.to_string().repeat(400))),
        (
            "prompts",
            format!("\x1b]8;;https://example.org/{cycle}\x07$\x1b]8;;\x07\r\n"),
        ),
    ]
}

/// A screen of characters most grid fonts lack, no two frames alike until the ideographs run out.
fn glyphs(frame: usize) -> String {
    let mut text = String::from("\x1b[m\x1b[H\x1b[2J\x1b[?2027h");
    for i in 0..1200 {
        text.push(char::from_u32(0x4e00 + ((frame * 1200 + i) % 20_900) as u32).unwrap());
    }
    for i in 0..300 {
        text.push(char::from_u32(0x1f300 + (i % 250) as u32).unwrap());
        text.push('a');
        text.push(char::from_u32(0x300 + ((frame + i) % 0x60) as u32).unwrap());
    }
    text.push_str("\u{1f469}\u{200d}\u{1f4bb}\u{1f1e8}\u{1f1ed}\x1b[1mbold\x1b[3mitalic\x1b[m");
    text
}

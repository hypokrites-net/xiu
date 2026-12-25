//! Deterministic masks and a real offscreen painter shared by console tests.
use super::*;
use crate::cells::CellLook;
use crate::glyphs::{Face, Fallback, FontSource, Layered, MissingBoxes};
use std::{cell::Cell, rc::Rc};
use xiu_core::grid::CellSize;
use xiu_glyphs::{GlyphCache, face_hash};
use xiu_term::{Config, Term};

pub(crate) struct StandIn(pub(crate) f64);

impl FontSource for StandIn {
    fn cell(&self) -> CellSize {
        CellSize {
            width: (10. * self.0).round() as u32,
            height: (14. * self.0).round() as u32,
        }
    }
    fn set_scale(&mut self, scale: f64) {
        self.0 = scale;
    }
    fn grid_face(&self) -> ([u8; 32], u32) {
        (face_hash(b"xiu console test bitmap"), 0)
    }
    fn source(&mut self, label: &str) -> Option<[u8; 32]> {
        self.source_for(label, Face::Regular)
    }
    fn source_for(&mut self, _: &str, face: Face) -> Option<[u8; 32]> {
        Some(face_hash(&[face as u8]))
    }
    fn baseline(&self) -> i32 {
        self.cell().height as i32 - 2
    }
    fn draw(&mut self, label: &str, w: u16, h: u16) -> Option<Vec<u8>> {
        self.draw_for(label, w, h, Face::Regular)
    }
    fn draw_for(&mut self, label: &str, w: u16, h: u16, face: Face) -> Option<Vec<u8>> {
        // Mix every scalar, including combining marks. The first two interior pixels on
        // scanline 2 encode the face; the centre is a fully covered colour sample.
        let bits = label
            .chars()
            .fold(0u32, |bits, c| bits.rotate_left(7) ^ c as u32);
        let mut mask = vec![0; usize::from(w) * usize::from(h)];
        for y in 1..h.saturating_sub(1) {
            for x in 1..w.saturating_sub(1) {
                let coverage = if (x, y) == (w / 2, h / 2) {
                    255
                } else if y == 2 && x <= 2 {
                    255 * ((face as u8 >> (x - 1)) & 1)
                } else {
                    let shift = (3 * u32::from(y) + u32::from(x) + face as u32) % 32;
                    [0, 96, 255, 255][(bits.rotate_right(shift) & 3) as usize]
                };
                mask[usize::from(y) * usize::from(w) + usize::from(x)] = coverage;
            }
        }
        Some(mask)
    }
    fn describe(&self) -> String {
        "fixed code-point and face bits".into()
    }
}

/// A real missing-box fallback, counted at the point its bitmap is requested.
struct CountBoxes {
    boxes: MissingBoxes,
    count: Rc<Cell<usize>>,
}

impl GlyphSource for CountBoxes {
    fn cell(&self) -> CellSize {
        self.boxes.cell()
    }
    fn set_scale(&mut self, scale: f64) {
        self.boxes.set_scale(scale);
    }
    fn rasterize(&mut self, label: &str, w: u16, h: u16) -> Vec<u8> {
        self.count.set(self.count.get() + 1);
        self.boxes.rasterize(label, w, h)
    }
    fn describe(&self) -> String {
        self.boxes.describe()
    }
}

impl Fallback for CountBoxes {
    fn set_baseline(&mut self, baseline: Option<i32>) {
        self.boxes.set_baseline(baseline);
    }
}

pub(crate) fn term(cols: usize, rows: usize) -> Term {
    Term::new(Config {
        cols,
        rows,
        ..Config::default()
    })
}

pub(crate) struct TestConsole {
    pub(crate) painter: Painter,
    pub(crate) cache: GlyphCache,
    pub(crate) size: (u32, u32),
    pub(crate) target: wgpu::Texture,
    boxes: Rc<Cell<usize>>,
}

impl TestConsole {
    pub(crate) fn new(gpu: &HeadlessDevice, term: &Term, scale: f64, budget: usize) -> Self {
        let cache = GlyphCache::new(&gpu.device, &gpu.queue, budget).unwrap();
        Self::with_cache(gpu, term, scale, cache)
    }

    pub(crate) fn with_cache(
        gpu: &HeadlessDevice,
        term: &Term,
        scale: f64,
        cache: GlyphCache,
    ) -> Self {
        let boxes = Rc::new(Cell::new(0));
        // Layered's rasterize_for and draw_bitmap_for pass the requested face to draw_for.
        let source = Layered::new(
            Some(StandIn(scale)),
            CountBoxes {
                boxes: MissingBoxes::new(scale),
                count: boxes.clone(),
            },
        );
        Self::with_glyphs(gpu, term, scale, cache, Box::new(source), boxes)
    }

    /// With the letters of `source`: the stand-in's for a reference, a font's for a picture to
    /// look at.
    pub(crate) fn with_glyphs(
        gpu: &HeadlessDevice,
        term: &Term,
        scale: f64,
        cache: GlyphCache,
        source: Box<dyn GlyphSource>,
        boxes: Rc<Cell<usize>>,
    ) -> Self {
        let mut painter = Painter::new(&gpu.device, &gpu.queue, &cache, FORMAT, source, scale);
        painter.set_anisotropy(gpu.anisotropy);
        let cell = painter.cell();
        let margins = painter.margins();
        let size = (
            margins.left + term.cols() as u32 * cell.width + margins.right,
            margins.top + term.rows() as u32 * cell.height + margins.bottom,
        );
        let target = snapshot_texture(&gpu.device, FORMAT, size.0, size.1);
        Self {
            painter,
            cache,
            size,
            target,
            boxes,
        }
    }

    pub(crate) fn paint(&mut self, gpu: &HeadlessDevice, term: &Term) {
        self.cache.begin_frame();
        self.painter.paint_term(
            &gpu.device,
            &gpu.queue,
            &mut self.cache,
            &self.target.create_view(&Default::default()),
            self.size,
            term,
            CellLook {
                identity: 1,
                ..CellLook::LINE_SHELL
            },
            None,
            Chrome::at_start(true),
        );
        assert_eq!(
            self.painter.unresolved_glyphs(),
            (0, 0),
            "all visible glyphs must fit and resolve"
        );
        assert_eq!(
            self.boxes.get(),
            0,
            "the stand-in covers every requested glyph"
        );
    }

    pub(crate) fn pixels(&self, gpu: &HeadlessDevice, console: bool) -> Vec<u8> {
        let texture = if console {
            self.painter.console_texture()
        } else {
            &self.target
        };
        read_pixels(
            &gpu.device,
            &gpu.queue,
            texture,
            texture.width(),
            texture.height(),
            gpu.backend,
        )
        .unwrap()
    }

    /// The complete offscreen frame, including the same post-panel chrome pass
    /// used after optional page drawing on a window surface.
    pub(crate) fn full_frame(
        &mut self,
        gpu: &HeadlessDevice,
        grid: &Term,
        widgets: crate::Widgets<'_>,
    ) {
        self.viewport_frame(gpu, grid, &Default::default(), widgets);
    }

    pub(crate) fn viewport_frame(
        &mut self,
        gpu: &HeadlessDevice,
        grid: &Term,
        extras: &crate::TermExtras,
        widgets: crate::Widgets<'_>,
    ) {
        self.cache.begin_frame();
        let target = self.target.create_view(&Default::default());
        let prepared = self.painter.prepare_viewport(
            &gpu.device,
            &gpu.queue,
            &mut self.cache,
            self.size,
            grid,
            CellLook {
                identity: 1,
                ..CellLook::LINE_SHELL
            },
            extras,
        );
        self.painter.paint_prepared(
            &gpu.device,
            &gpu.queue,
            &target,
            self.size,
            prepared,
            None,
            Chrome::at_start(true),
        );
        self.painter.paint_widgets(
            &gpu.device,
            &gpu.queue,
            &mut self.cache,
            &target,
            self.size,
            widgets,
        );
        assert_eq!(self.painter.unresolved_glyphs(), (0, 0));
        assert_eq!(self.boxes.get(), 0);
    }
}

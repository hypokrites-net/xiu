//! How the page gets to another place: in one go, or along a short way, and by the bar at its right edge.
use super::input::Interactive;
use super::*;

/// How long the way to a new place takes.
const WAY_MS: f32 = 120.;
/// How soon the next step may come. The screen says how many are seen.
const STEP_MS: u64 = 4;

/// The thumb of the bar, in CSS pixels of the window.
const THUMB: f32 = 8.;
const BESIDE: f32 = 2.;
const LEAST: f32 = 24.;
/// From the right edge, what of the window takes hold of the bar.
const GRAB: f32 = 16.;

pub(super) struct Way {
    from: [f32; 2],
    to: [f32; 2],
    start: u64,
}

impl Way {
    /// Quick at first and slow at the end. None when it is over.
    fn at(&self, now: u64) -> Option<[f32; 2]> {
        let part = now.saturating_sub(self.start) as f32 / WAY_MS;
        let left = (1. - part).powi(3);
        let between = |axis: usize| self.to[axis] - (self.to[axis] - self.from[axis]) * left;
        (part < 1.).then(|| [between(0), between(1)])
    }
}

/// The bar of a page that is taller than its window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bar {
    /// Where the thumb is in the window.
    pub thumb: Rect,
    /// How far the page goes for a pixel of the thumb.
    pub ratio: f32,
}

impl Bar {
    fn new([width, height]: [f32; 2], whole: f32, at: f32) -> Option<Self> {
        let hidden = whole - height;
        if hidden < 1. || height <= 0. {
            return None;
        }
        let long = (height * height / whole).max(LEAST).min(height);
        let room = height - long;
        let thumb = Rect::new(
            width - THUMB - BESIDE,
            room * (at / hidden).clamp(0., 1.),
            THUMB,
            long,
        );
        let ratio = if room > 0. { hidden / room } else { 0. };
        Some(Self { thumb, ratio })
    }

    /// Whether a point of the window is on the bar, thumb or not.
    pub fn takes(&self, x: f32) -> bool {
        x >= self.thumb.x + THUMB + BESIDE - GRAB
    }

    /// Seen on a light page and on a dark one.
    pub fn colour(held: bool) -> Color {
        Color::rgba(128, 128, 128, if held { 230 } else { 160 })
    }
}

impl<T: TextSystem + GlyphRasterizer + Send> LocalPage<T> {
    /// The place where the page is, or where it is going to be.
    pub(super) fn aim(&self) -> [f32; 2] {
        self.way.as_ref().map_or(self.origin, |way| way.to)
    }

    /// Sets off for another place. With less motion it is there at once.
    pub(super) fn glide(&mut self, to: [f32; 2]) -> bool {
        let Some(to) = self.within(to) else {
            return false;
        };
        if self.session.viewport().reduced_motion {
            return self.pan(to);
        }
        self.way = (to != self.origin).then_some(Way {
            from: self.origin,
            to,
            start: self.clock.now,
        });
        self.way.is_some()
    }

    /// Goes on along the way. Whether the page moved, and when the next step is due.
    pub(super) fn step_on(&mut self, moves: bool) -> (bool, Option<u64>) {
        let now = self.clock.now;
        let Some(way) = self.way.take() else {
            return (false, None);
        };
        let Some(at) = way.at(now).filter(|_| moves) else {
            return (self.pan(way.to), None);
        };
        // Between two pixels everything would be drawn a little softer than at rest.
        let scale = self.viewport().device_pixel_ratio;
        let moved = self.pan(at.map(|v| (v * scale).round() / scale));
        self.way = Some(way);
        (moved, Some(now + STEP_MS))
    }

    /// Whether the page lets its window show a bar. Asked after each layout.
    pub(super) fn ask_bar(&mut self) {
        let doc = self.session.document();
        let mut nodes = (0..doc.len()).filter_map(|i| doc.node_id(i));
        let html = nodes.find(|&n| doc.is_html_element(n, "html"));
        let engine = &mut self.fonts.engine;
        self.bar = html.is_some_and(|html| {
            engine.resolved_value(&mut self.session, html, None, "scrollbar-width") != "none"
        });
    }

    pub(super) fn bar_now(&self) -> Option<Bar> {
        let v = self.viewport();
        let whole = self.document_size()[1];
        self.bar
            .then(|| Bar::new([v.width, v.height], whole, self.origin[1]))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::tests::{Folder, written};
    use crate::page::web::tests::{SCREEN_FORMAT, pixels, screen};
    use crate::tab::scroll::Motion;
    use xiu_draw::{GlyphCache, headless_device};

    /// The bar lies over the page at the edge of the window and changes nothing else, at each scale. A page that hides
    /// it has none.
    #[test]
    fn the_bar_is_drawn_at_the_edge_of_a_long_page_that_lets_it() {
        let Some(gpu) = headless_device() else {
            return;
        };
        let tmp = Folder::new();
        for scale in [1., 2.] {
            let size = [320, 128];
            let css = size.map(|side| side as f32 / scale);
            let [hidden, shown] = ["none", "auto"].map(|bar| {
                let html = format!(
                    "<style>html {{scrollbar-width:{bar}}} body {{margin:0;background:#ace}}</style>
                    <div style='height:900px'></div>"
                );
                let source = written(&tmp.page(&html));
                let mut page =
                    xiu_render::page::Page::shared(source.clone(), 0., &gpu.device, &gpu.queue);
                let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
                let target = screen(&gpu.device, size);
                let view = target.create_view(&Default::default());
                let mut frame = || {
                    cache.begin_frame();
                    let whole = (size[0], size[1]);
                    page.draw(
                        &gpu.device,
                        &gpu.queue,
                        &mut cache,
                        &view,
                        SCREEN_FORMAT,
                        whole,
                        (0, 0),
                        scale,
                        false,
                    )
                    .unwrap();
                    pixels(&gpu, &target)
                };
                let start = frame();
                source.lock().unwrap().set_scroll([0., 900. - css[1]]);
                [start, frame()]
            });
            for (end, (hidden, shown)) in hidden.iter().zip(&shown).enumerate() {
                let apart = |x: u32, y: u32| {
                    let i = ((y * size[0] + x) * 4) as usize;
                    hidden[i..i + 4] != shown[i..i + 4]
                };
                let all = |x: u32| (0..size[1]).filter(|&y| apart(x, y)).count() as f32;
                let left = ((css[0] - THUMB - BESIDE) * scale) as u32;
                assert!((0..left).all(|x| all(x) == 0.));
                let middle = left + (THUMB / 2. * scale) as u32;
                assert_eq!(all(middle), LEAST * scale);
                assert!(apart(middle, [0, size[1] - 1][end]), "{end} at {scale}");
            }
        }
    }

    /// The new text can be a list of other things, and nobody asked to go down in it.
    #[test]
    fn a_page_that_is_written_anew_does_not_go_on_along_an_old_way() {
        let html = "<div style='height:3000px'>x</div>";
        for (again, at) in [(false, 300.), (true, 0.)] {
            let view = Viewport {
                reduced_motion: false,
                ..viewport(640., 300., 1.)
            };
            let source = own::Writer::fixed().write(html, view, 1).unwrap();
            let mut page = source.lock().unwrap();
            page.layout([640., 300.], 1.).unwrap();
            page.set_time(1000);
            page.send(input::Command::Scroll(Motion::PageDown));
            assert_eq!(page.origin(), Some([0.; 2]), "it only sets off");
            if again {
                page.renew(html, 2);
            }
            page.animate(true, 1200);
            assert_eq!(page.origin(), Some([0., at]));
        }
    }

    /// The thumb of a very long page can still be taken, and its ends are the ends of the page.
    #[test]
    fn the_thumb_goes_from_end_to_end_and_is_never_too_small() {
        assert_eq!(Bar::new([640., 300.], 300., 0.), None);
        assert_eq!(Bar::new([640., 300.], 200., 0.), None);
        for (whole, long) in [(600., 150.), (30_000., LEAST)] {
            let start = Bar::new([640., 300.], whole, 0.).unwrap();
            let end = Bar::new([640., 300.], whole, whole - 300.).unwrap();
            assert_eq!((start.thumb.y, start.thumb.height), (0., long));
            assert_eq!(end.thumb.y + end.thumb.height, 300.);
            let way = (end.thumb.y - start.thumb.y) * start.ratio;
            assert!((way - (whole - 300.)).abs() < 0.1, "{way}");
        }
        let bar = Bar::new([640., 300.], 600., 0.).unwrap();
        assert!(bar.takes(639.) && bar.takes(630.) && !bar.takes(620.));
    }
}

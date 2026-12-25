//! The strip and address bar stay on the window when the console tilts.
//! Keep only hit rectangles and stable ids after drawing, never session text.
use super::{CellSize, Face, Labels, Rect};
use xiu_core::controls::Stop;
use xiu_core::grid::margins;

#[derive(Clone, Copy)]
pub struct TabLabel<'a> {
    pub id: u64,
    pub title: &'a str,
    pub url: &'a str,
    pub state: &'a str,
}

#[derive(Clone, Copy)]
pub struct TabBars<'a> {
    /// Children in command order. The line shell always has its own λ button.
    pub tabs: &'a [TabLabel<'a>],
    pub active: u64,
    /// A prompt or a launch refusal takes priority over transient previews.
    pub message: Option<&'a str>,
    /// Where the keys stand, whichever tab is selected.
    pub focus: Option<Stop>,
}

#[derive(Clone, Default)]
pub struct TabHits {
    strip: Rect,
    address: Rect,
    root: Rect,
    first: usize,
    buttons: Vec<(u64, Rect)>,
}

impl TabHits {
    pub fn new(size: (u32, u32), cell: CellSize, scale: f64, bars: TabBars<'_>) -> Self {
        let mut hits = Self::default();
        hits.layout(size, cell, margins(scale).top.max(cell.height), bars);
        hits
    }

    pub(super) fn layout(
        &mut self,
        (w, h): (u32, u32),
        cell: CellSize,
        top: u32,
        bars: TabBars<'_>,
    ) {
        let top = top.min(h);
        self.strip = Rect {
            x: 0,
            y: top,
            width: w,
            height: cell.height.min(h - top),
        };
        let y = h.saturating_sub(cell.height).max(top + self.strip.height);
        self.address = Rect {
            y,
            height: h - y,
            ..self.strip
        };
        let col = cell.width.max(1);
        self.root = Rect {
            width: w.min(3 * col),
            ..self.strip
        };
        self.buttons.clear();
        // Keep λ fixed and slide a contiguous range of children around the
        // selected one. The number printed on each button stays global.
        let room = w - self.root.width;
        let n = bars.tabs.len();
        let count = n.min((room / (8 * col)).max(3) as usize);
        let active = bars
            .tabs
            .iter()
            .position(|t| t.id == bars.active)
            .unwrap_or(0);
        self.first = active.saturating_sub(count / 2).min(n - count);
        for (i, tab) in bars.tabs[self.first..].iter().take(count).enumerate() {
            let edge = |k: usize| self.root.width + (room as usize * k / count) as u32;
            self.buttons.push((
                tab.id,
                Rect {
                    x: edge(i),
                    width: edge(i + 1) - edge(i),
                    ..self.strip
                },
            ));
        }
    }

    pub fn tab_hit(&self, x: f64, y: f64) -> Option<u64> {
        if self.root.contains((x, y)) {
            return Some(0);
        }
        self.buttons
            .iter()
            .find(|(_, r)| r.contains((x, y)))
            .map(|(id, _)| *id)
    }

    pub fn address_hit(&self, x: f64, y: f64) -> bool {
        self.address.contains((x, y))
    }

    /// The strip, for a frame that shows the bars.
    pub fn strip(&self) -> Option<Rect> {
        (self.strip.height > 0).then_some(self.strip)
    }

    /// The button of the child `id`, or of λ for zero. None when the strip has no room for it.
    pub fn button(&self, id: u64) -> Option<Rect> {
        if id == 0 {
            return (self.root.height > 0).then_some(self.root);
        }
        self.buttons
            .iter()
            .find(|(tab, r)| *tab == id && r.height > 0)
            .map(|(_, r)| *r)
    }

    /// The cross at the end of a tab, drawn while the keys stand on it.
    pub fn cross(&self, id: u64, cell: CellSize) -> Option<Rect> {
        let tab = self.button(id)?;
        let width = (3 * cell.width).min(tab.width);
        Some(Rect {
            x: tab.x + tab.width - width,
            width,
            ..tab
        })
    }

    pub fn address_rect(&self) -> Rect {
        self.address
    }
}

impl Labels<'_> {
    pub(super) fn focus_edge(&mut self, rect: Rect) {
        let width = (self.cell.height / 16).max(1).min(rect.width);
        self.fill(Rect { width, ..rect }, self.palette.ring, 1.);
    }

    /// One character in the middle of `rect`.
    fn middle(&mut self, mut rect: Rect, text: &str, face: Face, ink: [u8; 3]) {
        rect.x += rect.width.saturating_sub(self.cell.width) / 2;
        rect.width = self.cell.width.min(rect.width);
        self.label(rect, text, face, ink);
    }

    fn inset(&self, rect: Rect) -> Rect {
        let pad = self.cell.width.min(rect.width / 8);
        Rect {
            x: rect.x + pad,
            width: rect.width - 2 * pad,
            ..rect
        }
    }

    // Reserve the right end before clipping the title or address to whole
    // graphemes. An SSH key warning takes precedence over the title.
    fn state(&mut self, rect: Rect, state: &str) -> Rect {
        let col = self.cell.width;
        let full = state.len() as u32 * col;
        let warning = matches!(
            state,
            "key changed" | "key refused" | "check key" | "SSH error"
        );
        let room = if warning { full } else { full + 5 * col };
        let width = if rect.width >= room {
            full
        } else {
            col.min(rect.width)
        };
        let ink = match state {
            "running" => self.palette.running,
            "failed start" => self.palette.mark,
            _ if warning => self.palette.mark,
            _ => self.palette.dim,
        };
        self.label(
            Rect {
                x: rect.x + rect.width - width,
                width,
                ..rect
            },
            if warning && width < full { "!" } else { state },
            Face::Regular,
            ink,
        );
        Rect {
            width: rect.width.saturating_sub(width + col),
            ..rect
        }
    }

    fn prefix(&mut self, mut rect: Rect, text: &str, gap: u32) -> Rect {
        self.label(rect, text, Face::Bold, self.palette.ink);
        let width = (text.len() as u32 + gap) * self.cell.width;
        rect.x += width;
        rect.width = rect.width.saturating_sub(width);
        rect
    }

    // Both bars reserve the SSH marker outside any program title, user
    // rename, address prompt or preview. Only the resolved URL decides.
    fn content(&mut self, rect: Rect, tab: &TabLabel<'_>, number: Option<&str>) -> Rect {
        let mut text = self.inset(rect);
        if tab.url.starts_with("ssh://") {
            // On a crowded strip give up padding, then the number, before
            // clipping "remote" or the compact state indicator.
            let col = self.cell.width;
            let needed = (number.map_or(0, |n| n.len() as u32 + 1) + 8) * col;
            if text.width < needed {
                text = rect;
            }
            if let Some(number) = number
                && text.width >= needed
            {
                text = self.prefix(text, number, 1);
            }
            text = self.prefix(text, "remote", u32::from(text.width >= 8 * col));
            self.state(text, tab.state)
        } else {
            text = self.state(text, tab.state);
            if let Some(number) = number {
                text = self.prefix(text, number, 1);
            }
            text
        }
    }

    /// Returns where the address bar's text went.
    pub(super) fn tab_bars(
        &mut self,
        hits: &TabHits,
        bars: TabBars<'_>,
        preview: Option<&str>,
    ) -> Rect {
        self.fill(hits.strip, self.palette.panel, 1.);
        self.fill(hits.address, self.palette.panel, 1.);
        if bars.active == 0 {
            self.fill(hits.root, self.palette.focus, 1.);
            self.focus_edge(hits.root);
        }
        self.middle(hits.root, "λ", Face::Italic, self.palette.mark);
        let mut bottom = self.inset(hits.address);
        let mut address = "λ  Root";
        for (i, &(_, button)) in hits.buttons.iter().enumerate() {
            let index = hits.first + i;
            let tab = &bars.tabs[index];
            if bars.active == tab.id {
                self.fill(button, self.palette.focus, 1.);
                self.focus_edge(button);
                bottom = self.content(hits.address, tab, None);
                address = tab.url;
            }
            let mut room = button;
            if bars.focus == Some(Stop::CloseTab(tab.id))
                && let Some(cross) = hits.cross(tab.id, self.cell)
            {
                room.width -= cross.width;
                self.middle(cross, "×", Face::Bold, self.palette.ink);
                self.outline(cross);
            }
            let number = (index + 1).to_string();
            let text = self.content(room, tab, Some(&number));
            self.label(text, tab.title, Face::Regular, self.palette.ink);
        }
        self.label(
            bottom,
            bars.message.or(preview).unwrap_or(address),
            Face::Regular,
            self.palette.ink,
        );
        let place = match bars.focus {
            Some(Stop::Tab(id)) => hits.button(id),
            Some(Stop::NewTab) => Some(hits.address),
            _ => None,
        };
        if let Some(place) = place {
            self.outline(place);
        }
        bottom
    }
}

#[cfg(test)]
mod tests {
    use super::super::{INK, MARK, RING};
    use super::*;

    #[test]
    fn ssh_bars_keep_the_remote_badge_account_and_key_warning() {
        use crate::glyphs::FontSource;
        use crate::snapshot::console_fixture::{StandIn, TestConsole, term};
        let Some(gpu) = xiu_draw::headless_device() else {
            return;
        };
        let mut scene = TestConsole::new(&gpu, &term(84, 6), 1., 5 * 512 * 512);
        scene.painter.set_tab_bars(true);
        let grid = term(84, 4);
        let (width, height) = scene.size;
        for (count, message, status, state) in [
            (1, None, None, "key changed"),
            (1, Some("URL |"), Some("preview"), "check key"),
            (1, None, Some("preview"), "key refused"),
            (10, None, None, "SSH error"),
        ] {
            let tab = TabLabel {
                id: 17,
                title: "Local",
                url: "ssh://reader@example.test:2222",
                state,
            };
            let tabs: Vec<_> = (0..count)
                .map(|i| TabLabel {
                    id: tab.id + i,
                    ..tab
                })
                .collect();
            let bars = TabBars {
                tabs: &tabs,
                active: 17,
                message,
                focus: None,
            };
            scene.full_frame(
                &gpu,
                &grid,
                crate::Widgets {
                    tabs: Some(bars),
                    status,
                    ..Default::default()
                },
            );
            let pixels = scene.pixels(&gpu, false);
            let first_active_pixel = ((35 * width + 30) * 4) as usize;
            assert_eq!(pixels[first_active_pixel..first_active_pixel + 3], RING);
            // Compare the stand-in's opaque glyph pixels to the actual bars.
            let check = |x: u32, y: u32, text: &str, face, ink: [u8; 3]| {
                for (i, c) in text.char_indices().filter(|(_, c)| *c != ' ') {
                    let mask = StandIn(1.).draw_for(&c.to_string(), 10, 14, face).unwrap();
                    for (offset, _) in mask.iter().enumerate().filter(|(_, v)| **v == 255) {
                        let px = x + i as u32 * 10 + offset as u32 % 10;
                        let py = y + offset as u32 / 10;
                        let at = ((py * width + px) * 4) as usize;
                        assert_eq!(pixels[at..at + 3], ink, "{text} at {px},{py}");
                    }
                }
            };
            let right = width - 10 - state.len() as u32 * 10;
            if count == 1 {
                check(60, 35, "remote", Face::Bold, INK);
                check(130, 35, tab.title, Face::Regular, INK);
                check(right, 35, state, Face::Regular, MARK);
            } else {
                // A compact button is only 82 pixels wide.
                check(30, 35, "remote", Face::Bold, INK);
                check(102, 35, "!", Face::Regular, MARK);
            }
            check(10, height - 14, "remote", Face::Bold, INK);
            check(
                80,
                height - 14,
                message.or(status).unwrap_or(tab.url),
                Face::Regular,
                INK,
            );
            check(right, height - 14, state, Face::Regular, MARK);
        }
    }

    #[test]
    fn strip_keeps_the_active_tab_and_both_neighbours_clickable_at_minimum_width() {
        let cell = CellSize {
            width: 10,
            height: 21,
        };
        let tabs: Vec<_> = (0..64)
            .map(|i| TabLabel {
                id: 8 + 2 * i,
                title: "console",
                url: "shell://",
                state: "running",
            })
            .collect();
        for active in [0, 8, 84, 134] {
            let bars = TabBars {
                tabs: &tabs,
                active,
                message: None,
                focus: None,
            };
            let hits = TabHits::new((240, 100), cell, 1., bars);
            let first = match active {
                0 | 8 => 8,
                134 => 130,
                _ => active - 2,
            };
            let mut seen = 0;
            for id in std::iter::once(0).chain(tabs.iter().map(|t| t.id)) {
                let Some(r) = hits.button(id) else { continue };
                let (right, bottom) = (r.x + r.width - 1, r.y + r.height - 1);
                assert_eq!(hits.tab_hit(r.x.into(), r.y.into()), Some(id));
                assert_eq!(hits.tab_hit(right.into(), bottom.into()), Some(id));
                seen += 1;
            }
            assert_eq!(seen, 4);
            assert_eq!(hits.strip().unwrap().width, 240);
            assert!(TabHits::default().strip().is_none());
            assert!(TabHits::default().button(0).is_none());
            assert_eq!(hits.tab_hit(15., 34.99), None);
            assert_eq!(hits.tab_hit(29.99, 35.), Some(0));
            assert_eq!(hits.tab_hit(30., 35.), Some(first));
            assert_eq!(hits.tab_hit(100., 55.99), Some(first + 2));
            assert_eq!(hits.tab_hit(239.99, 55.99), Some(first + 4));
            assert_eq!(hits.tab_hit(240., 35.), None);
            assert_eq!(hits.tab_hit(30., 56.), None);
            assert!(!hits.address_hit(30., 78.99));
            assert!(hits.address_hit(30., 79.));
            assert!(!hits.address_hit(30., 100.));
        }
    }

    #[test]
    fn hidden_and_tiny_frames_cannot_reuse_an_old_target_or_overlap_buttons() {
        let cell = CellSize {
            width: 15,
            height: 31,
        };
        let bars = TabBars {
            tabs: &[],
            active: 0,
            message: None,
            focus: None,
        };
        let mut hits = TabHits::new((320, 200), cell, 1.5, bars);
        assert_eq!(hits.tab_hit(31., 60.), Some(0));
        assert_eq!(hits.tab_hit(45., 60.), None);
        assert!(hits.address_hit(319., 169.));
        hits.layout((20, 64), cell, margins(1.5).top, bars);
        assert_eq!(hits.tab_hit(19., 63.), Some(0));
        assert!(!hits.address_hit(19., 63.));
        assert_eq!(hits.tab_hit(31., 60.), None);
        assert!(!hits.address_hit(319., 169.));
        hits.layout((0, 0), cell, margins(1.5).top, bars);
        assert_eq!(hits.tab_hit(0., 0.), None);
        assert!(!hits.address_hit(0., 0.));
    }
}

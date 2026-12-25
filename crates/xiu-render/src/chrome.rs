//! Last GPU pass. Rectangles are in surface pixels and the terminal and the chrome resolve masks
//! through the same face selection, strike and glyph atlas.
use super::{Painter, colour_pass};
use crate::glyphs::{Face, GlyphSource, bitmap_for, console_strike, key_for};
use xiu_core::controls::menu_target;
use xiu_core::grid::CellSize;
use xiu_core::menu::{self, Anchor, Identity, Layout, Menu, Rect};
use xiu_draw::text::{Quad, Text};
use xiu_glyphs::{GlyphCache, GlyphKey, Strike};
use xiu_scheme::Theme;
use xiu_term::width::Widths;

#[path = "tabs.rs"]
mod tabs;
pub use tabs::{TabBars, TabHits, TabLabel};

#[derive(Clone, Copy, Default)]
pub struct Widgets<'a> {
    pub tabs: Option<TabBars<'a>>,
    pub menu: Option<(&'a Menu, &'a Layout)>,
    pub find: Option<&'a str>,
    /// Where the open field's own text is edited.
    pub caret: Option<Caret>,
    pub status: Option<&'a str>,
    pub flash: bool,
}

/// A byte offset in the field's text, at its caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caret {
    /// In [`Widgets::find`].
    Find(usize),
    /// In [`TabBars::message`].
    Address(usize),
}

/// The cell of a label's character at byte `at`, as [`Labels::label`] draws it: kept inside
/// `rect` when the text before it is clipped.
fn label_cell(rect: Rect, cell: CellSize, text: &str, at: usize) -> Rect {
    let widths = Widths::default();
    let last = (rect.x + rect.width).saturating_sub(cell.width).max(rect.x);
    let before: u32 = xiu_core::text::cells(text)
        .scan(0, |start, (_, label, _)| {
            let from = *start;
            *start += label.len();
            (from < at).then(|| widths.cluster_width(label) as u32 * cell.width)
        })
        .fold(0, u32::saturating_add);
    Rect {
        x: rect.x.saturating_add(before).min(last),
        y: rect.y + rect.height.saturating_sub(cell.height) / 2,
        width: cell.width,
        height: cell.height,
    }
}

const PANEL: [u8; 3] = [28, 33, 42];
// WCAG 2.1: text pairs at least 4.5:1 (MARK and DIM sit on FOCUS too), and
// the focus ring at least 3:1 against the panel and the focus fill.
const FOCUS: [u8; 3] = [30, 44, 66];
const RING: [u8; 3] = [120, 170, 230];
const INK: [u8; 3] = [240, 241, 244];
const DIM: [u8; 3] = [164, 169, 177];
const MARK: [u8; 3] = [255, 95, 87];
const RUNNING: [u8; 3] = [117, 222, 175];

#[derive(Clone, Copy)]
struct Palette {
    panel: [u8; 3],
    focus: [u8; 3],
    ring: [u8; 3],
    ink: [u8; 3],
    dim: [u8; 3],
    mark: [u8; 3],
    running: [u8; 3],
}

impl Palette {
    fn new(high_contrast: bool) -> Self {
        if high_contrast {
            Self {
                panel: [0; 3],
                focus: [32; 3],
                ring: [255; 3],
                ink: [255; 3],
                dim: [205; 3],
                mark: [255; 3],
                running: [255; 3],
            }
        } else {
            Self {
                panel: PANEL,
                focus: FOCUS,
                ring: RING,
                ink: INK,
                dim: DIM,
                mark: MARK,
                running: RUNNING,
            }
        }
    }
}

/// The search field in the free part of the title strip, `top` pixels high.
pub fn find_band(width: u32, cell: CellSize, top: u32, scale: f64) -> Rect {
    let x = (menu_target(scale).2.ceil() as u32 + cell.width).min(width);
    Rect {
        x,
        y: top.saturating_sub(cell.height) / 2,
        width: width - x,
        height: cell.height.min(top),
    }
}

/// The status line of a window without its two bars, below the title strip.
pub fn status_band((width, height): (u32, u32), cell: CellSize, top: u32) -> Rect {
    let h = cell.height.min(height.saturating_sub(top));
    Rect {
        x: 0,
        y: height - h,
        width,
        height: h,
    }
}

pub fn menu_layout(menu: &Menu, size: (u32, u32), cell: CellSize, scale: f64) -> Layout {
    let anchor = match menu.identity {
        Identity::Menu => {
            let (x, y) = menu.at.unwrap_or_else(|| {
                let (x, _, _, bottom) = menu_target(scale);
                (x.floor() as u32, bottom.ceil() as u32)
            });
            Anchor::Below { x, y }
        }
        Identity::Reserved(_) => Anchor::Center,
    };
    menu::layout(menu, size, cell, scale, anchor, |c| {
        Widths::default().width(c)
    })
}

struct Labels<'a> {
    device: &'a wgpu::Device,
    cache: &'a mut GlyphCache,
    source: &'a mut dyn GlyphSource,
    strike: Strike,
    cell: CellSize,
    srgb: bool,
    palette: Palette,
    quads: Vec<Quad>,
}

/// The four edges of a focus outline `px` thick, drawn inside `rect`.
fn focus_ring(rect: Rect, px: u32) -> [Rect; 4] {
    let px = px.min(rect.width.div_ceil(2)).min(rect.height.div_ceil(2));
    let Rect {
        x,
        y,
        width,
        height,
    } = rect;
    [
        Rect {
            x,
            y,
            width,
            height: px,
        },
        Rect {
            x,
            y: y + height - px,
            width,
            height: px,
        },
        Rect {
            x,
            y,
            width: px,
            height,
        },
        Rect {
            x: x + width - px,
            y,
            width: px,
            height,
        },
    ]
}

impl Labels<'_> {
    pub(super) fn outline(&mut self, rect: Rect) {
        let px = (self.cell.height / 16).max(1);
        for edge in focus_ring(rect, px) {
            self.fill(edge, self.palette.ring, 1.);
        }
    }

    fn tint(&self, rgb: [u8; 3], alpha: f32) -> [f32; 4] {
        let [r, g, b] = Theme::colour(rgb, self.srgb);
        [r, g, b, alpha]
    }

    fn fill(&mut self, rect: Rect, rgb: [u8; 3], alpha: f32) {
        self.quads.push(Quad {
            rect: [rect.x, rect.y, rect.width, rect.height].map(|n| n as f32),
            tint: self.tint(rgb, alpha),
            placement: None,
        });
    }

    // Emit whole graphemes inside the clipping rectangle, including in queries.
    fn label(&mut self, rect: Rect, text: &str, face: Face, rgb: [u8; 3]) {
        if rect.height < self.cell.height {
            return;
        }
        let y = rect.y + (rect.height - self.cell.height) / 2;
        let mut x = rect.x;
        let widths = Widths::default();
        for (_, label, _) in xiu_core::text::cells(text) {
            let span = widths.cluster_width(label) as u32 * self.cell.width;
            if span > (rect.x + rect.width).saturating_sub(x) {
                break;
            }
            if !label.trim().is_empty() {
                let key = key_for(
                    self.source,
                    self.strike,
                    label,
                    [span as u16, self.cell.height as u16],
                    face,
                );
                if let Ok(p) = self.cache.get(self.device, &key, &mut |k: &GlyphKey| {
                    bitmap_for(self.source, label, k, face)
                }) {
                    self.quads.push(Quad {
                        rect: [x, y, span, self.cell.height].map(|n| n as f32),
                        placement: Some(p),
                        tint: self.tint(rgb, 1.),
                    });
                }
            }
            x += span;
        }
    }

    fn panel(&mut self, menu: &Menu, layout: &Layout) {
        self.fill(layout.panel, self.palette.panel, 1.);
        self.fill(layout.focus, self.palette.focus, 1.);
        self.outline(layout.focus);
        for (rect, line) in layout.title.iter().zip(&layout.title_text) {
            self.label(*rect, line, Face::Regular, self.palette.ink);
        }
        let inset = self.cell.width.min(layout.panel.width / 8);
        if matches!(menu.identity, Identity::Reserved(_))
            && let Some(first) = layout.title.first()
        {
            self.label(
                Rect {
                    x: layout.panel.x + inset,
                    width: self.cell.width,
                    ..*first
                },
                "λ",
                Face::Italic,
                self.palette.mark,
            );
        }
        for ((item, row), lines) in menu.items[layout.first_item..]
            .iter()
            .zip(&layout.rows)
            .zip(&layout.row_text)
        {
            let rect = Rect {
                x: row.x + inset,
                width: row.width.saturating_sub(2 * inset),
                ..*row
            };
            let ink = if item.enabled.is_ok() {
                self.palette.ink
            } else {
                self.palette.dim
            };
            let h = self.cell.height;
            let y = rect.y + rect.height.saturating_sub(h * lines.len() as u32) / 2;
            for (i, line) in lines.iter().enumerate().take((rect.height / h) as usize) {
                self.label(
                    Rect {
                        y: y + i as u32 * h,
                        height: h,
                        ..rect
                    },
                    line,
                    Face::Regular,
                    ink,
                );
            }
        }
    }
}

impl Painter {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_widgets(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &mut GlyphCache,
        target: &wgpu::TextureView,
        size: (u32, u32),
        widgets: Widgets<'_>,
    ) {
        // Stage hit targets using the same layout as the labels. The renderer
        // publishes these rectangles and the panel grid after presentation.
        let cell = self.cell();
        let top = self.header_margins().top.min(size.1);
        self.caret = None;
        if let Some(bars) = widgets.tabs {
            self.tab_hits.layout(size, cell, top, bars);
        } else {
            self.tab_hits = TabHits::default();
        }
        if widgets.tabs.is_none()
            && widgets.menu.is_none()
            && widgets.find.is_none()
            && widgets.status.is_none()
            && !widgets.flash
            && self.scrollbar.is_none()
        {
            return;
        }
        let area = Rect {
            x: 0,
            y: top,
            width: size.0,
            height: size.1 - top,
        };
        let mut labels = Labels {
            device,
            cache,
            strike: console_strike(self.glyphs.as_ref(), self.scale, &self.settings),
            cell,
            srgb: self.format.is_srgb(),
            palette: Palette::new(self.high_contrast),
            source: self.glyphs.as_mut(),
            quads: Vec::new(),
        };
        let layers = self.widget_layers.get_or_insert_with(|| {
            std::array::from_fn(|_| Text::new(device, labels.cache, self.format))
        });
        if let Some(thumb) = self.scrollbar {
            labels.fill(thumb, labels.palette.dim, 1.);
        }
        if widgets.flash {
            labels.fill(area, [255, 224, 153], 0.24);
        }
        if let Some(find) = widgets.find {
            // Use the free part of the title strip. Leave the first and
            // last rows visible, even when the current match is there.
            let band = find_band(size.0, cell, top, self.scale);
            if let Some(Caret::Find(at)) = widgets.caret {
                let pad = (top.saturating_sub(band.height) / 2).min(2);
                let outline = Rect {
                    x: band.x.saturating_sub(pad),
                    y: band.y - pad,
                    width: band.width.saturating_add(pad),
                    height: band.height + 2 * pad,
                };
                labels.fill(outline, labels.palette.panel, 1.);
                labels.fill(band, labels.palette.focus, 1.);
                labels.outline(outline);
                self.caret = Some(label_cell(band, cell, find, at));
            } else {
                labels.fill(band, labels.palette.focus, 1.);
            }
            labels.label(band, find, Face::Regular, labels.palette.ink);
        }
        if let Some(tabs) = widgets.tabs {
            let address = labels.tab_bars(&self.tab_hits, tabs, widgets.status);
            if let (Some(Caret::Address(at)), Some(text)) = (widgets.caret, tabs.message) {
                labels.focus_edge(self.tab_hits.address_rect());
                self.caret = Some(label_cell(address, cell, text, at));
            }
        } else if let Some(status) = widgets.status {
            let band = status_band(size, cell, top);
            labels.fill(band, labels.palette.panel, 1.);
            labels.label(band, status, Face::Regular, labels.palette.ink);
        }
        layers[0].upload_terminal(
            device,
            queue,
            labels.cache,
            size,
            std::mem::take(&mut labels.quads),
        );
        if let Some((menu, layout)) = widgets.menu {
            labels.panel(menu, layout);
            layers[1].upload_terminal(device, queue, labels.cache, size, labels.quads);
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Xiu chrome"),
        });
        {
            let mut pass = colour_pass(&mut encoder, "window chrome", target, wgpu::LoadOp::Load);
            layers[0].draw(&mut pass);
            if let Some((_, layout)) = widgets.menu {
                let r = layout.panel;
                if r.width > 0 && r.height > 0 {
                    pass.set_scissor_rect(r.x, r.y, r.width, r.height);
                    layers[1].draw(&mut pass);
                }
            }
        }
        queue.submit([encoder.finish()]);
    }
}

#[cfg(test)]
mod a11y_tests {
    use super::*;

    // Every built-in scheme is covered by these same opaque widget surfaces.
    #[test]
    fn chrome_text_pairs_meet_4_5_to_1() {
        for high_contrast in [false, true] {
            let p = Palette::new(high_contrast);
            let threshold = if high_contrast { 7. } else { 4.5 };
            for ground in [p.panel, p.focus] {
                for ink in [p.ink, p.dim, p.mark, p.running] {
                    let c = Theme::contrast(ink, ground);
                    assert!(c >= threshold, "{ink:?} on {ground:?}: {c:.2}:1");
                }
                let c = Theme::contrast(p.ring, ground);
                assert!(c >= 3., "ring {c:.2}:1");
            }
        }
    }

    #[test]
    fn notice_ink_has_contrast_on_the_plain_background() {
        use xiu_core::shell::LineKind;
        for kind in [LineKind::Output, LineKind::Error] {
            let (r, g, b) = crate::paint::line_colour(kind);
            assert!(Theme::contrast([r, g, b], [0; 3]) >= 4.5);
        }
    }

    #[test]
    fn focus_ring_is_visible_on_every_focus_rect() {
        for rect in [
            Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            Rect {
                x: 4,
                y: 9,
                width: 300,
                height: 20,
            },
        ] {
            let edges = focus_ring(rect, 2);
            for e in edges {
                assert!(e.width > 0 && e.height > 0);
                assert!(e.x >= rect.x && e.x + e.width <= rect.x + rect.width);
                assert!(e.y >= rect.y && e.y + e.height <= rect.y + rect.height);
            }
        }
    }
}

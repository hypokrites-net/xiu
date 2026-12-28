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
pub use tabs::{
    Ground, Ink, Place, RowBlock, RowItem, RowLook, Shown, TabBars, TabHits, TabLabel, right_floor,
};

#[derive(Clone, Copy, Default)]
pub struct Widgets<'a> {
    pub tabs: Option<TabBars<'a>>,
    pub menu: Option<(&'a Menu, &'a Layout)>,
    pub find: Option<&'a str>,
    /// The title of what is in front, in the middle of the title strip ([`title_place`]). The search field covers it
    /// while that is open.
    pub title: Option<&'a str>,
    /// Where the open field's own text is edited.
    pub caret: Option<Caret>,
    pub status: Option<&'a str>,
    /// What a key has just set, for a moment: on a line of its own beside the message or the status, with the row of
    /// tabs and without it.
    pub sign: Option<&'a str>,
    /// The frames a second, at the right end of the title strip ([`StripEnd`]). The search field covers them while
    /// that is open. They are a picture only: they have no part in [`TabHits`], so nothing there is clicked, selected or
    /// read aloud.
    pub frames: Option<&'a str>,
    /// Which Xiu this is, last in the title strip. A picture only, as the frames are.
    pub version: Option<&'a str>,
    pub flash: bool,
}

/// A byte offset in the field's text, at its caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caret {
    /// In [`Widgets::find`].
    Find(usize),
    /// In [`TabBars::address`].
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
// The line around a pop-up: at least 3:1 against the panel, so that one lying on another is
// told apart, and with the shadow against any ground of a program.
const EDGE: [u8; 3] = [112, 122, 138];

#[derive(Clone, Copy)]
struct Palette {
    panel: [u8; 3],
    focus: [u8; 3],
    ring: [u8; 3],
    ink: [u8; 3],
    dim: [u8; 3],
    mark: [u8; 3],
    edge: [u8; 3],
    /// How dark a pop-up's shadow is at most. High contrast has the edge alone, twice as thick.
    shadow: f32,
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
                edge: [255; 3],
                shadow: 0.,
            }
        } else {
            Self {
                panel: PANEL,
                focus: FOCUS,
                ring: RING,
                ink: INK,
                dim: DIM,
                mark: MARK,
                edge: EDGE,
                shadow: 0.5,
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

/// The fewest cells a title that is cut still has. With less room there is none.
const TITLE_CELLS: u32 = 6;

/// Where the title stands in the title strip, `top` pixels high, and what of it has room. It is centred in the window.
/// Where it would touch the symbols or the texts at the right `end` it moves aside, then it is cut, and a window too narrow for
/// that has none.
pub fn title_place<'a>(
    width: u32,
    cell: CellSize,
    top: u32,
    scale: f64,
    text: &'a str,
    end: StripEnd<'_>,
) -> Option<(Rect, std::borrow::Cow<'a, str>)> {
    let mut free = find_band(width, cell, top, scale);
    if let Some(place) = end
        .places(width, cell, top, scale)
        .into_iter()
        .flatten()
        .next()
    {
        free.width = place.x - free.x;
    }
    // As much is left free at the right end as beside the word Menu.
    let room = free.width.checked_sub(cell.width)? / cell.width;
    let wanted = tabs::cells(text, u32::MAX);
    if wanted == 0 || top < cell.height || room < wanted.min(TITLE_CELLS) {
        return None;
    }
    let text = tabs::cut(text, room);
    let taken = tabs::cells(&text, room) * cell.width;
    let place = Rect {
        x: (width.saturating_sub(taken) / 2)
            .min(free.x + free.width - cell.width - taken)
            .max(free.x),
        width: taken,
        ..free
    };
    Some((place, text))
}

/// The status line of a window without its row of tabs: the last line, never over the title strip.
pub fn status_band((width, height): (u32, u32), cell: CellSize, top: u32) -> Rect {
    let h = cell.height.min(height.saturating_sub(top));
    Rect {
        x: 0,
        y: height - h,
        width,
        height: h,
    }
}

/// The texts at the right end of the title strip: there they cover nothing of what is shown below it.
#[derive(Clone, Copy, Default)]
pub struct StripEnd<'a> {
    pub frames: Option<&'a str>,
    /// The last one, in the corner.
    pub version: Option<&'a str>,
}

impl StripEnd<'_> {
    /// Where the frames and the version stand in a strip `top` pixels high. Neither is cut. Without room for both the
    /// version goes, which somebody can also ask for, and without room for the frames there is nothing.
    fn places(&self, width: u32, cell: CellSize, top: u32, scale: f64) -> [Option<Rect>; 2] {
        let free = find_band(width, cell, top, scale);
        // The first cell that is taken at the right, or the edge of the window.
        let before = |right: u32, text: &str| {
            let wide = tabs::cells(text, u32::MAX) * cell.width;
            let x = right.checked_sub(wide + cell.width);
            x.filter(|x| *x >= free.x && top >= cell.height)
                .map(|x| Rect {
                    x,
                    width: wide,
                    ..free
                })
        };
        let version = self.version.and_then(|text| before(width, text));
        let Some(frames) = self.frames else {
            return [None, version];
        };
        // Their grounds reach half a cell further, and a cell of the strip is seen between them.
        let beside = version.and_then(|at| before(at.x.checked_sub(cell.width)?, frames));
        match beside {
            Some(place) => [Some(place), version],
            None => [before(width, frames), None],
        }
    }
}

/// The places of `menu` and of the pop-ups it was opened from. The first of them says where the
/// chain begins: below the word Menu, at a right click, at a block of the row, or in the middle.
pub fn menu_layout(menu: &Menu, size: (u32, u32), cell: CellSize, scale: f64) -> Layout {
    let root = menu.root();
    let anchor = match root.identity {
        Identity::Menu => {
            let (x, y) = root.at.unwrap_or_else(|| {
                let (x, _, _, bottom) = menu_target(scale);
                (x.floor() as u32, bottom.ceil() as u32)
            });
            if root.above {
                Anchor::Above { x, y }
            } else {
                Anchor::Below { x, y }
            }
        }
        Identity::Reserved(_) => Anchor::Center,
    };
    menu::layout(menu, size, cell, scale, anchor, |c| {
        Widths::default().width(c)
    })
}

/// How thick the line around a pop-up is.
fn edge_px(cell: CellSize, high_contrast: bool) -> u32 {
    (cell.height / 16).max(1) * if high_contrast { 2 } else { 1 }
}

/// `rect` with `px` more on each side, as far as the window goes.
fn grown(rect: Rect, px: u32, (width, height): (u32, u32)) -> Rect {
    let x = rect.x.saturating_sub(px);
    let y = rect.y.saturating_sub(px);
    Rect {
        x,
        y,
        width: (rect.x + rect.width + px).min(width).saturating_sub(x),
        height: (rect.y + rect.height + px).min(height).saturating_sub(y),
    }
}

/// How far a pop-up's shadow reaches beyond it.
fn shadow_reach(cell: CellSize) -> u32 {
    3 * (cell.height / 8).max(1)
}

/// A pop-up's shadow: three steps, each a part of the darkness, the widest the lightest, a
/// little lower than the pop-up as if lit from above.
fn shadow(panel: Rect, cell: CellSize, size: (u32, u32)) -> [(Rect, f32); 3] {
    let step = shadow_reach(cell) / 3;
    [3, 2, 1].map(|n| {
        let lowered = Rect {
            y: panel.y + step,
            ..panel
        };
        (grown(lowered, n * step, size), 1. / 3.)
    })
}

/// What a pop-up's layer may draw on: the pop-up with its edge and its shadow.
fn reach(panel: Rect, cell: CellSize, size: (u32, u32)) -> Rect {
    let step = shadow_reach(cell) / 3;
    let lowered = Rect {
        height: panel.height + step,
        ..panel
    };
    grown(lowered, shadow_reach(cell).max(edge_px(cell, true)), size)
}

struct Labels<'a> {
    size: (u32, u32),
    device: &'a wgpu::Device,
    cache: &'a mut GlyphCache,
    source: &'a mut dyn GlyphSource,
    strike: Strike,
    cell: CellSize,
    srgb: bool,
    palette: Palette,
    row: tabs::RowColours,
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

    /// One pop-up of a chain. The topmost has the keys and the ring. Those below it are dimmed as
    /// far as they stay readable, with the row that leads on in full ink.
    fn panel(&mut self, menu: &Menu, layout: &Layout, top: bool) {
        let px = edge_px(self.cell, self.palette.shadow == 0.);
        for (rect, alpha) in shadow(layout.panel, self.cell, self.size) {
            self.fill(rect, [0; 3], alpha * self.palette.shadow);
        }
        self.fill(grown(layout.panel, px, self.size), self.palette.edge, 1.);
        self.fill(layout.panel, self.palette.panel, 1.);
        self.fill(layout.focus, self.palette.focus, 1.);
        if top {
            self.outline(layout.focus);
        }
        let plain = if top {
            self.palette.ink
        } else {
            self.palette.dim
        };
        for (rect, line) in layout.title.iter().zip(&layout.title_text) {
            self.label(*rect, line, Face::Regular, plain);
        }
        if let Some(cross) = layout.close {
            let h = self.cell.height.min(cross.height);
            self.label(
                Rect {
                    x: cross.x + cross.width.saturating_sub(self.cell.width) / 2,
                    y: layout.title.first().map_or(cross.y, |line| line.y),
                    width: self.cell.width,
                    height: h,
                },
                "×",
                Face::Regular,
                plain,
            );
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
        // An arrow that leads nowhere stays, quiet. The others are in the text of their rows.
        for pair in layout.arrows.iter().flatten() {
            for (arrow, shape) in pair.iter().zip(["‹", "›"]) {
                if !arrow.on {
                    self.label(arrow.glyph, shape, Face::Regular, self.palette.dim);
                }
            }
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
            let ink = if item.enabled.is_ok() && (top || *row == layout.focus) {
                self.palette.ink
            } else {
                self.palette.dim
            };
            let h = self.cell.height;
            if !item.children.is_empty() && rect.width >= 2 * self.cell.width {
                self.label(
                    Rect {
                        x: rect.x + rect.width - self.cell.width,
                        width: self.cell.width,
                        ..rect
                    },
                    "›",
                    Face::Regular,
                    ink,
                );
            }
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
        let tabs = widgets.tabs.map(|bars| TabBars {
            message: bars.message.or(widgets.status),
            sign: widgets.sign,
            ..bars
        });
        if let Some(bars) = tabs {
            self.tab_hits.layout(size, cell, top, self.row_at, bars);
        } else {
            self.tab_hits = TabHits::default();
        }
        if widgets.tabs.is_none()
            && widgets.menu.is_none()
            && widgets.find.is_none()
            && widgets.title.is_none()
            && widgets.status.is_none()
            && widgets.sign.is_none()
            && widgets.frames.is_none()
            && widgets.version.is_none()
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
            size,
            device,
            cache,
            strike: console_strike(self.glyphs.as_ref(), self.scale, &self.settings),
            cell,
            srgb: self.format.is_srgb(),
            palette: Palette::new(self.high_contrast),
            row: tabs::RowColours::new(self.row_look, self.high_contrast),
            source: self.glyphs.as_mut(),
            quads: Vec::new(),
        };
        // The lowest pop-up first. Each has a layer of its own: a layer draws all its boxes
        // before its letters, and the letters of a pop-up must not show through the one on it.
        let mut chain: Vec<(&Menu, &Layout)> = widgets.menu.map_or_else(Vec::new, |(menu, top)| {
            std::iter::successors(Some(menu), |m| m.parent())
                .zip(top.chain())
                .collect()
        });
        chain.reverse();
        let layers = &mut self.widget_layers;
        while layers.len() < 1 + chain.len() {
            layers.push(Text::new(device, labels.cache, self.format));
        }
        if let Some(thumb) = self.scrollbar {
            labels.fill(thumb, labels.palette.dim, 1.);
        }
        if widgets.flash {
            labels.fill(area, [255, 224, 153], 0.24);
        }
        let end = StripEnd {
            frames: widgets.frames,
            version: widgets.version,
        };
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
        } else if let Some((place, title)) = widgets
            .title
            .and_then(|title| title_place(size.0, cell, top, self.scale, title, end))
        {
            // On black, as the word Menu, and in the quiet colour: a program that sets its title cannot make it look
            // like something of the window's own.
            let ground = Rect {
                x: place.x - cell.width / 2,
                width: place.width + cell.width,
                ..place
            };
            labels.fill(ground, [0; 3], 1.);
            labels.label(place, &title, Face::Regular, labels.palette.dim);
        }
        if widgets.find.is_none() {
            let places = end.places(size.0, cell, top, self.scale);
            for (place, text) in places.into_iter().zip([end.frames, end.version]) {
                let (Some(place), Some(text)) = (place, text) else {
                    continue;
                };
                let ground = Rect {
                    x: place.x - cell.width / 2,
                    width: place.width + cell.width,
                    ..place
                };
                labels.fill(ground, [0; 3], 1.);
                labels.label(place, text, Face::Regular, labels.palette.dim);
            }
        }
        if let Some(tabs) = tabs {
            let address = labels.tab_bars(&self.tab_hits, tabs);
            if let (Some(Caret::Address(at)), Some(text)) = (widgets.caret, tabs.address) {
                labels.focus_edge(self.tab_hits.address_rect());
                self.caret = Some(label_cell(address, cell, text, at));
            }
        } else {
            // The status first, on the last line, then the sign above it if there is room.
            let mut band = status_band(size, cell, top);
            for text in [widgets.status, widgets.sign].into_iter().flatten() {
                if band.y < top {
                    break;
                }
                labels.fill(band, labels.palette.panel, 1.);
                labels.label(band, text, Face::Regular, labels.palette.ink);
                let Some(y) = band.y.checked_sub(cell.height) else {
                    break;
                };
                band.y = y;
            }
        }
        layers[0].upload_terminal(
            device,
            queue,
            labels.cache,
            size,
            std::mem::take(&mut labels.quads),
        );
        for (i, (menu, layout)) in chain.iter().enumerate() {
            labels.panel(menu, layout, i + 1 == chain.len());
            layers[1 + i].upload_terminal(
                device,
                queue,
                labels.cache,
                size,
                std::mem::take(&mut labels.quads),
            );
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Xiu chrome"),
        });
        {
            let mut pass = colour_pass(&mut encoder, "window chrome", target, wgpu::LoadOp::Load);
            layers[0].draw(&mut pass);
            for (i, (_, layout)) in chain.iter().enumerate() {
                let r = reach(layout.panel, cell, size);
                if r.width > 0 && r.height > 0 {
                    pass.set_scissor_rect(r.x, r.y, r.width, r.height);
                    layers[1 + i].draw(&mut pass);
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
                for ink in [p.ink, p.dim, p.mark] {
                    let c = Theme::contrast(ink, ground);
                    assert!(c >= threshold, "{ink:?} on {ground:?}: {c:.2}:1");
                }
                let c = Theme::contrast(p.ring, ground);
                assert!(c >= 3., "ring {c:.2}:1");
            }
            // A pop-up on another is told apart by its edge alone, where the shadow falls on
            // the same dark panel.
            let c = Theme::contrast(p.edge, p.panel);
            assert!(c >= 3., "edge {c:.2}:1");
            assert_eq!(p.shadow == 0., high_contrast);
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

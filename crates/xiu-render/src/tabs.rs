//! The row of tabs and the address bar stay on the window when the console tilts. The row is drawn as a status
//! line with arrows: λ at the far left, a block for each tab, and at the right the blocks that plug-ins of the
//! window fill. Keep only hit rectangles and stable ids after drawing, never session text.
use super::{CellSize, Face, Labels, Rect};
use xiu_core::controls::Stop;
use xiu_core::grid::margins;
use xiu_scheme::Theme;
use xiu_term::width::Widths;

type Rgb = [u8; 3];

/// The arrows are the cell-exact ones that the renderer draws itself, so no font has to hold them.
const SOLID: &str = "\u{e0b0}";
const THIN: &str = "\u{e0b1}";
const SOLID_LEFT: &str = "\u{e0b2}";
const THIN_LEFT: &str = "\u{e0b3}";

/// The most cells of a tab's name, and the shorter limits that are tried when even the selected tab and its two
/// neighbours do not fit. With none, a tab is its number.
const NAME_CELLS: [u32; 10] = [20, 16, 12, 8, 6, 4, 3, 2, 1, 0];
/// The most cells of one text at the right.
const TEXT_CELLS: u32 = 32;
/// λ between two blanks, and its arrow.
const ROOT_CELLS: u32 = 4;

#[derive(Clone, Copy)]
pub struct TabLabel<'a> {
    pub id: u64,
    /// The name the row shows: the program that runs in the tab, or the name it was given.
    pub title: &'a str,
    pub url: &'a str,
    pub state: &'a str,
    pub place: Place,
}

/// Where a tab's program runs, as the row tells it: a tab on another computer has a colour of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Here,
    /// On another computer, and the tab's name says so.
    Remote,
    /// On another computer under a name that the person gave: the word `remote` stands before it.
    RemoteNamed,
}

/// Which set of colours the row has. Under high contrast neither: black, white and greys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowLook {
    #[default]
    Classic,
    Vivid,
}

/// The ground of a block at the right, by its role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ground {
    /// Darker than the bar: for what is measured.
    Well,
    /// Lifted from the bar.
    Slab,
    /// A name tag.
    Tag,
    /// The name tag of another computer, in the colour of a tab that is there.
    Remote,
    /// As the block at the far left.
    Edge,
}

/// The colour of a text or of a bar on its block, by its role.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ink {
    /// Beside what matters more.
    Quiet,
    /// What the block is for.
    #[default]
    Bright,
    /// A measure that is fine,
    Calm,
    /// one that is high,
    Warm,
    /// and one at its limit.
    Hot,
}

impl Ink {
    /// The role of a measure that is `percent` of its whole: warm from 70, hot from `hot`.
    pub fn heat(percent: f64, hot: f64) -> Self {
        if percent >= hot {
            Self::Hot
        } else if percent >= 70. {
            Self::Warm
        } else {
            Self::Calm
        }
    }
}

/// What a plug-in shows in one place of its block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown<'a> {
    Text(&'a str),
    /// Narrow bars, two to a cell, the oldest first: each its height in percent and its colour.
    Bars(&'a [(u8, Ink)]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowItem<'a> {
    pub shown: Shown<'a>,
    /// Of a text. Bars bring their own.
    pub ink: Ink,
    pub bold: bool,
    /// When the row is short of room, what has the lowest rank at the right goes first.
    pub rank: u8,
}

/// One plug-in's block at the right of the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowBlock<'a> {
    pub ground: Ground,
    pub items: &'a [RowItem<'a>],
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
    /// The blocks at the right of the row, from left to right. Tabs come first: these give way to them.
    pub right: &'a [RowBlock<'a>],
}

#[derive(Clone, Copy)]
struct Tone {
    ground: Rgb,
    quiet: Rgb,
    bright: Rgb,
    /// Calm, warm, hot.
    heat: [Rgb; 3],
}

impl Tone {
    const fn plain(ground: Rgb, ink: Rgb) -> Self {
        Self {
            ground,
            quiet: ink,
            bright: ink,
            heat: [ink; 3],
        }
    }

    fn ink(&self, ink: Ink) -> Rgb {
        match ink {
            Ink::Quiet => self.quiet,
            Ink::Bright => self.bright,
            Ink::Calm => self.heat[0],
            Ink::Warm => self.heat[1],
            Ink::Hot => self.heat[2],
        }
    }
}

/// Every colour of the row. Each text has 4.5 to 1 on its ground, 7 to 1 under high contrast.
#[derive(Clone, Copy)]
pub(super) struct RowColours {
    bar: Rgb,
    /// A tab that is not selected: its number and thin arrow, its name, and a state that is a warning.
    number: Rgb,
    name: Rgb,
    warn: Rgb,
    /// The selected tab's block, with its number and its name.
    select: Rgb,
    select_number: Rgb,
    select_name: Rgb,
    /// A tab on another computer: its name while it is not selected, and its block with its number and name while
    /// it is. Nothing else in the row has this colour.
    remote_name: Rgb,
    remote: Rgb,
    remote_number: Rgb,
    remote_ink: Rgb,
    /// The mark at λ while Root is in front.
    root_mark: Rgb,
    well: Tone,
    slab: Tone,
    tag: Tone,
    edge: Tone,
}

const CLASSIC: RowColours = RowColours {
    bar: [28, 28, 28],
    number: [148, 148, 148],
    name: [175, 175, 0],
    warn: [255, 110, 100],
    select: [0, 118, 156],
    select_number: [225, 243, 255],
    select_name: [255, 255, 255],
    remote_name: [175, 135, 255],
    remote: [120, 90, 200],
    remote_number: [245, 240, 255],
    remote_ink: [255, 255, 255],
    root_mark: [0, 118, 156],
    well: Tone {
        ground: [18, 18, 18],
        quiet: [148, 148, 148],
        bright: [240, 241, 244],
        heat: [[135, 175, 0], [215, 175, 0], [255, 110, 100]],
    },
    slab: Tone {
        ground: [48, 48, 48],
        quiet: [164, 164, 164],
        bright: [255, 255, 255],
        heat: [[135, 175, 0], [215, 175, 0], [255, 110, 100]],
    },
    tag: Tone::plain([238, 238, 238], [28, 28, 28]),
    edge: Tone::plain([238, 238, 238], [28, 28, 28]),
};

const VIVID: RowColours = RowColours {
    bar: [0, 43, 54],
    number: [147, 161, 161],
    name: [95, 215, 215],
    warn: [255, 110, 100],
    select: [0, 112, 235],
    select_number: [255, 255, 255],
    select_name: [255, 255, 255],
    remote_name: [255, 95, 215],
    remote: [215, 0, 135],
    remote_number: [255, 255, 255],
    remote_ink: [255, 255, 255],
    root_mark: [0, 43, 54],
    well: Tone {
        ground: [0, 30, 38],
        quiet: [147, 161, 161],
        bright: [255, 255, 255],
        heat: [[0, 215, 0], [255, 215, 0], [255, 70, 70]],
    },
    slab: Tone {
        ground: [255, 135, 0],
        quiet: [40, 20, 0],
        bright: [0, 0, 0],
        heat: [[0, 0, 0]; 3],
    },
    tag: Tone::plain([0, 122, 160], [255, 255, 255]),
    edge: Tone::plain([175, 215, 0], [0, 0, 0]),
};

const CONTRAST: RowColours = RowColours {
    bar: [0; 3],
    number: [255; 3],
    name: [255; 3],
    warn: [255; 3],
    select: [255; 3],
    select_number: [0; 3],
    select_name: [0; 3],
    remote_name: [255; 3],
    remote: [255; 3],
    remote_number: [0; 3],
    remote_ink: [0; 3],
    root_mark: [0; 3],
    well: Tone {
        ground: [0; 3],
        quiet: [205; 3],
        bright: [255; 3],
        heat: [[255; 3]; 3],
    },
    slab: Tone {
        ground: [32; 3],
        quiet: [205; 3],
        bright: [255; 3],
        heat: [[255; 3]; 3],
    },
    tag: Tone::plain([205; 3], [0; 3]),
    edge: Tone::plain([205; 3], [0; 3]),
};

impl RowColours {
    pub(super) fn new(look: RowLook, high_contrast: bool) -> Self {
        match look {
            _ if high_contrast => CONTRAST,
            RowLook::Classic => CLASSIC,
            RowLook::Vivid => VIVID,
        }
    }

    fn tone(&self, ground: Ground) -> Tone {
        match ground {
            Ground::Well => self.well,
            Ground::Slab => self.slab,
            Ground::Tag => self.tag,
            Ground::Remote => Tone::plain(self.remote, self.remote_ink),
            Ground::Edge => self.edge,
        }
    }
}

/// The cells `text` takes, whole characters only, and at most `most`.
fn cells(text: &str, most: u32) -> u32 {
    let widths = Widths::default();
    let mut cols = 0;
    for (_, label, _) in xiu_core::text::cells(text) {
        let next = cols + widths.cluster_width(label) as u32;
        if next > most {
            break;
        }
        cols = next;
    }
    cols
}

fn warning(state: &str) -> bool {
    matches!(
        state,
        "key changed" | "key refused" | "check key" | "SSH error"
    )
}

/// What a tab's block holds, in cells: its number, and with room a thin arrow, the mark of an SSH tab, the name,
/// and a state other than running.
#[derive(Clone, Copy, Default)]
struct Shape {
    number: u32,
    named: bool,
    remote: bool,
    name: u32,
    /// The state's cells: one for the `!` that stands for a warning when the names are gone.
    state: u32,
}

impl Shape {
    fn new(tab: &TabLabel<'_>, index: usize, limit: u32) -> Self {
        let number = (index + 1).to_string().len() as u32;
        let remote = tab.place == Place::RemoteNamed;
        let state = match tab.state {
            "running" => 0,
            state if limit == 0 => u32::from(warning(state)),
            state => cells(state, TEXT_CELLS),
        };
        Self {
            number,
            named: limit > 0 || remote || state > 0,
            remote,
            name: cells(tab.title, limit),
            state,
        }
    }

    /// An arrow's cell and a blank at each end, the number, and the rest behind the thin arrow.
    fn cells(self) -> u32 {
        let mut rest = 0;
        if self.named {
            rest = 2 + self.name + 1;
            if self.remote {
                rest += 6 + u32::from(self.name > 0);
            }
            if self.state > 0 {
                rest += self.state + u32::from(self.name > 0 || self.remote);
            }
        }
        4 + self.number + rest
    }
}

fn item_cells(item: &RowItem<'_>) -> u32 {
    match item.shown {
        Shown::Text(text) => cells(text, TEXT_CELLS),
        Shown::Bars(bars) => bars.len().div_ceil(2) as u32,
    }
}

/// The items of `block` that are shown while those below the rank `floor` have gone.
fn kept<'a>(block: &RowBlock<'a>, floor: u16) -> impl Iterator<Item = &'a RowItem<'a>> {
    block
        .items
        .iter()
        .filter(move |item| u16::from(item.rank) >= floor && item_cells(item) > 0)
}

/// The cells of the right side: for each block that still shows something an arrow and a blank, then each item
/// and a blank.
fn right_cells(blocks: &[RowBlock<'_>], floor: u16) -> u32 {
    blocks
        .iter()
        .map(|block| {
            let items: u32 = kept(block, floor).map(|item| item_cells(item) + 1).sum();
            if items > 0 { 2 + items } else { 0 }
        })
        .sum()
}

/// The lowest rank that a right side of `cells` cells still shows of `blocks`: what has the lowest rank gives way
/// first. None when there is nothing to show, or not even room for what is ranked highest.
pub fn right_floor(blocks: &[RowBlock<'_>], cells: u32) -> Option<u8> {
    let items = blocks.iter().flat_map(|block| block.items);
    let mut ranks: Vec<u8> = items
        .filter(|item| item_cells(item) > 0)
        .map(|item| item.rank)
        .collect();
    ranks.sort_unstable();
    ranks.dedup();
    ranks
        .into_iter()
        .find(|&floor| right_cells(blocks, floor.into()) <= cells)
}

#[derive(Clone, Default)]
pub struct TabHits {
    strip: Rect,
    address: Rect,
    root: Rect,
    first: usize,
    buttons: Vec<(u64, Rect)>,
    /// The most cells of a name in this row.
    limit: u32,
    /// The right side, and the lowest rank that it still shows.
    right: Rect,
    floor: u16,
    /// The cells that the tabs leave to the right side. None while they need the whole row.
    spare: Option<u32>,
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
            width: w.min(ROOT_CELLS * col),
            ..self.strip
        };
        self.buttons.clear();
        self.right = Rect {
            x: w,
            width: 0,
            ..self.strip
        };
        self.floor = u16::MAX;
        self.spare = None;
        let room = (w - self.root.width) / col;
        let n = bars.tabs.len();
        let active = bars
            .tabs
            .iter()
            .position(|t| t.id == bars.active)
            .unwrap_or(0);
        let width = |index: usize, limit| Shape::new(&bars.tabs[index], index, limit).cells();
        // Names give way until the selected tab and both its neighbours fit, λ stays where it is.
        let near = active.saturating_sub(1)..n.min(active + 2);
        self.limit = NAME_CELLS
            .into_iter()
            .find(|&limit| near.clone().map(|i| width(i, limit)).sum::<u32>() <= room)
            .unwrap_or(0);
        let widths: Vec<u32> = (0..n).map(|i| width(i, self.limit)).collect();
        // A contiguous run of tabs slides around the selected one. The number on each stays global.
        let (mut first, mut end, mut used) = (active, active, 0);
        if n > 0 {
            (end, used) = (active + 1, widths[active]);
            loop {
                let before = end - first;
                if end < n && used + widths[end] <= room {
                    used += widths[end];
                    end += 1;
                }
                if first > 0 && used + widths[first - 1] <= room {
                    first -= 1;
                    used += widths[first];
                }
                if end - first == before {
                    break;
                }
            }
        }
        self.first = first;
        let mut x = self.root.width;
        for (tab, cells) in bars.tabs[first..end].iter().zip(&widths[first..end]) {
            let width = (cells * col).min(w - x);
            if width > 0 {
                let place = Rect {
                    x,
                    width,
                    ..self.strip
                };
                self.buttons.push((tab.id, place));
            }
            x += width;
        }
        // Tabs come first. The right side keeps what fits beside all of them at their full names.
        if self.limit == NAME_CELLS[0] && end - first == n {
            self.spare = Some(room - used);
            if let Some(floor) = right_floor(bars.right, room - used) {
                let width = right_cells(bars.right, floor.into()) * col;
                self.floor = floor.into();
                self.right = Rect {
                    x: w - width,
                    width,
                    ..self.strip
                };
            }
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

    /// The right side of the row as drawn: nothing there takes a click. None when the tabs left it no room.
    pub fn right(&self) -> Option<Rect> {
        (self.right.width > 0 && self.right.height > 0).then_some(self.right)
    }

    /// The cells that the tabs leave to the right side, whatever stands there. None while the tabs need the whole
    /// row: then nothing at the right is shown.
    pub fn spare(&self) -> Option<u32> {
        self.spare
    }

    /// Whether the right side shows what a plug-in ranked `rank`.
    pub fn keeps(&self, rank: u8) -> bool {
        self.right().is_some() && u16::from(rank) >= self.floor
    }

    pub fn address_rect(&self) -> Rect {
        self.address
    }
}

impl Labels<'_> {
    pub(super) fn focus_edge(&mut self, rect: Rect) {
        self.edge(rect, self.palette.ring);
    }

    fn edge(&mut self, rect: Rect, rgb: Rgb) {
        let width = (self.cell.height / 16).max(1).min(rect.width);
        self.fill(Rect { width, ..rect }, rgb, 1.);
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
        let warning = warning(state);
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

    // The address bar reserves the SSH marker outside any program title, user
    // rename, address prompt or preview. Only the resolved URL decides.
    fn content(&mut self, rect: Rect, tab: &TabLabel<'_>) -> Rect {
        let mut text = self.inset(rect);
        if tab.url.starts_with("ssh://") {
            // On a crowded bar give up the padding before clipping "remote" or the compact state indicator.
            let col = self.cell.width;
            if text.width < 8 * col {
                text = rect;
            }
            text = self.prefix(text, "remote", u32::from(text.width >= 8 * col));
        }
        self.state(text, tab.state)
    }

    /// `text` from the cell `at` of `within` on, on at most `most` cells; `at` moves on behind it.
    fn put(&mut self, within: Rect, at: &mut u32, most: u32, text: &str, face: Face, ink: Rgb) {
        let col = self.cell.width;
        let x = within.x + *at * col;
        let end = within.x + within.width;
        let width = (most * col).min(end.saturating_sub(x));
        self.label(Rect { x, width, ..within }, text, face, ink);
        *at += most;
    }

    /// The frame of the place that has the keys, in the first colour that is told apart from `ground`.
    fn frame(&mut self, place: Rect, ground: Rgb) {
        let px = (self.cell.height / 16).max(1);
        let rgb = [self.palette.ring, [255; 3], self.row.bar]
            .into_iter()
            .find(|&rgb| Theme::contrast(rgb, ground) >= 3.)
            .unwrap_or(self.palette.ring);
        for edge in super::focus_ring(place, px) {
            self.fill(edge, rgb, 1.);
        }
    }

    /// The ground under a tab and the colour of its name there.
    fn grounds(&self, tab: &TabLabel<'_>, selected: bool) -> (Rgb, Rgb) {
        let c = self.row;
        match (selected, tab.place != Place::Here) {
            (true, false) => (c.select, c.select_name),
            (true, true) => (c.remote, c.remote_ink),
            (false, false) => (c.bar, c.name),
            (false, true) => (c.bar, c.remote_name),
        }
    }

    /// λ on the block at the far left, and its arrow onto the bar.
    fn root(&mut self, root: Rect, front: bool) {
        let col = self.cell.width;
        let tone = self.row.edge;
        let block = Rect {
            width: root.width.min((ROOT_CELLS - 1) * col),
            ..root
        };
        self.fill(block, tone.ground, 1.);
        if front {
            self.edge(block, self.row.root_mark);
        }
        self.middle(block, "λ", Face::Bold, tone.bright);
        let arrow = Rect {
            x: root.x + block.width,
            width: root.width - block.width,
            ..root
        };
        self.label(arrow, SOLID, Face::Regular, tone.ground);
    }

    /// One tab: on its own block with an arrow at each end when it is selected, on the bar otherwise.
    fn tab(
        &mut self,
        button: Rect,
        tab: &TabLabel<'_>,
        index: usize,
        limit: u32,
        look: (bool, bool),
    ) {
        let (selected, cross) = look;
        let col = self.cell.width;
        let shape = Shape::new(tab, index, limit);
        let c = self.row;
        let (ground, number, name, warn) = match (selected, tab.place != Place::Here) {
            (true, false) => (c.select, c.select_number, c.select_name, c.select_name),
            (true, true) => (c.remote, c.remote_number, c.remote_ink, c.remote_ink),
            (false, false) => (c.bar, c.number, c.name, c.warn),
            (false, true) => (c.bar, c.number, c.remote_name, c.warn),
        };
        if selected {
            self.fill(button, ground, 1.);
            self.label(button, SOLID, Face::Regular, self.row.bar);
            let cells = shape.cells();
            if button.width >= cells * col {
                let end = Rect {
                    x: button.x + (cells - 1) * col,
                    width: col,
                    ..button
                };
                self.fill(end, self.row.bar, 1.);
                self.label(end, SOLID, Face::Regular, ground);
            }
        }
        // The cross takes the tab's last cells while the keys stand on it.
        let text = Rect {
            width: button
                .width
                .saturating_sub(if cross { 3 * col } else { col }),
            ..button
        };
        let bold = if selected { Face::Bold } else { Face::Regular };
        let mut at = 2;
        let digits = (index + 1).to_string();
        self.put(
            text,
            &mut at,
            shape.number + 1,
            &digits,
            Face::Regular,
            number,
        );
        if !shape.named {
            return;
        }
        self.put(text, &mut at, 2, THIN, Face::Regular, number);
        if shape.remote {
            let gap = u32::from(shape.name > 0);
            self.put(text, &mut at, 6 + gap, "remote", Face::Bold, name);
        }
        let gap = u32::from(shape.state > 0 && (shape.name > 0 || shape.remote));
        let cells = shape.name;
        self.put(text, &mut at, cells, tab.title, bold, name);
        at += gap;
        if shape.state > 0 {
            let (state, ink) = match tab.state {
                state if warning(state) && limit == 0 => ("!", warn),
                state if warning(state) || state.starts_with("failed") => (state, warn),
                state => (state, number),
            };
            self.put(text, &mut at, shape.state, state, Face::Regular, ink);
        }
    }

    /// The blocks of the plug-ins, against the right end of the row.
    fn right(&mut self, hits: &TabHits, blocks: &[RowBlock<'_>]) {
        let Some(right) = hits.right() else { return };
        let col = self.cell.width;
        let mut at = 0;
        let mut before = None;
        for block in blocks {
            let cells: u32 = kept(block, hits.floor)
                .map(|item| item_cells(item) + 1)
                .sum();
            if cells == 0 {
                continue;
            }
            let tone = self.row.tone(block.ground);
            let whole = Rect {
                x: right.x + at * col,
                width: ((2 + cells) * col).min(right.width - at * col),
                ..right
            };
            self.fill(whole, tone.ground, 1.);
            // Blocks on one ground are parted by a thin arrow, any others by a solid one.
            if before == Some(block.ground) {
                self.put(right, &mut at, 2, THIN_LEFT, Face::Regular, tone.quiet);
            } else {
                let under = before.map_or(self.row.bar, |g| self.row.tone(g).ground);
                self.fill(
                    Rect {
                        width: col,
                        ..whole
                    },
                    under,
                    1.,
                );
                self.put(right, &mut at, 2, SOLID_LEFT, Face::Regular, tone.ground);
            }
            before = Some(block.ground);
            for item in kept(block, hits.floor) {
                let cells = item_cells(item);
                match item.shown {
                    Shown::Text(text) => {
                        let face = if item.bold { Face::Bold } else { Face::Regular };
                        self.put(right, &mut at, cells, text, face, tone.ink(item.ink));
                    }
                    Shown::Bars(bars) => {
                        let place = Rect {
                            x: right.x + at * col,
                            width: cells * col,
                            ..right
                        };
                        self.bars(place, bars, tone);
                        at += cells;
                    }
                }
                at += 1;
            }
        }
    }

    /// Narrow bars on a line: rectangles, so no font has to hold them. A bar of nothing is still a mark on the line.
    fn bars(&mut self, rect: Rect, bars: &[(u8, Ink)], tone: Tone) {
        let pad = self.cell.height / 6;
        let most = self.cell.height.saturating_sub(2 * pad).max(1);
        let unit = (self.cell.height / 14).max(1);
        let slots = 2 * (rect.width / self.cell.width.max(1)).max(1);
        let y = rect.y + (rect.height.saturating_sub(self.cell.height)) / 2 + pad;
        for (i, &(percent, ink)) in bars.iter().enumerate() {
            let edge = |k: u32| rect.x + rect.width * k / slots;
            let (x, next) = (edge(i as u32), edge(i as u32 + 1));
            let width = (next - x).saturating_sub(unit).max(1);
            let height = (most * u32::from(percent.min(100))).div_ceil(100).max(unit);
            self.fill(
                Rect {
                    x,
                    y: y + most - height.min(most),
                    width,
                    height: height.min(most),
                },
                tone.ink(ink),
                1.,
            );
        }
    }

    /// Returns where the address bar's text went.
    pub(super) fn tab_bars(
        &mut self,
        hits: &TabHits,
        bars: TabBars<'_>,
        preview: Option<&str>,
    ) -> Rect {
        self.fill(hits.strip, self.row.bar, 1.);
        self.fill(hits.address, self.palette.panel, 1.);
        self.root(hits.root, bars.active == 0);
        let mut bottom = self.inset(hits.address);
        let mut address = "λ  Root";
        for (i, &(_, button)) in hits.buttons.iter().enumerate() {
            let index = hits.first + i;
            let tab = &bars.tabs[index];
            let selected = bars.active == tab.id;
            if selected {
                bottom = self.content(hits.address, tab);
                address = tab.url;
            }
            let cross = hits
                .cross(tab.id, self.cell)
                .filter(|_| bars.focus == Some(Stop::CloseTab(tab.id)));
            self.tab(button, tab, index, hits.limit, (selected, cross.is_some()));
            if let Some(cross) = cross {
                let (ground, ink) = self.grounds(tab, selected);
                self.fill(cross, ground, 1.);
                self.middle(cross, "×", Face::Bold, ink);
                self.frame(cross, ground);
            }
        }
        self.right(hits, bars.right);
        self.label(
            bottom,
            bars.message.or(preview).unwrap_or(address),
            Face::Regular,
            self.palette.ink,
        );
        match bars.focus {
            Some(Stop::Tab(0)) => self.frame(hits.root, self.row.edge.ground),
            Some(Stop::Tab(id)) => {
                if let (Some(place), Some(tab)) =
                    (hits.button(id), bars.tabs.iter().find(|t| t.id == id))
                {
                    let (ground, _) = self.grounds(tab, bars.active == id);
                    self.frame(place, ground);
                }
            }
            Some(Stop::NewTab) => self.outline(hits.address),
            _ => {}
        }
        bottom
    }
}

#[cfg(test)]
mod tests {
    use super::super::{INK, MARK};
    use super::*;

    const CELL: CellSize = CellSize {
        width: 10,
        height: 21,
    };

    fn tab(id: u64, title: &'static str) -> TabLabel<'static> {
        TabLabel {
            id,
            title,
            url: "shell://",
            state: "running",
            place: Place::Here,
        }
    }

    fn text(text: &'static str, rank: u8) -> RowItem<'static> {
        RowItem {
            shown: Shown::Text(text),
            ink: Ink::Bright,
            bold: false,
            rank,
        }
    }

    /// The four blocks as the window's own plug-ins fill them: 31 cells for the load, 21 for the day and the
    /// time, 10 for the host.
    const BARS: [(u8, Ink); 16] = [(40, Ink::Calm); 16];
    const LOAD: [RowItem<'static>; 3] = [
        RowItem {
            shown: Shown::Bars(&BARS),
            ink: Ink::Calm,
            bold: false,
            rank: 1,
        },
        RowItem {
            shown: Shown::Text("3.5%"),
            ink: Ink::Calm,
            bold: false,
            rank: 2,
        },
        RowItem {
            shown: Shown::Text("0.50 0.33 0.33"),
            ink: Ink::Calm,
            bold: false,
            rank: 0,
        },
    ];
    const DATE: [RowItem<'static>; 1] = [RowItem {
        shown: Shown::Text("2026-12-24"),
        ink: Ink::Quiet,
        bold: false,
        rank: 3,
    }];
    const TIME: [RowItem<'static>; 1] = [RowItem {
        shown: Shown::Text("19:36"),
        ink: Ink::Bright,
        bold: true,
        rank: 4,
    }];
    const HOST: [RowItem<'static>; 1] = [RowItem {
        shown: Shown::Text("example"),
        ink: Ink::Bright,
        bold: true,
        rank: 5,
    }];
    const RIGHT: [RowBlock<'static>; 4] = [
        RowBlock {
            ground: Ground::Well,
            items: &LOAD,
        },
        RowBlock {
            ground: Ground::Slab,
            items: &DATE,
        },
        RowBlock {
            ground: Ground::Slab,
            items: &TIME,
        },
        RowBlock {
            ground: Ground::Tag,
            items: &HOST,
        },
    ];

    fn row<'a>(tabs: &'a [TabLabel<'a>], active: u64, right: &'a [RowBlock<'a>]) -> TabBars<'a> {
        TabBars {
            tabs,
            active,
            message: None,
            focus: None,
            right,
        }
    }

    #[test]
    fn every_text_of_the_row_is_readable_on_its_block_in_each_set() {
        for (set, least) in [(CLASSIC, 4.5), (VIVID, 4.5), (CONTRAST, 7.)] {
            let mut pairs = vec![
                (set.number, set.bar),
                (set.name, set.bar),
                (set.warn, set.bar),
                (set.remote_name, set.bar),
                (set.select_number, set.select),
                (set.select_name, set.select),
                (set.remote_number, set.remote),
                (set.remote_ink, set.remote),
            ];
            let grounds = [
                Ground::Well,
                Ground::Slab,
                Ground::Tag,
                Ground::Remote,
                Ground::Edge,
            ];
            for tone in grounds.map(|ground| set.tone(ground)) {
                let inks = [Ink::Quiet, Ink::Bright, Ink::Calm, Ink::Warm, Ink::Hot];
                pairs.extend(inks.map(|ink| (tone.ink(ink), tone.ground)));
            }
            for (ink, ground) in pairs {
                let c = Theme::contrast(ink, ground);
                assert!(c >= least, "{ink:?} on {ground:?}: {c:.2}:1");
            }
            // What only marks a place is told apart from its ground, as the frame of the keys is.
            for (mark, ground) in [
                (set.root_mark, set.edge.ground),
                (set.select, set.bar),
                (set.remote, set.bar),
                (set.edge.ground, set.bar),
            ] {
                assert!(
                    Theme::contrast(mark, ground) >= 3.,
                    "{mark:?} on {ground:?}"
                );
            }
        }
        for set in [CLASSIC, VIVID] {
            // Another computer's colours are used for nothing else in the row.
            let mut others = vec![set.bar, set.number, set.name, set.warn, set.select];
            others.extend([set.select_number, set.root_mark]);
            for tone in [set.well, set.slab, set.tag, set.edge] {
                others.extend([tone.ground, tone.quiet, tone.bright]);
                others.extend(tone.heat);
            }
            assert!(!others.contains(&set.remote_name) && !others.contains(&set.remote));
        }
        // The sets are used as asked for, and high contrast replaces either.
        for look in [RowLook::Classic, RowLook::Vivid] {
            assert_eq!(RowColours::new(look, true).select, CONTRAST.select);
        }
        assert_eq!(
            RowColours::new(RowLook::Classic, false).select,
            CLASSIC.select
        );
        assert_eq!(RowColours::new(RowLook::Vivid, false).select, VIVID.select);
        assert_eq!(RowLook::default(), RowLook::Classic);
    }

    #[test]
    fn a_measure_is_calm_then_warm_from_70_and_hot_from_its_limit() {
        for (percent, hot, ink) in [
            (0., 100., Ink::Calm),
            (69.9, 100., Ink::Calm),
            (70., 100., Ink::Warm),
            (99.9, 100., Ink::Warm),
            (100., 100., Ink::Hot),
            (250., 100., Ink::Hot),
            (94.9, 95., Ink::Warm),
            (95., 95., Ink::Hot),
        ] {
            assert_eq!(Ink::heat(percent, hot), ink, "{percent} of {hot}");
        }
    }

    #[test]
    fn a_tab_is_as_wide_as_its_text_and_a_new_one_stands_at_the_right_end() {
        let mut tabs = vec![tab(3, "bash"), tab(9, "powershell"), tab(4, "vim")];
        let hits = TabHits::new((1200, 100), CELL, 1., row(&tabs, 9, &[]));
        // λ and its arrow, then for each tab an arrow's cell and a blank at both ends, its number, a thin arrow
        // between blanks, and its name.
        let places: Vec<_> = [0, 3, 9, 4].map(|id| hits.button(id).unwrap()).into();
        assert_eq!(
            places.iter().map(|r| (r.x, r.width)).collect::<Vec<_>>(),
            [(0, 40), (40, 120), (160, 180), (340, 110)]
        );
        // Which tab is selected moves nothing.
        let other = TabHits::new((1200, 100), CELL, 1., row(&tabs, 3, &[]));
        assert_eq!(other.button(9), hits.button(9));
        tabs.push(tab(11, "less"));
        let hits = TabHits::new((1200, 100), CELL, 1., row(&tabs, 9, &[]));
        assert_eq!(hits.button(4).unwrap(), places[3]);
        let new = hits.button(11).unwrap();
        assert_eq!((new.x, new.width), (450, 120));
        assert_eq!(hits.tab_hit(449., 40.), Some(4));
        assert_eq!(hits.tab_hit(450., 40.), Some(11));
        assert_eq!(hits.tab_hit(569.99, 40.), Some(11));
        assert_eq!(hits.tab_hit(570., 40.), None);
        // The cross is the last three cells of its tab.
        let cross = hits.cross(11, CELL).unwrap();
        assert_eq!((cross.x, cross.width), (540, 30));
        // A long name ends at twenty cells, a wide character counts two, and a state other than running stands in
        // the block too, as does the word before a given name of a tab on another computer.
        let long = [
            tab(1, "a-name-that-is-longer-than-twenty-cells"),
            tab(2, "修修修"),
            TabLabel {
                state: "ended",
                ..tab(3, "zsh")
            },
            TabLabel {
                state: "key changed",
                place: Place::RemoteNamed,
                ..tab(4, "example")
            },
            TabLabel {
                place: Place::Remote,
                ..tab(5, "example")
            },
        ];
        let hits = TabHits::new((2000, 100), CELL, 1., row(&long, 1, &[]));
        let widths: Vec<_> = long
            .iter()
            .map(|t| hits.button(t.id).unwrap().width)
            .collect();
        assert_eq!(widths, [280, 140, 170, 340, 150]);
    }

    #[test]
    fn the_right_side_gives_way_to_the_tabs_lowest_rank_first() {
        let tabs = [tab(1, "vim"), tab(2, "zsh"), tab(3, "htop")];
        // 4 cells of λ and 34 of tabs. The right side: 31 for the load, of which 9 the bars, 5 the share and 15
        // the three numbers; 13 the day, 8 the time, 10 the host.
        for (cells, right, kept) in [
            (120, 62, 0..6),
            (100, 62, 0..6),
            (99, 47, 1..6),
            (85, 47, 1..6),
            (84, 38, 2..6),
            (76, 38, 2..6),
            (75, 31, 3..6),
            (69, 31, 3..6),
            (68, 18, 4..6),
            (56, 18, 4..6),
            (55, 10, 5..6),
            (48, 10, 5..6),
            (47, 0, 6..6),
            (38, 0, 6..6),
        ] {
            let hits = TabHits::new((cells * 10, 100), CELL, 1., row(&tabs, 2, &RIGHT));
            let shown = hits.right().map_or(0, |r| r.width / 10);
            assert_eq!(shown, right, "{cells} cells");
            if let Some(r) = hits.right() {
                assert_eq!(r.x + r.width, cells * 10);
                // Nothing there takes a click.
                assert_eq!(hits.tab_hit(f64::from(r.x), 40.), None);
                assert_eq!(hits.tab_hit(f64::from(cells * 10 - 1), 40.), None);
            }
            for rank in 0..6 {
                assert_eq!(
                    hits.keeps(rank),
                    kept.contains(&rank),
                    "{cells} cells, {rank}"
                );
            }
            // All tabs keep their whole names meanwhile.
            let widths = [1, 2, 3].map(|id| hits.button(id).unwrap().width);
            assert_eq!(widths, [110, 110, 120], "{cells} cells");
            // The row says what the tabs leave, and anyone can ask what a right side shows in that room.
            assert_eq!(hits.spare(), Some(cells - 38), "{cells} cells");
            let floor = (!kept.is_empty()).then_some(kept.start);
            assert_eq!(right_floor(&RIGHT, cells - 38), floor, "{cells} cells");
        }
        // The right side is gone before a name is cut, and names are cut before a tab beside the selected one
        // is hidden.
        let hits = TabHits::new((370, 100), CELL, 1., row(&tabs, 2, &RIGHT));
        assert!(hits.right().is_none() && hits.spare().is_none());
        let widths = [1, 2, 3].map(|id| hits.button(id).unwrap().width);
        assert_eq!(widths, [110, 110, 110]);
        // Blocks that show nothing take no room, and an empty list is no right side.
        let empty = [RowBlock {
            ground: Ground::Well,
            items: &[text("", 0)],
        }];
        for right in [&empty[..], &[]] {
            let hits = TabHits::new((1200, 100), CELL, 1., row(&tabs, 2, right));
            assert!(hits.right().is_none() && !hits.keeps(0));
            assert_eq!((hits.spare(), right_floor(right, 82)), (Some(82), None));
        }
    }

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
                place: Place::RemoteNamed,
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
                right: &[],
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
            // The selected tab's block begins behind λ and its arrow, in the colour of another computer.
            let selected = ((36 * width + 55) * 4) as usize;
            assert_eq!(pixels[selected..selected + 3], CLASSIC.remote);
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
            // In the row: the number, the word before a name that was given, the name, the warning.
            check(60, 35, "1", Face::Regular, CLASSIC.remote_number);
            check(100, 35, "remote", Face::Bold, CLASSIC.remote_ink);
            check(170, 35, tab.title, Face::Bold, CLASSIC.remote_ink);
            check(230, 35, state, Face::Regular, CLASSIC.remote_ink);
            if count > 1 {
                let x = 40 + Shape::new(&tab, 0, NAME_CELLS[0]).cells() * 10;
                check(x + 20, 35, "2", Face::Regular, CLASSIC.number);
                check(x + 60, 35, "remote", Face::Bold, CLASSIC.remote_name);
                check(x + 130, 35, tab.title, Face::Regular, CLASSIC.remote_name);
                check(x + 190, 35, state, Face::Regular, CLASSIC.warn);
            }
            let right = width - 10 - state.len() as u32 * 10;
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
        let tabs: Vec<_> = (0..64).map(|i| tab(8 + 2 * i, "console")).collect();
        for active in [0, 8, 84, 134] {
            let bars = row(&tabs, active, &RIGHT);
            let hits = TabHits::new((240, 100), CELL, 1., bars);
            let index = tabs.iter().position(|t| t.id == active).unwrap_or(0);
            for near in &tabs[index.saturating_sub(1)..(index + 2).min(64)] {
                assert!(hits.button(near.id).is_some(), "{active}: {}", near.id);
            }
            // Between two neighbours the names have gone: a tab is an arrow's cell and a blank at both ends of
            // its number. At either end of the tabs there is one neighbour, and room for a letter or two of each
            // name. What is shown is one run without a gap behind λ, and nothing else is there.
            let (width, count) = if index == 0 || index == 63 {
                (100, 2)
            } else {
                (60, 3)
            };
            let mut x = 40;
            let mut seen = 0;
            for tab in &tabs {
                let Some(r) = hits.button(tab.id) else {
                    continue;
                };
                assert_eq!((r.x, r.width), (x, width), "{active}");
                let (right, bottom) = (r.x + r.width - 1, r.y + r.height - 1);
                assert_eq!(hits.tab_hit(r.x.into(), r.y.into()), Some(tab.id));
                assert_eq!(hits.tab_hit(right.into(), bottom.into()), Some(tab.id));
                x += r.width;
                seen += 1;
            }
            assert_eq!(seen, count, "{active}");
            assert!(x <= 240);
            assert_eq!(hits.tab_hit(f64::from(x), 35.), None);
            assert!(hits.right().is_none());
            let first = match active {
                0 | 8 => 8,
                _ => active - 2,
            };
            assert_eq!(hits.strip().unwrap().width, 240);
            assert!(TabHits::default().strip().is_none());
            assert!(TabHits::default().button(0).is_none());
            assert_eq!(hits.tab_hit(15., 34.99), None);
            assert_eq!(hits.tab_hit(39.99, 35.), Some(0));
            assert_eq!(hits.tab_hit(40., 35.), Some(first));
            assert_eq!(hits.tab_hit(240., 35.), None);
            assert_eq!(hits.tab_hit(40., 56.), None);
            assert!(!hits.address_hit(30., 78.99));
            assert!(hits.address_hit(30., 79.));
            assert!(!hits.address_hit(30., 100.));
        }
        // With a little more room the names come back shortened, before any tab but those three is added.
        let hits = TabHits::new((490, 100), CELL, 1., row(&tabs, 84, &[]));
        let widths: Vec<_> = tabs
            .iter()
            .filter_map(|t| hits.button(t.id))
            .map(|r| r.width)
            .collect();
        assert_eq!(widths, [150, 150, 150]);
    }

    #[test]
    fn hidden_and_tiny_frames_cannot_reuse_an_old_target_or_overlap_buttons() {
        let cell = CellSize {
            width: 15,
            height: 31,
        };
        let bars = row(&[], 0, &RIGHT);
        let mut hits = TabHits::new((320, 200), cell, 1.5, bars);
        assert_eq!(hits.tab_hit(59., 60.), Some(0));
        assert_eq!(hits.tab_hit(60., 60.), None);
        assert!(hits.address_hit(319., 169.));
        assert_eq!(hits.right().map(|r| (r.x, r.width)), Some((170, 150)));
        hits.layout((20, 64), cell, margins(1.5).top, bars);
        assert_eq!(hits.tab_hit(19., 63.), Some(0));
        assert!(!hits.address_hit(19., 63.));
        assert_eq!(hits.tab_hit(31., 60.), None);
        assert!(!hits.address_hit(319., 169.));
        assert!(hits.right().is_none() && !hits.keeps(5));
        hits.layout((0, 0), cell, margins(1.5).top, bars);
        assert_eq!(hits.tab_hit(0., 0.), None);
        assert!(!hits.address_hit(0., 0.));
        assert!(hits.right().is_none());
    }
}

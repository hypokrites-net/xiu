//! The row of tabs stays on the window when the console tilts. It is drawn as a status line with arrows: λ at the
//! far left, a block for each tab, a button for a new one, and at the right the blocks that plug-ins of the window
//! fill. While an address is typed its line covers the row, with the suggestions beside it. What the window has to
//! say, and what a block has no room for, stands on lines of their own over the text, only as long as there is
//! something to say. Keep only hit rectangles and stable ids after drawing, never session text.
use super::{CellSize, Face, Labels, Rect, edge_px, grown};
use xiu_core::controls::{RowAt, Stop};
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
const LAMBDA_CELLS: u32 = 4;
/// The button for a new tab: + between two blanks.
const NEW_CELLS: u32 = 3;
/// The most suggestions that are shown at once.
const SUGGESTIONS: usize = 8;

#[derive(Clone, Copy)]
pub struct TabLabel<'a> {
    pub id: u64,
    /// The name the row shows: the program that runs in the tab, or the name it was given.
    pub title: &'a str,
    pub url: &'a str,
    pub state: &'a str,
    pub place: Place,
}

/// What the block of such a tab says as long as the tab is there.
const NOT_SECRET: &str = "not secret";

impl TabLabel<'_> {
    /// Whether all that comes and goes in the tab can be read on the way, by its address.
    pub fn not_secret(&self) -> bool {
        self.url.starts_with("telnet://") || self.url.starts_with("ftp://")
    }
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
    /// For what is measured of the graphics card. What is fine there is blue, so that it is never taken for a [`Self::Well`].
    Card,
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

#[derive(Clone, Copy, Default)]
pub struct TabBars<'a> {
    /// The sessions, in command order. The window's console is none of them: λ is its button.
    pub tabs: &'a [TabLabel<'a>],
    /// The one in front: a tab, or the console, which is zero. Any other number when neither is.
    pub active: u64,
    /// The console, out of sight, printed something: λ has a dot. Not drawn while the console is in front.
    pub news: bool,
    /// The line in which an address or a name is typed. It covers the row, and nothing else is told meanwhile.
    pub address: Option<&'a str>,
    /// What the line can be completed to, and the one that is chosen.
    pub suggestions: &'a [&'a str],
    pub chosen: Option<usize>,
    /// What the window has to say, on a line beside the row. It takes priority over transient previews.
    pub message: Option<&'a str>,
    /// What a key has just set ([`super::Widgets::sign`]), on a line of its own beside the message, which it never
    /// takes the place of.
    pub sign: Option<&'a str>,
    /// What a block of the row has no room for, on a line at that block.
    pub hint: Option<(Stop, &'a str)>,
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
    /// A tab that is not selected: its number and thin arrow, its name, and a state that is a warning or that
    /// waits for something.
    number: Rgb,
    name: Rgb,
    warn: Rgb,
    wait: Rgb,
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
    /// The block of λ while the console is in front: red in every set.
    console: Tone,
    well: Tone,
    card: Tone,
    slab: Tone,
    tag: Tone,
    edge: Tone,
}

const CLASSIC: RowColours = RowColours {
    bar: [28, 28, 28],
    number: [148, 148, 148],
    name: [175, 175, 0],
    warn: [255, 110, 100],
    wait: [255, 175, 0],
    select: [0, 118, 156],
    select_number: [225, 243, 255],
    select_name: [255, 255, 255],
    remote_name: [175, 135, 255],
    remote: [120, 90, 200],
    remote_number: [245, 240, 255],
    remote_ink: [255, 255, 255],
    console: Tone::plain([190, 18, 24], [255, 255, 255]),
    well: Tone {
        ground: [18, 18, 18],
        quiet: [148, 148, 148],
        bright: [240, 241, 244],
        heat: [[135, 175, 0], [215, 175, 0], [255, 110, 100]],
    },
    card: Tone {
        ground: [22, 32, 52],
        quiet: [158, 164, 176],
        bright: [240, 241, 244],
        heat: [[95, 175, 255], [215, 175, 0], [255, 110, 100]],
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
    wait: [255, 215, 0],
    select: [0, 112, 235],
    select_number: [255, 255, 255],
    select_name: [255, 255, 255],
    remote_name: [255, 95, 215],
    remote: [215, 0, 135],
    remote_number: [255, 255, 255],
    remote_ink: [255, 255, 255],
    console: Tone::plain([200, 0, 20], [255, 255, 255]),
    well: Tone {
        ground: [0, 30, 38],
        quiet: [147, 161, 161],
        bright: [255, 255, 255],
        heat: [[0, 215, 0], [255, 215, 0], [255, 70, 70]],
    },
    card: Tone {
        ground: [16, 24, 72],
        quiet: [170, 178, 205],
        bright: [255, 255, 255],
        heat: [[95, 190, 255], [255, 215, 0], [255, 110, 110]],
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
    wait: [255; 3],
    select: [255; 3],
    select_number: [0; 3],
    select_name: [0; 3],
    remote_name: [255; 3],
    remote: [255; 3],
    remote_number: [0; 3],
    remote_ink: [0; 3],
    // The one colour here. It is told by its lightness too: the block is light while another is in front.
    console: Tone::plain([178, 0, 0], [255; 3]),
    well: Tone {
        ground: [0; 3],
        quiet: [205; 3],
        bright: [255; 3],
        heat: [[255; 3]; 3],
    },
    // Told from the processors by its lightness and its name.
    card: Tone {
        ground: [32; 3],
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
            Ground::Card => self.card,
            Ground::Slab => self.slab,
            Ground::Tag => self.tag,
            Ground::Remote => Tone::plain(self.remote, self.remote_ink),
            Ground::Edge => self.edge,
        }
    }
}

/// The cells `text` takes, whole characters only, and at most `most`.
pub(super) fn cells(text: &str, most: u32) -> u32 {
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

/// `text` on at most `most` cells. What is left out has … in its place.
pub(super) fn cut(text: &str, most: u32) -> std::borrow::Cow<'_, str> {
    if cells(text, u32::MAX) <= most {
        return text.into();
    }
    let widths = Widths::default();
    let mut left = most.saturating_sub(1);
    let mut kept = String::new();
    for (_, label, _) in xiu_core::text::cells(text) {
        let Some(rest) = left.checked_sub(widths.cluster_width(label) as u32) else {
            break;
        };
        left = rest;
        kept.push_str(label);
    }
    (kept + "…").into()
}

/// What a tab that does not just run shows in its block, before the word for it and also when the names are gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sign {
    Ended,
    Waits,
    Asks,
    Warning,
}

impl Sign {
    fn of(state: &str) -> Option<Self> {
        Some(match state {
            // A tab that has no session yet, or a page, says that by its name.
            "running" | "connected" | "new" | "page" => return None,
            "ended" | "stopped" => Self::Ended,
            "verifying" | "connecting" => Self::Waits,
            "asks" | "check key" => Self::Asks,
            _ => Self::Warning,
        })
    }

    fn text(self) -> &'static str {
        match self {
            Self::Ended => "■",
            Self::Waits => "…",
            Self::Asks => "?",
            Self::Warning => "!",
        }
    }

    /// Its colour on the bar.
    fn ink(self, row: &RowColours) -> Rgb {
        match self {
            Self::Ended => row.number,
            Self::Waits | Self::Asks => row.wait,
            Self::Warning => row.warn,
        }
    }
}

/// What a tab's block holds, in cells: its number, and with room a thin arrow, the mark of an SSH tab, the name,
/// that nothing in it is secret, and a state other than running.
#[derive(Clone, Copy, Default)]
struct Shape {
    number: u32,
    named: bool,
    remote: bool,
    name: u32,
    /// As the state's cells, for [`NOT_SECRET`].
    open: u32,
    /// With short names that sign has no words and stands in the place of the thin arrow, where nothing covers it.
    lone: bool,
    /// The state's cells: its sign, a blank and the word, or the sign alone when the names are gone.
    state: u32,
}

impl Shape {
    fn new(tab: &TabLabel<'_>, index: usize, limit: u32) -> Self {
        let number = (index + 1).to_string().len() as u32;
        let remote = tab.place == Place::RemoteNamed;
        let state = match tab.state {
            _ if Sign::of(tab.state).is_none() => 0,
            _ if limit == 0 => 1,
            state => 2 + cells(state, TEXT_CELLS),
        };
        let lone = tab.not_secret() && limit < 12;
        let open = if tab.not_secret() && !lone {
            2 + NOT_SECRET.len() as u32
        } else {
            0
        };
        Self {
            number,
            named: limit > 0 || remote || lone || state > 0,
            remote,
            name: cells(tab.title, limit),
            open,
            lone,
            state,
        }
    }

    /// The blank before the sign that nothing is secret, and the one before the state.
    fn gaps(self) -> (u32, u32) {
        let named = self.name > 0 || self.remote;
        (
            u32::from(self.open > 0 && named),
            u32::from(self.state > 0 && (named || self.open > 0)),
        )
    }

    /// An arrow's cell and a blank at each end, the number, and the rest behind the thin arrow.
    fn cells(self) -> u32 {
        let mut rest = 0;
        if self.named {
            rest = 2 + self.name + 1;
            if self.remote {
                rest += 6 + u32::from(self.name > 0);
            }
            let (open, state) = self.gaps();
            rest += open + self.open + state + self.state;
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
    /// The line of an address covers the row: nothing of the row is seen or clicked.
    covered: bool,
    /// The suggestions that are shown, by their number.
    list: Vec<(usize, Rect)>,
    message: Rect,
    sign: Rect,
    hint: Rect,
    lambda: Rect,
    new: Rect,
    first: usize,
    buttons: Vec<(u64, Rect)>,
    /// The most cells of a name in this row.
    limit: u32,
    /// The right side, and the lowest rank that it still shows.
    right: Rect,
    floor: u16,
    /// The blocks that are shown there, by their number in [`TabBars::right`].
    plugins: Vec<(usize, Rect)>,
    /// The cells that the tabs leave to the right side. None while they need the whole row.
    spare: Option<u32>,
}

impl TabHits {
    pub fn new(size: (u32, u32), cell: CellSize, scale: f64, at: RowAt, bars: TabBars<'_>) -> Self {
        let mut hits = Self::default();
        hits.layout(size, cell, margins(scale).top.max(cell.height), at, bars);
        hits
    }

    /// `top` is where the title strip ends.
    pub(super) fn layout(
        &mut self,
        (w, h): (u32, u32),
        cell: CellSize,
        top: u32,
        at: RowAt,
        bars: TabBars<'_>,
    ) {
        let top = top.min(h);
        let height = cell.height.min(h - top);
        self.strip = Rect {
            x: 0,
            y: match at {
                RowAt::Bottom => h - height,
                RowAt::Top => top,
            },
            width: w,
            height,
        };
        self.covered = bars.address.is_some();
        self.row(w, cell.width.max(1), bars);
        self.beside((top, h), cell, at, bars);
    }

    /// What stands beside the row: the suggestions, or what the window and a block have to say.
    fn beside(&mut self, (top, h): (u32, u32), cell: CellSize, at: RowAt, bars: TabBars<'_>) {
        self.list.clear();
        (self.message, self.sign, self.hint) = Default::default();
        let (col, line, strip) = (cell.width.max(1), cell.height, self.strip);
        if line == 0 || strip.height < line {
            return;
        }
        let lines = match at {
            RowAt::Bottom => (strip.y - top) / line,
            RowAt::Top => (h - strip.y - line) / line,
        };
        // The line that is `n` lines away from the row.
        let place = |n: u32, x: u32, width: u32| {
            (n < lines).then(|| Rect {
                x,
                y: match at {
                    RowAt::Bottom => strip.y - (n + 1) * line,
                    RowAt::Top => strip.y + (n + 1) * line,
                },
                width,
                height: line,
            })
        };
        let wide = |text: &str| ((cells(text, strip.width / col) + 2) * col).min(strip.width);
        if self.covered {
            let shown = bars.suggestions.len().min(SUGGESTIONS).min(lines as usize);
            // As many as there is room for, moved on as far as the chosen one needs it.
            let first = bars.chosen.map_or(0, |at| (at + 1).saturating_sub(shown));
            let names = bars.suggestions.iter().skip(first).take(shown);
            let width = names.map(|name| wide(name)).max().unwrap_or(0);
            for i in 0..shown {
                // They are read from the top on, wherever the row is.
                let away = match at {
                    RowAt::Bottom => shown - 1 - i,
                    RowAt::Top => i,
                };
                let place = place(away as u32, 0, width.max((24 * col).min(strip.width)));
                self.list.extend(place.map(|place| (first + i, place)));
            }
            return;
        }
        if let Some(text) = bars.message.filter(|text| !text.is_empty()) {
            let width = wide(text);
            self.message = place(0, strip.width - width, width).unwrap_or_default();
        }
        if let Some(text) = bars.sign {
            // The message may be a question: the sign is one line further away, or not there without room for both.
            let width = wide(text);
            let away = u32::from(self.message.width > 0);
            self.sign = place(away, strip.width - width, width).unwrap_or_default();
        }
        let block = bars.hint.and_then(|(stop, text)| {
            let block = match stop {
                Stop::Tab(id) => self.button(id),
                Stop::NewTab => self.new_tab(),
                Stop::Plugin(at) => self.plugin(at),
                _ => None,
            };
            Some((block?, text))
        });
        if let Some((block, text)) = block {
            let width = wide(text);
            let x = block.x.min(strip.width - width);
            // What the window says stays where it is: the hint goes over it where both need the same cells.
            let said = [self.message, self.sign];
            let free = |at: &Rect| {
                let mut said = said.iter().filter(|r| r.width > 0 && r.y == at.y);
                said.all(|r| at.x + at.width <= r.x)
            };
            let mut places = (0..3).filter_map(|n| place(n, x, width));
            self.hint = places.find(free).unwrap_or_default();
        }
    }

    fn row(&mut self, w: u32, col: u32, bars: TabBars<'_>) {
        self.lambda = Rect {
            width: w.min(LAMBDA_CELLS * col),
            ..self.strip
        };
        self.buttons.clear();
        self.right = Rect {
            x: w,
            width: 0,
            ..self.strip
        };
        self.floor = u16::MAX;
        self.plugins.clear();
        self.spare = None;
        let mut room = (w - self.lambda.width) / col;
        let n = bars.tabs.len();
        let active = bars
            .tabs
            .iter()
            .position(|t| t.id == bars.active)
            .unwrap_or(0);
        let width = |index: usize, limit| Shape::new(&bars.tabs[index], index, limit).cells();
        // Names give way until the selected tab and both its neighbours fit, λ stays where it is.
        let near = active.saturating_sub(1)..n.min(active + 2);
        // The button for a new tab has its cells before any name, but not before one of these three.
        let least: u32 = near.clone().map(|i| width(i, 0)).sum();
        let button = room >= least + NEW_CELLS;
        if button {
            room -= NEW_CELLS;
        }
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
        let mut x = self.lambda.width;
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
        self.new = Rect {
            x,
            width: if button { NEW_CELLS * col } else { 0 },
            ..self.strip
        };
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
                let mut x = self.right.x;
                for (at, block) in bars.right.iter().enumerate() {
                    let width = right_cells(std::slice::from_ref(block), floor.into()) * col;
                    if width > 0 {
                        let place = Rect {
                            x,
                            width,
                            ..self.strip
                        };
                        self.plugins.push((at, place));
                    }
                    x += width;
                }
            }
        }
    }

    pub fn tab_hit(&self, x: f64, y: f64) -> Option<u64> {
        if self.covered {
            return None;
        }
        if self.lambda.contains((x, y)) {
            return Some(0);
        }
        self.buttons
            .iter()
            .find(|(_, r)| r.contains((x, y)))
            .map(|(id, _)| *id)
    }

    pub fn new_tab_hit(&self, x: f64, y: f64) -> bool {
        self.new_tab().is_some_and(|r| r.contains((x, y)))
    }

    pub fn address_hit(&self, x: f64, y: f64) -> bool {
        self.address_rect().contains((x, y))
    }

    /// The suggestion there, by its number in [`TabBars::suggestions`].
    pub fn suggestion_hit(&self, x: f64, y: f64) -> Option<usize> {
        self.suggestions()
            .find(|(_, r)| r.contains((x, y)))
            .map(|(i, _)| i)
    }

    /// Whether the point is on the row, or on the line that covers it.
    pub fn row_hit(&self, x: f64, y: f64) -> bool {
        self.strip.contains((x, y))
    }

    /// The row, for a frame that shows it.
    pub fn strip(&self) -> Option<Rect> {
        (self.strip.height > 0 && !self.covered).then_some(self.strip)
    }

    /// The button of the child `id`, or of λ for zero. None when the strip has no room for it, and while an address
    /// is typed there.
    pub fn button(&self, id: u64) -> Option<Rect> {
        self.held(id).filter(|_| !self.covered)
    }

    /// Whether the row has room for the tab, seen or covered.
    pub fn holds(&self, id: u64) -> bool {
        self.held(id).is_some()
    }

    fn held(&self, id: u64) -> Option<Rect> {
        if id == 0 {
            return (self.lambda.height > 0).then_some(self.lambda);
        }
        self.buttons
            .iter()
            .find(|(tab, r)| *tab == id && r.height > 0)
            .map(|(_, r)| *r)
    }

    /// The button for a new tab. None when the tabs left it no room.
    pub fn new_tab(&self) -> Option<Rect> {
        (self.new.width > 0 && self.new.height > 0 && !self.covered).then_some(self.new)
    }

    /// The suggestions that are shown, each with its number in [`TabBars::suggestions`].
    pub fn suggestions(&self) -> impl Iterator<Item = (usize, Rect)> + '_ {
        self.list.iter().copied()
    }

    /// Where [`TabBars::message`] stands, while there is one.
    pub fn message(&self) -> Option<Rect> {
        (self.message.width > 0).then_some(self.message)
    }

    /// Where [`TabBars::sign`] stands.
    pub fn sign(&self) -> Option<Rect> {
        (self.sign.width > 0).then_some(self.sign)
    }

    /// Where [`TabBars::hint`] stands.
    pub fn hint(&self) -> Option<Rect> {
        (self.hint.width > 0).then_some(self.hint)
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

    /// The block at the right with this number in [`TabBars::right`], while it is seen.
    fn plugin(&self, at: usize) -> Option<Rect> {
        let shown = self.plugins.iter().find(|(n, _)| *n == at);
        shown
            .map(|(_, place)| *place)
            .filter(|place| place.height > 0 && !self.covered)
    }

    /// The number of the block at the right that is there. It takes no click, but it can have a hint.
    pub fn plugin_hit(&self, x: f64, y: f64) -> Option<usize> {
        let on = |(_, place): &&(usize, Rect)| !self.covered && place.contains((x, y));
        self.plugins.iter().find(on).map(|(at, _)| *at)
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

    /// The line in which an address is typed, in the row's place. Empty while none is.
    pub fn address_rect(&self) -> Rect {
        if self.covered {
            self.strip
        } else {
            Rect::default()
        }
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

    pub(super) fn inset(&self, rect: Rect) -> Rect {
        let pad = self.cell.width.min(rect.width / 8);
        Rect {
            x: rect.x + pad,
            width: rect.width - 2 * pad,
            ..rect
        }
    }

    /// A line of its own over the text, with the edge of a pop-up around it.
    fn note(&mut self, place: Rect, text: &str) {
        let px = edge_px(self.cell, self.palette.shadow == 0.);
        self.fill(grown(place, px, self.size), self.palette.edge, 1.);
        self.fill(place, self.palette.panel, 1.);
        let inside = self.inset(place);
        let text = cut(text, inside.width / self.cell.width.max(1));
        self.label(inside, &text, Face::Regular, self.palette.ink);
    }

    /// The line of an address in the row's place, and what it can be completed to.
    fn address(&mut self, hits: &TabHits, bars: TabBars<'_>, text: &str) -> Rect {
        let whole = hits.list.iter().map(|(_, r)| *r).reduce(|a, b| Rect {
            y: a.y.min(b.y),
            height: a.height + b.height,
            ..a
        });
        if let Some(whole) = whole {
            self.note(whole, "");
        }
        for &(i, place) in &hits.list {
            let chosen = bars.chosen == Some(i);
            if chosen {
                self.fill(place, self.palette.focus, 1.);
                self.outline(place);
            }
            let ink = if chosen {
                self.palette.ink
            } else {
                self.palette.dim
            };
            let inside = self.inset(place);
            self.label(inside, bars.suggestions[i], Face::Regular, ink);
        }
        self.fill(hits.strip, self.palette.panel, 1.);
        let line = self.inset(hits.strip);
        self.label(line, text, Face::Regular, self.palette.ink);
        line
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

    /// The block of λ: red while the console is in front.
    fn lambda_tone(&self, front: bool) -> Tone {
        if front {
            self.row.console
        } else {
            self.row.edge
        }
    }

    /// λ on the block at the far left, and its arrow onto the bar. The letter is bold while the console is in
    /// front, so that not only the colour tells it.
    fn lambda(&mut self, lambda: Rect, front: bool, news: bool) {
        let col = self.cell.width;
        let tone = self.lambda_tone(front);
        let block = Rect {
            width: lambda.width.min((LAMBDA_CELLS - 1) * col),
            ..lambda
        };
        self.fill(block, tone.ground, 1.);
        let face = if front { Face::Bold } else { Face::Regular };
        self.middle(block, "λ", face, tone.bright);
        // Beside the letter's head, in its own colour: told without a colour, and in every font.
        let side = (col / 2).max(2);
        if news && !front && block.width == (LAMBDA_CELLS - 1) * col {
            let dot = Rect {
                x: block.x + 2 * col + (col - side) / 2,
                y: block.y + (block.height / 5).min(block.height.saturating_sub(side)),
                width: side,
                height: side.min(block.height),
            };
            self.fill(dot, tone.bright, 1.);
        }
        let arrow = Rect {
            x: lambda.x + block.width,
            width: lambda.width - block.width,
            ..lambda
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
        let (ground, number, name) = match (selected, tab.place != Place::Here) {
            (true, false) => (c.select, c.select_number, c.select_name),
            (true, true) => (c.remote, c.remote_number, c.remote_ink),
            (false, false) => (c.bar, c.number, c.name),
            (false, true) => (c.bar, c.number, c.remote_name),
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
        if shape.lone {
            self.sign(text, &mut at, Sign::Warning, selected);
            at += 1;
        } else {
            self.put(text, &mut at, 2, THIN, Face::Regular, number);
        }
        if shape.remote {
            let gap = u32::from(shape.name > 0);
            self.put(text, &mut at, 6 + gap, "remote", Face::Bold, name);
        }
        let gaps = shape.gaps();
        let cells = shape.name;
        self.put(text, &mut at, cells, tab.title, bold, name);
        let open = (shape.open > 0).then_some(Sign::Warning);
        let signs = [
            (open, gaps.0, shape.open, NOT_SECRET),
            (Sign::of(tab.state), gaps.1, shape.state, tab.state),
        ];
        for (sign, gap, cells, word) in signs {
            let Some(sign) = sign else { continue };
            at += gap;
            self.sign(text, &mut at, sign, selected);
            if cells > 1 {
                at += 1;
                let ink = if selected { name } else { sign.ink(&c) };
                self.put(text, &mut at, cells - 2, word, Face::Regular, ink);
            }
        }
    }

    /// On a selected block a sign keeps its colour, on a chip of the bar.
    fn sign(&mut self, text: Rect, at: &mut u32, sign: Sign, selected: bool) {
        let col = self.cell.width;
        if selected && (*at + 1) * col <= text.width {
            let chip = Rect {
                x: text.x + *at * col,
                width: col,
                ..text
            };
            self.fill(chip, self.row.bar, 1.);
        }
        let ink = sign.ink(&self.row);
        self.put(text, at, 1, sign.text(), Face::Bold, ink);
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

    /// The row with what stands beside it, or the line of an address. Returns where that line's text went.
    pub(super) fn tab_bars(&mut self, hits: &TabHits, bars: TabBars<'_>) -> Rect {
        if let Some(address) = bars.address {
            return self.address(hits, bars, address);
        }
        if let (Some(place), Some(text)) = (hits.message(), bars.message) {
            self.note(place, text);
        }
        if let (Some(place), Some(text)) = (hits.sign(), bars.sign) {
            self.note(place, text);
        }
        if let (Some(place), Some((_, text))) = (hits.hint(), bars.hint) {
            self.note(place, text);
        }
        self.fill(hits.strip, self.row.bar, 1.);
        self.lambda(hits.lambda, bars.active == 0, bars.news);
        for (i, &(_, button)) in hits.buttons.iter().enumerate() {
            let index = hits.first + i;
            let tab = &bars.tabs[index];
            let selected = bars.active == tab.id;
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
        if let Some(new) = hits.new_tab() {
            self.middle(new, "+", Face::Regular, self.row.number);
        }
        self.right(hits, bars.right);
        match bars.focus {
            Some(Stop::Tab(0)) => {
                let ground = self.lambda_tone(bars.active == 0).ground;
                self.frame(hits.lambda, ground);
            }
            Some(Stop::Tab(id)) => {
                if let (Some(place), Some(tab)) =
                    (hits.button(id), bars.tabs.iter().find(|t| t.id == id))
                {
                    let (ground, _) = self.grounds(tab, bars.active == id);
                    self.frame(place, ground);
                }
            }
            Some(Stop::NewTab) => {
                if let Some(new) = hits.new_tab() {
                    self.frame(new, self.row.bar);
                }
            }
            _ => {}
        }
        Rect::default()
    }
}

#[cfg(test)]
mod tests {
    use super::super::INK;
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
            right,
            ..Default::default()
        }
    }

    fn at_top(size: (u32, u32), cell: CellSize, scale: f64, bars: TabBars<'_>) -> TabHits {
        TabHits::new(size, cell, scale, RowAt::Top, bars)
    }

    #[test]
    fn the_row_is_the_last_line_or_the_first_and_an_address_covers_it() {
        let tabs = [tab(3, "bash"), tab(9, "vim")];
        let bars = row(&tabs, 9, &RIGHT);
        let bottom = TabHits::new((1200, 100), CELL, 1., RowAt::Bottom, bars);
        let top = at_top((1200, 100), CELL, 1., bars);
        // Nothing of it is another one but its height in the window.
        for hits in [&bottom, &top] {
            let places = [0, 3, 9].map(|id| hits.button(id).unwrap().x);
            assert_eq!(places, [0, 40, 160]);
            assert_eq!(hits.new_tab().map(|r| (r.x, r.width)), Some((270, 30)));
            assert_eq!(hits.spare(), Some(120 - 27 - 3));
            assert!(hits.address_rect() == Rect::default() && hits.message().is_none());
        }
        for (hits, y) in [(&bottom, 79), (&top, 35)] {
            let strip = hits.strip().unwrap();
            assert_eq!((strip.y, strip.height), (y, 21));
            let (above, on, last) = (f64::from(y) - 0.01, f64::from(y), f64::from(y) + 20.99);
            assert_eq!(
                (hits.tab_hit(45., above), hits.row_hit(45., above)),
                (None, false)
            );
            assert_eq!(
                (hits.tab_hit(45., on), hits.tab_hit(45., last)),
                (Some(3), Some(3))
            );
            assert!(hits.new_tab_hit(270., on) && hits.new_tab_hit(299.9, last));
            assert!(!hits.new_tab_hit(269.9, on) && !hits.new_tab_hit(300., on));
        }
        // Nothing of the row is seen or clicked while an address is typed there, and what the window measures for
        // it goes on.
        let typed = TabBars {
            address: Some("URL |"),
            message: Some("not now"),
            hint: Some((Stop::Tab(3), "nor this")),
            ..bars
        };
        let hits = TabHits::new((1200, 100), CELL, 1., RowAt::Bottom, typed);
        assert_eq!(hits.address_rect(), bottom.strip().unwrap());
        assert!(hits.address_hit(45., 80.) && hits.row_hit(45., 80.));
        assert_eq!(
            (hits.tab_hit(45., 80.), hits.new_tab_hit(275., 80.)),
            (None, false)
        );
        assert!(hits.strip().is_none() && hits.button(3).is_none() && hits.new_tab().is_none());
        assert!(hits.message().is_none() && hits.hint().is_none());
        assert!(hits.holds(0) && hits.holds(3) && hits.holds(9) && !hits.holds(4));
        assert_eq!(hits.spare(), bottom.spare());
        assert!(hits.keeps(5));
    }

    #[test]
    fn what_the_window_says_stands_beside_the_row_and_a_hint_at_its_block() {
        let tabs = [tab(3, "bash"), tab(9, "vim")];
        let with = |at, size, message, hint| {
            let bars = TabBars {
                message,
                hint,
                ..row(&tabs, 9, &[])
            };
            let hits = TabHits::new(size, CELL, 1., at, bars);
            let place = |r: Option<Rect>| r.map(|r| (r.x, r.y, r.width));
            (place(hits.message()), place(hits.hint()))
        };
        let (large, few) = ((600, 200), (600, 76));
        let said = Some("ten  cells");
        let hint = Some((Stop::Tab(9), "shell://"));
        // Against the right end, one line above the row, or below it; the hint begins where its block does.
        assert_eq!(
            with(RowAt::Bottom, large, said, hint),
            (Some((480, 158, 120)), Some((160, 158, 100)))
        );
        assert_eq!(
            with(RowAt::Top, large, said, hint),
            (Some((480, 56, 120)), Some((160, 56, 100)))
        );
        // λ and the button have one too, and a tab that is not in the row has none.
        let at = |stop| with(RowAt::Bottom, large, None, Some((stop, "x"))).1;
        assert_eq!(at(Stop::Tab(0)), Some((0, 158, 30)));
        assert_eq!(at(Stop::NewTab), Some((270, 158, 30)));
        assert_eq!((at(Stop::Tab(4)), at(Stop::CloseTab(9))), (None, None));
        // Both on the same cells: the hint is one line further away. It never leaves the window.
        let long = "x".repeat(50);
        let wide = with(RowAt::Bottom, large, said, Some((Stop::Tab(9), &long)));
        assert_eq!(wide, (Some((480, 158, 120)), Some((80, 137, 520))));
        let long = "x".repeat(500);
        let (message, _) = with(RowAt::Bottom, large, Some(&long), None);
        assert_eq!(message, Some((0, 158, 600)));
        // Without a line between the title and the row there is neither.
        assert_eq!(with(RowAt::Bottom, few, said, hint), (None, None));
        assert_eq!(with(RowAt::Top, few, said, hint), (None, None));
        assert_eq!(with(RowAt::Bottom, large, Some(""), None), (None, None));
    }

    #[test]
    fn the_sign_of_a_key_has_a_line_of_its_own_and_takes_no_message_away() {
        let tabs = [tab(3, "bash"), tab(9, "vim")];
        let sign = Some("Opacity 70 %");
        let with = |at, height, message, hint, address| {
            let bars = TabBars {
                message,
                sign,
                hint,
                address,
                ..row(&tabs, 9, &[])
            };
            let hits = TabHits::new((600, height), CELL, 1., at, bars);
            [hits.message(), hits.sign(), hits.hint()].map(|r| r.map(|r| (r.x, r.y, r.width)))
        };
        let asks = Some("paste waiting");
        // Alone it stands where a message would. With one it is a line further away, and the message where it was.
        let alone = with(RowAt::Bottom, 200, None, None, None);
        assert_eq!(alone, [None, Some((460, 158, 140)), None]);
        let both = with(RowAt::Bottom, 200, asks, None, None);
        assert_eq!(both, [Some((450, 158, 150)), Some((460, 137, 140)), None]);
        let top = with(RowAt::Top, 200, asks, None, None);
        assert_eq!(top, [Some((450, 56, 150)), Some((460, 77, 140)), None]);
        // A window with one line to spare keeps the message.
        let low = with(RowAt::Bottom, 35 + 21 + 21, asks, None, None);
        assert_eq!(low, [Some((450, 35, 150)), None, None]);
        // A hint that needs their cells goes over both.
        let long = "x".repeat(50);
        let hint = Some((Stop::Tab(9), long.as_str()));
        let [_, _, over] = with(RowAt::Bottom, 200, asks, hint, None);
        assert_eq!(over, Some((80, 116, 520)));
        let [_, _, over] = with(RowAt::Bottom, 200, None, hint, None);
        assert_eq!(over, Some((80, 137, 520)));
        // Nothing is told while an address is typed.
        assert_eq!(
            with(RowAt::Bottom, 200, None, None, Some("URL |")),
            [None; 3]
        );
    }

    #[test]
    fn suggestions_stand_beside_the_address_and_move_with_the_chosen_one() {
        let names: Vec<String> = (0..12).map(|i| format!("profile-{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let list = |at, size, chosen, count: usize| {
            let bars = TabBars {
                address: Some("|"),
                suggestions: &names[..count],
                chosen,
                ..row(&[], 0, &[])
            };
            let hits = TabHits::new(size, CELL, 1., at, bars);
            let list: Vec<_> = hits.suggestions().map(|(i, r)| (i, r.y)).collect();
            for (i, r) in hits.suggestions() {
                assert_eq!((r.x, r.width, r.height), (0, 240, 21));
                assert_eq!(hits.suggestion_hit(1., f64::from(r.y)), Some(i));
            }
            assert_eq!(hits.suggestion_hit(1., hits.strip.y.into()), None);
            assert_eq!(
                hits.suggestion_hit(241., f64::from(list.first().map_or(0, |l| l.1))),
                None
            );
            list
        };
        let large = (600, 400);
        // Read from the top on in both places, with the last one beside the row at the bottom.
        assert_eq!(
            list(RowAt::Bottom, large, None, 3),
            [(0, 316), (1, 337), (2, 358)]
        );
        assert_eq!(
            list(RowAt::Top, large, Some(1), 3),
            [(0, 56), (1, 77), (2, 98)]
        );
        assert!(list(RowAt::Bottom, large, None, 0).is_empty());
        let shown = |chosen, height| {
            let list = list(RowAt::Bottom, (600, height), chosen, 12);
            (list.first().map(|l| l.0), list.len())
        };
        // Eight at most, and fewer in a low window, always with the chosen one.
        assert_eq!(shown(None, 400), (Some(0), 8));
        assert_eq!(shown(Some(7), 400), (Some(0), 8));
        assert_eq!(shown(Some(8), 400), (Some(1), 8));
        assert_eq!(shown(Some(11), 400), (Some(4), 8));
        assert_eq!(shown(Some(11), 35 + 21 + 42), (Some(10), 2));
        assert_eq!(shown(Some(11), 40), (None, 0));
    }

    #[test]
    fn a_tab_that_does_not_just_run_has_a_sign_and_a_colour_with_and_without_names() {
        for (state, text, ink) in [
            ("ended", "■", CLASSIC.number),
            ("verifying", "…", CLASSIC.wait),
            ("asks", "?", CLASSIC.wait),
            ("check key", "?", CLASSIC.wait),
            ("key changed", "!", CLASSIC.warn),
            ("key refused", "!", CLASSIC.warn),
            ("SSH error", "!", CLASSIC.warn),
            ("failed", "!", CLASSIC.warn),
            ("failed start", "!", CLASSIC.warn),
            ("not drawn", "!", CLASSIC.warn),
        ] {
            let sign = Sign::of(state).unwrap();
            assert_eq!((sign.text(), sign.ink(&CLASSIC)), (text, ink), "{state}");
            assert_ne!(ink, CLASSIC.name);
            let tab = TabLabel {
                state,
                ..tab(1, "zsh")
            };
            let shape = |limit| Shape::new(&tab, 0, limit);
            assert_eq!(shape(20).state, 2 + state.len() as u32, "{state}");
            assert_eq!((shape(0).state, shape(0).named), (1, true), "{state}");
        }
        assert_eq!(Sign::of("running"), None);
        assert_eq!(Shape::new(&tab(1, "zsh"), 0, 0).cells(), 5);
    }

    #[test]
    fn a_telnet_tab_says_in_every_state_and_width_that_it_is_not_secret() {
        for (state, sign) in [
            ("connected", None),
            ("connecting", Some(Sign::Waits)),
            ("stopped", Some(Sign::Ended)),
            ("ended", Some(Sign::Ended)),
            ("refused", Some(Sign::Warning)),
            ("no answer", Some(Sign::Warning)),
        ] {
            assert_eq!(Sign::of(state), sign, "{state}");
            for place in [Place::Remote, Place::RemoteNamed] {
                let tab = TabLabel {
                    url: "telnet://box",
                    state,
                    place,
                    ..tab(1, "box")
                };
                for limit in NAME_CELLS {
                    let shape = Shape::new(&tab, 0, limit);
                    let whole = if limit >= 12 { 12 } else { 0 };
                    let told = (shape.open, shape.lone, shape.named);
                    assert_eq!(told, (whole, limit < 12, true), "{state} {limit}");
                    // As many cells more as the words and their blank have.
                    let other = TabLabel {
                        url: "ssh://a@box",
                        ..tab
                    };
                    let less = Shape::new(&other, 0, limit);
                    assert_eq!((less.open, less.state), (0, shape.state));
                    if limit > 0 {
                        let gap = u32::from(whole > 0);
                        assert_eq!(shape.cells(), less.cells() + whole + gap);
                    }
                }
            }
        }
        for (url, open) in [("ftp://box", true), ("sftp://box", false)] {
            let tab = TabLabel {
                url,
                ..tab(1, "box")
            };
            assert_eq!(tab.not_secret(), open, "{url}");
        }
        // A number alone still has the sign beside it, before the three cells that a cross takes.
        let tab = TabLabel {
            url: "telnet://box",
            ..tab(1, "box")
        };
        assert_eq!(Shape::new(&tab, 0, 0).cells(), 8);
    }

    #[test]
    fn the_sign_that_nothing_is_secret_is_drawn_whichever_tab_is_selected() {
        use crate::snapshot::console_fixture::{TestConsole, term};
        let Some(gpu) = xiu_draw::headless_device() else {
            return;
        };
        // Behind λ (4 cells), an arrow, a blank, the number, a blank, a thin arrow, a blank, the name and a blank.
        let whole = 40 + 10 * (2 + 2 + 2 + 3 + 1);
        // In place of the thin arrow with names cut short, and with numbers alone.
        let lone = 40 + 10 * (2 + 2);
        let cross = Some(Stop::CloseTab(1));
        for (cols, count, sign, active, focus) in [
            (84, 1, whole, 0, None),
            (84, 1, whole, 1, None),
            (84, 1, whole, 1, cross),
            (40, 5, lone, 1, None),
            (40, 5, lone, 2, None),
            (40, 5, lone, 1, cross),
            (23, 5, lone, 1, None),
            (23, 5, lone, 1, cross),
        ] {
            let mut scene = TestConsole::new(&gpu, &term(cols, 6), 1., 5 * 512 * 512);
            scene.painter.set_tab_bars(true);
            let grid = term(cols, 4);
            let (width, height) = scene.size;
            let mut warned = |url| {
                let name = if count == 1 {
                    "box"
                } else {
                    "a-computer-with-a-long-name"
                };
                let tabs: Vec<_> = (1..=count)
                    .map(|id| TabLabel {
                        url,
                        state: "connected",
                        place: Place::Remote,
                        ..tab(id, name)
                    })
                    .collect();
                let bars = TabBars {
                    tabs: &tabs,
                    active,
                    focus,
                    ..Default::default()
                };
                let widgets = crate::Widgets {
                    tabs: Some(bars),
                    ..Default::default()
                };
                scene.full_frame(&gpu, &grid, widgets);
                let pixels = scene.pixels(&gpu, false);
                let cell =
                    (height - 14..height).flat_map(|y| (sign..sign + 10).map(move |x| (x, y)));
                let at = cell.map(|(x, y)| ((y * width + x) * 4) as usize);
                at.filter(|&at| pixels[at..at + 3] == CLASSIC.warn).count()
            };
            assert!(warned("telnet://box") > 0, "{cols} {active} {focus:?}");
            assert_eq!(warned("ssh://a@box"), 0, "{cols} {active} {focus:?}");
        }
    }

    #[test]
    fn every_text_of_the_row_is_readable_on_its_block_in_each_set() {
        for (set, least) in [(CLASSIC, 4.5), (VIVID, 4.5), (CONTRAST, 7.)] {
            let mut pairs = vec![
                (set.number, set.bar),
                (set.name, set.bar),
                (set.warn, set.bar),
                (set.wait, set.bar),
                (set.remote_name, set.bar),
                (set.select_number, set.select),
                (set.select_name, set.select),
                (set.remote_number, set.remote),
                (set.remote_ink, set.remote),
            ];
            let grounds = [
                Ground::Well,
                Ground::Card,
                Ground::Slab,
                Ground::Tag,
                Ground::Remote,
                Ground::Edge,
            ];
            for tone in grounds
                .map(|ground| set.tone(ground))
                .into_iter()
                .chain([set.console])
            {
                let inks = [Ink::Quiet, Ink::Bright, Ink::Calm, Ink::Warm, Ink::Hot];
                pairs.extend(inks.map(|ink| (tone.ink(ink), tone.ground)));
            }
            for (ink, ground) in pairs {
                let c = Theme::contrast(ink, ground);
                assert!(c >= least, "{ink:?} on {ground:?}: {c:.2}:1");
            }
            // What only marks a place is told apart from its ground, as the frame of the keys is.
            for (mark, ground) in [
                (set.console.ground, set.edge.ground),
                (set.select, set.bar),
                (set.remote, set.bar),
                (set.edge.ground, set.bar),
            ] {
                assert!(
                    Theme::contrast(mark, ground) >= 3.,
                    "{mark:?} on {ground:?}"
                );
            }
            // Beside the processors the graphics card is a block of its own.
            let (load, card) = (set.tone(Ground::Well), set.tone(Ground::Card));
            assert_ne!(load.ground, card.ground);
            // λ is on red in every set while the console is in front, and on no red otherwise.
            let red = |[r, g, b]: Rgb| r >= 150 && u32::from(r) > 5 * u32::from(g.max(b));
            assert!(red(set.console.ground) && !red(set.edge.ground));
        }
        for set in [CLASSIC, VIVID] {
            // A share that is fine is blue for the card and green for the processors.
            let ([r, g, b], [_, green, blue]) = (
                set.tone(Ground::Card).ink(Ink::Calm),
                set.tone(Ground::Well).ink(Ink::Calm),
            );
            assert!(b > g && g > r && green > blue);
            // Another computer's colours are used for nothing else in the row.
            let mut others = vec![set.bar, set.number, set.name, set.warn, set.wait];
            others.push(set.select);
            others.push(set.select_number);
            for tone in [set.well, set.card, set.slab, set.tag, set.edge, set.console] {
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
        let hits = at_top((1200, 100), CELL, 1., row(&tabs, 9, &[]));
        // λ and its arrow, then for each tab an arrow's cell and a blank at both ends, its number, a thin arrow
        // between blanks, and its name.
        let places: Vec<_> = [0, 3, 9, 4].map(|id| hits.button(id).unwrap()).into();
        assert_eq!(
            places.iter().map(|r| (r.x, r.width)).collect::<Vec<_>>(),
            [(0, 40), (40, 120), (160, 180), (340, 110)]
        );
        // Which tab is selected moves nothing.
        let other = at_top((1200, 100), CELL, 1., row(&tabs, 3, &[]));
        assert_eq!(other.button(9), hits.button(9));
        tabs.push(tab(11, "less"));
        let hits = at_top((1200, 100), CELL, 1., row(&tabs, 9, &[]));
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
        let hits = at_top((2000, 100), CELL, 1., row(&long, 1, &[]));
        let widths: Vec<_> = long
            .iter()
            .map(|t| hits.button(t.id).unwrap().width)
            .collect();
        assert_eq!(widths, [280, 140, 190, 360, 150]);
    }

    #[test]
    fn the_right_side_gives_way_to_the_tabs_lowest_rank_first() {
        let tabs = [tab(1, "vim"), tab(2, "zsh"), tab(3, "htop")];
        // 4 cells of λ, 34 of tabs and 3 of the button. The right side: 31 for the load, of which 9 the bars, 5 the
        // share and 15 the three numbers; 13 the day, 8 the time, 10 the host.
        for (cells, right, kept) in [
            (120, 62, 0..6),
            (103, 62, 0..6),
            (102, 47, 1..6),
            (88, 47, 1..6),
            (87, 38, 2..6),
            (79, 38, 2..6),
            (78, 31, 3..6),
            (72, 31, 3..6),
            (71, 18, 4..6),
            (59, 18, 4..6),
            (58, 10, 5..6),
            (51, 10, 5..6),
            (50, 0, 6..6),
            (41, 0, 6..6),
        ] {
            let hits = at_top((cells * 10, 100), CELL, 1., row(&tabs, 2, &RIGHT));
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
            assert_eq!(hits.spare(), Some(cells - 41), "{cells} cells");
            let floor = (!kept.is_empty()).then_some(kept.start);
            assert_eq!(right_floor(&RIGHT, cells - 41), floor, "{cells} cells");
        }
        // Each block is found where it is drawn, by its number, also when one before it has gone.
        let place = |hits: &TabHits, x: u32| hits.plugin_hit(f64::from(x * 10), 40.);
        let hits = at_top((1200, 100), CELL, 1., row(&tabs, 2, &RIGHT));
        for (at, from, to) in [(0, 58, 89), (1, 89, 102), (2, 102, 110), (3, 110, 120)] {
            assert_eq!(
                (place(&hits, from), place(&hits, to - 1)),
                (Some(at), Some(at))
            );
            assert_eq!(
                hits.plugin(at).map(|r| (r.x, r.width)),
                Some((from * 10, (to - from) * 10))
            );
        }
        assert_eq!(
            (place(&hits, 57), hits.plugin_hit(600., 100.)),
            (None, None)
        );
        let hits = at_top((780, 100), CELL, 1., row(&tabs, 2, &RIGHT));
        assert_eq!((place(&hits, 47), place(&hits, 46)), (Some(1), None));
        assert!(hits.plugin(0).is_none());
        let typed = TabBars {
            address: Some("URL |"),
            ..row(&tabs, 2, &RIGHT)
        };
        assert_eq!(place(&at_top((1200, 100), CELL, 1., typed), 60), None);
        // The right side is gone before a name is cut, and names are cut before a tab beside the selected one
        // is hidden.
        let hits = at_top((370, 100), CELL, 1., row(&tabs, 2, &RIGHT));
        assert!(hits.right().is_none() && hits.spare().is_none());
        let widths = [1, 2, 3].map(|id| hits.button(id).unwrap().width);
        assert_eq!(widths, [100, 100, 100]);
        assert_eq!(hits.new_tab().map(|r| (r.x, r.width)), Some((340, 30)));
        // Blocks that show nothing take no room, and an empty list is no right side.
        let empty = [RowBlock {
            ground: Ground::Well,
            items: &[text("", 0)],
        }];
        for right in [&empty[..], &[]] {
            let hits = at_top((1200, 100), CELL, 1., row(&tabs, 2, right));
            assert!(hits.right().is_none() && !hits.keeps(0));
            assert_eq!((hits.spare(), right_floor(right, 79)), (Some(79), None));
        }
    }

    #[test]
    fn ssh_tabs_keep_the_remote_badge_and_key_warning_and_messages_stand_above_the_row() {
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
            (
                1,
                Some("Clipboard busy"),
                Some("https://example.test/"),
                "check key",
            ),
            (1, None, Some("https://example.test/"), "key refused"),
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
                ..Default::default()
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
            let y = height - 14;
            let selected = (((y + 1) * width + 55) * 4) as usize;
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
            // In the row: the number, the word before a name that was given, the name, the warning with its sign in
            // its colour on a chip of the bar.
            check(60, y, "1", Face::Regular, CLASSIC.remote_number);
            check(100, y, "remote", Face::Bold, CLASSIC.remote_ink);
            check(170, y, tab.title, Face::Bold, CLASSIC.remote_ink);
            let sign = Sign::of(state).unwrap();
            check(230, y, sign.text(), Face::Bold, sign.ink(&CLASSIC));
            let chip = ((y * width + 230) * 4) as usize;
            assert_eq!(pixels[chip..chip + 3], CLASSIC.bar);
            check(250, y, state, Face::Regular, CLASSIC.remote_ink);
            if count > 1 {
                let x = 40 + Shape::new(&tab, 0, NAME_CELLS[0]).cells() * 10;
                check(x + 20, y, "2", Face::Regular, CLASSIC.number);
                check(x + 60, y, "remote", Face::Bold, CLASSIC.remote_name);
                check(x + 130, y, tab.title, Face::Regular, CLASSIC.remote_name);
                check(x + 190, y, "!", Face::Bold, CLASSIC.warn);
                check(x + 210, y, state, Face::Regular, CLASSIC.warn);
            }
            // What the window has to say goes before a preview, on the line above, against the right end.
            let message_at = scene.painter.tab_hits.message();
            assert_eq!(message_at.is_some(), message.or(status).is_some());
            if let Some(text) = message.or(status) {
                let x = width - (text.len() as u32 + 1) * 10;
                check(x, y - 14, text, Face::Regular, INK);
            }
        }
    }

    #[test]
    fn lambda_is_bold_on_red_only_while_the_console_is_in_front() {
        use crate::glyphs::FontSource;
        use crate::snapshot::console_fixture::{StandIn, TestConsole, term};
        let Some(gpu) = xiu_draw::headless_device() else {
            return;
        };
        let mut scene = TestConsole::new(&gpu, &term(84, 6), 1., 5 * 512 * 512);
        scene.painter.set_tab_bars(true);
        let tabs = [tab(1, "one")];
        let mask = |face| StandIn(1.).draw_for("λ", 10, 14, face).unwrap();
        assert_ne!(mask(Face::Bold), mask(Face::Regular));
        // The console, a tab, and what is neither.
        for (active, news) in [
            (0, false),
            (0, true),
            (1, false),
            (1, true),
            (u64::MAX, true),
        ] {
            let front = active == 0;
            let bars = TabBars {
                tabs: &tabs,
                active,
                news,
                ..Default::default()
            };
            scene.full_frame(
                &gpu,
                &term(84, 4),
                crate::Widgets {
                    tabs: Some(bars),
                    ..Default::default()
                },
            );
            let (width, height) = scene.size;
            let pixels = scene.pixels(&gpu, false);
            let at = |x: u32, y: u32| {
                let at = ((y * width + x) * 4) as usize;
                [pixels[at], pixels[at + 1], pixels[at + 2]]
            };
            let tone = if front { CLASSIC.console } else { CLASSIC.edge };
            // λ stands in the middle of its three cells, in the last line.
            let y = height - 14;
            assert_eq!(at(2, y + 1), tone.ground, "{active}");
            // What the console printed out of sight is a dot behind the letter, which it leaves as it is.
            let dot = (20..30).flat_map(|x| (y..height).map(move |y| (x, y)));
            let dark = dot.filter(|&(x, y)| at(x, y) == tone.bright).count();
            assert_eq!(dark, if news && !front { 25 } else { 0 }, "{active} {news}");
            let face = if front { Face::Bold } else { Face::Regular };
            for (i, value) in mask(face).iter().enumerate() {
                let is = at(10 + i as u32 % 10, y + i as u32 / 10);
                match value {
                    255 => assert_eq!(is, tone.bright, "{active}: {i}"),
                    0 => assert_eq!(is, tone.ground, "{active}: {i}"),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn strip_keeps_the_active_tab_and_both_neighbours_clickable_at_minimum_width() {
        let tabs: Vec<_> = (0..64).map(|i| tab(8 + 2 * i, "console")).collect();
        for active in [0, 8, 84, 134] {
            let bars = row(&tabs, active, &RIGHT);
            let hits = at_top((240, 100), CELL, 1., bars);
            let index = tabs.iter().position(|t| t.id == active).unwrap_or(0);
            for near in &tabs[index.saturating_sub(1)..(index + 2).min(64)] {
                assert!(hits.button(near.id).is_some(), "{active}: {}", near.id);
            }
            // The names have gone: a tab is an arrow's cell and a blank at both ends of its number. What is shown is
            // one run without a gap behind λ, and behind it the button, where three numbers leave it room.
            let (width, count, button) = match index {
                0 => (50, 3, true),
                63 => (60, 2, true),
                _ => (60, 3, false),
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
            let new = hits.new_tab().map(|r| (r.x, r.width));
            assert_eq!(new, button.then_some((x, 30)), "{active}");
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
        }
        // With a little more room the names come back shortened, before any tab but those three is added.
        let hits = at_top((490, 100), CELL, 1., row(&tabs, 84, &[]));
        let widths: Vec<_> = tabs
            .iter()
            .filter_map(|t| hits.button(t.id))
            .map(|r| r.width)
            .collect();
        assert_eq!(widths, [130, 130, 130]);
    }

    #[test]
    fn a_line_that_is_too_long_says_that_something_is_left_out() {
        for (most, shown) in [(9, "file:///a"), (8, "file://…"), (1, "…"), (0, "…")] {
            assert_eq!(cut("file:///a", most), shown);
        }
        // A wide character is whole or not there.
        assert_eq!(
            (cut("修修修", 6), cut("修修修", 4)),
            ("修修修".into(), "修…".into())
        );
    }

    #[test]
    fn hidden_and_tiny_frames_cannot_reuse_an_old_target_or_overlap_buttons() {
        let cell = CellSize {
            width: 15,
            height: 31,
        };
        let bars = TabBars {
            message: Some("busy"),
            ..row(&[], 0, &RIGHT)
        };
        let typed = TabBars {
            address: Some("URL |"),
            suggestions: &["work"],
            ..bars
        };
        let mut hits = at_top((320, 200), cell, 1.5, bars);
        assert_eq!(hits.tab_hit(59., 60.), Some(0));
        assert_eq!(hits.tab_hit(60., 60.), None);
        assert_eq!(hits.right().map(|r| (r.x, r.width)), Some((170, 150)));
        assert!(hits.new_tab().is_some() && hits.message().is_some());
        for at in [RowAt::Bottom, RowAt::Top] {
            let top = margins(1.5).top;
            hits.layout((320, 200), cell, top, at, typed);
            assert!(hits.address_hit(319., hits.strip.y.into()));
            assert_eq!(hits.suggestions().count(), 1);
            hits.layout((20, 64), cell, top, at, bars);
            assert_eq!(hits.tab_hit(19., 63.), Some(0));
            assert_eq!(hits.tab_hit(31., 60.), None);
            assert!(hits.right().is_none() && !hits.keeps(5));
            assert!(hits.new_tab().is_none() && hits.message().is_none());
            assert_eq!(
                (hits.suggestions().count(), hits.address_rect().width),
                (0, 0)
            );
            hits.layout((0, 0), cell, top, at, typed);
            assert_eq!(hits.tab_hit(0., 0.), None);
            assert!(!hits.address_hit(0., 0.) && !hits.row_hit(0., 0.));
            assert!(hits.right().is_none() && hits.suggestions().count() == 0);
        }
    }
}

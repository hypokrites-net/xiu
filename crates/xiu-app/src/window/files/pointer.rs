//! Where everything stands in a folder tab, and what the mouse and the keys do there. The page is drawn from the same
//! numbers, so what is under the pointer is what is seen under it.
use super::explorer::{Common, Explorer, title};
use super::jobs::Act;
use super::source::*;
use super::view::*;

pub(crate) const TOOLS: f32 = 44.;
pub(crate) const LINE: f32 = 28.;
/// Height of a menu item and the padding and border around all the items.
pub(super) const MENU_ROW: f32 = 28.;
pub(super) const MENU_INSET: f32 = 10.;
pub(crate) const ROW: f32 = 26.;
/// A line of the list of jobs.
pub(crate) const TASK: f32 = 34.;
pub(crate) const CELL: [f32; 2] = [116., 104.];
/// The rooms and the sizes of small, middle and large icons.
const CELLS: [[f32; 2]; 3] = [[92., 84.], CELL, [180., 160.]];
pub(crate) const SIGNS: [u32; 3] = [32, 48, 96];
/// Before somebody has made them wider.
pub(crate) const COLUMN: f32 = 236.;
pub(crate) const SIDE: f32 = 190.;
/// About as wide is a letter of the page.
const LETTER: f32 = 7.2;
/// What a scroll bar takes at most.
const BAR: f32 = 16.;
/// Below this the side list goes, and the tools become fewer.
pub(crate) const NARROW: f32 = 640.;
/// What is known of the chosen thing, at the right, and from which width of the window on it has room.
pub(crate) const INFO: f32 = 240.;
const INFO_FROM: f32 = 760.;
/// The heading of a group is as high as a row of the list.
pub(crate) const HEAD: f32 = ROW;
/// What the line under the name of an icon takes that says how large it is.
pub(crate) const FACT: f32 = 16.;

const DOUBLE_MS: u64 = 500;
/// A folder under what is dragged opens after so long.
const OPENS_MS: u64 = 900;
/// So far the mouse goes before it drags.
const FAR: f32 = 6.;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    fn meets(self, other: Self) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }
}

/// What the mouse was pressed on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum On {
    Row(usize, usize, usize),
    Ground(usize, usize),
    Favourite(usize),
    /// A border that can be moved, and how wide it was.
    Edge(Border, f32),
    /// The headings of the list.
    Heads,
    Step(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Border {
    /// At the left of a heading.
    Head(usize),
    /// At the right of a folder that has a column.
    Column(usize),
    Side,
}

#[derive(Clone, Debug)]
struct Down {
    on: On,
    at: [f32; 2],
    secondary: bool,
    /// It was chosen before, and is chosen alone when nothing is dragged.
    alone: bool,
}

/// Where what is dragged would land.
#[derive(Clone)]
pub(crate) enum Target {
    Folder(Link, Vec<u8>),
    /// Between the favourites, before this one.
    Side(usize),
    /// Another tab of the window.
    Tab(u64),
}

impl PartialEq for Target {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Folder(a, p), Self::Folder(b, q)) => a.same_place(b) && p == q,
            (Self::Side(a), Self::Side(b)) => a == b,
            (Self::Tab(a), Self::Tab(b)) => a == b,
            _ => false,
        }
    }
}

pub(crate) struct Drag {
    pub link: Link,
    pub items: Vec<Vec<u8>>,
    /// The favourite that is dragged itself.
    pub favourite: Option<usize>,
    pub over: Option<Target>,
    /// None where it cannot land.
    pub act: Option<Act>,
    pub at: [f32; 2],
    /// Another program drags it.
    pub outside: bool,
    since: u64,
}

impl Drag {
    /// Whether it is for other programs, too. A favourite is only a place.
    #[cfg(any(windows, test))]
    pub(crate) fn goes_out(&self) -> bool {
        !self.outside && self.favourite.is_none()
    }
}

#[derive(Default)]
pub(crate) struct Mouse {
    down: Option<Down>,
    /// Around what is being chosen, in the page.
    pub frame: Option<Area>,
    pub drag: Option<Drag>,
    clicked: Option<(u64, Vec<u8>)>,
    bordered: Option<(u64, Border)>,
    /// Where the button was pressed last.
    pub last: [f32; 2],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Down { secondary: bool },
    Move,
    Up,
    Cancel,
}

fn numbers(press: &str) -> (&str, Vec<usize>) {
    let (what, rest) = press.split_once(':').unwrap_or((press, ""));
    let numbers = rest.split(':').map_while(|n| n.parse().ok()).collect();
    (what, numbers)
}

/// Fold from the place towards the current folder until the line fits. Allow for
/// the text, the button padding and border, and a 12 px separator between parts.
pub(super) fn folded_steps(parts: &[(String, &[u8])], width: f32) -> std::ops::Range<usize> {
    let wide = |(name, _): &(String, &[u8])| {
        (xiu_core::text::str_width(name) as f32 * LETTER + 14.).max(28.) + 12.
    };
    let mut used = parts.iter().map(wide).sum::<f32>() - 12.;
    let mut end = 1;
    if used > width {
        used += 28. + 12.; // The ellipsis and its separator.
        while used > width && end + 2 < parts.len() {
            used -= wide(&parts[end]);
            end += 1;
        }
    }
    1..end
}

impl Explorer {
    pub(crate) fn side_width(&self, common: &Common) -> f32 {
        if common.side_hidden || self.size[0] < NARROW {
            0.
        } else {
            common.side.min(self.size[0] / 2.)
        }
    }

    /// Where the lines below the folders begin.
    pub(crate) fn foot(&self, common: &Common) -> f32 {
        let tasks = common.tasks.len().min(5) as f32 * TASK;
        let way = if common.way_hidden { 0. } else { LINE };
        (self.size[1] - LINE - way - tasks).max(TOOLS + 60.)
    }

    /// Why what is known of the chosen thing has no room at the right, if it has none.
    pub(crate) fn no_info(&self) -> Option<&'static str> {
        (self.size[0] < INFO_FROM)
            .then_some("The window is too narrow for it. Alt+Enter says it, too.")
    }

    /// The width of what is known of the chosen thing, at the right.
    pub(crate) fn info_width(&self, common: &Common) -> f32 {
        if common.info && self.no_info().is_none() {
            INFO
        } else {
            0.
        }
    }

    /// The room of one half, without the line that names it.
    pub(crate) fn area(&self, half: usize, common: &Common) -> Area {
        let side = self.side_width(common);
        let count = self.halves.len() as f32;
        let w = (self.size[0] - side - self.info_width(common)) / count;
        let named = if self.halves.len() > 1 { LINE } else { 0. };
        let y = TOOLS + named;
        Area {
            x: side + w * half as f32,
            y,
            w,
            h: (self.foot(common) - y).max(40.),
        }
    }

    /// The part of a half in which the rows of a column are, as it is seen in the page.
    pub(crate) fn body(&self, half: usize, column: usize, common: &Common) -> Area {
        let area = self.area(half, common);
        match self.halves[half].view.how.look {
            Look::Icons => area,
            Look::List => Area {
                y: area.y + ROW,
                h: area.h - ROW,
                ..area
            },
            Look::Columns => {
                let across = self.scroll(&format!("h{half}"))[0];
                Area {
                    x: area.x + common.column * column as f32 - across,
                    w: common.column,
                    h: area.h - BAR,
                    ..area
                }
            }
            Look::Gallery => Area {
                y: area.y + area.h - CELL[1] - BAR,
                h: CELL[1] + BAR,
                ..area
            },
        }
    }

    pub(crate) fn part(&self, half: usize, column: usize) -> String {
        match self.halves[half].view.how.look {
            Look::Columns => format!("c{half}-{column}"),
            _ => format!("v{half}"),
        }
    }

    pub(crate) fn scroll(&self, id: &str) -> [f32; 2] {
        self.scrolls.get(id).copied().unwrap_or_default()
    }

    /// The room of one icon with its name.
    pub(crate) fn cell(&self, half: usize) -> [f32; 2] {
        let how = self.halves[half].view.how;
        match how.look {
            Look::Icons => CELLS[usize::from(how.big).min(2)],
            _ => CELL,
        }
    }

    /// The same with the line that says how large each is, where somebody asked for it.
    fn cell_in(&self, half: usize, common: &Common) -> [f32; 2] {
        let [w, h] = self.cell(half);
        let fact = common.icon_facts && self.halves[half].view.how.look == Look::Icons;
        [w, h + if fact { FACT } else { 0. }]
    }

    /// Where the heading of a group stands in what is scrolled.
    pub(crate) fn head_place(
        &self,
        half: usize,
        column: usize,
        group: usize,
        common: &Common,
    ) -> Area {
        let view = &self.halves[half].view;
        let heads = view.heads_of(column);
        let first = self.place_in(half, column, heads[group].0, common);
        Area {
            x: 0.,
            y: first.y - HEAD,
            w: self.area(half, common).w,
            h: HEAD,
        }
    }

    /// So many stand beside each other.
    pub(crate) fn across(&self, half: usize, common: &Common) -> usize {
        match self.halves[half].view.how.look {
            Look::Icons => {
                (((self.area(half, common).w - BAR) / self.cell(half)[0]) as usize).max(1)
            }
            _ => 1,
        }
    }

    /// Where a row of the column that has the keys stands in what is scrolled.
    pub(crate) fn place(&self, half: usize, at: usize, common: &Common) -> Area {
        self.place_in(half, self.halves[half].view.active, at, common)
    }

    /// Where a row stands in what is scrolled. Each group begins a line of its own under its heading.
    pub(crate) fn place_in(&self, half: usize, column: usize, at: usize, common: &Common) -> Area {
        let [w, h] = self.cell_in(half, common);
        let view = &self.halves[half].view;
        let heads = view.heads_of(column);
        // The group of the row: the last that begins at it or before it.
        let group = heads.partition_point(|(first, _)| *first <= at);
        match view.how.look {
            Look::Icons => {
                let across = self.across(half, common);
                let (mut first, mut y) = (0, 0.);
                for (begins, _) in heads.iter().take(group) {
                    let lines = (begins - first).div_ceil(across);
                    y += lines as f32 * h + HEAD;
                    first = *begins;
                }
                let at = at - first;
                Area {
                    x: (at % across) as f32 * w,
                    y: y + (at / across) as f32 * h,
                    w,
                    h,
                }
            }
            Look::Gallery => Area {
                x: at as f32 * w,
                y: 0.,
                w,
                h,
            },
            Look::List | Look::Columns => Area {
                x: 0.,
                y: at as f32 * ROW + group as f32 * HEAD,
                w: self.area(half, common).w,
                h: ROW,
            },
        }
    }

    /// The rows that are drawn: those in sight and some around them, in steps, so that the page is not written anew at
    /// every turn of the wheel.
    pub(crate) fn drawn(
        &self,
        half: usize,
        column: usize,
        common: &Common,
    ) -> std::ops::Range<usize> {
        let view = &self.halves[half].view;
        let count = view.columns[column].len();
        let body = self.body(half, column, common);
        let [x, y] = self.scroll(&self.part(half, column));
        let across = self.across(half, common);
        let (from, seen, one) = match view.how.look {
            Look::Icons => (y, body.h, self.cell_in(half, common)[1]),
            Look::Gallery => (x, body.w, CELL[0]),
            _ => (y, body.h, ROW),
        };
        let step = 16;
        let lines = (seen / one).ceil() as usize + 1;
        let first = (from / one) as usize / step * step;
        let first = first.saturating_sub(step);
        let last = first + (lines / step + 4) * step;
        if view.heads_of(column).is_empty() || view.how.look == Look::Gallery {
            return (first * across).min(count)..(last * across).min(count);
        }
        // Under headings a row is not where its number says: the same lines, found by where the rows stand.
        let (top, bottom) = (first as f32 * one, last as f32 * one);
        let before = |limit: f32, ends: bool| {
            let (mut low, mut high) = (0, count);
            while low < high {
                let middle = (low + high) / 2;
                let place = self.place_in(half, column, middle, common);
                let edge = if ends { place.y + place.h } else { place.y };
                if edge <= limit {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            low
        };
        before(top, true)..before(bottom, false)
    }

    /// Scrolls so that the row with the cursor is seen.
    pub(crate) fn reveal_in(&mut self, common: &Common) {
        let half = self.front;
        let column = self.halves[half].view.active;
        if self.halves[half].view.columns[column].is_empty() {
            return;
        }
        let mut row = self.place(half, self.halves[half].view.cursor, common);
        // The first of a group is seen with its heading.
        let heads = self.halves[half].view.heads_of(column);
        if heads
            .iter()
            .any(|(first, _)| *first == self.halves[half].view.cursor)
            && self.halves[half].view.how.look != Look::Gallery
        {
            row.y -= HEAD;
            row.h += HEAD;
        }
        let body = self.body(half, column, common);
        let id = self.part(half, column);
        let [x, y] = self.scroll(&id);
        let near =
            |at: f32, from: f32, len: f32, seen: f32| at.max(from + len - seen).min(from).max(0.);
        let to = match self.halves[half].view.how.look {
            Look::Gallery => [near(x, row.x, row.w, body.w - BAR), 0.],
            _ => [0., near(y, row.y, row.h, body.h - 2.)],
        };
        if to != [x, y] {
            self.scrolls.insert(id.clone(), to);
            self.scrolled.push(id);
        }
        if self.halves[half].view.how.look == Look::Columns {
            let id = format!("h{half}");
            let [x, _] = self.scroll(&id);
            let area = self.area(half, common);
            // The next column is seen, too.
            let wide = common.column;
            let to = near(x, wide * column as f32, wide * 2., area.w);
            if to != x {
                self.scrolls.insert(id.clone(), [to, 0.]);
                self.scrolled.push(id);
            }
        }
    }

    /// The mouse in the page. `press` is what a button under it would ask for. False leaves it to the page.
    pub(crate) fn pointer(
        &mut self,
        event: Event,
        at: [f32; 2],
        press: Option<&str>,
        mods: Mods,
        now: u64,
        common: &mut Common,
    ) -> bool {
        match event {
            Event::Down { secondary } => self.down(at, press, secondary, mods, common),
            Event::Move => self.moved(at, press, mods, now, common),
            Event::Up => self.up(at, now, common),
            Event::Cancel => {
                let was = self.mouse.down.is_some() || self.mouse.drag.is_some();
                self.mouse.down = None;
                self.mouse.frame = None;
                self.mouse.drag = None;
                was
            }
        }
    }

    fn down(
        &mut self,
        at: [f32; 2],
        press: Option<&str>,
        secondary: bool,
        mods: Mods,
        common: &mut Common,
    ) -> bool {
        self.mouse.last = at;
        self.forget_letters();
        let Some(press) = press.filter(|_| self.ask.is_none() && self.menu.is_none()) else {
            return false;
        };
        let (what, n) = numbers(press);
        let mut alone = false;
        let on = match (what, n.as_slice()) {
            ("n", &[half, column, row]) if half < self.halves.len() => {
                self.take_front(half, column, common);
                let view = self.view_mut();
                let Some(path) = view.rows().get(row).map(|r| r.item.path.clone()) else {
                    return true;
                };
                let chosen = view.chosen.contains(&path);
                match () {
                    _ if secondary && chosen => view.cursor = row,
                    _ if mods.shift && !secondary => view.stretch(row),
                    _ if mods.ctrl && !secondary => view.turn(row),
                    _ if chosen => {
                        view.cursor = row;
                        alone = true;
                    }
                    _ => view.pick(row),
                }
                On::Row(half, column, row)
            }
            ("g", &[half, column]) if half < self.halves.len() => {
                self.take_front(half, column, common);
                if !mods.ctrl && !mods.shift {
                    self.view_mut().chosen.clear();
                }
                On::Ground(half, column)
            }
            ("fav", &[at]) if !secondary => On::Favourite(at),
            ("step", &[half, step]) if secondary && half == self.front => On::Step(step),
            ("edge", &[column]) if !secondary && (1..4).contains(&column) => {
                On::Edge(Border::Head(column), common.widths[column])
            }
            ("column-edge", &[half, column]) if !secondary && half < self.halves.len() => {
                self.front = half;
                On::Edge(Border::Column(column), common.column)
            }
            ("side-edge", _) if !secondary => On::Edge(Border::Side, common.side),
            (
                "by-name" | "by-time" | "by-size" | "by-kind" | "by-rights" | "by-ending" | "edge",
                _,
            ) if secondary => On::Heads,
            _ => return false,
        };
        self.mouse.down = Some(Down {
            on,
            at,
            secondary,
            alone,
        });
        true
    }

    fn moved(
        &mut self,
        at: [f32; 2],
        press: Option<&str>,
        mods: Mods,
        now: u64,
        common: &mut Common,
    ) -> bool {
        if self.mouse.drag.is_some() {
            self.aim(at, press, mods, now, common);
            return true;
        }
        let Some(down) = self.mouse.down.clone() else {
            return false;
        };
        let [x, y] = down.at;
        if let On::Edge(border, width) = down.on {
            let by = at[0] - x;
            match border {
                // It is at the left of its column: the name takes what is left.
                Border::Head(column) => common.widths[column] = (width - by).clamp(50., 400.),
                // All are as wide, so those before it take their part.
                Border::Column(column) => {
                    common.column = (width + by / (column + 1) as f32).clamp(120., 600.);
                }
                Border::Side => common.side = (width + by).clamp(120., 500.),
            }
            return true;
        }
        if down.secondary || (at[0] - x).hypot(at[1] - y) < FAR {
            return true;
        }
        match down.on {
            On::Ground(half, column) => self.frame(half, column, down.at, at, common),
            On::Row(..) => {
                let view = self.view();
                let items: Vec<_> = view.picked().iter().map(|i| i.path.clone()).collect();
                if !items.is_empty() {
                    self.begin_drag(view.link.clone(), items, None, at, now);
                    self.aim(at, press, mods, now, common);
                }
            }
            On::Favourite(number) => {
                if let Some(place) = common.favourites.get(number) {
                    let link = Link::new(Box::new(super::local::Local::default()), &place.address);
                    self.begin_drag(link, vec![place.path.clone()], Some(number), at, now);
                    self.aim(at, press, mods, now, common);
                }
            }
            On::Edge(..) | On::Heads | On::Step(_) => {}
        }
        true
    }

    /// The border is where the longest of what is there has room.
    fn fit(&mut self, border: Border, common: &mut Common) {
        let rows = || self.view().rows().iter().take(5000);
        let longest = |words: &dyn Fn(&Row) -> usize| rows().map(words).max().unwrap_or(0) as f32;
        let name = |row: &Row| super::names::plain(row.item.name()).chars().count();
        let size = |row: &Row| {
            let size = row.item.entry.size.map(super::page::size_words);
            size.map_or(4, |words| words.len())
        };
        let kind = |row: &Row| super::names::sort_words(&row.item.entry).chars().count();
        match border {
            // As long as "2026-12-25 12:00" and its heading.
            Border::Head(1) => common.widths[1] = 16. * LETTER + 20.,
            Border::Head(2) => common.widths[2] = (longest(&size) * LETTER + 24.).clamp(60., 400.),
            Border::Head(_) => common.widths[3] = (longest(&kind) * LETTER + 24.).clamp(60., 400.),
            Border::Column(_) => {
                common.column = (longest(&name) * LETTER + 70.).clamp(120., 600.);
            }
            Border::Side => common.side = SIDE,
        }
    }

    pub(crate) fn begin_drag(
        &mut self,
        link: Link,
        items: Vec<Vec<u8>>,
        favourite: Option<usize>,
        at: [f32; 2],
        since: u64,
    ) {
        self.mouse.frame = None;
        self.mouse.drag = Some(Drag {
            link,
            items,
            favourite,
            over: None,
            act: None,
            at,
            outside: false,
            since,
        });
    }

    /// One thing more that another program drags.
    pub(crate) fn comes_from_outside(&mut self, item: Vec<u8>, now: u64) {
        if let Some(drag) = self.mouse.drag.as_mut().filter(|drag| drag.outside) {
            drag.items.push(item);
            return;
        }
        self.mouse.down = None;
        self.begin_drag(super::explorer::here(), vec![item], None, [0.; 2], now);
        if let Some(drag) = &mut self.mouse.drag {
            drag.outside = true;
        }
    }

    /// What was dragged in another tab goes on in this one.
    pub(crate) fn take_over(&mut self, drag: Drag, now: u64) {
        self.mouse.drag = Some(Drag {
            over: None,
            act: None,
            since: now,
            ..drag
        });
    }

    /// Something is open that has to be answered before anything else.
    pub(crate) fn busy(&self) -> bool {
        self.ask.is_some() || self.menu.is_some() || self.large
    }

    /// The mouse is another's now.
    #[cfg(any(windows, test))]
    pub(crate) fn pointer_away(&mut self) {
        self.mouse.down = None;
        self.mouse.frame = None;
        self.mouse.drag = None;
    }

    /// What the frame from `a` to `b` touches is chosen.
    fn frame(&mut self, half: usize, column: usize, a: [f32; 2], b: [f32; 2], common: &Common) {
        let body = self.body(half, column, common);
        let to = [
            b[0].clamp(body.x, body.x + body.w),
            b[1].clamp(body.y, body.y + body.h),
        ];
        let frame = Area {
            x: a[0].min(to[0]),
            y: a[1].min(to[1]),
            w: (a[0] - to[0]).abs(),
            h: (a[1] - to[1]).abs(),
        };
        self.mouse.frame = Some(frame);
        let [left, up] = self.scroll(&self.part(half, column));
        let inside = Area {
            x: frame.x - body.x + left,
            y: frame.y - body.y + up,
            ..frame
        };
        // Only what can be meant is measured, also among very many.
        let drawn = self.drawn(half, column, common);
        let met: Vec<usize> = drawn
            .filter(|row| self.place_in(half, column, *row, common).meets(inside))
            .collect();
        if let Some(last) = met.last() {
            self.halves[half].view.cursor = *last;
        }
        self.halves[half].view.choose(met);
    }

    /// Where what is dragged would land now.
    pub(crate) fn aim(
        &mut self,
        at: [f32; 2],
        press: Option<&str>,
        mods: Mods,
        now: u64,
        common: &Common,
    ) {
        let over = press.and_then(|press| self.target(press, at, common));
        self.aim_at(over, at, mods, now);
    }

    pub(crate) fn aim_at(&mut self, over: Option<Target>, at: [f32; 2], mods: Mods, now: u64) {
        let Some(drag) = &mut self.mouse.drag else {
            return;
        };
        drag.at = at;
        if drag.over != over {
            drag.since = now;
        }
        drag.act = match &over {
            Some(Target::Folder(link, folder)) if drag.favourite.is_none() => {
                let windows = link.at.windows_names();
                let into_itself =
                    |item: &Vec<u8>| link.same_place(&drag.link) && within(folder, item, windows);
                let stays = |item: &Vec<u8>| {
                    link.same_place(&drag.link)
                        && split(item).is_some_and(|(above, _)| above == folder.as_slice())
                };
                let act = match mods {
                    Mods { ctrl: true, .. } => Act::Copy,
                    Mods { shift: true, .. } => Act::Move,
                    // The pointer is the other program's, and says that it copies.
                    _ if drag.outside => Act::Copy,
                    _ => Self::usual(&drag.link, &drag.items, link, folder),
                };
                let copies = act == Act::Copy && (mods.ctrl || !drag.outside);
                let no = folder.is_empty()
                    || drag.items.iter().any(into_itself)
                    || (!copies && drag.items.iter().all(stays));
                (!no).then_some(act)
            }
            _ => None,
        };
        drag.over = over;
    }

    fn target(&self, press: &str, at: [f32; 2], common: &Common) -> Option<Target> {
        let (what, n) = numbers(press);
        let of = |half: usize, path: &[u8]| {
            let link = self.halves[half].view.link.clone();
            Target::Folder(link, path.to_vec())
        };
        let half = n.first().copied().filter(|h| *h < self.halves.len());
        match (what, n.as_slice()) {
            ("n", &[_, column, row]) => {
                let view = &self.halves[half?].view;
                let item = &view.columns.get(column)?.get(row)?.item;
                let ground = std::iter::once(&view.path).chain(&view.trail).nth(column)?;
                Some(of(half?, if item.folder() { &item.path } else { ground }))
            }
            ("g", &[_, column]) => {
                let view = &self.halves[half?].view;
                let ground = std::iter::once(&view.path).chain(&view.trail).nth(column)?;
                Some(of(half?, ground))
            }
            ("step", &[_, step]) => {
                let steps = super::explorer::steps(&self.halves[half?].view);
                Some(of(half?, steps.get(step)?.1))
            }
            // Its upper and lower edge are between two, its middle is the folder.
            ("fav", &[number]) => {
                let top = self.favourite_top(number);
                let part = (at[1] - top) / ROW;
                let place = common.favourites.get(number)?;
                let moves = self
                    .mouse
                    .drag
                    .as_ref()
                    .is_some_and(|d| d.favourite.is_some());
                match () {
                    _ if part < 0.3 || (moves && part < 0.5) => Some(Target::Side(number)),
                    _ if part > 0.7 || moves => Some(Target::Side(number + 1)),
                    _ if place.address.is_empty() => {
                        Some(Target::Folder(super::explorer::here(), place.path.clone()))
                    }
                    _ => None,
                }
            }
            ("dev", &[number]) => {
                let place = common.devices.get(number)?;
                place
                    .address
                    .is_empty()
                    .then(|| Target::Folder(super::explorer::here(), place.path.clone()))
            }
            ("side-end", _) => Some(Target::Side(common.favourites.len())),
            _ => None,
        }
    }

    /// Where a favourite is seen in the page.
    fn favourite_top(&self, number: usize) -> f32 {
        TOOLS + LINE + number as f32 * ROW - self.scroll("side")[1]
    }

    fn up(&mut self, at: [f32; 2], now: u64, common: &mut Common) -> bool {
        let down = self.mouse.down.take();
        self.mouse.frame = None;
        if let Some(drag) = self.mouse.drag.take() {
            self.land(drag, common);
            return true;
        }
        let Some(down) = down else {
            return false;
        };
        match down.on {
            On::Row(_, _, row) if down.secondary => {
                let _ = row;
                self.open_menu(at, common);
            }
            On::Ground(..) if down.secondary => self.open_menu(at, common),
            On::Row(_, _, row) => {
                let Some(item) = self.view().rows().get(row).map(|r| r.item.clone()) else {
                    return true;
                };
                if down.alone {
                    self.view_mut().pick(row);
                }
                let double = self
                    .mouse
                    .clicked
                    .take()
                    .is_some_and(|(then, path)| path == item.path && now - then <= DOUBLE_MS);
                if double {
                    self.open(&item, false, common);
                } else {
                    self.mouse.clicked = Some((now, item.path.clone()));
                    self.after_move(common);
                }
            }
            On::Favourite(number) => self.press(&format!("fav:{number}"), at, common),
            On::Heads => self.heads_menu(at),
            On::Step(step) => {
                if let Some((_, path)) = super::explorer::steps(self.view()).get(step) {
                    self.share_menu(at, Some(path.to_vec()), common);
                }
            }
            On::Edge(border, _) => {
                let before = self.mouse.bordered.replace((now, border));
                if before.is_some_and(|(then, one)| one == border && now - then <= DOUBLE_MS) {
                    self.fit(border, common);
                }
                common.changed = true;
            }
            On::Ground(..) => {}
        }
        true
    }

    /// What was dragged is let go.
    pub(crate) fn land(&mut self, drag: Drag, common: &mut Common) {
        match (drag.over, drag.act) {
            (Some(Target::Folder(link, folder)), Some(act)) => {
                self.carry(act, &drag.link, drag.items, Some((link, folder)), common);
            }
            (Some(Target::Side(at)), _) => {
                if let [one] = drag.items.as_slice() {
                    let known = drag.favourite.is_some()
                        || (drag.outside && super::outside::is_folder(one));
                    let row = self.view().rows().iter().find(|r| r.item.path == *one);
                    if known || row.is_some_and(|r| r.item.folder()) {
                        self.favour(&drag.link, one.clone(), at, common);
                    } else {
                        self.message = Some("Only folders are kept at the side.".into());
                    }
                }
            }
            // Dragged off, it goes.
            (over, _) if drag.favourite.is_some() => {
                let beside = drag.at[0] > self.side_width(common);
                let number = drag.favourite.unwrap_or_default();
                if beside && !matches!(over, Some(Target::Side(_))) {
                    self.press(&format!("no-favourite:{number}"), drag.at, common);
                }
            }
            _ => {}
        }
    }

    /// When something happens here without the person.
    pub(crate) fn due(&self) -> Option<u64> {
        let drag = self.mouse.drag.as_ref()?;
        matches!(drag.over, Some(Target::Folder(..) | Target::Tab(_)))
            .then_some(drag.since + OPENS_MS)
    }

    /// The folder under what is dragged opens after a moment. The tab that has to come to the front, if it is one.
    pub(crate) fn tick(&mut self, now: u64, common: &mut Common) -> Option<u64> {
        if self.due().is_none_or(|due| now < due) {
            return None;
        }
        let drag = self.mouse.drag.as_mut()?;
        drag.since = now;
        match drag.over.clone()? {
            Target::Tab(id) => Some(id),
            Target::Folder(link, folder) => {
                let opened = (0..self.halves.len()).find(|half| {
                    let view = &self.halves[*half].view;
                    view.link.same_place(&link)
                        && view.path != folder
                        && view.columns.iter().flatten().any(|r| r.item.path == folder)
                });
                if let Some(half) = opened {
                    self.front = half;
                    self.go(folder, common);
                    if let Some(drag) = &mut self.mouse.drag {
                        drag.over = None;
                    }
                }
                None
            }
            Target::Side(_) => None,
        }
    }

    /// What the line at the bottom says of what is dragged.
    pub(crate) fn drag_words(&self) -> Option<String> {
        let drag = self.mouse.drag.as_ref()?;
        let what = match drag.items.len() {
            1 => "one thing".into(),
            n => format!("{n} things"),
        };
        Some(match (&drag.over, drag.act) {
            (Some(Target::Folder(link, folder)), Some(act)) => {
                let to = View::new(link.clone(), folder.clone());
                let does = if act == Act::Copy { "Copy" } else { "Move" };
                format!("{does} {what} to {}", title(&to))
            }
            (Some(Target::Side(_)), _) => "Keep it here at the side".into(),
            _ if drag.favourite.is_some() => "Take it off the side".into(),
            _ => format!("{what}, nowhere to put"),
        })
    }

    /// A key without a field that takes it. `text` is what it types. Whether it does something here.
    pub(crate) fn key(
        &mut self,
        name: &str,
        text: Option<&str>,
        mods: Mods,
        now: u64,
        common: &mut Common,
    ) -> bool {
        let none = Mods::default();
        let typing = super::explorer::FIELDS.contains(&self.focus.as_str());
        if name == "Escape" {
            self.forget_letters();
        }
        if self.mouse.drag.is_some() || self.mouse.frame.is_some() {
            if name == "Escape" {
                self.pointer(Event::Cancel, [0.; 2], None, none, now, common);
            }
            return true;
        }
        if let Some(menu) = &mut self.menu {
            let count = menu.items.len();
            match name {
                "Escape" => self.press("close-menu", [0.; 2], common),
                "ArrowDown" | "Tab" | "ArrowUp" => {
                    let by = if name == "ArrowUp" { count - 1 } else { 1 };
                    menu.on = (menu.on + by) % count;
                    // A deep path can have more ancestors than fit on the page.
                    let row = menu.on as f32 * MENU_ROW;
                    let height = self.size[1] - MENU_INSET;
                    let y = self.scroll("folder-menu")[1];
                    let to = y.max(row + MENU_ROW - height).min(row);
                    if to != y {
                        self.scrolls.insert("folder-menu".into(), [0., to]);
                        self.scrolled.push("folder-menu".into());
                    }
                }
                "Enter" | " " | "Space" => {
                    let (press, at) = (menu.items[menu.on].0.clone(), menu.at);
                    self.press(&press, at, common);
                }
                _ => {}
            }
            return true;
        }
        if name == "Escape" {
            match () {
                _ if self.ask.is_some() => self.press("no", [0.; 2], common),
                _ if self.large => self.press("end-look", [0.; 2], common),
                _ if self.view().search.is_some() || typing => {
                    self.press("end-seek", [0.; 2], common);
                }
                _ if !self.view().chosen.is_empty() => self.view_mut().chosen.clear(),
                _ => return false,
            }
            return true;
        }
        if self.ask.is_some() {
            return false;
        }
        let at = [self.side_width(common) + 40., TOOLS];
        let letter = name.to_lowercase();
        let press = match (mods.ctrl, mods.shift, mods.alt, letter.as_str()) {
            // With `Ctrl` they are the tabs of the window.
            (false, false, true, "1") => "icons",
            (false, false, true, "2") => "list",
            (false, false, true, "3") => "columns",
            (false, false, true, "4") => "gallery",
            (true, false, false, "f") => "to-filter",
            (true, false, false, "l") => "ask-way",
            (true, false, false, "h") => "hidden",
            (true, false, false, "r") | (false, false, false, "f5") => "reload",
            (true, true, false, "n") => "new-folder",
            (false, false, false, "f9") => "side",
            (false, false, true, "arrowleft") => "back",
            (false, false, true, "arrowright") => "forward",
            (false, false, true, "arrowup") => "above",
            _ if typing => "",
            (true, false, false, "i") => "info",
            (true, false, false, "j") => "view-menu",
            (true, false, false, "a") => "all",
            (true, false, false, "c") => "copy",
            (true, false, false, "x") => "cut",
            (true, false, false, "v") => "paste",
            (true, true, false, "v") => "paste-move",
            (true, false, false, "d") => "duplicate",
            (true, false, false, "z") => "undo",
            (true, false, false, "o" | "arrowdown") => "open",
            (true, false, false, "arrowup") => "above",
            (false, false, true, "enter") => "facts",
            _ => "",
        };
        if !press.is_empty() {
            self.press(press, at, common);
            return true;
        }
        // A button that was reached with Tab has these keys itself.
        let own = self.focus.is_empty() || self.focus.starts_with("r-");
        if !own || mods.ctrl || mods.alt || common.asks().is_some() {
            return false;
        }
        if self.large && matches!(name, " " | "Space" | "Enter") {
            self.press("end-look", at, common);
            return true;
        }
        match name {
            "Enter" | "F2" => self.press("rename", at, common),
            "Delete" => self.press("delete", at, common),
            "Backspace" => self.press("above", at, common),
            " " | "Space" => self.letters(" ", now, common),
            "ContextMenu" => {
                let half = self.front;
                let column = self.view().active;
                let body = self.body(half, column, common);
                let row = self.place(half, self.view().cursor, common);
                let [x, y] = self.scroll(&self.part(half, column));
                let at = [body.x + row.x - x + 40., body.y + row.y - y + ROW];
                self.open_menu(at, common);
            }
            _ if self.steps(name, mods.shift, common) => self.forget_letters(),
            _ if self.large => return false,
            _ => match text.filter(|t| !t.chars().any(char::is_control) && !t.is_empty()) {
                Some(text) => self.letters(text, now, common),
                None => return false,
            },
        }
        true
    }

    /// The icon in the line below or above the cursor that stands nearest under or over it.
    fn line_beside(&self, down: bool, common: &Common) -> usize {
        let half = self.front;
        let view = self.view();
        let (cursor, count) = (view.cursor, view.rows().len());
        let place = |at: usize| self.place_in(half, 0, at, common);
        let here = place(cursor);
        let mut at = cursor;
        if down {
            while at < count && place(at).y == here.y {
                at += 1;
            }
            if at >= count {
                return cursor;
            }
            let line = place(at).y;
            while at + 1 < count && place(at + 1).y == line && place(at).x < here.x {
                at += 1;
            }
        } else {
            while at > 0 && place(at - 1).y == here.y {
                at -= 1;
            }
            if at == 0 {
                return cursor;
            }
            at -= 1;
            let line = place(at).y;
            while at > 0 && place(at - 1).y == line && place(at).x > here.x {
                at -= 1;
            }
        }
        at
    }

    /// The keys that go from one row to another.
    fn steps(&mut self, name: &str, shift: bool, common: &mut Common) -> bool {
        let across = self.across(self.front, common) as isize;
        let area = self.body(self.front, 0, common);
        let look = self.view().how.look;
        let line = match look {
            Look::Icons => self.cell_in(self.front, common)[1],
            _ => ROW,
        };
        let page = (area.h / line) as isize * across;
        // Under headings the line above and below is not so many icons away: it is found by where they stand.
        let beside = match (name, look) {
            ("ArrowUp" | "ArrowDown", Look::Icons) if !self.view().heads_of(0).is_empty() => {
                Some(self.line_beside(name == "ArrowDown", common))
            }
            _ => None,
        };
        let view = self.view_mut();
        let row = view.rows().get(view.cursor).cloned();
        let by = match (name, look) {
            ("ArrowUp", Look::Gallery) | ("ArrowDown", Look::Gallery) => return false,
            ("ArrowUp" | "ArrowDown", _) if beside.is_some() => {
                beside.unwrap_or(view.cursor) as isize - view.cursor as isize
            }
            ("ArrowUp", _) => -across,
            ("ArrowDown", _) => across,
            ("ArrowLeft", Look::Icons | Look::Gallery) => -1,
            ("ArrowRight", Look::Icons | Look::Gallery) => 1,
            ("ArrowRight" | "ArrowLeft", Look::List) => {
                let Some(row) = row.filter(|row| row.item.folder()) else {
                    return true;
                };
                let open = view.open.contains(&row.item.path);
                if open != (name == "ArrowRight") {
                    let at = view.cursor;
                    self.fold(at, common);
                }
                return true;
            }
            ("ArrowRight", Look::Columns) => {
                if view.active + 1 < view.columns.len() {
                    view.active += 1;
                    view.pick(0);
                    self.after_move(common);
                }
                return true;
            }
            ("ArrowLeft", Look::Columns) => {
                if view.active > 0 {
                    let path = view.trail.get(view.active - 1).cloned();
                    view.active -= 1;
                    let row = view
                        .rows()
                        .iter()
                        .position(|r| Some(&r.item.path) == path.as_ref());
                    view.pick(row.unwrap_or(0));
                    let active = view.active;
                    view.beside(active + 1, None);
                    self.reveal_in(common);
                }
                return true;
            }
            ("PageUp", _) => -page.max(1),
            ("PageDown", _) => page.max(1),
            ("Home", _) => isize::MIN / 2,
            ("End", _) => isize::MAX / 2,
            _ => return false,
        };
        let last = view.rows().len() as isize - 1;
        if last < 0 {
            return true;
        }
        // Without a choice the first key chooses where one is.
        let to = if view.chosen.is_empty() && by.abs() <= across {
            view.cursor as isize
        } else {
            view.cursor as isize + by
        };
        let to = to.clamp(0, last) as usize;
        if shift {
            view.stretch(to);
        } else {
            view.pick(to);
        }
        self.after_move(common);
        if self.large && look != Look::Gallery {
            self.look_at_cursor();
        }
        true
    }
}

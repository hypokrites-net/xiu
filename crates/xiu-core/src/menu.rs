//! Xiu-owned commands, their keyboard navigation and their geometry in device pixels.
use crate::grid::CellSize;
use crate::text::str_width;
pub mod preferences;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reserved {
    Root,
    End,
    Trust,
    Keyboard,
    SshKey,
    /// A program or a paste wants to change what a profile starts.
    Program,
    Notice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identity {
    Menu,
    Reserved(Reserved),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Window,
    Tab,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    SendInput,
    Close,
    ManageSessions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Copy,
    Paste,
    SelectAll,
    Find,
    OpenLink,
    RevealLink,
    Clear,
    ToggleTimes,
    ToggleClipboard,
    AllowKeyboard,
    TrustSshKey,
    AllowProgram,
    Cancel,
    Ok,
    InterruptAndClose,
    CloseNow,
    EndForcibly,
    CloseThem,
    KeepTab,
    Root,
    NewTab,
    /// Of the tab that the menu is about ([`Menu::of_tab`]).
    RenameTab,
    CloseTab,
    Preferences,
    Preference(preferences::Field),
    ToggleText,
    ToggleFrames,
    Help,
    ReloadPage,
    ClosePage,
    CloseWindow,
    Telnet(crate::telnet::Ask),
    /// The files of the computer that the tab is on.
    FilesThere,
    /// Of the place on the page of a new tab that the menu is about.
    Place(OnPlace),
    Submenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnPlace {
    Open,
    /// In another tab.
    Aside,
    /// The shell in this folder, where the card itself opens the folder.
    Shell,
    /// The files of this computer, where the card itself opens a session on it.
    Files,
    Change,
    TakeOff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub id: &'static str,
    pub label: String,
    pub glyph: Option<char>,
    pub scope: Scope,
    pub capability: Option<Capability>,
    pub enabled: Result<(), &'static str>,
    pub action: Action,
    pub children: Vec<MenuItem>,
    pub spoken: Spoken,
    pub arrows: Option<Arrows>,
}

/// A value between two arrows, which go through the values the row can have. The label holds it
/// after the columns of the name, as wide as the longest of them, so that `›` stays where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrows {
    value: String,
    /// The columns of the longest value.
    widest: usize,
    /// What follows the second arrow.
    after: String,
    /// Whether `‹` leads anywhere, and `›`.
    pub less: bool,
    pub more: bool,
    /// Whether the values go from less to more. Else they are a list that goes round.
    pub ordered: bool,
}

/// The columns of the name before a value.
const NAME_COLUMNS: usize = 16;

/// `‹ ` before a value and ` ›` after it.
const BESIDE_VALUE: usize = 4;

impl Arrows {
    /// Whether the one or the other leads anywhere.
    pub fn leads(&self, more: bool) -> bool {
        if more { self.more } else { self.less }
    }
}

/// The parts of a label that is laid out in columns, or that names what a press will do instead
/// of how things are. Without parts the label is read as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spoken {
    pub name: Option<String>,
    pub value: Option<String>,
    /// Whether what `name` names is on, for a row that switches it.
    pub checked: Option<bool>,
    pub shortcut: Option<&'static str>,
}

impl MenuItem {
    pub fn new(id: &'static str, label: impl Into<String>, scope: Scope, action: Action) -> Self {
        Self {
            id,
            label: label.into(),
            glyph: None,
            scope,
            capability: None,
            enabled: Ok(()),
            action,
            children: Vec::new(),
            spoken: Spoken::default(),
            arrows: None,
        }
    }

    /// A row with a `value` between two arrows, both of which lead on. `widest` is the columns
    /// of the longest value it can have, and `after` follows the second arrow.
    pub fn with_arrows(
        id: &'static str,
        name: &str,
        value: &str,
        widest: usize,
        after: &str,
        action: Action,
    ) -> Self {
        // Four columns at least keep the two arrows apart for a finger.
        let widest = widest.max(str_width(value)).max(4);
        let gap = " ".repeat(widest - str_width(value));
        let label = format!("{name:<NAME_COLUMNS$}‹ {value}{gap} ›{after}");
        let mut item = Self::new(id, label, Scope::Window, action);
        item.spoken.name = Some(name.into());
        item.spoken.value = Some(value.into());
        item.arrows = Some(Arrows {
            value: value.into(),
            widest,
            after: after.into(),
            less: true,
            more: true,
            ordered: false,
        });
        item
    }

    /// The row's name in plain words.
    pub fn name(&self) -> &str {
        self.spoken.name.as_deref().unwrap_or(&self.label)
    }

    /// A row that switches `name`, which is `on` now.
    pub fn switches(mut self, name: &str, on: bool) -> Self {
        self.spoken.name = Some(name.into());
        self.spoken.checked = Some(on);
        self
    }

    pub fn row_label(&self) -> String {
        let mut label = String::new();
        if let Some(glyph) = self.glyph {
            label.push(glyph);
            label.push(' ');
        }
        label.push_str(&self.label);
        if let Err(reason) = self.enabled {
            label.push_str(" · ");
            label.push_str(reason);
        }
        label
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    pub identity: Identity,
    /// Device pixels at the press that opened a context menu.
    pub at: Option<(u32, u32)>,
    /// Whether `at` is the lower edge of the pop-up: it opens upwards.
    pub above: bool,
    /// The tab whose block in the row this is the menu of.
    pub of_tab: Option<u64>,
    pub title_lines: Vec<String>,
    pub items: Vec<MenuItem>,
    pub focus: usize,
    pub default: usize,
    /// The least columns of its text: those of what its rows can come to show.
    pub columns: usize,
    /// The first row to show, while the focus is in sight from there. Without it as many rows
    /// as fit are shown from the focus on.
    pub top: Option<usize>,
    parent: Option<Box<Menu>>,
    // First visible command in the Help document (title_lines[0] is its heading).
    help_line: Option<usize>,
    prefix: String,
    last_typed: u64,
}

impl Menu {
    /// Show a child panel. Escape restores the exact parent and its focus.
    pub fn open_child(&mut self, child: Menu) {
        self.parent = Some(Box::new(std::mem::replace(self, child)));
    }

    /// How many panels Escape goes back through.
    pub fn depth(&self) -> usize {
        std::iter::successors(self.parent.as_deref(), |m| m.parent.as_deref()).count()
    }

    /// The pop-up this one was opened from. Its focus is the row that leads here.
    pub fn parent(&self) -> Option<&Menu> {
        self.parent.as_deref()
    }

    /// The first pop-up of the chain, which says where the chain is anchored.
    pub fn root(&self) -> &Menu {
        std::iter::successors(Some(self), |m| m.parent.as_deref())
            .last()
            .unwrap()
    }

    /// Goes `steps` pop-ups back, as far as there are any, each with its focus as it was left.
    pub fn back(&mut self, steps: usize) {
        for _ in 0..steps {
            let Some(parent) = self.parent.take() else {
                return;
            };
            *self = *parent;
        }
        self.prefix.clear();
    }

    /// A panel of settings or of lines to read, which has a cross. A question has its answers,
    /// and a list of commands closes with a press beside it.
    pub fn has_cross(&self) -> bool {
        self.scrolls() || self.identity == Identity::Reserved(Reserved::Root)
    }

    /// The wheel over this pop-up: `rows` down, or up when negative. Lines to read move, and
    /// else the focus, which never wraps here.
    pub fn scroll(&mut self, rows: isize) {
        self.prefix.clear();
        if let Some(line) = &mut self.help_line {
            let last = self.title_lines.len().saturating_sub(1).max(1);
            *line = line.saturating_add_signed(rows).clamp(1, last);
            return;
        }
        let Some(last) = self.items.len().checked_sub(1) else {
            return;
        };
        let enabled = |i: &usize| self.items[*i].enabled.is_ok();
        let from = self.focus.min(last);
        let target = from.saturating_add_signed(rows).min(last);
        // The row that far, or the next one beyond it that can be chosen, or else the last
        // one before it: a row that is off does not stop the wheel.
        let found = match rows {
            0 => None,
            1.. => (target..=last)
                .find(enabled)
                .or_else(|| (from + 1..target).rev().find(enabled)),
            _ => (0..=target)
                .rev()
                .find(enabled)
                .or_else(|| (target + 1..from).find(enabled)),
        };
        if let Some(i) = found {
            self.focus = i;
        }
    }

    /// Whether Up, Down and the page keys move the lines above the rows (Help).
    pub fn scrolls(&self) -> bool {
        self.help_line.is_some()
    }

    pub fn new(
        identity: Identity,
        title_lines: Vec<String>,
        items: Vec<MenuItem>,
        default: usize,
    ) -> Self {
        let start = default.min(items.len().saturating_sub(1));
        let focus = (start..items.len())
            .chain(0..start)
            .find(|&i| items[i].enabled.is_ok())
            .unwrap_or(start);
        Self {
            identity,
            at: None,
            above: false,
            of_tab: None,
            title_lines,
            items,
            default: focus,
            focus,
            columns: 0,
            top: None,
            parent: None,
            help_line: None,
            prefix: String::new(),
            last_typed: 0,
        }
    }
}

/// The way to Root, Xiu's own command line.
fn commands_of_xiu() -> MenuItem {
    MenuItem::new("xiu.root", "Commands of Xiu", Scope::Window, Action::Root)
}

/// The switch of the frames a second. Its label has room for the mark in both states, so that it stays in its place.
fn frames_row(on: bool) -> MenuItem {
    const NAME: &str = "Frames a second";
    let row = MenuItem::new(FRAMES, NAME, Scope::Window, Action::ToggleFrames);
    MenuItem {
        glyph: Some(if on { '✓' } else { ' ' }),
        ..row.switches(NAME, on)
    }
}

const FRAMES: &str = "xiu.view.frames";

/// Marks in the window's menu, which may be a part of another one, whether the frames a second are shown.
pub fn mark_frames(items: &mut [MenuItem], on: bool) {
    for item in items {
        if item.id == FRAMES {
            *item = frames_row(on);
        }
        mark_frames(&mut item.children, on);
    }
}

/// The window menu. Sessions are local to this window.
pub fn window_menu() -> Menu {
    let item = |id, label, action| MenuItem::new(id, label, Scope::Window, action);
    let mut sessions = item(
        "xiu.sessions",
        "Sessions & Preferences",
        Action::Preferences,
    );
    sessions.capability = Some(Capability::ManageSessions);
    let mut view = item("xiu.view", "View", Action::Submenu);
    view.children
        .push(item("xiu.view.text", "Show/hide text", Action::ToggleText));
    view.children.push(frames_row(false));
    let mut close = item("xiu.close.window", "Close window", Action::CloseWindow);
    close.capability = Some(Capability::Close);
    Menu::new(
        Identity::Menu,
        vec!["Menu".into()],
        vec![
            commands_of_xiu(),
            view,
            item("xiu.help", "Help", Action::Help),
            sessions,
            item("xiu.sessions.new", "New tab…", Action::NewTab),
            close,
        ],
        0,
    )
}

/// The menu of a tab in the row: over its rows `lines` with what the row has no room for. λ, which is
/// zero, is the console: it has no name to give and does not close, and the way to Root stands there.
pub fn tab_menu(tab: u64, lines: Vec<String>) -> Menu {
    let item = |id, label, action| MenuItem::new(id, label, Scope::Tab, action);
    let mut items = Vec::new();
    if tab != 0 {
        items.push(item("xiu.tab.rename", "Rename…", Action::RenameTab));
        let mut close = item("xiu.tab.close", "Close tab", Action::CloseTab);
        close.capability = Some(Capability::Close);
        items.push(close);
    } else {
        items.push(commands_of_xiu());
    }
    items.push(MenuItem::new(
        "xiu.sessions.new",
        "New tab…",
        Scope::Window,
        Action::NewTab,
    ));
    let mut menu = Menu::new(Identity::Menu, lines, items, 0);
    menu.of_tab = Some(tab);
    menu
}

/// One command per line, in the same order as the caller's command list.
pub fn help(commands: impl IntoIterator<Item = (&'static str, &'static str)>) -> Menu {
    let mut menu = Menu::new(
        Identity::Reserved(Reserved::Notice),
        vec!["Help".into()],
        vec![MenuItem::new(
            "xiu.help.ok",
            "OK",
            Scope::Window,
            Action::Ok,
        )],
        0,
    );
    menu.title_lines.extend(
        commands
            .into_iter()
            .map(|(name, description)| format!("{name}  {description}")),
    );
    menu.help_line = Some(1);
    menu
}

/// A panel of lines to read under a heading, without rows to choose: the lines from `first` on
/// are shown, as many as fit, and it has a cross. What is in the lines is the caller's.
pub fn sheet(heading: &str, lines: impl IntoIterator<Item = String>, first: usize) -> Menu {
    let mut menu = Menu::new(
        Identity::Reserved(Reserved::Notice),
        vec![heading.into()],
        Vec::new(),
        0,
    );
    menu.title_lines.extend(lines);
    let last = menu.title_lines.len().saturating_sub(1).max(1);
    menu.help_line = Some((1 + first).min(last));
    menu
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Space,
    /// Printable scalar and event time in milliseconds.
    TypeAhead(char, u64),
    Home,
    End,
    Tab,
    BackTab,
    Enter,
    Escape,
}

impl MenuKey {
    /// Shared by the window controls, prompts and preferences. Call only
    /// for presses without Control, Alt or Super.
    pub fn from_logical(name: &str, shift: bool, repeat: bool, now: u64) -> Option<Self> {
        use MenuKey::*;
        Some(match name {
            "Tab" if shift => BackTab,
            "Tab" => Tab,
            "ArrowUp" => Up,
            "ArrowDown" => Down,
            "ArrowLeft" => Left,
            "ArrowRight" => Right,
            "Home" => Home,
            "End" => End,
            "PageUp" => PageUp,
            "PageDown" => PageDown,
            "Enter" if !repeat => Enter,
            "Space" | " " if !repeat => Space,
            "Escape" if !repeat => Escape,
            _ => {
                let mut chars = name.chars();
                let ch = chars.next()?;
                if chars.next().is_some() || ch.is_control() || ch.is_whitespace() {
                    return None;
                }
                TypeAhead(ch, now)
            }
        })
    }

    /// Arrows and Tab wrap. Pages move by visible rows, clamping at
    /// either end and looking back if the remaining rows are disabled.
    pub(crate) fn destination(
        self,
        focus: usize,
        count: usize,
        page: usize,
        enabled: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        use MenuKey::*;
        let last = count.checked_sub(1)?;
        let at = focus.min(last);
        match self {
            Home => (0..count).find(|&i| enabled(i)),
            End => (0..count).rfind(|&i| enabled(i)),
            Tab | Down | Right => (at + 1..count).chain(0..=at).find(|&i| enabled(i)),
            BackTab | Up | Left => (0..at).rev().chain((at..count).rev()).find(|&i| enabled(i)),
            PageDown => {
                let target = at.saturating_add(page.max(1)).min(last);
                (target..count)
                    .chain((at..target).rev())
                    .find(|&i| enabled(i))
            }
            PageUp => {
                let target = at.saturating_sub(page.max(1));
                (0..=target)
                    .rev()
                    .chain(target + 1..=at)
                    .find(|&i| enabled(i))
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuOutcome {
    Stay,
    Back,
    Activate(Action),
}

/// Shared by Enter and a release on a drawn row. The parent remembers its focus.
pub fn activate(menu: &mut Menu, index: usize) -> MenuOutcome {
    let Some(item) = menu.items.get(index).filter(|i| i.enabled.is_ok()) else {
        return MenuOutcome::Stay;
    };
    menu.prefix.clear();
    menu.focus = index;
    if !item.children.is_empty() {
        let child = Menu::new(
            menu.identity,
            vec![item.label.clone()],
            item.children.clone(),
            0,
        );
        menu.open_child(child);
        return MenuOutcome::Stay;
    }
    if item.action == Action::Ok
        && let Some(parent) = menu.parent.take()
    {
        *menu = *parent;
        return MenuOutcome::Stay;
    }
    MenuOutcome::Activate(item.action)
}

/// Before the first frame there is no viewport to measure.
pub fn key(menu: &mut Menu, key: MenuKey) -> MenuOutcome {
    key_in(menu, key, None)
}

pub fn key_in(menu: &mut Menu, key: MenuKey, layout: Option<&Layout>) -> MenuOutcome {
    use MenuKey::*;
    let page = layout.map_or(8, |l| l.page_rows).max(1);
    if let TypeAhead(ch, now) = key {
        // This question comes unasked, while one may be typing. No letter may reach its yes.
        if menu.identity != Identity::Reserved(Reserved::Program) {
            menu.search(ch, now);
        }
        return MenuOutcome::Stay;
    }
    menu.prefix.clear();
    if let Some(line) = &mut menu.help_line {
        let last = menu.title_lines.len().saturating_sub(1).max(1);
        match key {
            Up => *line = line.saturating_sub(1).max(1),
            Down => *line = line.saturating_add(1).min(last),
            PageUp => *line = line.saturating_sub(page).max(1),
            PageDown => *line = line.saturating_add(page).min(last),
            Home => *line = 1,
            End => *line = last,
            _ => {}
        }
    }
    match key {
        Enter | Space => return activate(menu, menu.focus),
        Right
            if menu
                .items
                .get(menu.focus)
                .is_some_and(|i| !i.children.is_empty()) =>
        {
            return activate(menu, menu.focus);
        }
        Left | Escape if menu.parent.is_some() => {
            *menu = *menu.parent.take().unwrap();
            return MenuOutcome::Stay;
        }
        Escape => {
            return menu
                .items
                .iter()
                .find(|i| {
                    i.enabled.is_ok()
                        && matches!(i.action, Action::Cancel | Action::KeepTab | Action::Ok)
                })
                .map_or(MenuOutcome::Back, |i| MenuOutcome::Activate(i.action));
        }
        _ => {}
    }
    if let Some(index) = key.destination(menu.focus, menu.items.len(), page, |i| {
        menu.items[i].enabled.is_ok()
    }) {
        menu.focus = index;
    }
    MenuOutcome::Stay
}

impl Menu {
    fn search(&mut self, ch: char, now: u64) {
        if ch.is_control() || ch.is_whitespace() {
            return;
        }
        let letter = ch.to_lowercase().to_string();
        // Repeating an initial cycles matches. A new prefix starts after
        // the current row, whereas a refinement includes the current row.
        if now.saturating_sub(self.last_typed) > 750
            || self.prefix == letter
            || self.prefix.len() >= 128
        {
            self.prefix.clear();
        }
        self.last_typed = now;
        let refining = !self.prefix.is_empty();
        self.prefix.push_str(&letter);
        let find = |prefix: &str, include: bool| {
            let (start, end, at) = match self.help_line {
                Some(line) => (1, self.title_lines.len(), line),
                None => (0, self.items.len(), self.focus),
            };
            let from = at.saturating_add(usize::from(!include)).min(end);
            (from..end).chain(start..from).find(|&i| {
                let label = if self.help_line.is_some() {
                    &self.title_lines[i]
                } else if self.items[i].enabled.is_ok() {
                    &self.items[i].label
                } else {
                    return false;
                };
                label
                    .trim_start()
                    .chars()
                    .flat_map(char::to_lowercase)
                    .take(prefix.chars().count())
                    .eq(prefix.chars())
            })
        };
        let mut hit = find(&self.prefix, refining);
        if hit.is_none() && refining {
            self.prefix = letter;
            hit = find(&self.prefix, false);
        }
        if let Some(i) = hit {
            if let Some(line) = &mut self.help_line {
                *line = i;
            } else {
                self.focus = i;
            }
        } else {
            self.prefix.clear();
        }
    }
}

/// Rectangles are half open, as are the GPU's scissors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn contains(self, (x, y): (f64, f64)) -> bool {
        x >= self.x as f64
            && x < (self.x + self.width) as f64
            && y >= self.y as f64
            && y < (self.y + self.height) as f64
    }
}

#[derive(Clone, Copy)]
pub enum Anchor {
    Center,
    Below {
        x: u32,
        y: u32,
    },
    /// With its lower edge at `y`: what opens from the bottom of the window.
    Above {
        x: u32,
        y: u32,
    },
    /// Beside `row` of the pop-up `panel`, which opened this one.
    Beside {
        panel: Rect,
        row: Rect,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub panel: Rect,
    pub title: Vec<Rect>,
    pub title_text: Vec<String>,
    pub rows: Vec<Rect>,
    pub row_text: Vec<Vec<String>>,
    /// The two arrows of each drawn row that has them, `‹` first. One that leads nowhere is not
    /// in the row's text.
    pub arrows: Vec<Option<[Arrow; 2]>>,
    /// Rows per page even when the final Help page is only partly filled.
    pub page_rows: usize,
    pub first_item: usize,
    pub focus: Rect,
    /// The cross of a panel that has one, in the line of its title.
    pub close: Option<Rect>,
    /// The pop-up this one lies on, whose `focus` is the row that leads here.
    pub parent: Option<Box<Layout>>,
}

impl Layout {
    /// This pop-up and those below it, the topmost first.
    pub fn chain(&self) -> impl Iterator<Item = &Layout> {
        std::iter::successors(Some(self), |l| l.parent.as_deref())
    }

    /// The row at `index` of the menu, while it is among the drawn ones.
    pub fn row(&self, index: usize) -> Option<Rect> {
        self.rows.get(index.checked_sub(self.first_item)?).copied()
    }

    /// The two arrows of the row at `index` of the menu, while it is among the drawn ones.
    pub fn arrows(&self, index: usize) -> Option<&[Arrow; 2]> {
        let row = index.checked_sub(self.first_item)?;
        self.arrows.get(row)?.as_ref()
    }

    /// Whether the point is on an arrow of the row at `index`, and whether that is `›`.
    pub fn arrow(&self, index: usize, point: (f64, f64)) -> Option<bool> {
        let [less, more] = self.arrows(index)?;
        if less.target.contains(point) {
            Some(false)
        } else {
            more.target.contains(point).then_some(true)
        }
    }
}

/// `‹` or `›` of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrow {
    /// Where it is drawn.
    pub glyph: Rect,
    /// Where a press is one on it.
    pub target: Rect,
    /// Whether it leads anywhere.
    pub on: bool,
}

/// What of a chain of pop-ups lies under a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// A row of the pop-up that many steps back (0 is the topmost).
    Row(usize, usize),
    /// The cross of the topmost pop-up.
    Cross,
    /// A pop-up that many steps back, beside its rows.
    Panel(usize),
}

/// The topmost pop-up under `point` hides those below it there.
pub fn spot(layout: &Layout, point: (f64, f64)) -> Option<Spot> {
    let (back, top) = layout
        .chain()
        .enumerate()
        .find(|(_, l)| l.panel.contains(point))?;
    if back == 0 && top.close.is_some_and(|r| r.contains(point)) {
        return Some(Spot::Cross);
    }
    Some(hit(top, point).map_or(Spot::Panel(back), |row| Spot::Row(back, row)))
}

fn ellipsis(mut line: String, columns: usize, width: &impl Fn(char) -> usize) -> String {
    let mut used: usize = line.chars().map(width).sum();
    while used + width('…') > columns {
        let Some(c) = line.pop() else { return line };
        used -= width(c);
    }
    line.push('…');
    line
}

/// The line of a row with arrows in `columns`, and the columns `‹` and `›` stand at. What is
/// said after them goes first where there is no room, then the end of the value, then of the name.
/// None where not even the arrows fit.
fn arrow_line(
    item: &MenuItem,
    arrows: &Arrows,
    columns: usize,
    width: &impl Fn(char) -> usize,
) -> Option<(String, [usize; 2])> {
    const LEAST_VALUE: usize = 4;
    let room = columns.checked_sub(BESIDE_VALUE + 1)? + 1;
    let measure = |s: &str| s.chars().map(width).sum::<usize>();
    let fitted = |s: &str, to: usize| {
        let mut s = if measure(s) > to {
            ellipsis(s.to_owned(), to, width)
        } else {
            s.to_owned()
        };
        s.push_str(&" ".repeat(to.saturating_sub(measure(&s))));
        s
    };
    let value = arrows
        .widest
        .min(room.saturating_sub(NAME_COLUMNS).max(LEAST_VALUE).min(room));
    let name = NAME_COLUMNS.min(room - value);
    let mut line = String::new();
    if name > 0 {
        line = fitted(item.name(), name);
    }
    let less = name;
    let more = name + value + BESIDE_VALUE - 1;
    let glyph = |on, c| if on { c } else { ' ' };
    line.push(glyph(arrows.less, '‹'));
    line.push(' ');
    line.push_str(&fitted(&arrows.value, value));
    line.push(' ');
    line.push(glyph(arrows.more, '›'));
    let left = columns - more - 1;
    if measure(&arrows.after) <= left {
        line.push_str(&arrows.after);
    } else if left > 0 {
        line.push_str(&ellipsis(arrows.after.clone(), left, width));
    }
    Some((line, [less, more]))
}

/// Keep a disabled command and its explanation together. Prefer word breaks,
/// splitting a single long word only when no whole word fits.
fn wrap_row(mut text: &str, columns: usize, width: &impl Fn(char) -> usize) -> Vec<String> {
    let mut lines = Vec::new();
    while !text.is_empty() {
        let mut used = 0;
        let end = text.char_indices().find_map(|(i, c)| {
            used += width(c);
            (used > columns).then_some(i)
        });
        let Some(end) = end else {
            lines.push(text.into());
            break;
        };
        if end == 0 {
            // No complete glyph fits the viewport.
            break;
        }
        let split = if text.as_bytes()[end] == b' ' {
            end
        } else {
            text[..end].rfind(' ').filter(|i| *i > 0).unwrap_or(end)
        };
        let (line, rest) = text.split_at(split);
        lines.push(line.into());
        text = rest.trim_start_matches(' ');
    }
    lines
}

/// Wrap ordinary titles, reserving only one row for the paste preview. Read only
/// the visible prefix, even when a program name or clipboard line is very long.
fn title_lines(
    menu: &Menu,
    columns: usize,
    limit: usize,
    width: &impl Fn(char) -> usize,
) -> Vec<String> {
    let mut out = Vec::new();
    if columns == 0 || limit == 0 {
        return out;
    }
    if let Some(start) = menu.help_line {
        for line in menu
            .title_lines
            .iter()
            .take(1)
            .chain(menu.title_lines.iter().skip(start))
            .take(limit)
        {
            let mut used = 0;
            let mut clipped = false;
            let shown = line
                .chars()
                .take_while(|c| {
                    used += width(*c);
                    clipped = used > columns;
                    !clipped
                })
                .collect();
            out.push(if clipped {
                ellipsis(shown, columns, width)
            } else {
                shown
            });
        }
        return out;
    }
    'titles: for (index, text) in menu.title_lines.iter().enumerate() {
        if out.len() == limit {
            let last = out.pop().unwrap();
            out.push(ellipsis(last, columns, width));
            break;
        }
        let preview = index == 1 && menu.identity == Identity::Reserved(Reserved::Trust);
        let mut line = String::new();
        let mut used = 0;
        for c in text.chars() {
            let span = width(c);
            if used + span > columns {
                if preview || out.len() + 1 == limit || span > columns {
                    out.push(ellipsis(line, columns, width));
                    continue 'titles;
                }
                out.push(std::mem::take(&mut line));
                used = 0;
            }
            line.push(c);
            used += span;
        }
        out.push(line);
    }
    out
}

/// `width` is the terminal renderer’s per-scalar column measure. Passing it in
/// keeps xiu-core independent of the emulator and its platform width policies.
///
/// `anchor` places the first pop-up of the chain. A submenu lies beside the row that opened it,
/// and a panel that was opened from a row in the middle, both on top of what opened them.
pub fn layout(
    menu: &Menu,
    viewport: (u32, u32),
    cell: CellSize,
    scale: f64,
    anchor: Anchor,
    width: impl Fn(char) -> usize,
) -> Layout {
    chain(menu, viewport, cell, scale, anchor, &width)
}

fn chain(
    menu: &Menu,
    viewport: (u32, u32),
    cell: CellSize,
    scale: f64,
    anchor: Anchor,
    width: &dyn Fn(char) -> usize,
) -> Layout {
    let below = menu
        .parent
        .as_deref()
        .map(|parent| chain(parent, viewport, cell, scale, anchor, width));
    let anchor = match (&below, menu.identity) {
        (None, _) => anchor,
        (Some(_), Identity::Reserved(_)) => Anchor::Center,
        (Some(parent), Identity::Menu) => Anchor::Beside {
            panel: parent.panel,
            row: parent.focus,
        },
    };
    let mut own = place(menu, viewport, cell, scale, anchor, width);
    own.parent = below.map(Box::new);
    own
}

/// The columns of the small arrow of a row that opens a submenu, with the gap before it.
pub const ARROW_COLUMNS: usize = 2;

fn place(
    menu: &Menu,
    viewport: (u32, u32),
    cell: CellSize,
    scale: f64,
    anchor: Anchor,
    width: &dyn Fn(char) -> usize,
) -> Layout {
    let (vw, vh) = viewport;
    let cw = cell.width.max(1);
    let ch = cell.height.max(1);
    let row_h = ch.max((24.0 * scale).ceil() as u32).max(1);
    let pad = cw.min(vw / 8);
    let mark = if matches!(menu.identity, Identity::Reserved(_)) {
        2 * cw
    } else {
        0
    };
    let text_cap = (vw.saturating_sub(2 * pad + mark) / cw).min(72) as usize;
    let row_labels: Vec<_> = menu.items.iter().map(MenuItem::row_label).collect();
    let measure = |s: &str| {
        s.chars()
            .scan(0, |cols, c| {
                if *cols >= text_cap {
                    return None;
                }
                *cols += width(c);
                Some(*cols)
            })
            .last()
            .unwrap_or(0)
    };
    let arrow = |item: &MenuItem| {
        if item.children.is_empty() {
            0
        } else {
            ARROW_COLUMNS
        }
    };
    let content_cols = menu
        .title_lines
        .iter()
        .map(|line| measure(line))
        .chain(
            menu.items
                .iter()
                .zip(&row_labels)
                .map(|(item, label)| measure(label) + arrow(item)),
        )
        .max()
        .unwrap_or(0)
        .max(menu.columns)
        .max(12)
        .min(text_cap);
    let wanted = content_cols as u32 * cw + 2 * pad + mark;
    // The cross has two columns of its own beside the title, where the window has them.
    let cross = if menu.has_cross() && wanted + 2 * cw <= vw {
        2 * cw
    } else {
        0
    };
    let panel_w = (wanted + cross).min(vw);
    let columns = (panel_w.saturating_sub(2 * pad) / cw) as usize;
    let mut stand = vec![None; menu.items.len()];
    let all_text: Vec<_> = menu
        .items
        .iter()
        .zip(row_labels)
        .zip(&mut stand)
        .map(|((item, label), stand)| {
            let columns = columns.saturating_sub(arrow(item));
            if let Some(arrows) = &item.arrows
                && let Some((line, at)) = arrow_line(item, arrows, columns, &width)
            {
                *stand = Some(at);
                return vec![line];
            }
            if item.enabled.is_err() {
                wrap_row(&label, columns, &width)
            } else if label.chars().map(width).sum::<usize>() > columns {
                // A row is one line. What does not fit ends in the mark that says so.
                vec![ellipsis(label, columns, &width)]
            } else {
                vec![label]
            }
        })
        .collect();
    let heights: Vec<_> = all_text
        .iter()
        .map(|lines| row_h.max(ch * lines.len() as u32))
        .collect();
    let tallest = heights.iter().copied().max().unwrap_or(row_h);
    // Leave space for one wrapped explanation beside the enabled focus row.
    // At the smallest heights the Menu target already identifies the panel.
    let minimum = row_h + if tallest > row_h { tallest } else { ch };
    let desired_rows: u32 = heights.iter().sum();
    let vpad = (ch / 2).min(vh.saturating_sub(minimum) / 2);
    let room = vh.saturating_sub(2 * vpad);
    let title_limit = if menu.help_line.is_some() {
        // All the room is the lines' where there is no row under them.
        let rows = if menu.items.is_empty() { 0 } else { row_h };
        (room.saturating_sub(rows) / ch) as usize
    } else if room >= row_h + ch && (tallest == row_h || room >= minimum + ch) {
        // The whole command, as far as the window has room for it.
        let most = if menu.identity == Identity::Reserved(Reserved::Program) {
            u32::MAX
        } else {
            4
        };
        ((room.saturating_sub(desired_rows) / ch).clamp(1, most)) as usize
    } else {
        0
    };
    let title_text = title_lines(menu, content_cols, title_limit, &width);
    let title_h = ch * title_text.len() as u32;
    let row_room = room.saturating_sub(title_h);
    // How many rows fit from `first` on, and their height.
    let from = |first: usize| {
        let (mut past, mut used) = (first, 0);
        for &h in &heights[first..] {
            if used + h > row_room && past > first {
                break;
            }
            used += h.min(row_room);
            past += 1;
        }
        (first, past, used)
    };
    let focus = menu.focus.min(heights.len().saturating_sub(1));
    let (mut first_item, past, mut used) = menu
        .top
        .filter(|top| *top <= focus)
        .map(from)
        .filter(|(_, past, _)| *past > focus)
        .unwrap_or_else(|| from(focus));
    while first_item > 0 && used + heights[first_item - 1] <= row_room {
        first_item -= 1;
        used += heights[first_item];
    }
    let panel_h = 2 * vpad + title_h + used;
    let (x, y) = match anchor {
        Anchor::Center => ((vw - panel_w) / 2, (vh - panel_h) / 2),
        Anchor::Below { x, y } => (x.min(vw - panel_w), y.min(vh - panel_h)),
        Anchor::Above { x, y } => (x.min(vw - panel_w), y.min(vh).saturating_sub(panel_h)),
        Anchor::Beside { panel, row } => {
            // About one column lies on the parent's edge, so that the chain reads as one.
            let lap = cw.min(panel.width / 2);
            let right = panel.x + panel.width - lap;
            let (x, y) = if right + panel_w <= vw {
                (right, row.y)
            } else if panel.x + lap >= panel_w {
                (panel.x + lap - panel_w, row.y)
            } else {
                // No room on either side: over the parent, below the row that leads here.
                (panel.x.min(vw - panel_w), row.y + row.height)
            };
            (x, y.min(vh - panel_h))
        }
    };
    let panel = Rect {
        x,
        y,
        width: panel_w,
        height: panel_h,
    };
    let title: Vec<_> = (0..title_text.len())
        .map(|i| Rect {
            x: (x + pad + mark).min(x + panel_w),
            y: y + vpad + i as u32 * ch,
            width: panel_w.saturating_sub(2 * pad + mark + cross),
            height: ch,
        })
        .collect();
    // As high as a row from the panel's upper edge, so that a finger finds it.
    let close = title.first().filter(|_| cross > 0).map(|line| Rect {
        x: x + panel_w - (cross + pad).min(panel_w),
        y,
        width: (cross + pad).min(panel_w),
        height: (line.y + line.height - y).max(row_h.min(panel_h)),
    });
    let rows: Vec<_> = heights[first_item..past]
        .iter()
        .scan(y + vpad + title_h, |y, h| {
            let rect = Rect {
                x,
                y: *y,
                width: panel_w,
                height: row_room.min(*h),
            };
            *y += rect.height;
            Some(rect)
        })
        .collect();
    let focus = rows
        .get(menu.focus.saturating_sub(first_item))
        .copied()
        .unwrap_or_default();
    let arrows = menu.items[first_item..past]
        .iter()
        .zip(&stand[first_item..past])
        .zip(&rows)
        .map(|((item, at), row)| {
            let (arrows, at) = (item.arrows.as_ref()?, (*at)?);
            Some(arrow_rects(arrows, at, *row, pad, cw, scale))
        })
        .collect();
    Layout {
        panel,
        arrows,
        title,
        title_text,
        page_rows: if menu.help_line.is_some() {
            title_limit.saturating_sub(1)
        } else {
            rows.len()
        },
        row_text: all_text
            .into_iter()
            .skip(first_item)
            .take(past - first_item)
            .zip(&rows)
            .map(|(mut lines, row)| {
                // A wrapped reason in a row that is cut says so as well.
                let fit = (row.height / ch).max(1) as usize;
                if lines.len() > fit {
                    lines.truncate(fit);
                    let last = lines.pop().unwrap_or_default();
                    lines.push(ellipsis(last, columns, &width));
                }
                lines
            })
            .collect(),
        rows,
        first_item,
        focus,
        close,
        parent: None,
    }
}

/// The arrows at the two columns `at` of the text of `row`, each in the middle of an area that a
/// finger can hit: as high as the row, 24 pixels wide or two columns, and up to the other's.
fn arrow_rects(
    arrows: &Arrows,
    at: [usize; 2],
    row: Rect,
    pad: u32,
    cw: u32,
    scale: f64,
) -> [Arrow; 2] {
    let wide = ((24. * scale).ceil() as u32).max(2 * cw);
    let (left, right) = (row.x, row.x + row.width);
    let glyph = at.map(|column| Rect {
        x: (row.x + pad + column as u32 * cw).min(right),
        width: cw,
        ..row
    });
    let middle = (glyph[0].x + glyph[1].x + cw) / 2;
    let target = |glyph: Rect, least: u32, most: u32| {
        let x = (glyph.x + cw / 2).saturating_sub(wide / 2).max(least);
        Rect {
            x,
            width: (x + wide).min(most).saturating_sub(x),
            ..row
        }
    };
    [
        Arrow {
            glyph: glyph[0],
            target: target(glyph[0], left, middle),
            on: arrows.less,
        },
        Arrow {
            glyph: glyph[1],
            target: target(glyph[1], middle, right),
            on: arrows.more,
        },
    ]
}

pub fn hit(layout: &Layout, point: (f64, f64)) -> Option<usize> {
    layout
        .rows
        .iter()
        .position(|r| r.contains(point))
        .map(|i| layout.first_item + i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::question;

    #[test]
    fn list_pages_use_presented_rows_and_skip_disabled_items() {
        use MenuKey::*;
        let mut m = window_menu();
        m.items[2].enabled = Err("off");
        m.items[5].enabled = Err("off");
        let view = layout(
            &m,
            (640, 80),
            CellSize {
                width: 8,
                height: 16,
            },
            1.,
            Anchor::Center,
            |_| 1,
        );
        assert_eq!(view.page_rows, 2);
        for (press, expected) in [
            (PageDown, 3),
            (PageDown, 4),
            (PageDown, 4),
            (PageUp, 1),
            (PageUp, 0),
            (Up, 4),
            (Down, 0),
            (BackTab, 4),
            (Tab, 0),
            (Left, 4),
            (Right, 0),
        ] {
            assert_eq!(key_in(&mut m, press, Some(&view)), MenuOutcome::Stay);
            assert_eq!(m.focus, expected, "{press:?}");
        }
        for i in &mut m.items {
            i.enabled = Err("off");
        }
        for press in [
            Up,
            Down,
            Home,
            End,
            PageUp,
            PageDown,
            Enter,
            Space,
            TypeAhead('h', 1),
        ] {
            assert_eq!(key(&mut m, press), MenuOutcome::Stay);
            assert_eq!(m.focus, 0);
        }
        m.items.clear();
        for press in [Tab, BackTab, PageDown, Space, TypeAhead('a', 0)] {
            assert_eq!(key(&mut m, press), MenuOutcome::Stay);
        }
    }

    #[test]
    fn type_ahead_refines_cycles_expires_and_ignores_disabled_labels() {
        let mut m = window_menu();
        for (row, name) in m
            .items
            .iter_mut()
            .zip(["Zero", "Été", "Élan", "Écho", "Taxi", "修"])
        {
            row.label = name.into();
        }
        m.items[2].enabled = Err("off");
        m.items[3].glyph = Some('!');
        for (ch, time, expected) in [
            ('é', 0, 1),
            ('É', 1, 3),
            ('t', 2, 1),
            ('x', 3, 1),
            ('é', 4, 3),
            ('t', 1000, 4),
            ('修', 1001, 5),
        ] {
            assert_eq!(key(&mut m, MenuKey::TypeAhead(ch, time)), MenuOutcome::Stay);
            assert_eq!(m.focus, expected);
        }
    }

    #[test]
    fn nested_menu_restores_one_opener_per_escape_or_left() {
        use MenuKey::*;
        for (open, close) in [(Right, Left), (Space, Escape), (Enter, Escape)] {
            let mut m = window_menu();
            m.items[1].children = window_menu().items;
            for _ in 0..2 {
                key(&mut m, Down);
                assert_eq!(key(&mut m, open), MenuOutcome::Stay);
                assert_eq!(m.focus, 0);
            }
            assert_eq!(
                key(&mut m, Space),
                MenuOutcome::Activate(Action::ToggleText)
            );
            for _ in 0..2 {
                assert_eq!(key(&mut m, close), MenuOutcome::Stay);
                assert_eq!(m.focus, 1);
            }
            assert_eq!(key(&mut m, Escape), MenuOutcome::Back);
        }
    }

    /// The mark is all that says how the switch stands, to the eye and to a reader, also in the menu of a right
    /// click, which has the window's menu inside.
    #[test]
    fn the_frames_a_second_are_a_switch_with_a_mark_that_is_off_at_first() {
        fn row(items: &[MenuItem]) -> &MenuItem {
            let own = items.iter().find(|i| i.id == "xiu.view.frames");
            own.unwrap_or_else(|| {
                row(&items
                    .iter()
                    .find(|i| !i.children.is_empty())
                    .unwrap()
                    .children)
            })
        }
        let mut inside = MenuItem::new("test", "Menu", Scope::Window, Action::Submenu);
        inside.children = window_menu().items;
        for mut items in [window_menu().items, vec![inside]] {
            let plain = items.clone();
            for (on, label) in [
                (false, "  Frames a second"),
                (true, "✓ Frames a second"),
                (false, "  Frames a second"),
            ] {
                mark_frames(&mut items, on);
                let row = row(&items);
                assert_eq!(row.row_label(), label);
                assert_eq!(
                    (row.name(), row.spoken.checked),
                    ("Frames a second", Some(on))
                );
                assert_eq!(row.action, Action::ToggleFrames);
                assert_eq!(items == plain, !on, "off is how the menu is made");
            }
        }
    }

    #[test]
    fn a_panel_knows_its_depth_and_whether_its_lines_move() {
        let mut m = window_menu();
        assert_eq!((m.depth(), m.scrolls()), (0, false));
        key(&mut m, MenuKey::TypeAhead('v', 0));
        key(&mut m, MenuKey::Right);
        assert_eq!((m.depth(), m.scrolls()), (1, false));
        m.open_child(help([("a", "")]));
        assert_eq!((m.depth(), m.scrolls()), (2, true));
        key(&mut m, MenuKey::Escape);
        assert_eq!(m.depth(), 1);
        let row = MenuItem::new("t", "Hide it", Scope::Tab, Action::ToggleTimes);
        assert_eq!(row.name(), "Hide it");
        let row = row.switches("It", true);
        assert_eq!((row.name(), row.spoken.checked), ("It", Some(true)));
        assert_eq!(row.row_label(), "Hide it");
    }

    #[test]
    fn page_up_from_a_short_last_help_page_uses_the_viewport_capacity() {
        let mut m = help([("a", ""), ("b", ""), ("c", ""), ("d", "")]);
        let cell = CellSize {
            width: 8,
            height: 16,
        };
        for (press, line) in [
            (MenuKey::End, 4),
            (MenuKey::PageUp, 2),
            (MenuKey::PageDown, 4),
        ] {
            let view = layout(&m, (640, 88), cell, 1., Anchor::Center, |_| 1);
            assert_eq!(view.page_rows, 2);
            key_in(&mut m, press, Some(&view));
            assert_eq!(m.help_line, Some(line));
        }
    }

    #[test]
    fn help_pages_and_search_keep_the_ok_button_focused() {
        use MenuKey::*;
        let mut m = help([("alpha", ""), ("beta", ""), ("gamma", ""), ("delta", "")]);
        for (press, line) in [
            (PageDown, 4),
            (PageUp, 1),
            (TypeAhead('G', 1), 3),
            (Up, 2),
            (End, 4),
            (Home, 1),
        ] {
            assert_eq!(key(&mut m, press), MenuOutcome::Stay);
            assert_eq!((m.help_line, m.focus), (Some(line), 0));
        }
        assert_eq!(key(&mut m, Space), MenuOutcome::Activate(Action::Ok));
    }

    #[test]
    fn initial_focus_skips_disabled_defaults_even_at_the_end() {
        for (default, expected) in [(0, 1), (2, 3), (4, 1), (99, 1)] {
            let mut items = window_menu().items;
            for i in [0, 2, 4, 5] {
                items[i].enabled = Err("unavailable");
            }
            let m = Menu::new(Identity::Menu, vec![], items, default);
            assert_eq!((m.default, m.focus), (expected, expected));
        }
    }

    #[test]
    fn disabled_explanation_fits_its_row_in_a_twenty_by_six_menu() {
        let mut m = window_menu();
        m.items[3].enabled = Err("unavailable in this session");
        let cell = CellSize {
            width: 9,
            height: 16,
        };
        let mut seen = false;
        for _ in 0..4 {
            let g = layout(
                &m,
                (180, 96),
                cell,
                1.,
                Anchor::Below { x: 94, y: 29 },
                |_| 1,
            );
            for (i, row) in g.rows.iter().enumerate() {
                let n = g.first_item + i;
                if m.items[n].enabled.is_err() {
                    let cols = (row.width - 2 * cell.width) / cell.width;
                    let lines = row.height / cell.height;
                    assert!(
                        cols * lines >= m.items[n].row_label().chars().count() as u32,
                        "disabled row {n} cannot display its reason"
                    );
                    let labels = &g.row_text[i];
                    assert!(labels.iter().all(|s| s.chars().count() <= cols as usize));
                    assert!(labels.len() <= lines as usize);
                    assert_eq!(labels.join(" "), m.items[n].row_label());
                    assert_eq!(
                        hit(&g, (row.x as f64, (row.y + row.height - 1) as f64)),
                        Some(n)
                    );
                    assert_eq!(activate(&mut m, n), MenuOutcome::Stay);
                    seen = true;
                }
            }
            key(&mut m, MenuKey::Down);
            assert!(m.items[m.focus].enabled.is_ok());
        }
        assert!(seen);
    }

    #[test]
    fn window_menu_commands_and_preferences_belong_to_the_window() {
        let mut m = window_menu();
        assert_eq!(
            m.items.iter().map(|i| i.id).collect::<Vec<_>>(),
            [
                "xiu.root",
                "xiu.view",
                "xiu.help",
                "xiu.sessions",
                "xiu.sessions.new",
                "xiu.close.window"
            ]
        );
        assert!(m.items.iter().all(|i| i.scope == Scope::Window));
        assert_eq!(m.items[3].capability, Some(Capability::ManageSessions));
        assert_eq!(
            activate(&mut m, 3),
            MenuOutcome::Activate(Action::Preferences)
        );
        assert_eq!(activate(&mut m, 4), MenuOutcome::Activate(Action::NewTab));
        assert_eq!(activate(&mut m, 1), MenuOutcome::Stay);
        assert_eq!(
            key(&mut m, MenuKey::Enter),
            MenuOutcome::Activate(Action::ToggleText)
        );
        assert_eq!(key(&mut m, MenuKey::Escape), MenuOutcome::Stay);
        assert_eq!(m.items[m.focus].id, "xiu.view");
        assert_eq!(
            activate(&mut m, 5),
            MenuOutcome::Activate(Action::CloseWindow)
        );
        assert_eq!(activate(&mut m, 2), MenuOutcome::Activate(Action::Help));
        m.open_child(help([("help", "list commands")]));
        assert_eq!(key(&mut m, MenuKey::Enter), MenuOutcome::Stay);
        assert_eq!(m.items[m.focus].id, "xiu.help");
    }

    #[test]
    fn pointer_and_keyboard_share_enabled_actions_and_restore_submenu_focus() {
        let item = |id| MenuItem::new(id, id, Scope::Window, Action::Help);
        let mut disabled = item("xiu.sessions");
        disabled.enabled = Err("comes with tabs and profiles");
        let mut child = item("xiu.view");
        child.children = vec![item("xiu.view.text")];
        let mut menu = Menu::new(
            Identity::Menu,
            vec!["Menu".into()],
            vec![item("xiu.root"), disabled, child],
            0,
        );
        assert!(
            menu.items[1]
                .row_label()
                .contains("comes with tabs and profiles")
        );
        assert_eq!(activate(&mut menu, 1), MenuOutcome::Stay);
        assert_eq!(menu.focus, 0);
        for (k, f) in [
            (MenuKey::Down, 2),
            (MenuKey::Tab, 0),
            (MenuKey::BackTab, 2),
            (MenuKey::Up, 0),
            (MenuKey::End, 2),
            (MenuKey::Home, 0),
        ] {
            assert_eq!(key(&mut menu, k), MenuOutcome::Stay);
            assert_eq!(menu.focus, f);
        }
        assert_eq!(activate(&mut menu, 2), MenuOutcome::Stay);
        assert_eq!(menu.items[menu.focus].id, "xiu.view.text");
        assert_eq!(key(&mut menu, MenuKey::Escape), MenuOutcome::Stay);
        assert_eq!(menu.items[menu.focus].id, "xiu.view");
        assert_eq!(key(&mut menu, MenuKey::Escape), MenuOutcome::Back);
    }

    #[test]
    fn drawn_rows_are_inside_the_viewport_and_each_pixel_hits_its_item() {
        let mut menu = question::close(
            "a very long job name ".repeat(30),
            &[Action::InterruptAndClose, Action::CloseNow, Action::Cancel],
            Action::Cancel,
        );
        for scale in [1., 1.5, 2.] {
            let cell = CellSize {
                width: (9. * scale) as u32,
                height: (16. * scale) as u32,
            };
            for viewport in [(900, 600), (20 * cell.width, 6 * cell.height)] {
                for anchor in [
                    Anchor::Center,
                    Anchor::Below {
                        x: viewport.0 - 1,
                        y: viewport.1 - 1,
                    },
                ] {
                    for focus in 0..menu.items.len() {
                        menu.focus = focus;
                        let g = layout(&menu, viewport, cell, scale, anchor, |_| 1);
                        assert!(
                            g.panel.x + g.panel.width <= viewport.0
                                && g.panel.y + g.panel.height <= viewport.1
                        );
                        assert!(g.title.len() <= 4);
                        assert!(g.title_text.last().unwrap().ends_with('…'));
                        assert_eq!(g.focus, g.rows[menu.focus - g.first_item]);
                        for (i, r) in g.rows.iter().enumerate() {
                            assert!(r.height >= (24. * scale) as u32);
                            assert_eq!(hit(&g, (r.x as f64, r.y as f64)), Some(g.first_item + i));
                            assert_eq!(
                                hit(
                                    &g,
                                    ((r.x + r.width - 1) as f64, (r.y + r.height - 1) as f64)
                                ),
                                Some(g.first_item + i)
                            );
                            assert_eq!(hit(&g, ((r.x + r.width) as f64, r.y as f64)), None);
                        }
                    }
                }
            }
        }
    }

    const CELL: CellSize = CellSize {
        width: 10,
        height: 20,
    };

    fn row(id: &'static str) -> MenuItem {
        MenuItem::new(id, id, Scope::Window, Action::Help)
    }

    #[test]
    fn a_submenu_lies_beside_its_row_then_left_of_it_then_on_its_parent() {
        let mut m = window_menu();
        assert_eq!(activate(&mut m, 1), MenuOutcome::Stay);
        let at = |x, viewport| layout(&m, viewport, CELL, 1., Anchor::Below { x, y: 30 }, |_| 1);
        // Room on the right: at the row's height, one column on the parent's edge.
        let g = at(40, (900, 600));
        let p = g.parent.as_deref().unwrap();
        assert!(p.parent.is_none());
        assert_eq!(p.focus, p.rows[1]);
        assert_eq!(g.panel.x, p.panel.x + p.panel.width - CELL.width);
        assert_eq!(g.panel.y, p.focus.y);
        // None on the right: the same on the left.
        let g = at(600, (900, 600));
        let p = g.parent.as_deref().unwrap();
        assert!(p.panel.x + p.panel.width - CELL.width + g.panel.width > 900);
        assert_eq!(g.panel.x + g.panel.width, p.panel.x + CELL.width);
        assert_eq!(g.panel.y, p.focus.y);
        // On neither side: on the parent, one row lower, so that its row stays to be seen.
        let g = at(40, (300, 600));
        let p = g.parent.as_deref().unwrap();
        assert_eq!(g.panel.x, p.panel.x);
        assert_eq!(g.panel.y, p.focus.y + p.focus.height);
        assert!(g.panel.x + g.panel.width <= 300);
        // The chain is as long as the menu is deep, the topmost first.
        assert_eq!(g.chain().count(), m.depth() + 1);
        assert_eq!(g.chain().next().unwrap().panel, g.panel);
    }

    #[test]
    fn a_submenu_that_would_leave_the_window_at_the_bottom_is_moved_up() {
        let mut last = row("last");
        last.children = (0..6).map(|_| row("child")).collect();
        let mut m = Menu::new(Identity::Menu, vec![], vec![row("a"), row("b"), last], 0);
        assert_eq!(activate(&mut m, 2), MenuOutcome::Stay);
        let viewport = (900, 400);
        let g = layout(
            &m,
            viewport,
            CELL,
            1.,
            Anchor::Below { x: 40, y: 390 },
            |_| 1,
        );
        let p = g.parent.as_deref().unwrap();
        assert_eq!(p.panel.y + p.panel.height, 400);
        assert!(
            p.focus.y + g.panel.height > 400,
            "it would leave the window"
        );
        assert_eq!(g.panel.y + g.panel.height, 400);
        assert_eq!(g.rows.len(), 6);
        // In a window lower than the submenu its rows move under the focus, inside the window.
        let g = layout(
            &m,
            (900, 100),
            CELL,
            1.,
            Anchor::Below { x: 40, y: 0 },
            |_| 1,
        );
        assert!(g.rows.len() < 6 && g.panel.height <= 100);
        assert!(g.parent.as_deref().unwrap().panel.height <= 100);
    }

    #[test]
    fn a_menu_of_the_row_ends_where_it_is_told_to_and_stays_in_the_window() {
        let m = tab_menu(3, vec!["shell://".into(), "running".into()]);
        let at = |x, y, viewport| layout(&m, viewport, CELL, 1., Anchor::Above { x, y }, |_| 1);
        let g = at(40, 580, (900, 600));
        assert_eq!((g.panel.x, g.panel.y + g.panel.height), (40, 580));
        assert_eq!(g.title_text, ["shell://", "running"]);
        let g = at(890, 580, (900, 600));
        assert_eq!(g.panel.x + g.panel.width, 900);
        // No room above: from the window's upper edge, and never out of it.
        let g = at(40, 60, (900, 600));
        assert_eq!(g.panel.y, 0);
        assert!(at(0, 9999, (900, 90)).panel.height <= 90);
        // λ keeps its name and stays open.
        let actions = |m: &Menu| m.items.iter().map(|i| i.action).collect::<Vec<_>>();
        assert_eq!(
            actions(&m),
            [Action::RenameTab, Action::CloseTab, Action::NewTab]
        );
        assert_eq!(
            actions(&tab_menu(0, vec![])),
            [Action::Root, Action::NewTab]
        );
        assert_eq!(m.of_tab, Some(3));
    }

    #[test]
    fn the_topmost_pop_up_under_a_point_hides_those_below_it() {
        let mut m = window_menu();
        activate(&mut m, 1);
        let g = layout(
            &m,
            (900, 600),
            CELL,
            1.,
            Anchor::Below { x: 40, y: 30 },
            |_| 1,
        );
        let p = g.parent.as_deref().unwrap();
        let on = |r: Rect, dx: u32| ((r.x + dx) as f64, (r.y + 1) as f64);
        assert_eq!(spot(&g, on(g.rows[0], 1)), Some(Spot::Row(0, 0)));
        assert_eq!(spot(&g, on(p.rows[0], 1)), Some(Spot::Row(1, 0)));
        assert_eq!(spot(&g, on(p.rows[5], 1)), Some(Spot::Row(1, 5)));
        // The column both lie on is the submenu's.
        let lap = on(p.focus, p.focus.width - 1);
        assert!(p.panel.contains(lap) && g.panel.contains(lap));
        assert_eq!(spot(&g, lap), Some(Spot::Panel(0)));
        assert_eq!(spot(&g, on(p.panel, 1)), Some(Spot::Panel(1)));
        assert_eq!(spot(&g, (899., 599.)), None);
        assert_eq!(hit(&g, on(p.rows[0], 1)), None);
    }

    #[test]
    fn back_goes_as_many_steps_as_there_are_and_keeps_each_focus() {
        let mut m = window_menu();
        m.items[1].children[0].children = vec![row("deep")];
        activate(&mut m, 1);
        activate(&mut m, 0);
        assert_eq!(m.depth(), 2);
        assert_eq!(m.root().items.len(), 6);
        assert_eq!(m.parent().unwrap().items[0].id, "xiu.view.text");
        let mut one = m.clone();
        one.back(1);
        assert_eq!((one.depth(), one.items[one.focus].id), (1, "xiu.view.text"));
        m.back(9);
        assert_eq!((m.depth(), m.items[m.focus].id), (0, "xiu.view"));
        m.back(0);
        assert_eq!(m.depth(), 0);
    }

    #[test]
    fn the_wheel_moves_the_focus_without_wrapping_and_the_lines_of_help() {
        let mut m = window_menu();
        m.items[1].enabled = Err("off");
        m.items[5].enabled = Err("off");
        for (rows, focus) in [(1, 2), (-1, 0), (-3, 0), (2, 2), (9, 4), (1, 4), (-9, 0)] {
            m.scroll(rows);
            assert_eq!(m.focus, focus, "{rows}");
        }
        let mut h = help([("a", ""), ("b", ""), ("c", ""), ("d", "")]);
        for (rows, line) in [(2, 3), (9, 4), (-1, 3), (-9, 1)] {
            h.scroll(rows);
            assert_eq!((h.help_line, h.focus), (Some(line), 0));
        }
    }

    #[test]
    fn a_row_that_does_not_fit_ends_in_the_mark_and_an_arrow_keeps_its_columns() {
        let mut m = window_menu();
        m.items[1].label = "A view of very many things".into();
        // 16 columns of text: the panel is as wide as the window.
        let g = layout(&m, (180, 400), CELL, 1., Anchor::Center, |_| 1);
        assert_eq!(g.panel.width, 180);
        let columns = (180 - 2 * 10) / 10;
        for (item, lines) in m.items.iter().zip(&g.row_text) {
            let room = columns
                - if item.children.is_empty() {
                    0
                } else {
                    ARROW_COLUMNS
                };
            assert_eq!(lines.len(), 1);
            let shown = &lines[0];
            assert!(shown.chars().count() <= room, "{shown:?}");
            if shown != &item.label {
                assert!(shown.ends_with('…'), "{shown:?}");
                assert!(item.label.starts_with(shown.trim_end_matches('…')));
            }
        }
        assert_eq!(g.row_text[0][0], "Commands of Xiu");
        assert_eq!(g.row_text[1][0], "A view of ver…");
        assert_eq!(g.row_text[3][0], "Sessions & Pref…");
        // With room, a row with an arrow makes the panel wide enough for both.
        let g = layout(&m, (900, 400), CELL, 1., Anchor::Center, |_| 1);
        assert_eq!(g.row_text[1][0], m.items[1].label);
        assert_eq!(g.panel.width, (26 + ARROW_COLUMNS as u32) * 10 + 20);
    }

    #[test]
    fn a_sheet_of_lines_lies_on_the_panel_it_was_opened_from_and_moves_its_lines() {
        let lines = || (0..30).map(|n| format!("line {n} of the chart"));
        let mut stack = window_menu();
        activate(&mut stack, 3);
        stack.open_child(Menu::new(
            Identity::Reserved(Reserved::Root),
            vec!["Settings".into()],
            (0..14).map(|_| row("setting")).collect(),
            0,
        ));
        stack.open_child(sheet("Keyboard", lines(), 4));
        assert_eq!(stack.depth(), 2);
        assert!(stack.has_cross() && stack.scrolls() && stack.items.is_empty());
        let g = layout(
            &stack,
            (900, 400),
            CELL,
            1.,
            Anchor::Below { x: 40, y: 30 },
            |_| 1,
        );
        // The heading stays, the lines under it begin at the fifth, and all the room is theirs.
        assert_eq!(g.title_text[0], "Keyboard");
        assert_eq!(g.title_text[1], "line 4 of the chart");
        assert!(g.rows.is_empty());
        assert_eq!(g.page_rows, g.title_text.len() - 1);
        assert_eq!(g.page_rows, 400 / 20 - 2);
        assert!(g.panel.height <= 400 && g.close.is_some());
        // It lies in the middle, on the settings, which lie on the menu at its own place.
        let settings = g.parent.as_deref().unwrap();
        let menu = settings.parent.as_deref().unwrap();
        assert_eq!(g.panel.x, (900 - g.panel.width) / 2);
        assert_eq!(settings.panel.x, (900 - settings.panel.width) / 2);
        assert_eq!((menu.panel.x, menu.panel.y), (40, 30));
        assert_eq!(menu.focus, menu.rows[3]);
        let inside = (450., (g.panel.y + g.panel.height / 2) as f64);
        assert!(settings.panel.contains(inside));
        assert_eq!(spot(&g, inside), Some(Spot::Panel(0)));
        assert_eq!(spot(&g, (45., 35.)), Some(Spot::Panel(2)));
        assert_eq!(spot(&g, (890., 5.)), None);
        // A first line past the end shows the last one. In a window with room all are shown.
        let far = sheet("Keyboard", lines(), 99);
        let g = layout(&far, (900, 400), CELL, 1., Anchor::Center, |_| 1);
        assert_eq!(g.title_text[1], "line 29 of the chart");
        let all = sheet("Keyboard", lines(), 0);
        let g = layout(&all, (900, 900), CELL, 1., Anchor::Center, |_| 1);
        assert_eq!((g.page_rows, g.title_text.len()), (900 / 20 - 2, 31));
        // In a window too narrow the lines end in the mark, and the panel is the window's width.
        let g = layout(&all, (120, 200), CELL, 1., Anchor::Center, |_| 1);
        assert_eq!(g.panel.width, 120);
        assert!(g.title_text[1].ends_with('…'));
    }

    #[test]
    fn panels_of_settings_and_of_help_have_a_cross_where_the_window_has_room() {
        let h = help([("alpha", "one"), ("beta", "two")]);
        assert!(h.has_cross());
        assert!(!window_menu().has_cross());
        let question = question::close("job", &[Action::CloseNow, Action::Cancel], Action::Cancel);
        assert!(!question.has_cross());
        let g = layout(&h, (900, 400), CELL, 1., Anchor::Center, |_| 1);
        let cross = g.close.unwrap();
        // In the title's line, right of the title's own room, up to the panel's corner.
        assert_eq!(cross.x + cross.width, g.panel.x + g.panel.width);
        assert_eq!(cross.y, g.panel.y);
        assert!(cross.x >= g.title[0].x + g.title[0].width);
        assert!(cross.height >= 24 && cross.width >= 2 * CELL.width);
        let middle = ((cross.x + cross.width / 2) as f64, (cross.y + 2) as f64);
        assert_eq!(spot(&g, middle), Some(Spot::Cross));
        assert_eq!(hit(&g, middle), None);
        // A window the panel fills has no columns for it: Esc and OK close as before.
        let g = layout(&h, (130, 400), CELL, 1., Anchor::Center, |_| 1);
        assert_eq!((g.panel.width, g.close), (130, None));
        let g = layout(&question, (900, 400), CELL, 1., Anchor::Center, |_| 1);
        assert_eq!(g.close, None);
    }

    #[test]
    fn paste_preview_fits_one_row_and_uses_the_supplied_column_measure() {
        let menu = question::paste(&"界".repeat(200), 2);
        let g = layout(
            &menu,
            (240, 200),
            CellSize {
                width: 10,
                height: 16,
            },
            1.,
            Anchor::Center,
            |c| if c == '界' { 2 } else { 1 },
        );
        assert_eq!(g.title.len(), 2);
        assert!(g.title_text[1].ends_with('…'));
        let columns: usize = g.title_text[1]
            .chars()
            .map(|c| if c == '界' { 2 } else { 1 })
            .sum();
        assert!(columns * 10 <= g.title[1].width as usize);
    }
}

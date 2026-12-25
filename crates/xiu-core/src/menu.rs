//! Xiu-owned commands, their keyboard navigation and their geometry in device pixels.
use crate::grid::CellSize;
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
    Preferences,
    Preference(preferences::Field),
    ToggleText,
    Help,
    ReloadPage,
    ClosePage,
    CloseWindow,
    Submenu,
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
        }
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
    pub title_lines: Vec<String>,
    pub items: Vec<MenuItem>,
    pub focus: usize,
    pub default: usize,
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
            title_lines,
            items,
            default: focus,
            focus,
            parent: None,
            help_line: None,
            prefix: String::new(),
            last_typed: 0,
        }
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
    let mut close = item("xiu.close.window", "Close window", Action::CloseWindow);
    close.capability = Some(Capability::Close);
    Menu::new(
        Identity::Menu,
        vec!["Menu".into()],
        vec![
            item("xiu.root", "Root terminal", Action::Root),
            view,
            item("xiu.help", "Help", Action::Help),
            sessions,
            item("xiu.sessions.new", "New tab…", Action::NewTab),
            close,
        ],
        0,
    )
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
    Below { x: u32, y: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub panel: Rect,
    pub title: Vec<Rect>,
    pub title_text: Vec<String>,
    pub rows: Vec<Rect>,
    pub row_text: Vec<Vec<String>>,
    /// Rows per page even when the final Help page is only partly filled.
    pub page_rows: usize,
    pub first_item: usize,
    pub focus: Rect,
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
pub fn layout(
    menu: &Menu,
    viewport: (u32, u32),
    cell: CellSize,
    scale: f64,
    anchor: Anchor,
    width: impl Fn(char) -> usize,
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
    let content_cols = menu
        .title_lines
        .iter()
        .chain(&row_labels)
        .map(|s| {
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
        })
        .max()
        .unwrap_or(0)
        .max(12)
        .min(text_cap);
    let panel_w = (content_cols as u32 * cw + 2 * pad + mark).min(vw);
    let columns = (panel_w.saturating_sub(2 * pad) / cw) as usize;
    let all_text: Vec<_> = menu
        .items
        .iter()
        .zip(row_labels)
        .map(|(item, label)| {
            if item.enabled.is_err() {
                wrap_row(&label, columns, &width)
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
        (room.saturating_sub(row_h) / ch) as usize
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
    let mut first_item = menu.focus.min(heights.len().saturating_sub(1));
    let mut past = first_item;
    let mut used = 0;
    for &h in &heights[first_item..] {
        if used + h > row_room && past > first_item {
            break;
        }
        used += h.min(row_room);
        past += 1;
    }
    while first_item > 0 && used + heights[first_item - 1] <= row_room {
        first_item -= 1;
        used += heights[first_item];
    }
    let panel_h = 2 * vpad + title_h + used;
    let (x, y) = match anchor {
        Anchor::Center => ((vw - panel_w) / 2, (vh - panel_h) / 2),
        Anchor::Below { x, y } => (x.min(vw - panel_w), y.min(vh - panel_h)),
    };
    let panel = Rect {
        x,
        y,
        width: panel_w,
        height: panel_h,
    };
    let title = (0..title_text.len())
        .map(|i| Rect {
            x: (x + pad + mark).min(x + panel_w),
            y: y + vpad + i as u32 * ch,
            width: panel_w.saturating_sub(2 * pad + mark),
            height: ch,
        })
        .collect();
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
    Layout {
        panel,
        title,
        title_text,
        page_rows: if menu.help_line.is_some() {
            title_limit.saturating_sub(1)
        } else {
            rows.len()
        },
        rows,
        row_text: all_text
            .into_iter()
            .skip(first_item)
            .take(past - first_item)
            .collect(),
        first_item,
        focus,
    }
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

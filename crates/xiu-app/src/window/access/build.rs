//! Turns a presented frame into a [`Draft`]. Everything is read from what was drawn or from the
//! model it was drawn from, never from a tab that is not in front, a composition, the clipboard
//! or a queue.
#[path = "fields.rs"]
mod fields;
use super::super::*;
use super::tree::{Allows, Area, Draft, Line, Node, Role};
use super::{Drawn, Key};
use crate::keyboard_page::{Choice, spoken::Shown};
use crate::tab::access::{Reach, Snapshot};
use xiu_core::controls::{Stop, Symbol};
use xiu_core::grid::CellSize;
use xiu_core::line::LineEditor;
use xiu_core::menu::{Identity, Rect};
use xiu_core::scene::{Camera, Grid};
use xiu_core::shell::{LineKind, PROMPT, View};
use xiu_render::{TabHits, find_band, title_place};
use xiu_term::access::Text;
use xiu_term::layout::Layout as KeyLayout;

/// The geometry of a presented frame.
pub(in crate::window) struct Frame {
    pub size: (u32, u32),
    pub cell: CellSize,
    pub scale: f64,
    /// The height of the title strip.
    pub title: u32,
    pub bars: TabHits,
    pub panel: Option<(Camera, Grid)>,
}

impl Frame {
    pub fn of(r: &Renderer) -> Self {
        Self {
            size: r.size(),
            cell: r.cell(),
            scale: r.scale(),
            title: r.title_height(),
            bars: r.tab_hits().clone(),
            panel: r.last_presented(),
        }
    }

    /// A stretch of the grid, `height` rows by `width` columns.
    fn cells(&self, row: usize, col: usize, height: usize, width: usize) -> Option<Area> {
        let (camera, grid) = self.panel?;
        camera.project_area(
            cell_origin(row, col, grid.cell, grid.margins),
            (
                width as u32 * grid.cell.width,
                height as u32 * grid.cell.height,
            ),
        )
    }

    fn grid(&self) -> Option<Area> {
        let (_, grid) = self.panel?;
        self.cells(0, 0, grid.rows, grid.cols)
    }
}

/// Who gets the keys, as far as the terminal's lock is needed to know it.
#[derive(Clone, Copy)]
pub(in crate::window) struct Keys {
    pub layout: KeyLayout,
    /// A program or the scanner takes every key.
    pub exclusive: bool,
}

fn area(r: Rect) -> Option<Area> {
    let (left, top) = (f64::from(r.x), f64::from(r.y));
    (r.width > 0 && r.height > 0).then_some((
        (left, top),
        (left + f64::from(r.width), top + f64::from(r.height)),
    ))
}

fn join(all: &[Rect]) -> Option<Area> {
    let (first, last) = (area(*all.first()?)?, area(*all.last()?)?);
    Some((first.0, last.1))
}

fn edit(node: &mut Node, edit: &LineEditor) {
    let text = edit.text();
    let at = |byte: usize| text[..byte].chars().count();
    let range = edit.selection();
    node.value = Some(text.into());
    node.line = Some(Line {
        caret: at(edit.cursor()),
        selection: at(range.start)..at(range.end),
    });
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(in crate::window) fn access_keys(&mut self, now: u64) -> Keys {
        let (layout, exclusive, _) = self.key_state(now);
        Keys { layout, exclusive }
    }

    /// The node the keys go to, in the order of [`Xiu::key`]. Without `controls`: where they go
    /// once Escape has left the window's controls.
    pub(super) fn key_owner(&self, keys: Keys, controls: bool) -> Key {
        let s = &self.surfaces;
        if let Some(menu) = s.widget() {
            return match menu.items.get(menu.focus) {
                Some(item) => s.item_key(item.id),
                None => s.panel_key(),
            };
        }
        if self.keyboard.page.active() {
            return self.page_focus(keys);
        }
        if controls
            && !keys.exclusive
            && let Some(stop) = self.pointer.focus.current()
        {
            return match stop {
                Stop::Control(symbol) => Key::Control(symbol),
                Stop::Tab(id) => Key::Tab(id),
                Stop::CloseTab(id) => Key::CloseTab(id),
                // The keys do not go to the right side.
                Stop::NewTab | Stop::Plugin(_) => Key::NewTab,
            };
        }
        if s.address.is_some() {
            return Key::Address;
        }
        #[cfg(feature = "page")]
        if let Some(key) = self.html_owner() {
            return key;
        }
        if !self.shown() {
            return Key::Window;
        }
        match s.active_id() {
            ROOT if keys.exclusive || self.shell.is_none() => Key::Document(ROOT),
            ROOT => Key::Input,
            id if s.find.is_some() && !keys.exclusive => Key::Find(id),
            id => Key::Document(id),
        }
    }

    fn page_focus(&self, keys: Keys) -> Key {
        match self.keyboard.page.shown(keys.layout) {
            Some(Shown::Preferences {
                menu, line, stage, ..
            }) => match menu.items.get(menu.focus) {
                Some(_) if menu.focus == 0 && line.is_some() => Key::Editor(stage),
                Some(row) => Key::Row(stage, row.id),
                None => Key::Page,
            },
            Some(Shown::Offers { offers, .. }) => offers
                .iter()
                .find(|o| o.focused)
                .map_or(Key::Page, |o| Key::Offer(o.choice)),
            None => Key::Page,
        }
    }

    /// The text of a frame that was not drawn from a terminal: Root, a page or the notice of a
    /// tab that has no terminal.
    ///
    /// `place` is where the rows are when that is not the grid of the frame.
    pub(super) fn drawn_text(
        &self,
        view: &View,
        frame: &Frame,
        place: Option<Grid>,
    ) -> Option<Drawn> {
        let (camera, grid) = frame.panel?;
        let grid = place.unwrap_or(grid);
        let page = self.keyboard.page.active();
        if !self.focused || !self.shown() && !page || self.keyboard.page.in_preferences() {
            return None;
        }
        let rows = view
            .rows
            .iter()
            .map(|r| xiu_core::text::cells(&r.text).map(|(_, label, width)| (label, width)));
        let content = Text::drawn(rows, grid.cols, view.cursor.map(|c| (c.row, c.col)));
        let id = if page {
            ROOT
        } else {
            self.surfaces.active_id()
        };
        let shell = self.shell.as_ref()?;
        let reach = (id == ROOT && !page)
            .then(|| shell.reach())
            .filter(|&(_, shown, total)| total > shown)
            .map(|(first, shown, total)| Reach {
                first: first as u64,
                shown: shown as u64,
                total: total as u64,
            });
        let key = if page { Key::Page } else { Key::Document(id) };
        let snapshot = Snapshot {
            id,
            title: self.document_name(key).into(),
            content,
            reach,
            camera,
            grid,
        };
        Some((key, Arc::new(snapshot)))
    }

    fn document_name(&self, key: Key) -> &str {
        match key {
            Key::Document(ROOT) => "Commands of Xiu",
            Key::Page => "Keyboard",
            _ => self
                .surfaces
                .tabs
                .current()
                .map_or("Terminal", |s| s.title()),
        }
    }

    pub(super) fn access_tree(&self, view: Option<&View>, frame: &Frame, keys: Keys) -> Draft {
        let mut d = Draft::default();
        let mut window = Node::new(Role::Window, &self.last_title);
        window.area = area(Rect {
            width: frame.size.0,
            height: frame.size.1,
            ..Rect::default()
        });
        window.allows = Allows::FOCUS;
        let window = d.add(None, Key::Window, window);
        self.controls_nodes(&mut d, window, keys);
        self.title_node(&mut d, window, frame);
        let shown = self.shown();
        // What a click behind a question or a page does: nothing.
        let free = self.surfaces.owner().is_none() && !self.keyboard.page.active();
        if shown && free && self.surfaces.front == Front::Tab {
            self.find_node(&mut d, window, frame, keys);
        }
        // The row of tabs is the window's, not the text's.
        self.tab_nodes(&mut d, window, frame, free);
        if self.keyboard.page.active() {
            self.page_nodes(&mut d, window, frame, keys);
        } else if self.html_visible() {
            #[cfg(feature = "page")]
            self.html_nodes(&mut d, window);
        } else if shown {
            self.document_nodes(&mut d, window, view, frame, keys, free);
        }
        self.bar_nodes(&mut d, window, frame, keys, free);
        self.panel_nodes(&mut d, window);
        d.focus = self.focused.then(|| self.key_owner(keys, true));
        d
    }

    fn controls_nodes(&self, d: &mut Draft, window: usize, keys: Keys) {
        let layout = self.pointer.layout();
        let owned = self.surfaces.owner().is_some();
        let by_key = self.focused && !owned && !self.keyboard.page.active() && !keys.exclusive;
        for symbol in Symbol::TARGETS {
            let (role, name) = match symbol {
                Symbol::Circle => (Role::Switch, "Show text"),
                Symbol::Triangle => (Role::Button, "Minimise"),
                Symbol::Square if layout.restore => (Role::Button, "Restore"),
                Symbol::Square => (Role::Button, "Maximise"),
                Symbol::Cross => (Role::Button, "Close"),
                Symbol::Menu => (Role::Button, "Menu"),
            };
            let mut node = Node::new(role, name);
            let (left, top, right, bottom) = layout.symbol(symbol).target();
            node.area = Some(((left, top), (right, bottom)));
            let usable = self.control_acts(symbol);
            node.state.disabled = !usable;
            node.state.checked = (symbol == Symbol::Circle).then(|| self.shown());
            node.state.expands = symbol == Symbol::Menu;
            node.allows = (Allows::PRESS | Allows::FOCUS.when(by_key)).when(usable);
            d.add(Some(window), Key::Control(symbol), node);
        }
    }

    /// The title of what is in front, on the line of the controls. The search field covers it.
    fn title_node(&self, d: &mut Draft, window: usize, frame: &Frame) {
        let title = self.front_title();
        if title.is_empty() {
            return;
        }
        let mut node = Node::new(Role::Label, &title);
        let (width, top) = (frame.size.0, frame.title);
        let end = xiu_render::StripEnd {
            frames: self.surfaces.frames.as_ref().map(|frames| frames.text()),
            version: Some(xiu_command::VERSION),
        };
        let place = title_place(width, frame.cell, top, frame.scale, &title, end);
        let place = place.filter(|_| self.surfaces.find.is_none() || !self.shown());
        node.area = place.and_then(|(place, _)| area(place));
        d.add(Some(window), Key::Title, node);
    }

    /// Behind a question or a menu a click reaches only the circle and the X.
    pub(super) fn control_acts(&self, symbol: Symbol) -> bool {
        self.surfaces.owner().is_none() || matches!(symbol, Symbol::Circle | Symbol::Cross)
    }

    fn find_node(&self, d: &mut Draft, window: usize, frame: &Frame, keys: Keys) {
        let Some(find) = &self.surfaces.find else {
            return;
        };
        let key = Key::Find(self.surfaces.active_id());
        let (query, words) = find.spoken();
        let mut node = Node::new(Role::Field, "Find");
        edit(&mut node, query);
        node.describe(&words);
        node.area = area(find_band(
            frame.size.0,
            frame.cell,
            frame.title,
            frame.scale,
        ));
        frame.find_places(&mut node);
        node.allows = self.field_allows(key, keys);
        d.add(Some(window), key, node);
    }

    /// A field that has the keys, or would have them without the window's controls.
    fn field_allows(&self, key: Key, keys: Keys) -> Allows {
        (Allows::FOCUS | Allows::SET_VALUE | Allows::RANGE.when(!self.composing))
            .when(self.focused && self.key_owner(keys, false) == key)
    }

    /// λ, a button of Xiu's own beside the tabs, then the tabs.
    fn tab_nodes(&self, d: &mut Draft, window: usize, frame: &Frame, free: bool) {
        let console = self.surfaces.tabs.console_info();
        let mut node = Node::new(Role::Button, "Console");
        let active = self.surfaces.marked(self.shown());
        // What the red ground of λ says to the eye.
        let front = match active {
            CONSOLE => "selected",
            _ => "not selected",
        };
        node.describe(&format!("{front}, {}, {}", console.state, console.url));
        let lambda = frame.bars.button(CONSOLE);
        node.area = lambda.and_then(area);
        node.state.disabled = !free;
        node.allows = Allows::PRESS.when(free);
        d.add(Some(window), Key::Tab(CONSOLE), node);
        let mut list = Node::new(Role::TabList, "Tabs");
        // Without λ, which is no tab.
        list.area = frame.bars.strip().and_then(|row| {
            let start = lambda.map_or(row.x, |l| l.x + l.width);
            area(Rect {
                x: start,
                width: (row.x + row.width).saturating_sub(start),
                ..row
            })
        });
        let list = d.add(Some(window), Key::Tabs, list);
        let tab = |id: u64, name: &str| {
            let mut node = Node::new(Role::Tab, name);
            node.area = frame.bars.button(id).and_then(area);
            node.state.selected = Some(id == active);
            node.state.disabled = !free;
            node.allows = Allows::SELECT.when(free);
            node
        };
        for slot in &self.surfaces.tabs.order {
            let label = slot.label();
            let mut node = tab(slot.id, label.title);
            let remote = label.place != xiu_render::Place::Here;
            let place = match remote {
                true if label.not_secret() => "remote, not secret, ",
                true => "remote, ",
                false => "",
            };
            let url = if label.url.is_empty() { "" } else { ", " };
            node.describe(&format!("{place}{}{url}{}", label.state, label.url));
            let closing = slot
                .pty
                .as_ref()
                .is_some_and(|t| t.status() == Some("closing"));
            node.state.busy = closing || matches!(label.state, "verifying" | "connecting");
            node.state.ended = matches!(label.state, "ended" | "stopped");
            node.state.failed = matches!(
                label.state,
                "failed start"
                    | "failed"
                    | "not drawn"
                    | "key changed"
                    | "key refused"
                    | "SSH error"
                    | "refused"
                    | "no answer"
                    | "not reached"
                    | "name not found"
                    | "lost"
            );
            let place = node.area;
            let node = d.add(Some(list), Key::Tab(slot.id), node);
            let mut close = Node::new(Role::Button, &format!("Close {}", label.title));
            close.area = match self.pointer.focus.current() {
                Some(Stop::CloseTab(id)) if id == slot.id => {
                    frame.bars.cross(id, frame.cell).and_then(area)
                }
                _ => place,
            };
            close.state.disabled = !free;
            close.allows = Allows::PRESS.when(free);
            d.add(Some(node), Key::CloseTab(slot.id), close);
        }
    }

    fn document_nodes(
        &self,
        d: &mut Draft,
        window: usize,
        view: Option<&View>,
        frame: &Frame,
        keys: Keys,
        free: bool,
    ) {
        let id = self.surfaces.active_id();
        let key = Key::Document(id);
        let mut node = Node::new(Role::Document, self.document_name(key));
        node.area = frame.grid();
        node.text = self.surfaces.access.text(key);
        let scrolls = node.text.as_ref().is_some_and(|t| t.reach.is_some());
        let keyed = self.focused && self.key_owner(keys, false) == key;
        node.allows = Allows::SCROLL.when(free && scrolls) | Allows::FOCUS.when(keyed);
        node.allows = node.allows
            | Allows::RANGE.when(
                free && self.focused
                    && node
                        .text
                        .as_ref()
                        .is_some_and(|s| s.content.origin.is_some() && !s.content.concealed),
            );
        let document = d.add(Some(window), key, node);
        let Some(shell) = self.shell.as_ref().filter(|_| id == ROOT) else {
            return;
        };
        if keys.exclusive {
            return;
        }
        let mut node = Node::new(Role::Field, "Command line");
        let (text, caret) = shell.input();
        let at = |byte: usize| text[..byte].chars().count();
        let range = shell.input_selection();
        node.value = Some(text.into());
        node.line = Some(Line {
            caret: at(caret),
            selection: at(range.start)..at(range.end),
        });
        if let Some(view) = view.filter(|v| v.cursor.is_some()) {
            let start = view
                .rows
                .iter()
                .rposition(|r| r.kind == LineKind::Input && r.text.starts_with(PROMPT))
                .unwrap_or(0);
            let cols = frame.panel.map_or(0, |(_, grid)| grid.cols);
            node.area = frame.cells(start, 0, view.rows.len() - start, cols);
        }
        frame.input_places(&mut node, shell);
        node.allows = self.field_allows(Key::Input, keys);
        d.add(Some(document), Key::Input, node);
    }

    /// The line of an address with its suggestions while it is open, else the way to it. A message or a status
    /// stands beside the row. All of it is the window's, and there while the text is hidden.
    fn bar_nodes(&self, d: &mut Draft, window: usize, frame: &Frame, keys: Keys, free: bool) {
        let s = &self.surfaces;
        if let Some(address) = &s.address {
            let mut node = Node::new(Role::Field, address.name());
            let (line, words) = address.spoken();
            match line {
                Some(line) => edit(&mut node, line),
                None => {
                    node.value = Some(String::new());
                    node.state.failed = true;
                }
            }
            node.describe(&words);
            node.area = area(frame.bars.address_rect());
            if node.line.is_some() {
                frame.address_places(&mut node);
            }
            node.allows = self.field_allows(Key::Address, keys);
            d.add(Some(window), Key::Address, node);
            let (names, chosen) = (address.suggestions(), address.chosen());
            let profiles = address.offered();
            if frame.bars.suggestions().next().is_none() {
                return;
            }
            let mut list = Node::new(Role::Menu, "Profiles");
            let places: Vec<_> = frame.bars.suggestions().map(|(_, place)| place).collect();
            list.area = join(&places);
            let list = d.add(Some(window), Key::Suggestions, list);
            for (at, place) in frame.bars.suggestions() {
                let Some(name) = names.get(at) else { continue };
                let mut node = Node::new(Role::MenuItem, name);
                node.area = area(place);
                node.state.selected = Some(chosen == Some(at));
                node.state.disabled = !free;
                node.allows = Allows::PRESS.when(free);
                d.add(Some(list), Key::Suggestion(profiles[at]), node);
            }
            return;
        }
        let status = s
            .tabs
            .as_ref()
            .filter(|_| s.front == Front::Tab)
            .and_then(Tab::status);
        let words = s
            .message
            .as_deref()
            .or(s.page_notice.as_deref())
            .or(status)
            .or(self.tip());
        if let Some(words) = words {
            let mut node = Node::new(Role::Message, words);
            node.area = frame.bars.message().and_then(area);
            d.add(Some(window), Key::Notice, node);
        }
        let mut node = Node::new(Role::Button, "New tab");
        node.shortcut = Some("Ctrl+Shift+T");
        node.area = frame.bars.new_tab().and_then(area);
        node.state.disabled = !free;
        node.allows = Allows::PRESS.when(free);
        d.add(Some(window), Key::NewTab, node);
    }

    /// The menu or the question that has the keys, after the menus it was opened from: each
    /// open pop-up with its rows, the lowest first, and in each the row that leads on as
    /// expanded.
    fn panel_nodes(&self, d: &mut Draft, window: usize) {
        let s = &self.surfaces;
        let (Some(menu), Some(layout)) = (s.widget(), &self.widget_pointer.layout) else {
            return;
        };
        let mut below: Vec<_> = std::iter::successors(menu.parent(), |m| m.parent())
            .zip(layout.chain().skip(1))
            .collect();
        below.reverse();
        for (parent, place) in below {
            let name = parent.title_lines.first().map_or("Terminal menu", |s| s);
            let mut node = Node::new(Role::Menu, name);
            node.area = area(place.panel);
            let of = s.panel_below(parent);
            let panel = d.add(Some(window), Key::Panel(of), node);
            for (i, item) in parent.items.iter().enumerate() {
                let role = match item.spoken.checked {
                    Some(_) => Role::Switch,
                    None => Role::MenuItem,
                };
                let mut node = Node::new(role, item.name());
                node.shortcut = item.spoken.shortcut;
                node.state.checked = item.spoken.checked;
                // The row that leads to the pop-up above this one is open, whatever it opened.
                let leads = i == parent.focus;
                node.state.expands = leads || !item.children.is_empty();
                node.state.expanded = leads.then_some(true);
                node.area = row(place, i);
                if let Err(reason) = item.enabled {
                    node.state.disabled = true;
                    node.describe(reason);
                }
                d.add(Some(panel), Key::Item(of, item.id), node);
            }
        }
        let is_menu = menu.identity == Identity::Menu;
        // The words in full when they were drawn in full, and else as they were cut.
        let whole = layout.title_text.concat() == menu.title_lines.concat();
        let lines: &[String] = if whole {
            &menu.title_lines
        } else {
            &layout.title_text
        };
        // Help is a heading and a page of lines. A question is read at once.
        let heading = if menu.scrolls() || is_menu {
            lines.first().cloned()
        } else {
            (!lines.is_empty()).then(|| lines.join(" "))
        };
        let role = if is_menu { Role::Menu } else { Role::Dialog };
        let fallback = if is_menu { "Terminal menu" } else { "Question" };
        let mut node = Node::new(role, heading.as_deref().unwrap_or(fallback));
        // Of the menu of a tab: its address, below its state.
        if is_menu && !menu.scrolls() && lines.len() > 1 {
            node.describe(&lines[1..].join(" "));
        }
        node.area = area(layout.panel);
        node.state.modal = true;
        node.allows = Allows::SCROLL.when(menu.scrolls());
        let panel = d.add(Some(window), s.panel_key(), node);
        if !is_menu {
            let skip = usize::from(menu.scrolls()).min(lines.len());
            if skip < lines.len() {
                let mut node = Node::new(Role::Label, &lines[skip..].join("\n"));
                node.area = layout.title.get(skip..).and_then(join);
                d.add(Some(panel), s.words_key(), node);
            }
        }
        for (i, item) in menu.items.iter().enumerate() {
            let role = match item.spoken.checked {
                Some(_) => Role::Switch,
                None if is_menu => Role::MenuItem,
                None => Role::Button,
            };
            let mut node = Node::new(role, item.name());
            node.shortcut = item.spoken.shortcut;
            node.state.checked = item.spoken.checked;
            node.state.expands = !item.children.is_empty();
            node.area = row(layout, i);
            if let Err(reason) = item.enabled {
                node.state.disabled = true;
                node.describe(reason);
            }
            node.allows = (Allows::PRESS | Allows::FOCUS).when(item.enabled.is_ok());
            d.add(Some(panel), s.item_key(item.id), node);
        }
    }

    fn page_nodes(&self, d: &mut Draft, window: usize, frame: &Frame, keys: Keys) {
        let free = self.surfaces.owner().is_none();
        let page = self.keyboard.page.shown(keys.layout);
        let Some(page) = page else {
            d.add(
                Some(window),
                Key::Page,
                Node::new(Role::Page, "Preferences"),
            );
            return;
        };
        match page {
            Shown::Preferences {
                menu,
                layout,
                line,
                stage,
            } => {
                let name = menu.title_lines.first().map_or("Preferences", |s| s);
                let mut node = Node::new(Role::Page, name);
                node.area = area(layout.panel);
                node.state.disabled = !free;
                let page = d.add(Some(window), Key::Page, node);
                // The hint for the row, or what was wrong with the last answer.
                if let Some(words) = layout.title_text.get(1..).filter(|w| !w.is_empty()) {
                    let mut node = Node::new(Role::Message, &words.join(" "));
                    node.area = layout.title.get(1..).and_then(join);
                    d.add(Some(page), Key::Hint, node);
                }
                for (i, item) in menu.items.iter().enumerate() {
                    if let Some(line) = line.filter(|_| i == 0) {
                        let mut node = Node::new(Role::Field, name);
                        edit(&mut node, line);
                        node.area = row(layout, i);
                        node.state.disabled = !free;
                        node.allows = (Allows::FOCUS
                            | Allows::SET_VALUE
                            | Allows::RANGE.when(self.focused && !self.composing))
                        .when(free);
                        frame.setting_places(&mut node, layout);
                        d.add(Some(page), Key::Editor(stage), node);
                        continue;
                    }
                    let role = match (&item.spoken.value, item.spoken.checked) {
                        (_, Some(_)) => Role::Switch,
                        (Some(_), _) => Role::Setting,
                        _ => Role::Button,
                    };
                    let mut node = Node::new(role, item.name());
                    if role == Role::Setting {
                        node.value.clone_from(&item.spoken.value);
                    }
                    node.state.checked = item.spoken.checked;
                    node.state.disabled = !free;
                    node.area = row(layout, i);
                    node.allows = (Allows::PRESS | Allows::FOCUS).when(free);
                    let setting = d.add(Some(page), Key::Row(stage, item.id), node);
                    let Some(arrows) = &item.arrows else { continue };
                    let names = if arrows.ordered {
                        ["less", "more"]
                    } else {
                        ["previous", "next"]
                    };
                    let places = layout.arrows(i);
                    for (which, name) in names.into_iter().enumerate() {
                        let more = which == 1;
                        let on = free && arrows.leads(more);
                        let mut node = Node::new(Role::Button, &format!("{}, {name}", item.name()));
                        node.area = places.and_then(|pair| area(pair[which].target));
                        node.state.disabled = !on;
                        node.allows = Allows::PRESS.when(on);
                        d.add(Some(setting), Key::Arrow(stage, item.id, more), node);
                    }
                }
            }
            Shown::Offers {
                name,
                offers,
                scrolls,
                sheet,
            } => {
                // On the text as a panel, the labels are in its lines under the heading.
                let cells = |row: usize, col: usize, height: usize, width: usize| match sheet {
                    None => frame.cells(row, col, height, width),
                    Some(panel) => {
                        let line = panel.title.get(1 + row)?;
                        area(Rect {
                            x: line.x + col as u32 * frame.cell.width,
                            y: line.y,
                            width: width as u32 * frame.cell.width,
                            height: height as u32 * frame.cell.height,
                        })
                    }
                };
                let mut node = Node::new(Role::Page, name);
                node.area = match sheet {
                    Some(panel) => area(panel.panel),
                    None => frame.grid(),
                };
                node.text = self.surfaces.access.text(Key::Page);
                node.state.disabled = !free;
                node.allows = Allows::SCROLL.when(free && scrolls);
                let page = d.add(Some(window), Key::Page, node);
                for offer in offers {
                    let role = if offer.chosen.is_some() {
                        Role::Choice
                    } else {
                        Role::Button
                    };
                    let mut node = Node::new(role, offer.name);
                    node.state.selected = offer.chosen;
                    node.state.disabled = !free;
                    node.area = offer
                        .cells
                        .and_then(|(row, col, height, width)| cells(row, col, height, width));
                    let act = match offer.choice {
                        Choice::Layout(_) => Allows::SELECT,
                        _ => Allows::PRESS,
                    };
                    node.allows = act.when(free);
                    d.add(Some(page), Key::Offer(offer.choice), node);
                }
            }
        }
    }
}

/// Row `i` of a panel, while it is in sight.
fn row(layout: &menu::Layout, i: usize) -> Option<Area> {
    area(*layout.rows.get(i.checked_sub(layout.first_item)?)?)
}

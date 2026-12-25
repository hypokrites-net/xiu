//! The host's Menu and Keyboard page. The same grid supplies glyphs and pointer targets
//! on every surface. Only the foreground page retains scanner records.

use std::collections::VecDeque;

use winit::event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use xiu_core::frame::FrameOutcome;
use xiu_core::grid::{CellSize, Margins};
use xiu_core::shell::{LineKind, View, ViewRow};
use xiu_core::text::{str_width, wrap};
use xiu_term::keyboard::ScanEvent;
use xiu_term::layout::{Layout, LayoutMods, ROWS};
mod preferences;
pub(crate) mod spoken;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Closed,
    Menu,
    Preferences,
    Keyboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Choice {
    Keyboard,
    Preferences,
    Item(usize),
    Layout(Layout),
}

struct Target {
    choice: Choice,
    row: usize,
    start: usize,
    end: usize,
}

#[derive(Default)]
pub struct KeyboardPage {
    page: Page,
    panel: Option<Box<preferences::Panel>>,
    pub preedit: String,
    sessions_focused: bool,
    clicked: Option<usize>,
    events: VecDeque<String>,
    mods: LayoutMods,
    held: Vec<String>,
    targets: Vec<Target>,
    prepared: Vec<Target>,
    mouse: Option<(f64, f64)>,
    pressed: Option<Choice>,
    touch: Option<(u64, Option<Choice>, f64)>,
    scroll: usize,
    max_scroll: usize,
    height: usize,
}

impl KeyboardPage {
    pub fn active(&self) -> bool {
        self.page != Page::Closed
    }

    pub fn scanning(&self) -> bool {
        self.page == Page::Keyboard
    }

    fn show(&mut self, page: Page) {
        *self = Self {
            sessions_focused: page != Page::Closed && self.sessions_focused,
            page,
            ..Self::default()
        };
    }

    pub fn open_keyboard(&mut self) {
        self.show(Page::Keyboard);
    }

    pub fn toggle_menu(&mut self) {
        self.show(if self.active() {
            Page::Closed
        } else {
            Page::Menu
        });
    }

    pub fn dismiss(&mut self) {
        self.show(Page::Closed);
    }

    pub fn key(&mut self, code: &str, pressed: bool, layout: Layout) -> Option<Layout> {
        if !pressed {
            return None;
        }
        match (self.page, code) {
            (Page::Menu, "Home" | "PageUp" | "KeyK") => self.sessions_focused = false,
            (Page::Menu, "End" | "PageDown" | "KeyS") => self.sessions_focused = true,
            (Page::Menu, "ArrowDown" | "ArrowUp" | "ArrowLeft" | "ArrowRight" | "Tab") => {
                self.sessions_focused = !self.sessions_focused;
            }
            (Page::Menu, "Enter" | "NumpadEnter" | "Space") if self.sessions_focused => {
                self.preferences();
            }
            (Page::Menu, "Enter" | "NumpadEnter" | "Space") => self.open_keyboard(),
            (Page::Menu, "Escape") => self.show(Page::Closed),
            (Page::Keyboard, "Escape") if self.panel.is_some() => self.preferences(),
            (Page::Keyboard, "Escape") => self.show(Page::Menu),
            (Page::Keyboard, "Home") => return Layout::ALL.first().copied(),
            (Page::Keyboard, "End") => return Layout::ALL.last().copied(),
            (
                Page::Keyboard,
                "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Tab" | "BackTab",
            ) => {
                let n = Layout::ALL.len();
                let current = Layout::ALL.iter().position(|l| *l == layout)?;
                let step = if matches!(code, "ArrowLeft" | "ArrowUp" | "BackTab") {
                    n - 1
                } else {
                    1
                };
                return Some(Layout::ALL[(current + step) % n]);
            }
            (Page::Keyboard, "PageUp") => {
                self.scroll = self.scroll.saturating_sub(self.height.max(1))
            }
            (Page::Keyboard, "PageDown") => {
                self.scroll = (self.scroll + self.height).min(self.max_scroll)
            }
            _ => {}
        }
        None
    }

    pub fn observe(&mut self, event: &ScanEvent, mods: LayoutMods) {
        if !self.scanning() {
            return;
        }
        self.mods = mods;
        self.held.retain(|code| code != &event.physical);
        if event.pressed {
            self.held.push(event.physical.clone());
        }
        self.events.push_front(event.to_string());
        self.events.truncate(16);
    }

    fn activate(&mut self, choice: Choice) -> Option<Layout> {
        match choice {
            Choice::Keyboard => {
                self.sessions_focused = false;
                self.open_keyboard();
            }
            Choice::Preferences => {
                self.sessions_focused |= self.page == Page::Menu;
                self.preferences();
            }
            Choice::Item(index) => self.clicked = Some(index),
            Choice::Layout(layout) => return Some(layout),
        }
        None
    }

    fn target(&self, at: (f64, f64), cell: CellSize, margins: Margins) -> Option<Choice> {
        if self.page == Page::Preferences {
            let layout = self.panel.as_ref()?.presented.as_ref()?;
            return xiu_core::menu::hit(layout, at).map(Choice::Item);
        }
        let x = at.0 - f64::from(margins.left);
        let y = at.1 - f64::from(margins.top);
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let col = x as usize / cell.width.max(1) as usize;
        let row = y as usize / cell.height.max(1) as usize;
        self.targets
            .iter()
            .find(|target| target.row == row && (target.start..target.end).contains(&col))
            .map(|target| target.choice)
    }

    /// A choice activates only on a press and release on the same visible label.
    pub fn pointer(
        &mut self,
        event: &WindowEvent,
        cell: CellSize,
        margins: Margins,
    ) -> Option<Layout> {
        if !self.active() {
            return None;
        }
        let choice = match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = Some((position.x, position.y));
                None
            }
            WindowEvent::CursorLeft { .. } => {
                self.mouse = None;
                self.pressed = None;
                None
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let here = self.mouse.and_then(|p| self.target(p, cell, margins));
                match state {
                    ElementState::Pressed => {
                        self.pressed = here;
                        None
                    }
                    ElementState::Released => self.pressed.take().filter(|c| Some(*c) == here),
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => f64::from(*y) * 3.0,
                    MouseScrollDelta::PixelDelta(p) => p.y / f64::from(cell.height.max(1)),
                };
                self.scroll_by(-lines.round() as isize);
                None
            }
            WindowEvent::Touch(t) => {
                let here = self.target((t.location.x, t.location.y), cell, margins);
                match t.phase {
                    TouchPhase::Started if self.touch.is_none() => {
                        self.touch = Some((t.id, here, t.location.y));
                        None
                    }
                    TouchPhase::Moved if self.touch.is_some_and(|(id, _, _)| id == t.id) => {
                        let (_, _, last_y) = self.touch?;
                        let rows =
                            ((last_y - t.location.y) / f64::from(cell.height.max(1))) as isize;
                        if rows != 0 {
                            self.scroll_by(rows);
                            self.touch = Some((t.id, None, t.location.y));
                        }
                        None
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled
                        if self.touch.is_some_and(|(id, _, _)| id == t.id) =>
                    {
                        let (_, began, _) = self.touch.take()?;
                        began.filter(|c| t.phase == TouchPhase::Ended && Some(*c) == here)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        choice.and_then(|c| self.activate(c))
    }

    fn scroll_by(&mut self, rows: isize) {
        if self.page == Page::Preferences
            && let Some(panel) = &mut self.panel
        {
            let menu = &mut panel.state.menu;
            menu.focus = menu
                .focus
                .saturating_add_signed(rows)
                .min(menu.items.len() - 1);
            self.pressed = None;
            return;
        }
        self.scroll = self.scroll.saturating_add_signed(rows).min(self.max_scroll);
    }

    pub fn view(
        &mut self,
        grid: (usize, usize),
        layout: Layout,
        notice: Option<&str>,
    ) -> Option<View> {
        if !self.active() {
            return None;
        }
        let cols = grid.0.max(1);
        self.height = grid.1.max(1);
        self.prepared.clear();
        let mut rows = Vec::new();
        if self.page == Page::Preferences {
            // The xiu-draw chrome pass paints the menu after this page.
            if let Some(notice) = notice {
                line(&mut rows, cols, notice, LineKind::Output);
            }
        } else if self.page == Page::Menu {
            line(&mut rows, cols, "Menu", LineKind::Banner);
            let label = |name: &str, focused| {
                if focused {
                    format!("[{name}]")
                } else {
                    name.to_owned()
                }
            };
            self.choices(
                &mut rows,
                cols,
                [
                    (Choice::Keyboard, label("Keyboard", !self.sessions_focused)),
                    (
                        Choice::Preferences,
                        label("Sessions & Preferences", self.sessions_focused),
                    ),
                ],
            );
        } else {
            line(&mut rows, cols, "Keyboard", LineKind::Banner);
            if self.panel.is_some() {
                self.choices(
                    &mut rows,
                    cols,
                    [(
                        Choice::Preferences,
                        "[Back to Sessions & Preferences]".into(),
                    )],
                );
            }
            let options = Layout::ALL.into_iter().map(|l| {
                let name = l.label();
                let label = if l == layout {
                    format!("[{name}]")
                } else {
                    name.to_owned()
                };
                (Choice::Layout(l), label)
            });
            self.choices(&mut rows, cols, options);
            if let Some(notice) = notice {
                line(&mut rows, cols, notice, LineKind::Output);
            }
            line(
                &mut rows,
                cols,
                "← → change layout    Esc back",
                LineKind::Output,
            );
            let heading = if layout == Layout::System {
                "Physical positions · System"
            } else {
                layout.label()
            };
            line(&mut rows, cols, heading, LineKind::Banner);
            for (index, codes) in ROWS.iter().enumerate() {
                let mut keys = " ".repeat([0, 2, 3, 4, 12].get(index).copied().unwrap_or(0));
                for &code in *codes {
                    let label = keycap(layout, code, self.mods);
                    if self.held.iter().any(|k| k == code) {
                        keys.push_str(&format!("⟨{label}⟩"));
                    } else {
                        keys.push_str(&format!("[{label}]"));
                    }
                }
                line(&mut rows, cols, &keys, LineKind::Output);
            }
            line(&mut rows, cols, "Key scanner", LineKind::Banner);
            if self.events.is_empty() {
                line(
                    &mut rows,
                    cols,
                    "Press a key. Bytes show PTY encoding.",
                    LineKind::Output,
                );
            }
            for event in &self.events {
                line(&mut rows, cols, event, LineKind::Output);
            }
        }
        self.max_scroll = rows.len().saturating_sub(self.height);
        self.scroll = self.scroll.min(self.max_scroll);
        // Freeze the visible row numbers with this layout. A scroll, DPI
        // change or profile edit may still be waiting for a successful draw.
        self.prepared.retain_mut(|t| {
            let Some(row) = t.row.checked_sub(self.scroll) else {
                return false;
            };
            t.row = row;
            row < self.height
        });
        let rows = rows
            .into_iter()
            .skip(self.scroll)
            .take(self.height)
            .collect();
        Some(View {
            rows,
            cursor: None,
            underlines: Vec::new(),
        })
    }

    pub fn frame_done(&mut self, outcome: FrameOutcome) {
        if outcome == FrameOutcome::Presented {
            std::mem::swap(&mut self.targets, &mut self.prepared);
        }
    }

    fn choices(
        &mut self,
        rows: &mut Vec<ViewRow>,
        cols: usize,
        choices: impl IntoIterator<Item = (Choice, String)>,
    ) {
        let mut row = String::new();
        for (choice, label) in choices {
            let width = str_width(&label);
            if !row.is_empty() && str_width(&row) + 2 + width > cols {
                line(rows, cols, &row, LineKind::Input);
                row.clear();
            }
            if width > cols {
                for part in wrap(&label, cols).rows {
                    self.prepared.push(Target {
                        choice,
                        row: rows.len(),
                        start: 0,
                        end: str_width(&part),
                    });
                    line(rows, cols, &part, LineKind::Input);
                }
                continue;
            }
            if !row.is_empty() {
                row.push_str("  ");
            }
            let start = str_width(&row);
            self.prepared.push(Target {
                choice,
                row: rows.len(),
                start,
                end: start + width,
            });
            row.push_str(&label);
        }
        if !row.is_empty() {
            line(rows, cols, &row, LineKind::Input);
        }
    }
}

fn line(rows: &mut Vec<ViewRow>, cols: usize, label: &str, kind: LineKind) {
    rows.extend(
        wrap(label, cols)
            .rows
            .into_iter()
            .map(|text| ViewRow { text, kind }),
    );
}

fn keycap(layout: Layout, code: &str, mods: LayoutMods) -> String {
    if code == "Space" {
        return "  Space  ".into();
    }
    if layout == Layout::System {
        return code
            .strip_prefix("Key")
            .or_else(|| code.strip_prefix("Digit"))
            .unwrap_or(match code {
                "Backquote" => "`",
                "Minus" => "−",
                "Equal" => "=",
                "BracketLeft" => "[",
                "BracketRight" => "]",
                "Backslash" => "\\",
                "IntlBackslash" => "ISO",
                "Semicolon" => ";",
                "Quote" => "'",
                "Comma" => ",",
                "Period" => ".",
                "Slash" => "/",
                _ => code,
            })
            .into();
    }
    layout
        .legend(code, mods)
        .map_or_else(|| "·".into(), |c| c.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::dpi::PhysicalPosition;
    use winit::event::DeviceId;

    fn rows(page: &mut KeyboardPage, layout: Layout) -> Vec<String> {
        page.view((160, 40), layout, None)
            .unwrap()
            .rows
            .into_iter()
            .map(|r| r.text)
            .collect()
    }

    #[test]
    fn menu_and_layout_picker_keyboard_order() {
        let mut page = KeyboardPage::default();
        page.toggle_menu();
        for (code, sessions) in [
            ("End", true),
            ("ArrowRight", false),
            ("KeyS", true),
            ("Home", false),
            ("PageDown", true),
            ("KeyK", false),
        ] {
            page.key(code, true, Layout::System);
            assert_eq!(page.sessions_focused, sessions);
        }
        page.key("Space", true, Layout::System);
        let last = Layout::ALL.len() - 1;
        let mut selected = Layout::ALL[0];
        for (code, index) in [
            ("BackTab", last),
            ("Tab", 0),
            ("ArrowUp", last),
            ("ArrowDown", 0),
            ("End", last),
            ("Home", 0),
        ] {
            selected = page.key(code, true, selected).unwrap();
            assert_eq!(selected, Layout::ALL[index]);
        }
    }

    #[test]
    fn open_pick_scan_and_return_to_the_prompt() {
        let mut page = KeyboardPage::default();
        let us = Layout::parse("us").unwrap();
        assert!(page.view((80, 24), us, None).is_none());
        page.toggle_menu();
        assert_eq!(
            rows(&mut page, us),
            ["Menu", "[Keyboard]  Sessions & Preferences"]
        );
        page.key("Enter", false, us);
        assert!(!page.scanning());
        page.key("Enter", true, us);
        assert!(page.scanning());
        let layout = page.key("ArrowRight", true, Layout::System).unwrap();
        assert_eq!(layout, us);
        for l in Layout::ALL {
            assert!(
                rows(&mut page, us)
                    .iter()
                    .any(|row| row.contains(l.label()))
            );
        }
        let event = ScanEvent {
            pressed: true,
            physical: "KeyA".into(),
            scancode: Some(30),
            result: "A".into(),
            bytes: vec![b'A'],
            modifiers: "Shift".into(),
            binding: Some("self-insert".into()),
            ..ScanEvent::default()
        };
        let mods = LayoutMods {
            shift: true,
            ..LayoutMods::default()
        };
        page.observe(&event, mods);
        let content = rows(&mut page, us);
        assert!(content.iter().any(|r| r == &event.to_string()));
        assert!(content.iter().any(|r| r.contains("⟨A⟩")));
        let up = ScanEvent {
            pressed: false,
            physical: "KeyA".into(),
            ..ScanEvent::default()
        };
        page.observe(&up, mods);
        let content = rows(&mut page, us);
        assert!(content.iter().any(|r| r == &up.to_string()));
        assert!(!content.iter().any(|r| r.contains("⟨A⟩")));
        page.key("Escape", true, us);
        page.key("Escape", true, us);
        assert!(!page.active());
        assert!(page.events.is_empty());
    }

    #[test]
    fn the_painted_layout_names_are_the_click_targets_at_any_width() {
        let us = Layout::parse("us").unwrap();
        let cell = CellSize {
            width: 9,
            height: 21,
        };
        let margins = Margins {
            left: 7,
            top: 35,
            right: 7,
            bottom: 7,
        };
        let moved = |col, row| WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(
                f64::from(margins.left + cell.width * col + 1),
                f64::from(margins.top + cell.height * row + 1),
            ),
        };
        let button = |state| WindowEvent::MouseInput {
            state,
            button: MouseButton::Left,
            device_id: DeviceId::dummy(),
        };
        let mut page = KeyboardPage::default();
        page.toggle_menu();
        page.view((40, 18), us, None);
        page.frame_done(FrameOutcome::Presented);
        page.pointer(&moved(2, 1), cell, margins);
        page.pointer(&button(ElementState::Pressed), cell, margins);
        page.pointer(&button(ElementState::Released), cell, margins);
        assert!(page.scanning());
        for cols in [4, 40, 160] {
            let rendered = page.view((cols, 40), us, Some("Session layout")).unwrap();
            page.frame_done(FrameOutcome::Presented);
            let t = page
                .targets
                .iter()
                .find(|t| t.choice == Choice::Layout(us))
                .unwrap();
            assert!(rendered.rows[t.row].text.contains("US"));
            let at = moved(t.start as u32, t.row as u32);
            page.pointer(&at, cell, margins);
            page.pointer(&button(ElementState::Pressed), cell, margins);
            page.pointer(&moved(0, 0), cell, margins);
            assert_eq!(
                page.pointer(&button(ElementState::Released), cell, margins),
                None
            );
            page.pointer(&at, cell, margins);
            page.pointer(&button(ElementState::Pressed), cell, margins);
            assert_eq!(
                page.pointer(&button(ElementState::Released), cell, margins),
                Some(us)
            );
        }
    }

    #[test]
    fn rewrapped_key_labels_are_inert_until_presented() {
        let mut page = KeyboardPage::default();
        page.toggle_menu();
        let at = (14., 1.);
        let cell = CellSize {
            width: 1,
            height: 1,
        };
        let hit = |page: &KeyboardPage| page.target(at, cell, Margins::even(0));
        page.view((60, 10), Layout::System, None);
        assert!(hit(&page).is_none());
        page.frame_done(FrameOutcome::Presented);
        assert!(matches!(hit(&page), Some(Choice::Preferences)));
        page.view((12, 10), Layout::System, None);
        page.frame_done(FrameOutcome::Missed(xiu_core::frame::Retry::Now));
        assert!(matches!(hit(&page), Some(Choice::Preferences)));
        page.view((12, 10), Layout::System, None);
        page.frame_done(FrameOutcome::Presented);
        assert!(hit(&page).is_none());
    }
}

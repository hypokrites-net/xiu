//! What a screen reader asks for goes the way of the key or the click that does the same. The
//! tree says what could be asked in the last frame; whether it still can is looked up again here.
use super::super::*;
use super::Key;
use super::build::Keys;
mod ranges;
use super::tree::{Action, Id};
use crate::tab::scroll::Motion;
use address::Bar;
use winit::event::{ElementState, MouseButton};
use xiu_core::menu::MenuKey;
use xiu_core::shell::Key as EditorKey;

/// What is left to do with the event loop.
#[derive(Debug, PartialEq)]
pub(in crate::window) enum Step {
    /// The node has gone, or it does not do this now.
    Nothing,
    Done,
    Control(controls::Action),
    Widget(MenuOutcome),
    /// Ask the system to bring the window to the front.
    Raise,
}

fn done(did: bool) -> Step {
    if did { Step::Done } else { Step::Nothing }
}

fn stroke(name: &str, mods: ModifiersState) -> Stroke {
    Stroke {
        code: name.into(),
        logical: name.into(),
        scan: None,
        text: None,
        unshifted: None,
        pressed: true,
        repeat: false,
        mods,
        altgr: false,
        caps: false,
        numlock: None,
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(in crate::window) fn access_step(&mut self, now: u64, id: Id, action: Action) -> Step {
        let Some(key) = self.surfaces.access.asked(id, &action) else {
            return Step::Nothing;
        };
        let keys = self.access_keys(now);
        // The conditions of a click on the bars.
        let bars = !self.keyboard.page.active() && self.surfaces.owner().is_none();
        let page = self.keyboard.page.active() && self.surfaces.owner().is_none();
        if let Action::TextRange(request) = action {
            return done(self.apply_range(key, keys, request));
        }
        match (key, &action) {
            #[cfg(feature = "page")]
            (Key::Html(generation, node), _) => done(self.html_action(generation, node, &action)),
            (Key::Window, Action::Focus) if !self.focused => Step::Raise,
            (Key::Control(symbol), Action::Press) if self.control_acts(symbol) => {
                Step::Control(symbol.action())
            }
            (Key::Control(symbol), Action::Focus)
                if self.focused
                    && !keys.exclusive
                    && !self.keyboard.page.active()
                    && self.surfaces.owner().is_none() =>
            {
                self.pointer.focus.go(symbol);
                Step::Done
            }
            (Key::Tab(CONSOLE), Action::Press) if bars => {
                self.click_bar(MouseButton::Left, Bar::Select(CONSOLE))
            }
            (Key::Tab(tab), Action::Select) if bars && self.has_tab(tab) => {
                self.click_bar(MouseButton::Left, Bar::Select(tab))
            }
            (Key::CloseTab(tab), Action::Press) if bars && self.has_tab(tab) => {
                self.click_bar(MouseButton::Middle, Bar::Close(tab))
            }
            (Key::NewTab, Action::Press) if bars => self.click_bar(MouseButton::Left, Bar::NewTab),
            (Key::Suggestion(at), Action::Press) if bars && self.surfaces.address.is_some() => {
                self.click_bar(MouseButton::Left, Bar::Suggestion(at))
            }
            (Key::Document(tab), Action::Scroll(motion))
                if bars && self.shown() && tab == self.surfaces.active_id() =>
            {
                self.scroll_document(*motion)
            }
            (Key::Document(_) | Key::Input | Key::Find(_) | Key::Address, Action::Focus)
                if self.focused && self.key_owner(keys, false) == key =>
            {
                self.pointer.focus = controls::Focus::default();
                Step::Done
            }
            (Key::Input | Key::Find(_) | Key::Address, Action::SetValue(text)) => {
                self.set_field(now, key, keys, text)
            }
            (Key::Item(_, id), Action::Press | Action::Focus)
                if self.surfaces.item_key(id) == key =>
            {
                self.menu_item(id, action == Action::Press)
            }
            (Key::Panel(_), Action::Scroll(motion)) if self.surfaces.panel_key() == key => {
                self.scroll_help(*motion)
            }
            (Key::Row(stage, id), Action::Press | Action::Focus)
                if page && self.keyboard.page.stage() == Some(stage) =>
            {
                let Some(shell) = &mut self.shell else {
                    return Step::Nothing;
                };
                done(if action == Action::Press {
                    self.keyboard.page.press_row(shell, id)
                } else {
                    self.keyboard.page.go_to_row(id)
                })
            }
            (Key::Arrow(stage, id, more), Action::Press)
                if page && self.keyboard.page.stage() == Some(stage) =>
            {
                let Some(shell) = &mut self.shell else {
                    return Step::Nothing;
                };
                done(self.keyboard.page.press_arrow(shell, id, more))
            }
            (Key::Editor(stage), Action::Focus | Action::SetValue(_))
                if page && self.keyboard.page.stage() == Some(stage) && !self.composing =>
            {
                let Some(shell) = &self.shell else {
                    return Step::Nothing;
                };
                done(match &action {
                    Action::SetValue(text) => {
                        !text.chars().any(char::is_control)
                            && self.keyboard.page.replace_line(shell, text)
                    }
                    _ => self.keyboard.page.go_to_editor(),
                })
            }
            (Key::Offer(choice), Action::Press | Action::Select) if page => {
                let offered = matches!(
                    self.keyboard.page.shown(keys.layout),
                    Some(crate::keyboard_page::spoken::Shown::Offers { offers, .. })
                        if offers.iter().any(|o| o.choice == choice)
                );
                if offered {
                    self.keyboard.choose(now, choice);
                }
                done(offered)
            }
            (Key::Page, Action::Scroll(motion)) if page => {
                let rows = rows(*motion, self.keyboard.page.page_rows());
                self.keyboard.page.roll(rows.saturating_neg());
                Step::Done
            }
            _ => Step::Nothing,
        }
    }

    fn has_tab(&self, id: u64) -> bool {
        self.surfaces.tabs.order.iter().any(|s| s.id == id)
    }

    fn click_bar(&mut self, button: MouseButton, bar: Bar) -> Step {
        for state in [ElementState::Pressed, ElementState::Released] {
            self.bar_button(state, button, Some(bar), &tabs::Launchers::native());
        }
        Step::Done
    }

    fn scroll_document(&mut self, motion: Motion) -> Step {
        if self.surfaces.front == Front::Tab {
            // In the alternate screen the program has these keys, not the window.
            let Some(tab) = self
                .surfaces
                .tabs
                .as_mut()
                .filter(|t| !t.state.with(|s| s.term.alt_screen()))
            else {
                return Step::Nothing;
            };
            tab.scroll(motion);
            return Step::Done;
        }
        let Some(shell) = &mut self.shell else {
            return Step::Nothing;
        };
        let rows = rows(motion, shell.grid().1.saturating_sub(1));
        shell.scroll_by(rows);
        Step::Done
    }

    /// Selects everything in the field that has the keys and types over it. A line only: a
    /// control character would be an Enter or a key, and those are the user's.
    fn set_field(&mut self, now: u64, key: Key, keys: Keys, text: &str) -> Step {
        if !self.focused
            || self.composing
            || text.chars().any(char::is_control)
            || self.key_owner(keys, false) != key
        {
            return Step::Nothing;
        }
        let all = Stroke {
            code: "KeyA".into(),
            ..stroke("a", ModifiersState::CONTROL)
        };
        let delete = stroke("Delete", ModifiersState::empty());
        let typed = Ime::Commit(text.into());
        match key {
            Key::Input => {
                let Some(shell) = &mut self.shell else {
                    return Step::Nothing;
                };
                shell.edit_key("a", true, false);
                let edit = if text.is_empty() {
                    EditorKey::Delete
                } else {
                    EditorKey::Text(text.into())
                };
                commands::key(&mut self.keyboard, shell, edit, now);
            }
            Key::Find(_) => {
                self.find_key(&all);
                self.find_key(&delete);
                if !text.is_empty() {
                    self.find_ime(&typed);
                }
            }
            _ => {
                let host = tabs::Launchers::native();
                self.address_key(&all, &host);
                self.address_key(&delete, &host);
                if !text.is_empty() {
                    self.address_ime(&typed);
                }
            }
        }
        Step::Done
    }

    /// The key of the item has the number of its panel: another panel has no such item.
    fn menu_item(&mut self, id: &'static str, press: bool) -> Step {
        let Some(menu) = self.surfaces.widget_mut() else {
            return Step::Nothing;
        };
        let Some(row) = menu.items.iter().position(|i| i.id == id) else {
            return Step::Nothing;
        };
        if menu.items[row].enabled.is_err() {
            return Step::Nothing;
        }
        if press {
            self.cancel_pointer();
            let menu = self.surfaces.widget_mut().unwrap();
            return Step::Widget(menu::activate(menu, row));
        }
        menu.focus = row;
        Step::Done
    }

    fn scroll_help(&mut self, motion: Motion) -> Step {
        let key = match motion {
            Motion::Lines(n) if n > 0 => MenuKey::Up,
            Motion::Lines(_) => MenuKey::Down,
            Motion::PageUp => MenuKey::PageUp,
            Motion::PageDown => MenuKey::PageDown,
            Motion::Top => MenuKey::Home,
            Motion::Bottom => MenuKey::End,
        };
        let times = match motion {
            Motion::Lines(n) => n.unsigned_abs().min(1000),
            _ => 1,
        };
        let layout = self.widget_pointer.layout.as_ref();
        let Some(menu) = self.surfaces.widget_mut().filter(|m| m.scrolls()) else {
            return Step::Nothing;
        };
        for _ in 0..times {
            menu::key_in(menu, key, layout);
        }
        Step::Done
    }
}

/// Rows up, for a view that shows `page` and one more.
fn rows(motion: Motion, page: usize) -> isize {
    let page = page.max(1) as isize;
    match motion {
        Motion::Lines(n) => n,
        Motion::PageUp => page,
        Motion::PageDown => -page,
        Motion::Top => isize::MAX,
        Motion::Bottom => -isize::MAX,
    }
}

impl Xiu {
    /// A reader came or left, or asks for something.
    pub(in crate::window) fn access_event(&mut self, event_loop: &ActiveEventLoop) {
        for (id, action) in self.surfaces.access.wake() {
            let now = self.started.elapsed().as_millis() as u64;
            match self.access_step(now, id, action) {
                Step::Nothing | Step::Done => {}
                Step::Control(action) => {
                    let outcome = Outcome {
                        action: Some(action),
                        ..Outcome::default()
                    };
                    self.act(event_loop, outcome);
                }
                Step::Widget(outcome) => self.dispatch_widget(event_loop, now, outcome),
                Step::Raise => {
                    if let Some(window) = &self.window {
                        // Out of the taskbar first, or it could not come to the front.
                        window.set_minimized(false);
                        window.focus_window();
                    }
                }
            }
            if self.window.is_none() {
                return;
            }
        }
        self.after(event_loop, Effect::Redraw);
    }
}

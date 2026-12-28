//! The URL or profile prompt is a window editor. A paste or IME commit inserts text,
//! only a distinct Enter press submits it.
use super::*;
use winit::event::{ElementState, MouseButton, TouchPhase};
use xiu_core::line::LineEditor;
use xiu_core::shell::MAX_PASTE_CHARS;

const REFUSED: &str = "URL refused. Enter one address without control characters.";
const BAD_NAME: &str = "Name refused. Enter one line without control characters.";

#[derive(Default)]
pub(super) struct Address {
    pub(super) edit: LineEditor,
    pub(super) preedit: String,
    caret: usize,
    invalid: bool,
    default_profile: String,
    /// The profiles that the line can be completed to.
    profiles: Vec<String>,
    /// What was typed by hand. The suggestions go by it, not by the one that is chosen among them.
    typed: String,
    /// The tab that gets what is typed as its name. Without one it opens a new tab.
    names: Option<u64>,
}

impl Address {
    /// The profiles whose name has what was typed in it. All of them for an empty line and for a whole name.
    pub(super) fn suggestions(&self) -> Vec<&str> {
        let offered = self.offered().into_iter();
        offered.map(|at| self.profiles[at].as_str()).collect()
    }

    /// The same by their numbers among all profiles, which stay while the line is open.
    pub(super) fn offered(&self) -> Vec<usize> {
        if self.names.is_some() || self.invalid {
            return Vec::new();
        }
        let typed = self.typed.to_lowercase();
        let all = self.profiles.contains(&self.typed);
        let names = self.profiles.iter().enumerate();
        names
            .filter(|(_, name)| all || name.to_lowercase().contains(&typed))
            .map(|(at, _)| at)
            .collect()
    }

    /// The suggestion that stands in the line.
    pub(super) fn chosen(&self) -> Option<usize> {
        let names = self.suggestions();
        names.iter().position(|name| *name == self.edit.text())
    }

    /// The next suggestion, or the one before. From a line that is none of them: the profile that Enter would open,
    /// if it is among them. What none of them fits gives way to all of them.
    fn step(&mut self, back: bool) {
        self.invalid = false;
        if self.suggestions().is_empty() {
            self.typed.clear();
        }
        let names = self.suggestions();
        let Some(last) = names.len().checked_sub(1) else {
            return;
        };
        let next = match self.chosen() {
            Some(0) if back => last,
            Some(at) if back => at - 1,
            Some(at) => (at + 1) % names.len(),
            None => names
                .iter()
                .position(|name| *name == self.default_profile)
                .unwrap_or(if back { last } else { 0 }),
        };
        let name = names[next].to_owned();
        self.edit.set(&name);
    }

    /// The line was changed by hand.
    fn edited(&mut self) {
        self.typed = self.edit.text().into();
    }

    pub(super) fn name(&self) -> &'static str {
        match self.names {
            Some(_) => "Name of the tab",
            None => "URL or profile",
        }
    }

    fn refused(&self) -> &'static str {
        if self.names.is_some() {
            BAD_NAME
        } else {
            REFUSED
        }
    }

    fn insert(&mut self, text: &str) {
        self.invalid = text.chars().any(char::is_control)
            || text.chars().count() > self.edit.room(MAX_PASTE_CHARS);
        if !self.invalid {
            self.edit.insert(text);
            self.edited();
        }
    }

    pub(super) fn clear_preedit(&mut self) {
        self.preedit.clear();
        self.caret = 0;
    }

    /// The address, unless the line shows a refusal in its place, and a hint in words.
    pub(super) fn spoken(&self) -> (Option<&LineEditor>, String) {
        if self.invalid {
            (None, self.refused().into())
        } else if self.edit.text().is_empty() && self.names.is_none() {
            (
                Some(&self.edit),
                format!("Enter opens {}", self.default_profile),
            )
        } else {
            (Some(&self.edit), String::new())
        }
    }

    #[cfg(test)]
    pub(super) fn prompt(&self, columns: usize) -> String {
        self.line(columns).0
    }

    /// The prompt as drawn, and where its caret is in it. Composed text stands at the caret of
    /// the address and has a caret of its own.
    pub(super) fn line(&self, columns: usize) -> (String, usize) {
        if self.invalid {
            return (self.refused().into(), 0);
        }
        let (left, right) = self.edit.display_parts();
        let (composed, rest) = self.preedit.split_at(self.caret);
        let right = format!("{rest}{right}");
        // Both labels of a width are as long as the reader's places take them to be.
        let label = match (columns, self.names) {
            (23.., None) => "URL or profile  ",
            (23.., Some(_)) => "Name of the tab ",
            (7.., None) => "URL ",
            (7.., Some(_)) => "Tab ",
            _ => "",
        };
        let before = format!("{left}{composed}");
        let room = columns.saturating_sub(label.len() + 1);
        let start = xiu_core::text::str_width(&before).saturating_sub(room);
        let visible: String = xiu_core::text::cells(&before)
            .skip_while(|(x, _, _)| *x < start)
            .map(|(_, g, _)| g)
            .collect();
        let line = if self.names.is_some() {
            format!("{label}{visible}|{right}   Enter keeps   Esc cancels")
        } else if before.is_empty() && right.is_empty() {
            format!(
                "{label}|   Enter opens {}   ↑↓ profiles   Esc cancels",
                self.default_profile
            )
        } else {
            format!("{label}{visible}|{right}   ↑↓ profiles   Enter opens   Esc cancels")
        };
        (line, label.len() + visible.len())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Bar {
    Select(u64),
    Close(u64),
    Menu(u64),
    NewTab,
    /// The line of an address.
    Address,
    /// A profile, by its number among all of them: what is typed meanwhile changes the list.
    Suggestion(usize),
    /// Beside that line: it goes, and nothing else comes of the click.
    Away,
}

impl Bar {
    /// In the row, by the tab there or the button for a new one.
    pub(super) fn hit(button: MouseButton, tab: Option<u64>, new: bool) -> Option<Self> {
        match (button, tab) {
            (MouseButton::Left, Some(id)) => Some(Self::Select(id)),
            (MouseButton::Middle, Some(id)) => Some(Self::Close(id)),
            (MouseButton::Right, Some(id)) => Some(Self::Menu(id)),
            (MouseButton::Left, None) if new => Some(Self::NewTab),
            _ => None,
        }
    }

    /// While an address is typed.
    fn beside(button: MouseButton, drawn: &WidgetPointer, (x, y): (f64, f64)) -> Self {
        match drawn.bars.suggestion_hit(x, y) {
            Some(at) if button == MouseButton::Left => {
                let profile = drawn.offered.get(at);
                profile.map_or(Self::Address, |&at| Self::Suggestion(at))
            }
            Some(_) => Self::Address,
            None if drawn.bars.address_hit(x, y) => Self::Address,
            None => Self::Away,
        }
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(super) fn ask_address(&mut self) {
        self.open_field(None);
    }

    /// The name that tab `id` has, to be typed over.
    pub(super) fn ask_name(&mut self, id: u64) {
        if self.surfaces.tabs.order.iter().any(|s| s.id == id) {
            self.open_field(Some(id));
        }
    }

    fn open_field(&mut self, names: Option<u64>) {
        if self.surfaces.owner().is_some() || self.keyboard.page.active() {
            return;
        }
        if self.key_state(self.started.elapsed().as_millis() as u64).1 {
            self.surfaces.message = Some("Keyboard in use".into());
            return;
        }
        self.cancel_composition();
        self.cancel_pointer();
        self.pointer.focus = controls::Focus::default();
        let mut edit = LineEditor::new();
        if let Some(slot) = names.and_then(|id| self.surfaces.tabs.by_id_mut(id)) {
            edit.set(slot.title());
            edit.key("a", true, false);
        }
        let profiles = self.shell.as_ref().unwrap().profiles();
        self.surfaces.address = Some(Address {
            edit,
            names,
            default_profile: profiles.default_name().into(),
            profiles: profiles.all().iter().map(|p| p.name.clone()).collect(),
            ..Default::default()
        });
        self.surfaces.message = None;
    }

    pub(super) fn address_key(&mut self, stroke: &Stroke, host: &tabs::Launchers<'_>) {
        let Some(address) = &mut self.surfaces.address else {
            return;
        };
        if !stroke.pressed {
            return;
        }
        let name = stroke.logical.as_str();
        let mods = stroke.mods;
        let before = address.edit.text().to_owned();
        if name == "Escape" {
            self.cancel_composition();
            self.surfaces.address = None;
        } else if !self.composing && name != "Process" {
            if name == "Enter" && !stroke.repeat && !address.invalid {
                self.submit_address(host);
            } else if ((mods == ModifiersState::CONTROL
                || mods == (ModifiersState::CONTROL | ModifiersState::SHIFT))
                && stroke.shortcut_letter("v", "KeyV"))
                || (mods == ModifiersState::SHIFT && name == "Insert")
            {
                if !stroke.repeat
                    && let Some(text) = self.clipboard.text()
                {
                    address.insert(&text);
                }
            } else if stroke.edit(&mut address.edit) {
                if matches!(name, "Backspace" | "Delete") {
                    address.invalid = false;
                }
                if address.edit.text() != before {
                    address.edited();
                }
            } else if stroke.altgr || (!mods.control_key() && !mods.alt_key() && !mods.super_key())
            {
                match name {
                    "ArrowUp" | "ArrowDown" if address.names.is_none() => {
                        address.step(name == "ArrowUp");
                    }
                    _ => {
                        if let Some(text) = &stroke.text {
                            address.insert(text);
                        }
                    }
                }
            }
        }
    }

    /// Opens what stands in the line, or gives the tab that name.
    fn submit_address(&mut self, host: &tabs::Launchers<'_>) {
        let Some(address) = self.surfaces.address.take() else {
            return;
        };
        let target = if address.edit.text().is_empty() && address.names.is_none() {
            address.default_profile
        } else {
            address.edit.text().to_owned()
        };
        if let Some(id) = address.names {
            self.name_tab(id, target, host);
        } else {
            self.open_text(&target, host);
        }
    }

    pub(super) fn address_ime(&mut self, event: &Ime) -> bool {
        let Some(address) = &mut self.surfaces.address else {
            return false;
        };
        address.clear_preedit();
        match event {
            Ime::Preedit(text, range) => {
                address.preedit.push_str(text);
                address.caret = preedit_caret(text, *range);
            }
            Ime::Commit(text) => address.insert(text),
            _ => {}
        }
        true
    }

    /// A key goes on from what the window said. What it says while an address is typed was not seen yet.
    pub(super) fn message_read(&mut self) {
        if self.surfaces.address.is_none() {
            self.surfaces.message = None;
        }
    }

    /// Whether the row is what a click would reach there. It is the window's, so also while the text is hidden.
    fn row_free(&self) -> bool {
        !self.keyboard.page.active() && self.surfaces.owner().is_none()
    }

    /// The pointer moves over the row, or away from it, or it presses: then no hint is in the way.
    pub(super) fn rest_on_row(&mut self, event: &WindowEvent, now: u64) {
        let on = match event {
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = (position.x, position.y);
                let bars = &self.widget_pointer.bars;
                let tab = bars.tab_hit(x, y).map(controls::Stop::Tab);
                // A block that has nothing to say in words is no place to rest on.
                let plugin = || {
                    let at = bars.plugin_hit(x, y)?;
                    self.surfaces.plugin_hint(at)?;
                    Some(controls::Stop::Plugin(at))
                };
                tab.or(bars.new_tab_hit(x, y).then_some(controls::Stop::NewTab))
                    .or_else(plugin)
                    .filter(|_| {
                        // Not on the way of a selection, or of a drag that is a program's.
                        self.row_free()
                            && !self.dragging()
                            && self.pointer.layout().zone(x, y) == controls::Zone::Content
                    })
            }
            WindowEvent::CursorLeft { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::Touch(_) => None,
            _ => return,
        };
        if self.widget_pointer.over_block(on, now) {
            self.redraw_scene();
        }
    }

    /// A finger does in the row what the left button does, and on the tab in front what the right one does.
    pub(super) fn bar_event(&mut self, event: &WindowEvent, host: &tabs::Launchers<'_>) -> bool {
        let (state, button, point) = match event {
            WindowEvent::CursorLeft { .. } => {
                self.bar_press = None;
                return false;
            }
            WindowEvent::MouseInput { state, button, .. } => {
                (*state, *button, self.widget_pointer.point)
            }
            WindowEvent::Touch(touch) => {
                let state = match touch.phase {
                    TouchPhase::Started => ElementState::Pressed,
                    TouchPhase::Ended => ElementState::Released,
                    TouchPhase::Moved => return self.bar_press.is_some(),
                    TouchPhase::Cancelled => return self.bar_press.take().is_some(),
                };
                let at = (touch.location.x, touch.location.y);
                (state, MouseButton::Left, Some(at))
            }
            _ => return false,
        };
        if !self.row_free() {
            self.bar_press = None;
            return false;
        }
        let typed = self.surfaces.address.is_some();
        let bars = &self.widget_pointer.bars;
        let zone = point.map(|(x, y)| self.pointer.layout().zone(x, y));
        let content = point.filter(|_| zone == Some(controls::Zone::Content));
        let hit = content.and_then(|(x, y)| {
            if typed {
                Some(Bar::beside(button, &self.widget_pointer, (x, y)))
            } else {
                Bar::hit(button, bars.tab_hit(x, y), bars.new_tab_hit(x, y))
            }
        });
        // A finger has no right button and does not rest: on the tab in front it opens the menu. While the text is
        // hidden no tab is seen in front, and it shows it.
        let hit = match (event, hit) {
            (WindowEvent::Touch(_), Some(Bar::Select(id)))
                if id == self.surfaces.active_id() && self.shown() =>
            {
                Some(Bar::Menu(id))
            }
            _ => hit,
        };
        // The line goes at the press, wherever that is. The symbols do what their keys do, and those leave it.
        let symbol = matches!(zone, Some(controls::Zone::Symbol(_)));
        let away = !symbol && matches!(hit, None | Some(Bar::Away));
        if typed && away && state == ElementState::Pressed {
            self.cancel_composition();
            self.surfaces.address = None;
            self.redraw_scene();
        }
        self.bar_button(state, button, hit, host)
    }

    pub(super) fn bar_button(
        &mut self,
        state: ElementState,
        button: MouseButton,
        hit: Option<Bar>,
        host: &tabs::Launchers<'_>,
    ) -> bool {
        if state == ElementState::Pressed {
            self.bar_press = hit.map(|h| (button, h));
            if hit.is_some() {
                self.cancel_pointer();
            }
            return hit.is_some();
        }
        let Some((pressed, action)) = self.bar_press else {
            return false;
        };
        if pressed != button {
            return false;
        }
        self.bar_press = None;
        if hit == Some(action) {
            self.use_bar(action, host);
        }
        true
    }

    /// What a click on the row does, and Enter where the keys stand. The keys go where a click
    /// leaves them.
    pub(super) fn use_bar(&mut self, action: Bar, host: &tabs::Launchers<'_>) {
        self.pointer.focus = controls::Focus::default();
        match action {
            // λ again puts the console away.
            Bar::Select(CONSOLE) if self.put_away() => {}
            Bar::Select(CONSOLE) => self.switch_to(CONSOLE),
            Bar::Select(id) => self.choose(id),
            // λ is no tab.
            Bar::Close(CONSOLE) => {}
            Bar::Close(id) => self.close_child(id),
            Bar::Menu(id) => self.open_tab_menu(id),
            // What is typed already stays.
            Bar::NewTab if self.surfaces.address.is_some() => {}
            Bar::NewTab => self.new_tab(true, host),
            Bar::Suggestion(at) => {
                self.cancel_composition();
                if let Some(address) = &mut self.surfaces.address
                    && let Some(name) = address.profiles.get(at).cloned()
                {
                    address.edit.set(&name);
                    self.submit_address(host);
                }
            }
            Bar::Address | Bar::Away => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::{empty_ui, stroke};

    #[cfg(feature = "page")]
    #[test]
    fn local_page_requires_a_choice_after_enter() {
        let folder = crate::page::tests::Folder::new();
        let path = folder.page("<p>Hello</p>");
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        x.ask_address();
        x.address_ime(&Ime::Commit(path.to_str().unwrap().into()));
        x.address_key(&stroke("Enter", "Enter"), &tabs::Launchers::native());
        let question = x.surfaces.widget().expect("ask before opening HTML");
        assert_eq!(question.items[question.focus].action, menu::Action::Cancel);
        assert!(x.html.source.is_none());
        assert!(x.html_answer(MenuOutcome::Activate(menu::Action::Cancel)));
        assert!(x.shown() && x.surfaces.widget().is_none());
    }

    #[test]
    fn address_keyboard_preserves_clusters_and_cancels_without_submit() {
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        x.ask_address();
        x.address_ime(&Ime::Commit("修 e\u{301}lan".into()));
        let ctrl = ModifiersState::CONTROL;
        let shift = ModifiersState::SHIFT;
        for (name, mods, expected) in [
            ("ArrowLeft", ctrl | shift, "修 |⟦e\u{301}lan⟧"),
            ("Delete", ctrl, "修 |"),
            ("Home", shift, "|⟦修 ⟧"),
            ("ArrowRight", ModifiersState::empty(), "修 |"),
            ("Backspace", ctrl, "|   Enter"),
        ] {
            let mut key = stroke(name, name);
            key.mods = mods;
            x.address_key(&key, &tabs::Launchers::native());
            assert!(
                x.surfaces
                    .address
                    .as_ref()
                    .unwrap()
                    .prompt(80)
                    .contains(expected),
                "{name}"
            );
        }
        x.address_key(&stroke("Escape", "Escape"), &tabs::Launchers::native());
        assert!(x.surfaces.address.is_none());
    }
}

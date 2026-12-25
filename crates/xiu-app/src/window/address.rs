//! The URL or profile prompt is a window editor. A paste or IME commit inserts text,
//! only a distinct Enter press submits it.
use super::*;
use winit::event::{ElementState, MouseButton};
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
    /// The tab that gets what is typed as its name. Without one it opens a new tab.
    names: Option<u64>,
}

impl Address {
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
        }
    }

    pub(super) fn clear_preedit(&mut self) {
        self.preedit.clear();
        self.caret = 0;
    }

    /// The address, unless the bar shows a refusal in its place, and a hint in words.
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
    Address,
}

impl Bar {
    pub(super) fn hit(button: MouseButton, tab: Option<u64>, address: bool) -> Option<Self> {
        match (button, tab) {
            (MouseButton::Left, Some(id)) => Some(Self::Select(id)),
            (MouseButton::Middle, Some(id)) => Some(Self::Close(id)),
            (MouseButton::Left, None) if address => Some(Self::Address),
            _ => None,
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
        if self.surfaces.owner().is_some() || self.keyboard.page.active() || !self.shown() {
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
        self.surfaces.address = Some(Address {
            edit,
            names,
            default_profile: self
                .shell
                .as_ref()
                .unwrap()
                .profiles()
                .default_name()
                .into(),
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
        if name == "Escape" {
            self.cancel_composition();
            self.surfaces.address = None;
        } else if !self.composing && name != "Process" {
            if name == "Enter" && !stroke.repeat && !address.invalid {
                let target = if address.edit.text().is_empty() && address.names.is_none() {
                    address.default_profile.clone()
                } else {
                    address.edit.text().to_owned()
                };
                let names = address.names;
                self.surfaces.address = None;
                if let Some(id) = names {
                    self.name_tab(id, target, host);
                } else if target.contains("://") {
                    self.open_address(&target, false, true, host);
                } else if html::is_page(std::path::Path::new(&target))
                    && self
                        .shell
                        .as_ref()
                        .and_then(|s| s.profiles().get(&target))
                        .is_none()
                {
                    self.ask_html(target.into(), None);
                } else {
                    self.open_profile(&target, true, host);
                }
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
            } else if stroke.altgr || (!mods.control_key() && !mods.alt_key() && !mods.super_key())
            {
                match name {
                    "ArrowUp" | "ArrowDown" if address.names.is_none() => {
                        let Some(shell) = &self.shell else { return };
                        let profiles = shell.profiles();
                        let all = profiles.all();
                        let next =
                            all.iter()
                                .position(|p| p.name == address.edit.text())
                                .map(|i| {
                                    if name == "ArrowUp" {
                                        (i + all.len() - 1) % all.len()
                                    } else {
                                        (i + 1) % all.len()
                                    }
                                });
                        address
                            .edit
                            .set(next.map_or(profiles.default_name(), |i| all[i].name.as_str()));
                        address.invalid = false;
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

    pub(super) fn bar_event(&mut self, event: &WindowEvent) -> bool {
        if matches!(event, WindowEvent::CursorLeft { .. }) {
            self.bar_press = None;
        }
        let WindowEvent::MouseInput { state, button, .. } = event else {
            return false;
        };
        if !self.shown() || self.keyboard.page.active() || self.surfaces.owner().is_some() {
            self.bar_press = None;
            return false;
        }
        let bars = &self.widget_pointer.bars;
        let hit = self.widget_pointer.point.and_then(|(x, y)| {
            if self.pointer.layout().zone(x, y) != controls::Zone::Content {
                return None;
            }
            Bar::hit(*button, bars.tab_hit(x, y), bars.address_hit(x, y))
        });
        self.bar_button(*state, *button, hit)
    }

    pub(super) fn bar_button(
        &mut self,
        state: ElementState,
        button: MouseButton,
        hit: Option<Bar>,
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
            self.use_bar(action);
        }
        true
    }

    /// What a click on the bars does, and Enter where the keys stand. The keys go where a click
    /// leaves them.
    pub(super) fn use_bar(&mut self, action: Bar) {
        self.pointer.focus = controls::Focus::default();
        match action {
            Bar::Select(id) => self.select_id(id),
            Bar::Close(0) => {}
            Bar::Close(id) => self.close_child(id),
            // What is typed already stays.
            Bar::Address if self.surfaces.address.is_some() => {}
            Bar::Address => self.ask_address(),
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

//! The keyboard and the pointer share one preferences controller.
//! Only a presented frame can publish new pointer targets.
use super::{KeyboardPage, Page};
use crate::keyboard::Stroke;
use winit::keyboard::ModifiersState;
use xiu_core::frame::FrameOutcome;
use xiu_core::grid::CellSize;
use xiu_core::menu::{
    self, Action, MenuKey, MenuOutcome,
    preferences::{Field, Flow, Preferences},
};
use xiu_core::shell::Shell;
use xiu_render::{Renderer, Widgets};
use xiu_term::layout::Layout;

pub(super) struct Panel {
    pub(super) state: Preferences,
    pub(super) presented: Option<menu::Layout>,
}

impl KeyboardPage {
    pub fn preferences(&mut self) {
        let panel = self.panel.take();
        self.show(Page::Preferences);
        self.panel = panel;
    }

    pub fn in_preferences(&self) -> bool {
        self.page == Page::Preferences
    }

    pub fn editing(&self) -> bool {
        self.in_preferences() && self.panel.as_ref().is_some_and(|p| p.state.editing())
    }

    pub fn insert(&mut self, shell: &Shell, text: &str) {
        if self.editing() && !self.sync(shell) {
            self.preedit.clear();
            let state = &mut self.panel.as_mut().unwrap().state;
            state.menu.focus = 0;
            state.insert(text);
        }
    }

    fn invalidate(&mut self) {
        self.preedit.clear();
        self.pressed = None;
        self.touch = None;
        self.clicked = None;
        if let Some(panel) = &mut self.panel {
            panel.presented = None;
        }
    }

    pub(super) fn sync(&mut self, shell: &Shell) -> bool {
        let panel = self.panel.get_or_insert_with(|| {
            Box::new(Panel {
                state: Preferences::new(shell),
                presented: None,
            })
        });
        if panel.state.refresh(shell) {
            self.invalidate();
            return true;
        }
        false
    }

    /// The page that lies on the text, on what `present` draws under it: the text of the tab or
    /// of Root, with the widgets it has anyway. `under` is the menu the settings were opened
    /// from, which stays drawn below them. `keys` is the layout the keys have, with its notice.
    pub fn render_floating(
        &mut self,
        shell: &Shell,
        renderer: &mut Renderer,
        under: Option<&menu::Menu>,
        keys: (Layout, Option<&str>),
        widgets: Widgets<'_>,
        present: impl FnOnce(&mut Renderer, Widgets<'_>) -> FrameOutcome,
    ) -> FrameOutcome {
        let window = (renderer.size(), renderer.cell(), renderer.scale());
        self.draw_floating(shell, under, keys, window, |menu, layout| {
            present(
                renderer,
                Widgets {
                    menu: Some((menu, layout)),
                    ..widgets
                },
            )
        })
    }

    /// The pop-ups of the open page, one on the other, the lowest first: the menu the settings
    /// were opened from, the settings, and on them the chart of the keyboard when it was
    /// opened from them. `present` shows them in a window of that size, cell and scale.
    pub(crate) fn draw_floating(
        &mut self,
        shell: &Shell,
        under: Option<&menu::Menu>,
        (keys, notice): (Layout, Option<&str>),
        (size, cell, scale): ((u32, u32), CellSize, f64),
        present: impl FnOnce(&menu::Menu, &menu::Layout) -> FrameOutcome,
    ) -> FrameOutcome {
        let columns = size.0 / cell.width.max(1);
        if self.page == Page::Preferences {
            self.sync(shell);
            let panel = self.panel.as_mut().unwrap();
            panel
                .state
                .show_preedit(columns.saturating_sub(4) as usize, &self.preedit);
        }
        let below = |top: menu::Menu, under: Option<menu::Menu>| match under {
            Some(mut stack) => {
                stack.open_child(top);
                stack
            }
            None => top,
        };
        let settings = self.panel.as_ref().map(|p| p.state.menu.clone());
        if self.page != Page::Keyboard {
            let Some(settings) = settings else {
                return FrameOutcome::Presented;
            };
            let stack = below(settings, under.cloned());
            let layout = xiu_render::menu_layout(&stack, size, cell, scale);
            let outcome = present(&stack, &layout);
            self.panel.as_mut().unwrap().present(outcome, layout);
            return outcome;
        }
        // The chart: as wide as its lines, which wrap where the window ends, and as many lines
        // as the window has room for. The others come with the wheel and the page keys.
        let cols = (columns as usize).saturating_sub(6).clamp(1, 72);
        self.prepared.clear();
        let mut lines = Vec::new();
        self.chart(&mut lines, cols, keys, notice);
        let under = settings.map(|settings| below(settings, under.cloned()));
        let (stack, layout) = loop {
            let text = lines.iter().map(|row| row.text.clone());
            let sheet = menu::sheet("Keyboard", text, self.scroll);
            let stack = below(sheet, under.clone());
            let layout = xiu_render::menu_layout(&stack, size, cell, scale);
            self.height = layout.page_rows.max(1);
            if self.scroll <= lines.len().saturating_sub(self.height) {
                break (stack, layout);
            }
            self.scroll = lines.len().saturating_sub(self.height);
        };
        self.settle(lines.len());
        let outcome = present(&stack, &layout);
        if outcome == FrameOutcome::Presented {
            let shown = lines.into_iter().skip(self.scroll).take(self.height);
            self.sheet = Some((layout, shown.collect()));
        }
        outcome
    }

    /// Brings the rows up to date and lets `draw` show them on a window `columns` wide.
    #[cfg(test)]
    pub(crate) fn draw_preferences(
        &mut self,
        shell: &Shell,
        columns: u32,
        draw: impl FnOnce(&menu::Menu) -> (FrameOutcome, menu::Layout),
    ) -> FrameOutcome {
        self.sync(shell);
        let panel = self.panel.as_mut().unwrap();
        panel
            .state
            .show_preedit(columns.saturating_sub(4) as usize, &self.preedit);
        let (outcome, layout) = draw(&panel.state.menu);
        panel.present(outcome, layout);
        outcome
    }

    fn act(&mut self, shell: &mut Shell, action: MenuOutcome, reverse: bool) {
        if action == MenuOutcome::Stay {
            return;
        }
        self.invalidate();
        let panel = self.panel.as_mut().unwrap();
        match panel.state.answer(shell, action, reverse) {
            Flow::Stay => (),
            Flow::Close if self.sessions_focused && action == MenuOutcome::Back => {
                self.show(Page::Menu)
            }
            Flow::Close => {
                // One step back: the window shows the menu again that led here, if one did.
                self.dismiss();
                self.stepped_back = true;
            }
            Flow::Keyboard => {
                let panel = self.panel.take();
                self.show(Page::Keyboard);
                self.panel = panel;
            }
        }
    }

    pub fn click(&mut self, shell: &mut Shell) {
        if !self.in_preferences() {
            return;
        }
        self.sync(shell);
        let Some(index) = self.clicked.take() else {
            return;
        };
        let state = &mut self.panel.as_mut().unwrap().state;
        if index == usize::MAX {
            // The cross is Esc by the pointer: one step back.
            let answer = menu::key_in(&mut state.menu, MenuKey::Escape, None);
            self.act(shell, answer, false);
            return;
        }
        if index == 0 && state.editor().is_some() {
            state.menu.focus = 0;
            return;
        }
        let answer = menu::activate(&mut state.menu, index);
        self.act(shell, answer, false);
    }

    pub fn input(&mut self, shell: &mut Shell, key: &Stroke, now: u64) {
        if !key.pressed || self.sync(shell) {
            return;
        }
        let panel = self.panel.as_mut().unwrap();
        let state = &mut panel.state;
        let name = key.logical.as_str();
        let plain = key.mods.is_empty();
        if state.menu.focus == 0
            && let Some(edit) = state.editor()
        {
            if key.mods == ModifiersState::CONTROL && key.code == "KeyU" {
                edit.set("");
                return;
            }
            if key.edit(edit) {
                return;
            }
            if plain && matches!(name, "Space" | " ") {
                state.insert(" ");
                return;
            }
            if (key.altgr || (key.mods - ModifiersState::SHIFT).is_empty())
                && let Some(text) = &key.text
                && !text.chars().any(char::is_control)
                && !text.is_empty()
            {
                state.insert(text);
                state.menu.focus = 0;
                return;
            }
        }
        let Some(mut nav) = key.menu_key(now) else {
            return;
        };
        if matches!(nav, MenuKey::Left | MenuKey::Right) {
            match state.menu.items[state.menu.focus].action {
                Action::Preference(Field::Details) => {
                    state.cycle_profile(shell, name == "ArrowLeft");
                    self.invalidate();
                    return;
                }
                Action::Preference(
                    Field::Profile
                    | Field::Layout
                    | Field::Scheme
                    | Field::Tabs
                    | Field::Opacity
                    | Field::ProfileOpacity,
                ) => {
                    nav = MenuKey::Enter;
                }
                _ => {}
            }
        }
        let answer = menu::key_in(&mut state.menu, nav, panel.presented.as_ref());
        self.act(shell, answer, name == "ArrowLeft");
    }
}

impl Panel {
    fn present(&mut self, outcome: FrameOutcome, layout: menu::Layout) {
        if outcome == FrameOutcome::Presented {
            self.presented = Some(layout);
        }
    }
}

#[cfg(test)]
mod tests;

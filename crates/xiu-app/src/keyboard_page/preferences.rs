//! The keyboard and the pointer share one preferences controller.
//! Only a presented frame can publish new pointer targets.
use super::{KeyboardPage, Page};
use crate::keyboard::Stroke;
use winit::keyboard::ModifiersState;
use xiu_core::controls::Chrome;
use xiu_core::frame::FrameOutcome;
use xiu_core::menu::{
    self, Action, MenuKey, MenuOutcome,
    preferences::{Field, Flow, Preferences},
};
use xiu_core::shell::{Shell, View};
use xiu_render::{Renderer, Widgets};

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

    pub fn render_preferences(
        &mut self,
        shell: &Shell,
        renderer: &mut Renderer,
        view: &View,
        animation: Option<f64>,
        chrome: Chrome,
        tabs: Option<xiu_render::TabBars<'_>>,
    ) -> FrameOutcome {
        let columns = renderer.size().0 / renderer.cell().width.max(1);
        self.draw_preferences(shell, columns, |menu| {
            let layout = renderer.menu_layout(menu);
            let outcome = renderer.render_with_widgets(
                view,
                animation,
                chrome,
                Widgets {
                    tabs,
                    menu: Some((menu, &layout)),
                    ..Default::default()
                },
            );
            (outcome, layout)
        })
    }

    /// Brings the rows up to date and lets `draw` show them on a window `columns` wide.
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
            Flow::Close => self.dismiss(),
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
                Action::Preference(Field::Profile | Field::Layout | Field::Scheme) => {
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

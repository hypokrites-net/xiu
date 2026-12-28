//! The window by keyboard. Ctrl+Shift+F6 puts the keys on the controls, and Tab goes on from there
//! over everything that is seen and can be used. `pointer.focus` alone says where they are:
//! whatever clears it gives them back to the terminal or to an open field. F13 to F16 press the
//! four symbols without it, on the way of the window's other shortcuts (`route_tab_key`).
use super::address::Bar;
use super::*;
use xiu_core::controls::{Stop, Symbol};

/// What the key of a symbol leaves to do: what a click on the symbol does.
pub(super) fn pressed(symbol: Symbol) -> Outcome {
    Outcome {
        action: Some(symbol.action()),
        cursor: None,
        redraw: true,
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// What Tab goes over, in the order of the screen. None is the open field that has the keys.
    fn ring(&self) -> Vec<Option<Stop>> {
        let mut ring: Vec<_> = Layout::stops().collect();
        let (s, bars) = (&self.surfaces, &self.widget_pointer.bars);
        // Composed text is not left half done.
        let field = (!self.composing).then_some(None);
        // The search is the text's, the row is the window's.
        if self.shown() && s.find.is_some() && s.address.is_none() {
            ring.extend(field);
        }
        let seen = |id: &u64| bars.button(*id).is_some();
        ring.extend(Some(CONSOLE).filter(seen).map(|id| Some(Stop::Tab(id))));
        for id in s.tabs.order.iter().map(|slot| slot.id).filter(seen) {
            ring.extend([Some(Stop::Tab(id)), Some(Stop::CloseTab(id))]);
        }
        if s.address.is_some() {
            ring.extend(field);
        } else if bars.new_tab().is_some() {
            ring.push(Some(Stop::NewTab));
        }
        ring
    }

    /// A tab that has gone, or that the strip has no room for now, does not keep the keys.
    pub(super) fn settle_focus(&mut self) {
        let focus = self.pointer.focus;
        if focus.symbol().is_none()
            && focus
                .current()
                .is_some_and(|s| !self.ring().contains(&Some(s)))
        {
            self.pointer.focus = controls::Focus::default();
        }
    }

    /// A key for the window itself. None when it belongs to the terminal or to an open field.
    pub(super) fn ring_key(&mut self, key: &Stroke) -> Option<Outcome> {
        self.settle_focus();
        let ring = self.ring();
        let mut action = None;
        let host = tabs::Launchers::native();
        match key.control_key(&ring, &mut self.pointer.focus)? {
            Some(Stop::Control(symbol)) => action = Some(symbol.action()),
            Some(Stop::Tab(id)) => self.use_bar(Bar::Select(id), &host),
            Some(Stop::CloseTab(id)) => self.use_bar(Bar::Close(id), &host),
            Some(Stop::NewTab) => self.use_bar(Bar::NewTab, &host),
            Some(Stop::Plugin(_)) => {}
            None => {
                if let Some(Stop::Tab(id) | Stop::CloseTab(id)) = self.pointer.focus.current() {
                    // The keys of the menu are those of the terminal's.
                    let plain = key.mods.is_empty();
                    match key.logical.as_str() {
                        "ContextMenu" if plain => self.open_tab_menu(id),
                        "F10" if key.mods == ModifiersState::SHIFT => self.open_tab_menu(id),
                        "F2" if plain && id != CONSOLE => self.ask_name(id),
                        "Delete" if plain && id != CONSOLE => self.use_bar(Bar::Close(id), &host),
                        _ => {}
                    }
                }
            }
        }
        Some(Outcome {
            action,
            cursor: None,
            redraw: true,
        })
    }
}

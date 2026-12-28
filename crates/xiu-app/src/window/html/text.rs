//! The text of a page: selected, copied, pasted into a field and composed by an input method.
use super::*;

/// What a page's field takes from the clipboard at once.
const PASTE: usize = 1 << 20;

/// What moving the mouse with the button down does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Drag {
    Never,
    Ready,
    Selecting,
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(super) fn html_selects(&self) -> bool {
        self.html
            .mouse
            .as_ref()
            .is_some_and(|(_, p)| p.drag == Drag::Selecting)
    }

    /// The mouse is here. With the button down it selects from where that was pressed.
    pub(super) fn html_drag(&mut self, to: (f64, f64)) {
        let (top, _) = self.page_room();
        let Some((MouseButton::Left, press)) = &mut self.html.mouse else {
            return;
        };
        let Some(at) = self
            .html
            .source
            .as_ref()
            .and_then(|s| s.lock().ok())
            .map(|p| p.point(to, top))
        else {
            return;
        };
        let start = press.start;
        let moved = (at[0] - start[0]).hypot(at[1] - start[1]);
        match press.drag {
            Drag::Never => return,
            Drag::Ready if moved <= 8. => return,
            Drag::Ready => {
                press.drag = Drag::Selecting;
                self.html_send(Command::Mark(start));
            }
            Drag::Selecting => {}
        }
        self.html_send(Command::Extend(at));
    }

    pub(super) fn html_text(&self) -> Option<String> {
        self.html.source.as_ref()?.lock().ok()?.selected()
    }

    /// Where the system has a second clipboard for what is selected.
    pub(super) fn publish_html_selection(&mut self) {
        if let Some(text) = self.html_text() {
            self.clipboard.publish(text);
        }
    }

    /// The chords for the text of a page. Without a selection or a field they do nothing.
    pub(super) fn html_clipboard(&mut self, stroke: &Stroke) -> bool {
        let (ctrl, shift) = (ModifiersState::CONTROL, ModifiersState::SHIFT);
        if !stroke.pressed || stroke.altgr || self.composing {
            return false;
        }
        let chord = stroke.mods == ctrl || stroke.mods == ctrl | shift;
        let insert = stroke.logical == "Insert";
        let copy =
            (chord && stroke.shortcut_letter("c", "KeyC")) || (stroke.mods == ctrl && insert);
        let paste =
            (chord && stroke.shortcut_letter("v", "KeyV")) || (stroke.mods == shift && insert);
        let all = stroke.mods == ctrl && stroke.shortcut_letter("a", "KeyA");
        if !(copy || paste || all) {
            return false;
        }
        if stroke.repeat {
            return true;
        }
        self.chrome_keys
            .insert(stroke.code.clone(), RepeatIn::Never);
        let typing = self
            .html
            .source
            .as_ref()
            .and_then(|s| s.lock().ok())
            .is_some_and(|p| p.typing());
        if copy {
            if let Some(text) = self.html_text() {
                let text = copy::line_endings(&text, cfg!(windows));
                if !self.clipboard.set_retrying(text) {
                    self.surfaces.page_notice =
                        Some("Copy failed: clipboard unavailable, try again".into());
                    self.html_redraw();
                }
            }
        } else if all && !typing {
            self.html_send(Command::SelectAll);
        } else if paste
            && typing
            && let Some(text) = self.clipboard.text()
        {
            if text.len() > PASTE {
                self.surfaces.page_notice = Some("Too much text for a field of a page".into());
                self.html_redraw();
            } else {
                self.html_send(Command::Engine(Input::Text(text)));
            }
        }
        true
    }

    pub(in crate::window) fn html_composes(&self) -> bool {
        let page = self.html.source.as_ref().and_then(|s| s.lock().ok());
        self.pointer.focus.current().is_none() && page.is_some_and(|p| p.composes())
    }

    pub(in crate::window) fn html_stops_composing(&mut self) {
        self.html_send(Command::Compose(String::new()));
    }

    pub(in crate::window) fn html_ime(&mut self, event: &Ime) -> bool {
        if !self.html_ready() || !self.html_composes() {
            return false;
        }
        self.html_send(match event {
            Ime::Preedit(text, _) => Command::Compose(text.clone()),
            Ime::Commit(text) => Command::Commit(text.clone()),
            Ime::Enabled | Ime::Disabled => Command::Compose(String::new()),
        });
        true
    }

    /// The caret of the page's focused field in the window, in whole pixels.
    pub(in crate::window) fn html_caret(&self) -> Option<xiu_core::menu::Rect> {
        if !self.html_ready() {
            return None;
        }
        let page = self.html.source.as_ref()?.lock().ok()?;
        let b = page.caret()?;
        let v = page.viewport();
        let [left, up] = page.origin()?;
        let scale = v.device_pixel_ratio;
        let (top, _) = self.page_room();
        let x = (b.x - left).clamp(0., v.width) * scale;
        let y = (b.y - up).clamp(0., v.height) * scale;
        Some(xiu_core::menu::Rect {
            x: x as u32,
            y: top + y as u32,
            width: (b.width * scale).ceil() as u32,
            height: (b.height * scale).ceil() as u32,
        })
    }
}

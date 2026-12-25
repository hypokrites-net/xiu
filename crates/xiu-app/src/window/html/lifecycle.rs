use super::*;
use crate::page::loading::Request;
use std::path::{Path, PathBuf};
use xiu_core::menu::Action;

pub(in crate::window) fn is_page(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ["html", "htm", "xhtml"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(256)
        .collect()
}

pub(super) struct Question {
    path: PathBuf,
    paste: Option<file_drop::Batch>,
}

impl Html {
    pub(in crate::window) fn open_first(&mut self, page: Option<PathBuf>) {
        self.startup = page;
    }

    pub(in crate::window) fn forget_question(&mut self) {
        self.question = None;
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(in crate::window) fn ask_html(&mut self, path: PathBuf, paste: Option<file_drop::Batch>) {
        let mut items = vec![MenuItem::new(
            "html.decline",
            "Cancel",
            Scope::Window,
            Action::Cancel,
        )];
        let focus = if paste.is_some() {
            items.push(MenuItem::new(
                "html.paste",
                "Paste path",
                Scope::Tab,
                Action::Paste,
            ));
            1
        } else {
            0
        };
        items.push(MenuItem::new(
            "html.show",
            "Open page",
            Scope::Window,
            Action::OpenLink,
        ));
        self.surfaces.menu = Some(Menu::new(
            Identity::Reserved(menu::Reserved::Notice),
            vec!["Open local HTML page?".into(), name(&path)],
            items,
            focus,
        ));
        self.html.question = Some(Box::new(Question { path, paste }));
        self.widget_pointer.layout = None;
        self.cancel_html_press();
        self.cancel_composition();
    }

    pub(super) fn file_question(&self) -> bool {
        self.surfaces
            .menu
            .as_ref()
            .and_then(|m| m.items.first())
            .is_some_and(|i| i.id == "html.decline")
    }

    pub(super) fn page_answer(&mut self, outcome: MenuOutcome) -> bool {
        if self.surfaces.owner() != Some(Owner::Menu) {
            return false;
        }
        if self.file_question() {
            if outcome != MenuOutcome::Stay {
                self.surfaces.menu = None;
                self.widget_pointer.layout = None;
                if let Some(q) = self.html.question.take() {
                    match outcome {
                        MenuOutcome::Activate(Action::OpenLink) => self.open_html(q.path),
                        MenuOutcome::Activate(Action::Paste) => {
                            if let Some(batch) = q.paste {
                                // The text may have been hidden under the question.
                                self.show_text();
                                self.paste_drop(batch, self.started.elapsed().as_millis() as u64);
                            }
                        }
                        _ => {}
                    }
                }
            }
            return true;
        }
        if let MenuOutcome::Activate(action @ (Action::ReloadPage | Action::ClosePage)) = outcome {
            self.surfaces.menu = None;
            self.widget_pointer.layout = None;
            self.pointer.focus = controls::Focus::default();
            self.page_action(action);
            return true;
        }
        false
    }

    pub(in crate::window) fn window_menu(&self) -> Menu {
        let mut menu = menu::window_menu();
        let mut add = |id, name: &'static str, shortcut: &'static str, action| {
            let mut item =
                MenuItem::new(id, format!("{name}    {shortcut}"), Scope::Window, action);
            item.spoken.name = Some(name.into());
            item.spoken.shortcut = Some(shortcut);
            menu.items.insert(menu.items.len() - 1, item);
        };
        if self.html.source.is_some() {
            add(
                "html.reload",
                "Reload page",
                "Ctrl+Shift+R",
                Action::ReloadPage,
            );
        }
        if self.html.source.is_some() || self.html.pending.is_some() {
            add(
                "html.close",
                "Close page",
                "Ctrl+Shift+H",
                Action::ClosePage,
            );
        }
        menu
    }

    pub(super) fn page_shortcut(&mut self, stroke: &Stroke, ctx: KeyContext) -> bool {
        if (self.html.source.is_none() && self.html.pending.is_none())
            || !stroke.pressed
            || !self.focused
            || ctx.exclusive
            || ctx.page
            || self.composing
            || self.surfaces.owner().is_some()
            || self.surfaces.address.is_some()
            || self.surfaces.find.is_some()
            || self.pointer.focus.current().is_some()
        {
            return false;
        }
        let chord = stroke.mods == (ModifiersState::CONTROL | ModifiersState::SHIFT);
        let action = if chord && stroke.shortcut_letter("h", "KeyH") {
            Action::ClosePage
        } else if chord && stroke.shortcut_letter("r", "KeyR") && self.html.source.is_some() {
            Action::ReloadPage
        } else if self.html.pending.is_some()
            && stroke.logical == "Escape"
            && stroke.mods.is_empty()
        {
            Action::Cancel
        } else {
            return false;
        };
        if !stroke.repeat {
            self.chrome_keys
                .insert(stroke.code.clone(), RepeatIn::Never);
            self.page_action(action);
        }
        true
    }

    fn page_action(&mut self, action: Action) {
        match action {
            Action::ReloadPage => {
                let request = self
                    .html
                    .source
                    .as_ref()
                    .and_then(|s| s.lock().ok())
                    .map(|s| s.reload());
                if let Some(request) = request {
                    self.load_html(request);
                }
            }
            Action::ClosePage => self.end_html(),
            Action::Cancel => {
                self.html.pending = None;
                self.surfaces.page_notice = None;
                self.html_redraw();
            }
            _ => {}
        }
    }

    /// The window's title while the page is what is seen of it.
    pub(in crate::window) fn page_title(&self) -> Option<String> {
        self.surfaces
            .page_name
            .as_deref()
            .filter(|_| !self.shown())
            .map(|name| tab_window_title(Some(name), ""))
    }

    pub(in crate::window) fn start_html(&mut self) {
        if let Some(path) = self.html.startup.take() {
            self.open_html(path);
        }
    }

    pub(in crate::window) fn open_html(&mut self, path: PathBuf) {
        self.load_html(Request::file(path));
    }

    pub(super) fn load_html(&mut self, mut request: Request) {
        self.html.pending = None;
        self.surfaces.page_notice = None;
        let path = match request.path() {
            Ok(path) => path,
            Err(why) => {
                self.surfaces.page_notice = Some(why);
                return;
            }
        };
        let layout = self.pointer.layout();
        let (w, h) = layout.size;
        let (top, bottom) = self.page_room();
        let height = h.saturating_sub(top + bottom);
        if w > 0 && height > 0 {
            let scale = layout.scale as f32;
            request.viewport =
                crate::page::viewport(w as f32 / scale, height as f32 / scale, scale);
        }
        request.viewport.reduced_motion = !self.motion_allowed(self.visuals.visual_preferences());
        self.html.generation += 1;
        request.generation = self.html.generation;
        let now = self.started.elapsed().as_millis() as u64;
        self.html.pending = Some(Box::new(self.html.loader.start(request, name(&path), now)));
        self.html_redraw();
    }

    pub(in crate::window) fn clear_html_error(&mut self) {
        if self.html.pending.is_none() && self.surfaces.page_notice.take().is_some() {
            self.html_redraw();
        }
    }

    pub(in crate::window) fn poll_html(&mut self, now: u64, deadline: &mut Option<u64>) -> bool {
        let Some(pending) = &self.html.pending else {
            return false;
        };
        // Do not change the surface under another question or an editor.
        if self.surfaces.owner().is_some()
            || self.surfaces.address.is_some()
            || self.keyboard.page.active()
        {
            return false;
        }
        if let Some(result) = pending.poll() {
            let pending = self.html.pending.take().unwrap();
            if self
                .html
                .source
                .as_ref()
                .is_some_and(|s| s.lock().map_or(true, |p| p.failed()))
            {
                self.stopped_html();
                return true;
            }
            match result {
                Ok(source) => {
                    if let Some(renderer) = &mut self.renderer {
                        on_renderer(renderer, &mut self.renderer_fault, |renderer| {
                            renderer.set_page(Some(source.clone()));
                        });
                        if self.renderer_fault {
                            self.surfaces.page_notice =
                                Some("Cannot display the HTML page.".into());
                            return true;
                        }
                    }
                    self.reset_page_input();
                    let title = source.lock().ok().and_then(|page| page.title());
                    self.html.source = Some(source);
                    self.surfaces.page_name = Some(title.unwrap_or_else(|| pending.name.clone()));
                    self.surfaces.page_notice = None;
                    self.surfaces.message = None;
                    if let Some(shell) = &mut self.shell {
                        shell.set_overlay(false);
                    }
                    self.transfer_owner();
                    self.follow_overlay();
                    self.update_title();
                }
                Err(reason) => {
                    self.surfaces.page_notice =
                        Some(format!("Cannot open page ({reason})   {}", pending.name));
                }
            }
            return true;
        }
        let next = now + 32;
        *deadline = Some(deadline.map_or(next, |d| d.min(next)));
        if now.saturating_sub(pending.started) >= 250 && self.surfaces.page_notice.is_none() {
            self.surfaces.page_notice =
                Some(format!("Loading page (Esc cancels)   {}", pending.name));
            return true;
        }
        false
    }

    /// Lets the page that is seen move on, and says when it does next. One that is not seen
    /// rests, and is as if it had gone on when it is seen again.
    pub(in crate::window) fn move_html(
        &mut self,
        now: u64,
        seen: bool,
        deadline: &mut Option<u64>,
    ) -> bool {
        if !seen || !self.html_visible() {
            return false;
        }
        let moves = self.motion_allowed(self.visuals.visual_preferences());
        let Some(mut page) = self.html.source.as_ref().and_then(|s| s.lock().ok()) else {
            return false;
        };
        let (changed, next) = page.animate(moves, now);
        *deadline = deadline.iter().copied().chain(next).min();
        changed
    }

    fn reset_page_input(&mut self) {
        self.html.mouse = None;
        self.html.touch = None;
        self.html.active = false;
        self.html.link = None;
        for owner in self.chrome_keys.values_mut() {
            if *owner == RepeatIn::Html {
                *owner = RepeatIn::Never;
            }
        }
        self.pointer.focus = controls::Focus::default();
        self.cancel_composition();
        self.cancel_pointer();
    }

    pub(super) fn stopped_html(&mut self) {
        self.end_html();
        self.surfaces.page_notice = Some("The HTML page stopped.".into());
    }

    pub(in crate::window) fn end_html(&mut self) {
        let loading = self.html.pending.take().is_some();
        self.surfaces.page_notice = None;
        self.surfaces.page_name = None;
        if self.html.source.take().is_some() || loading {
            if self.html_prompt() {
                self.surfaces.menu = None;
                self.widget_pointer.layout = None;
            }
            if let Some(renderer) = &mut self.renderer {
                on_renderer(renderer, &mut self.renderer_fault, |r| r.set_page(None));
            }
            self.reset_page_input();
            if let Some(shell) = &mut self.shell {
                shell.set_overlay(true);
            }
            self.transfer_owner();
            self.update_title();
            self.html_redraw();
        }
    }
}

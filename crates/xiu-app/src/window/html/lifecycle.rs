use super::paged::Place;
use super::*;
use crate::page::loading::Request;
use std::path::{Path, PathBuf};
use xiu_core::menu::Action;
use xiu_core::recent::{FileKind, Recent};

pub(in crate::window) fn is_page(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ["html", "htm", "xhtml"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
}

/// When the page of a new tab cannot be shown.
pub(super) const NO_PICKER: &str =
    "The page of this tab stopped. Go to λ and come back to try again.";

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
    address: Option<String>,
}

impl Html {
    pub(in crate::window) fn open_first(&mut self, page: Option<PathBuf>) {
        self.startup = page;
        self.writer.prepare();
    }

    /// Where the page of a new tab finds places. Without it only what the window has itself stands there.
    pub(in crate::window) fn look_in(&mut self, sources: xiu_core::found::Sources) {
        self.finder.sources = Some(sources);
    }

    /// Whether the window is to open with a page from a file.
    pub(in crate::window) fn is_asked(&self) -> bool {
        self.startup.is_some()
    }

    pub(in crate::window) fn forget_question(&mut self) {
        self.question = None;
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(in crate::window) fn ask_html(&mut self, path: PathBuf, paste: Option<file_drop::Batch>) {
        self.ask_page(Question {
            path,
            paste,
            address: None,
        });
    }

    pub(in crate::window) fn ask_page_address(&mut self, path: PathBuf, url: &str) {
        self.ask_page(Question {
            path,
            paste: None,
            address: Some(url.into()),
        });
    }

    fn ask_page(&mut self, question: Question) {
        let mut items = vec![MenuItem::new(
            "html.decline",
            "Cancel",
            Scope::Window,
            Action::Cancel,
        )];
        let focus = if question.paste.is_some() {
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
            vec!["Open local HTML page?".into(), name(&question.path)],
            items,
            focus,
        ));
        self.html.question = Some(Box::new(question));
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
                let aside = self.html.asks_aside.take();
                if outcome != MenuOutcome::Activate(Action::OpenLink)
                    && aside.is_some()
                    && self.surfaces.picker() == aside
                {
                    self.leave_picker();
                }
                if let Some(q) = self.html.question.take() {
                    match outcome {
                        MenuOutcome::Activate(Action::OpenLink) => {
                            self.open_page(q.path, q.address)
                        }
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
        let file = self.page_of_file();
        if file {
            add(
                "html.reload",
                "Reload page",
                "Ctrl+Shift+R",
                Action::ReloadPage,
            );
        }
        if file || self.html.pending.is_some() {
            add(
                "html.close",
                "Close page",
                "Ctrl+Shift+H",
                Action::ClosePage,
            );
        }
        menu
    }

    /// Whether the page is a document that can be loaded again. The pages of Xiu's own are not.
    fn page_of_file(&self) -> bool {
        self.html.source.is_some() && self.html.picker.is_none() && self.folder_tab().is_none()
    }

    pub(super) fn page_shortcut(&mut self, stroke: &Stroke, ctx: KeyContext) -> bool {
        let file = self.page_of_file();
        if (!file && self.html.pending.is_none())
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
        } else if chord && stroke.shortcut_letter("r", "KeyR") && file {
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

    pub(super) fn page_action(&mut self, action: Action) {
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
            Action::ClosePage => self.close_page(),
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
        self.sync_html();
        if let Some(path) = self.html.startup.take() {
            match path.to_str().filter(|path| path.starts_with("https://")) {
                Some(address) => self.start_site(address),
                None => self.load_html(Request::file(path)),
            }
        }
    }

    /// Somebody chose the page.
    pub(in crate::window) fn open_html(&mut self, path: PathBuf) {
        self.open_page(path, None);
    }

    fn open_page(&mut self, path: PathBuf, address: Option<String>) {
        self.load_html(Request::file(path));
        self.html.by_hand = Some(match address {
            Some(url) => Recent::File(url, FileKind::Page),
            None => Recent::Page(self.html.path.clone()),
        });
    }

    /// The part of the window that a page has now.
    pub(in crate::window) fn page_viewport(&self) -> lhtml_engine::Viewport {
        let layout = self.pointer.layout();
        let (w, h) = layout.size;
        let (top, bottom) = self.page_room();
        let height = h.saturating_sub(top + bottom);
        let mut viewport = crate::page::viewport(960., 540., 1.);
        if w > 0 && height > 0 {
            let scale = layout.scale as f32;
            viewport = crate::page::viewport(w as f32 / scale, height as f32 / scale, scale);
        }
        viewport.reduced_motion = !self.motion_allowed(self.visuals.visual_preferences());
        viewport
    }

    pub(super) fn load_html(&mut self, mut request: Request) {
        self.html.pending = None;
        self.surfaces.page_notice = None;
        let site = request.address().map(|url| {
            let host = url.host_str().unwrap_or_default();
            (url.to_string(), host.to_owned())
        });
        let (path, name) = match (site, request.path()) {
            (Some(site), _) => site,
            (None, Ok(path)) => {
                // Another window may start in another folder.
                let whole = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
                (whole.to_string_lossy().into_owned(), name(&path))
            }
            (None, Err(why)) => {
                self.surfaces.page_notice = Some(why);
                return;
            }
        };
        self.html.place = self.page_place();
        self.html.path = path;
        self.html.by_hand = None;
        request.viewport = self.page_viewport();
        self.html.generation += 1;
        request.generation = self.html.generation;
        let now = self.started.elapsed().as_millis() as u64;
        self.html.pending = Some(Box::new(self.html.loader.start(request, name, now)));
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
                Ok(source) if self.html.place != Place::Window => {
                    let title = source.lock().ok().and_then(|page| page.title());
                    self.surfaces.page_notice = None;
                    self.surfaces.message = None;
                    self.show_in_tab(source, title, pending.name.clone());
                    self.follow_overlay();
                    self.update_title();
                }
                Ok(source) => {
                    self.html.drawn = self.renderer.is_some();
                    if let Some(renderer) = &mut self.renderer {
                        on_renderer(renderer, &mut self.renderer_fault, |renderer| {
                            renderer.set_page(Some(source.clone()));
                        });
                        if self.renderer_fault.is_some() {
                            self.surfaces.page_notice =
                                Some("Cannot display the HTML page.".into());
                            return true;
                        }
                    }
                    self.reset_page_input();
                    let title = source.lock().ok().and_then(|page| page.title());
                    let site = site::of(&source);
                    self.html.source = Some(source);
                    self.surfaces.page_name = Some(match &site {
                        Some(site) => site::named(site, title.as_deref()),
                        None => title.unwrap_or_else(|| pending.name.clone()),
                    });
                    self.surfaces.page_notice = site.and_then(|site| site::left_out(site.left_out));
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

    pub(super) fn reset_page_input(&mut self) {
        self.let_go_of_bar();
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
        let stopped = match self.html.of {
            Some(id) if self.surfaces.picker().or(self.folder_tab()) == Some(id) => {
                self.html.folders.unwritten();
                self.html.source = None;
                self.html.picker = None;
                self.html.broken = Some(id);
                self.show_source();
                NO_PICKER
            }
            Some(id) => {
                self.retire(id);
                "The HTML page stopped."
            }
            None => {
                self.end_html();
                "The HTML page stopped."
            }
        };
        self.surfaces.page_notice = Some(stopped.into());
    }

    pub(in crate::window) fn end_html(&mut self) {
        if self.html.of.is_some() {
            self.drop_tab_page();
            return;
        }
        self.html.drawn = false;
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

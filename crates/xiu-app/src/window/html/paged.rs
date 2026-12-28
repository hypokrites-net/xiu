//! Which page is seen: that of the tab in front, or one of the window's own. The others wait beside it as they are.
use super::*;
use picker::Picker;

/// A page that is not in front.
pub(super) struct Kept {
    source: Shared,
    name: Option<String>,
    picker: Option<Picker>,
}

/// Where a page that is loading will be seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Place {
    /// In the window, without a tab.
    #[default]
    Window,
    /// The tab becomes the page.
    Tab(u64),
    NewTab,
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Where the next page goes: on the page in front, in the tab that picks its session, or in a new tab.
    pub(super) fn page_place(&self) -> Place {
        match self.surfaces.paged() {
            _ if self.folder_tab().is_some() => Place::NewTab,
            _ if !self.surfaces.picks => Place::Window,
            Some((id, _)) => Place::Tab(id),
            None => Place::NewTab,
        }
    }

    /// Brings the page of the tab in front to where the window looks for one, and puts the other away.
    pub(in crate::window) fn place_tab_page(&mut self) {
        let front = self.surfaces.paged().map(|(id, _)| id);
        if front == self.html.of {
            return;
        }
        self.reset_page_input();
        self.html.broken = None;
        self.html.folders.unwritten();
        let name = self.surfaces.page_name.take();
        let picker = self.html.picker.take();
        let old = self.html.source.take().map(|source| Kept {
            source,
            name,
            picker,
        });
        match (self.html.of, old) {
            (Some(id), Some(old)) => {
                self.html.tabs.insert(id, old);
            }
            (Some(_), None) => {}
            (None, old) => self.html.window = old,
        }
        let new = match front {
            Some(id) => self.html.tabs.remove(&id),
            None => self.html.window.take(),
        };
        if let Some(new) = new {
            self.html.source = Some(new.source);
            self.surfaces.page_name = new.name;
            self.html.picker = new.picker;
        }
        self.html.of = front;
        if self.surfaces.plays && front.is_none() && self.html.drawn {
            self.html.under = true;
        } else {
            self.show_source();
        }
    }

    /// The text has come over the page that was left, which is not seen any more.
    pub(in crate::window) fn drop_page_under(&mut self) {
        if self.html.under {
            self.show_source();
        }
    }

    /// Tab `id` has gone or is something else now. The page of a new tab is kept for the next one: its fonts are read.
    pub(in crate::window) fn forget_tab_page(&mut self, id: u64) {
        self.html.folders.forget(id);
        if self.html.place == Place::Tab(id) && self.html.pending.take().is_some() {
            self.surfaces.page_notice = None;
        }
        let source = if self.html.of == Some(id) {
            self.html.of = None;
            self.html.picker = None;
            self.surfaces.page_name = None;
            self.reset_page_input();
            let source = self.html.source.take();
            if let Some(window) = self.html.window.take() {
                self.html.source = Some(window.source);
                self.surfaces.page_name = window.name;
            }
            self.show_source();
            source
        } else {
            self.html.tabs.remove(&id).map(|kept| kept.source)
        };
        let own = |source: &Shared| source.lock().is_ok_and(|page| page.own() && !page.failed());
        if let Some(source) = source.filter(own) {
            self.html.spare = Some(source);
        }
    }

    /// The renderer draws the page that is in front.
    pub(super) fn show_source(&mut self) {
        self.html.drawn = self.renderer.is_some();
        self.html.under = false;
        if let Some(renderer) = &mut self.renderer {
            let source = self.html.source.clone();
            on_renderer(renderer, &mut self.renderer_fault, |renderer| {
                renderer.set_page(source.map(|source| source as _));
            });
        }
    }

    /// The page of the file `path` or of a site is there, and gets its tab.
    pub(super) fn show_in_tab(&mut self, source: Shared, title: Option<String>, name: String) {
        let site = site::of(&source);
        let id = match self.html.place {
            Place::Tab(id) if self.surfaces.tabs.holds(id) => {
                self.forget_tab_page(id);
                id
            }
            _ => {
                if self.full() {
                    return;
                }
                self.leave_for_new_tab();
                let id = self.surfaces.tabs.push_picker();
                self.surfaces.front = Front::Tab;
                id
            }
        };
        let tabs = &mut self.surfaces.tabs;
        // A page can call itself what it wants, so its file or its host stands before that, where no title pushes it
        // out.
        let title = if let Some(site) = &site {
            let label = title.clone().unwrap_or_else(|| site.host.clone());
            let front = site::named(site, title.as_deref());
            let left_out = site::left_out(site.left_out);
            tabs.turn_into_site(id, &site.address, (label, front.clone()), left_out);
            front
        } else {
            tabs.turn_into_file(id, &self.html.path, name.clone());
            title.map_or(name.clone(), |title| format!("{name}   {title}"))
        };
        let page = Kept {
            source,
            name: Some(title),
            picker: None,
        };
        self.html.tabs.insert(id, page);
        // The tab may be in front already, or somebody went on to another one meanwhile.
        self.text_follows(false);
        if self.html.of == Some(id) {
            self.surfaces.page_notice = site.and_then(|site| site::left_out(site.left_out));
        }
        self.sync_console();
        if let Some(recent) = self.html.by_hand.take() {
            self.remember(recent);
        }
        self.transfer_owner();
    }

    /// Closes the page in front: its tab goes, or the window's own page.
    pub(super) fn close_page(&mut self) {
        match self.html.of {
            Some(id) if self.html.pending.is_none() => self.close_child(id),
            Some(_) => {
                self.html.pending = None;
                self.surfaces.page_notice = None;
                self.html_redraw();
            }
            None => self.end_html(),
        }
    }

    /// The renderer goes. The page that it drew last may be why, so a page from a file is closed. The page of a new
    /// tab is written again, and the others wait for the next renderer.
    pub(super) fn drop_tab_page(&mut self) {
        if self.html.pending.take().is_some() {
            self.surfaces.page_notice = Some("Drawing failed. Open the page again.".into());
        }
        self.html.drawn = false;
        let Some(id) = self.html.of else { return };
        self.html.source = None;
        self.html.picker = None;
        self.html.folders.unwritten();
        let own = self.surfaces.picker().or(self.folder_tab());
        if own != Some(id) && self.closing.is_none() {
            self.retire(id);
            self.surfaces.page_notice = Some("The page was closed when drawing failed.".into());
        }
    }
}

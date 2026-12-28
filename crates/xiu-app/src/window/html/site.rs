//! The sites that Xiu shows itself. Only somebody at the window opens one: by its address, or with a link on a page of
//! the same site. The window calls it by the host that the connection was made to, before what the page calls itself.
use super::paged::Place;
use super::*;
use crate::page::loading::Request;
use crate::page::web::{AGAIN, BROWSER, NOT_FOR_BROWSER, Seen, for_browser};
use url::Url;
use xiu_core::recent::Recent;

/// What the window says of a page that left files out.
pub(super) fn left_out(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 file from another place was left out".into()),
        n => Some(format!("{n} files from other places were left out")),
    }
}

/// The host stands before the title, where no title pushes it out.
pub(super) fn named(site: &Seen, title: Option<&str>) -> String {
    match title {
        Some(title) => format!("{}   {title}", site.host),
        None => site.host.clone(),
    }
}

pub(super) fn of(source: &Shared) -> Option<Seen> {
    source.lock().ok()?.site()
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// The address, if this window shows its site itself.
    pub(in crate::window) fn site_of(&self, url: &str) -> Option<Url> {
        self.shell.as_ref()?.sites()?.shows(url)
    }

    /// As it is typed, where `https://` may be left out.
    pub(in crate::window) fn typed_site(&self, text: &str) -> Option<Url> {
        self.shell.as_ref()?.sites()?.shows_typed(text)
    }

    pub(in crate::window) fn open_site(&mut self, url: Url) {
        if self.window_closing() || (self.page_place() == Place::NewTab && self.full()) {
            return;
        }
        let recent = Recent::address(url.as_str());
        self.load_html(Request::site(url));
        self.html.by_hand = recent;
    }

    /// The window was started with a web address.
    pub(super) fn start_site(&mut self, address: &str) {
        match self.site_of(address) {
            Some(url) => self.load_html(Request::site(url)),
            None => {
                self.surfaces.page_notice = Some(
                    "Xiu does not show this site itself. Add it to \"Sites in Xiu\" in the preferences."
                        .into(),
                );
            }
        }
    }

    /// The buttons of the page that says why a page is not shown.
    pub(super) fn press_site(&mut self, press: &str) -> bool {
        match press {
            AGAIN => self.page_action(menu::Action::ReloadPage),
            BROWSER => {
                let site = self.html.source.as_ref().and_then(of);
                match site.and_then(|site| for_browser(&site.address)) {
                    Some(uri) => {
                        let _ = self.show_action(xiu_term::ViewerAction::Open(uri));
                    }
                    None => {
                        self.surfaces.page_notice = Some(NOT_FOR_BROWSER.into());
                        self.html_redraw();
                    }
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests;

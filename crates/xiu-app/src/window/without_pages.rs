//! The window of a build without the feature `page`: it has no page, and nothing in it asks for one.
use super::*;
use std::path::{Path, PathBuf};
use winit::event::MouseScrollDelta;
use xiu_core::session_url::Launch;

#[derive(Default)]
pub(super) struct Html {}

impl Html {
    pub(super) fn open_first(&mut self, _: Option<PathBuf>) {}

    pub(super) fn look_in(&mut self, _: xiu_core::found::Sources) {}

    pub(super) fn is_asked(&self) -> bool {
        false
    }
}

/// Without pages a file with such a name is a file like any other.
pub(super) fn is_page(_: &Path) -> bool {
    false
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(super) fn window_menu(&self) -> Menu {
        menu::window_menu()
    }

    pub(super) fn page_title(&self) -> Option<String> {
        None
    }

    pub(super) fn html_visible(&self) -> bool {
        false
    }

    pub(super) fn html_ready(&self) -> bool {
        false
    }

    pub(super) fn html_composes(&self) -> bool {
        false
    }

    pub(super) fn html_hover(&self) -> bool {
        false
    }

    pub(super) fn html_caret(&self) -> Option<xiu_core::menu::Rect> {
        None
    }

    pub(super) fn html_answer(&mut self, _: MenuOutcome) -> bool {
        false
    }

    pub(super) fn html_route(&mut self, _: &Stroke, _: KeyContext) -> Option<TabKey> {
        None
    }

    pub(super) fn html_ime(&mut self, _: &Ime) -> bool {
        false
    }

    pub(super) fn html_wheel(&mut self, _: MouseScrollDelta) -> bool {
        false
    }

    pub(super) fn html_pointer(&mut self, _: &WindowEvent, _: u64) -> bool {
        false
    }

    pub(super) fn poll_html(&mut self, _: u64, _: &mut Option<u64>) -> bool {
        false
    }

    pub(super) fn move_html(&mut self, _: u64, _: bool, _: &mut Option<u64>) -> bool {
        false
    }

    pub(super) fn start_html(&mut self) {}

    pub(super) fn sync_html(&mut self) {}

    pub(super) fn place_tab_page(&mut self) {}

    pub(super) fn drop_page_under(&mut self) {}

    pub(super) fn forget_tab_page(&mut self, _: u64) {}

    pub(super) fn open_chosen(&mut self, _: &tabs::Launchers<'_>) -> bool {
        false
    }

    /// A folder is shown by the system's own program.
    pub(super) fn open_folder(&mut self, _: &Launch, _: &str, _: Option<u64>) -> bool {
        false
    }

    pub(super) fn await_folder(&mut self, _: u64, _: &str) {}

    pub(super) fn poll_folders(&mut self, _: u64, _: &mut Option<u64>) -> bool {
        false
    }

    pub(super) fn folder_file_event(&mut self, _: &WindowEvent) -> bool {
        false
    }

    pub(super) fn land_outside(&mut self, _: u64) -> bool {
        false
    }

    pub(super) fn folder_cursor(&self) -> Option<winit::window::CursorIcon> {
        None
    }

    pub(super) fn end_html(&mut self) {}

    pub(super) fn clear_html_error(&mut self) {}

    pub(super) fn html_stops_composing(&mut self) {}

    pub(super) fn ask_html(&mut self, _: PathBuf, _: Option<file_drop::Batch>) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Harness;
    use crate::window::tests::{empty_ui, recv, stroke, ui};
    use xiu_pty::lifecycle::Kind;

    #[test]
    fn a_page_s_name_is_a_name_like_any_other() {
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        x.ask_address();
        x.address_ime(&Ime::Commit("notes.html".into()));
        x.address_key(&stroke("Enter", "Enter"), &tabs::Launchers::native());
        assert!(x.surfaces.widget().is_none(), "no question");
        assert_eq!(x.surfaces.message.as_deref(), Some("Unknown profile"));

        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let file = PathBuf::from("notes.html");
        assert!(x.file_event(&WindowEvent::HoveredFile(file.clone())));
        let tab = x.drop_target().map(|t| t.id);
        assert_eq!(x.file_drop.hover_for(tab), Some("Drop to paste notes.html"));
        assert!(x.file_event(&WindowEvent::DroppedFile(file)));
        assert!(x.flush_file_drop(1));
        assert_eq!(recv(&h.writes), b"'notes.html'");
        assert_eq!(x.window_menu().items, menu::window_menu().items);
    }
}

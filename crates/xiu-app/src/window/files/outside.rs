//! What is dragged between a folder and other programs. While another program drags, the window hears only what comes and
//! that it was let go, so the explorer asks where the mouse is. What comes is copied, as the pointer of the system says.
use super::*;
use std::path::Path;

/// So often it looks where the mouse is.
const LOOKS_MS: u64 = 50;

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Files of another program over a folder, or let go there. False where no folder is in front.
    pub(in crate::window) fn folder_file_event(&mut self, event: &WindowEvent) -> bool {
        if self.folder_tab().is_none() {
            return false;
        }
        let ms = self.started.elapsed().as_millis() as u64;
        let busy = self.popup_open() || self.folder_now().is_none_or(|(x, _)| x.busy());
        match event {
            WindowEvent::HoveredFile(path) => {
                self.land_outside(ms);
                let item = local::bytes(path);
                if let Some((x, _)) = self.folder_now().filter(|_| !busy) {
                    x.comes_from_outside(item, ms);
                    self.look_outside(ms);
                }
            }
            WindowEvent::HoveredFileCancelled => {
                if let Some((x, _)) = self.folder_now() {
                    x.mouse.drag = None;
                }
            }
            WindowEvent::DroppedFile(_) if busy => {
                let first = "Close what is open first, then drop the file again";
                self.surfaces.message = Some(first.into());
                if let Some((x, _)) = self.folder_now() {
                    x.mouse.drag = None;
                }
            }
            WindowEvent::DroppedFile(path) => self.html.folders.dropped.push(local::bytes(path)),
            _ => return false,
        }
        self.html.folders.acted = true;
        self.sync_folders();
        self.html_redraw();
        true
    }

    /// Everything that was let go at once goes to one place. Whether there was anything.
    pub(in crate::window) fn land_outside(&mut self, ms: u64) -> bool {
        let items = std::mem::take(&mut self.html.folders.dropped);
        if items.is_empty() {
            return false;
        }
        let Some((x, _)) = self.folder_now() else {
            return false;
        };
        x.mouse.drag = None;
        for item in items {
            x.comes_from_outside(item, ms);
        }
        self.look_outside(ms);
        self.let_go_outside();
        true
    }

    pub(super) fn let_go_outside(&mut self) {
        let Some((x, common)) = self.folder_now() else {
            return;
        };
        if let Some(drag) = x.mouse.drag.take() {
            if drag.act.is_none() && !matches!(drag.over, Some(pointer::Target::Side(_))) {
                x.message = Some("Nothing can be put there.".into());
            }
            x.land(drag, common);
        }
        self.html.folders.acted = true;
        self.sync_folders();
    }

    /// Where the mouse is, and which keys are held. Without a place it is over the folder that is seen.
    fn look_outside(&mut self, ms: u64) {
        #[cfg(windows)]
        if let Some(window) = &self.window
            && let Ok(corner) = window.inner_position()
            && let Some((x, y)) = give_out::mouse_at()
        {
            let at = (x - f64::from(corner.x), y - f64::from(corner.y));
            let [ctrl, shift, alt] = give_out::keys();
            self.aim_outside(Some(at), Mods { ctrl, shift, alt }, ms);
            return;
        }
        self.aim_outside(None, Mods::default(), ms);
    }

    pub(super) fn aim_outside(&mut self, at: Option<(f64, f64)>, mods: Mods, ms: u64) {
        let Some(at) = at else {
            if let Some((x, _)) = self.folder_now() {
                let view = x.view();
                let folder = pointer::Target::Folder(view.link.clone(), view.path.clone());
                let middle = x.size.map(|side| side / 2.);
                x.aim_at(Some(folder), middle, mods, ms);
            }
            return;
        };
        let top = self.page_room().0;
        let Some((point, press)) = self.html.source.as_ref().and_then(|s| {
            let page = s.lock().ok()?;
            let point = page.point(at, top);
            Some((point, page.press_at(point)))
        }) else {
            return;
        };
        let inside = self.pointer.layout().zone(at.0, at.1) == controls::Zone::Content;
        let tab = self.tab_under(at);
        if let Some((x, common)) = self.folder_now() {
            x.aim(point, press.filter(|_| inside).as_deref(), mods, ms, common);
            if let Some(tab) = tab {
                x.aim_at(Some(pointer::Target::Tab(tab)), point, mods, ms);
            }
        }
    }

    /// Looks again while another program drags over a folder. Whether something is another.
    pub(super) fn follow_outside(&mut self, ms: u64, deadline: &mut Option<u64>) -> bool {
        let state = |x: &mut Self| {
            let (x, _) = x.folder_now()?;
            let drag = x.mouse.drag.as_ref().filter(|drag| drag.outside)?;
            Some((drag.at, drag.over.clone(), drag.act))
        };
        let Some(before) = state(self) else {
            return false;
        };
        self.look_outside(ms);
        let next = ms + LOOKS_MS;
        *deadline = Some(deadline.map_or(next, |d| d.min(next)));
        state(self).is_none_or(|after| after != before)
    }

    /// What is dragged here leaves the window: the system drags it on, to whatever program takes it.
    pub(super) fn give_out(&mut self) {
        #[cfg(windows)]
        {
            let window = self.window.as_deref().and_then(crate::os::hwnd);
            let Some(window) = window.filter(|window| give_out::elsewhere(*window)) else {
                return;
            };
            let Some((x, _)) = self.folder_now() else {
                return;
            };
            let Some(drag) = x.mouse.drag.as_ref().filter(|d| d.goes_out()) else {
                return;
            };
            let paths = match paths_of(drag) {
                Ok(paths) => paths,
                Err(words) => {
                    x.message = Some(words.into());
                    return;
                }
            };
            let (link, items) = (drag.link.clone(), drag.items.clone());
            // The button is let go somewhere else, and nobody tells this window.
            x.pointer_away();
            self.html.folders.acted = true;
            self.sync_folders();
            let begun = give_out::drag(window, &paths);
            let Some((x, common)) = self.folder_now() else {
                return;
            };
            if !begun {
                x.message = Some("Windows cannot drag this to other programs.".into());
            }
            for item in &items {
                if let Some((folder, _)) = source::split(item) {
                    common.touch(&link, Some(folder));
                }
            }
        }
    }
}

/// The files for the system. What a server has is not here yet.
#[cfg(any(windows, test))]
pub(super) fn paths_of(drag: &pointer::Drag) -> Result<Vec<PathBuf>, &'static str> {
    if !drag.link.at.here() {
        return Err("Download it first. Other programs take only what is on this computer.");
    }
    let paths: Result<Vec<_>, _> = drag.items.iter().map(|item| local::native(item)).collect();
    paths.map_err(|_| "Windows cannot drag this to other programs.")
}

/// Whether this path of this computer is a folder.
pub(super) fn is_folder(path: &[u8]) -> bool {
    local::native(path).is_ok_and(|path| Path::is_dir(&path))
}

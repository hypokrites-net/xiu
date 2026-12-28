//! Where the window's place is kept, per OS account: the registry on Windows
//! (HKCU\Software\Liminal\Xiu, values `place`, `scheme`, `row`, `tabs`, `right-click`, `new-tabs`, `recent`, `effect`,
//! `places`, `sites`, `opacity`, `frames`, `ask-quit`, `shell` and `tip`), the XDG
//! state folder on Linux (liminal-xiu/window.toml). `LIMINAL_XIU_STATE` names a folder that is used instead, on either
//! OS, for checks and tests. Everything is behind [`PlaceStore`], with [`MemoryStore`] standing in
//! for tests, and the registry behind [`Registry`], so no test writes the user's registry or
//! folders.
//!
//! A place is kept whole or not at all: the registry's is one value written by one call, the
//! file is written beside and renamed over, and reading either refuses anything partial or mixed
//! (the window then opens afresh).

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::WindowPlace;
use crate::controls::{NewTabs, RightClick, RowAt};
use crate::recent;
use crate::sites::Sites;

/// The environment variable naming a folder that keeps the window's place instead of the OS's
/// own place.
pub const STATE_ENV: &str = "LIMINAL_XIU_STATE";

/// The file the place is kept in, inside a state folder.
pub const STATE_FILE: &str = "window.toml";

/// The registry key (under HKEY_CURRENT_USER) the place is kept in on Windows.
pub const REGISTRY_KEY: &str = r"Software\Liminal\Xiu";

/// The registry value (REG_SZ) holding the whole place: `x,y,w,h,maximised,dpi`.
pub const REGISTRY_VALUE: &str = "place";

/// Something that keeps the window's place between runs.
pub trait PlaceStore {
    /// The place kept last, or `None` when nothing (readable) is kept.
    fn load(&self) -> io::Result<Option<WindowPlace>>;
    /// Keeps `place`, replacing what was kept.
    fn save(&self, place: &WindowPlace) -> io::Result<()>;
    fn load_scheme(&self) -> io::Result<Option<String>>;
    fn save_scheme(&self, name: &str) -> io::Result<()>;
    /// The setting of the row of tabs, as the shell gave it to keep: lower-case words. A store that keeps none
    /// has none, and the row is then as Xiu comes.
    fn load_row(&self) -> io::Result<Option<String>> {
        Ok(None)
    }
    fn save_row(&self, _row: &str) -> io::Result<()> {
        Ok(())
    }
    /// Where the row of tabs stands: the value `tabs`, `bottom` or `top`. None when nothing (readable) is kept:
    /// then it is the bottom.
    fn load_tabs(&self) -> io::Result<Option<RowAt>> {
        Ok(None)
    }
    fn save_tabs(&self, _at: RowAt) -> io::Result<()> {
        Ok(())
    }
    /// What a right click does over a program that takes the mouse: the value `right-click`, `menu` or `program`.
    /// None when nothing (readable) is kept: then it is the menu.
    fn load_right_click(&self) -> io::Result<Option<RightClick>> {
        Ok(None)
    }
    fn save_right_click(&self, _to: RightClick) -> io::Result<()> {
        Ok(())
    }
    /// Whether the window shows its frames a second: the value `frames`, `on` or `off`. None when nothing (readable)
    /// is kept: then it does not.
    fn load_frames(&self) -> io::Result<Option<bool>> {
        Ok(None)
    }
    fn save_frames(&self, _on: bool) -> io::Result<()> {
        Ok(())
    }
    /// Whether closing the window asks about the programs in its tabs: the value `ask-quit`, `on` or `off`. None when
    /// nothing (readable) is kept: then it does not.
    fn load_ask_quit(&self) -> io::Result<Option<bool>> {
        Ok(None)
    }
    fn save_ask_quit(&self, _on: bool) -> io::Result<()> {
        Ok(())
    }
    /// What a new tab is: the value `new-tabs`, `page` or `default`. None when nothing (readable) is kept: then it
    /// is the page.
    fn load_new_tabs(&self) -> io::Result<Option<NewTabs>> {
        Ok(None)
    }
    fn save_new_tabs(&self, _to: NewTabs) -> io::Result<()> {
        Ok(())
    }
    /// The last sessions that were opened by hand, as [`crate::recent::Recents::words`] gives them: the value
    /// `recent`. None when nothing (readable) is kept: then there are none yet.
    fn load_recent(&self) -> io::Result<Option<String>> {
        Ok(None)
    }
    fn save_recent(&self, _words: &str) -> io::Result<()> {
        Ok(())
    }
    /// The folders at the side of a folder tab: the value `places`, words as those of `recent`. None when nothing
    /// (readable) is kept: then they are those that every account has.
    fn load_places(&self) -> io::Result<Option<String>> {
        Ok(None)
    }
    fn save_places(&self, _words: &str) -> io::Result<()> {
        Ok(())
    }
    /// The sites that Xiu shows itself, as [`crate::sites::Sites::words`] gives them: the value `sites`. None when
    /// nothing (readable) is kept: then the list is as Xiu comes.
    fn load_sites(&self) -> io::Result<Option<String>> {
        Ok(None)
    }
    fn save_sites(&self, _words: &str) -> io::Result<()> {
        Ok(())
    }
    /// Whether the text is switched on and off as a tube television does it
    /// ([`crate::overlay::Tube`]): the value `effect`, `on` or `off`, beside the place and the
    /// scheme. None when nothing (readable) is kept: then it is on.
    fn load_effect(&self) -> io::Result<Option<bool>> {
        Ok(None)
    }
    /// Whether the window opens with the shell's text shown: the value `shell`, `on` or `off`. None when nothing
    /// (readable) is kept: then it opens hidden.
    fn load_shell(&self) -> io::Result<Option<bool>> {
        Ok(None)
    }
    /// Whether a window without its text says how to bring it up: the value `tip`. None when nothing (readable) is
    /// kept: then it does.
    fn load_tip(&self) -> io::Result<Option<bool>> {
        Ok(None)
    }
    /// The text was brought up once: the tip is no longer needed.
    fn end_tip(&self) -> io::Result<()> {
        Ok(())
    }
    /// How see-through the window is, as [`xiu_command::Opacity::words`] gives it: the value
    /// `opacity`. None when nothing (readable) is kept: then it is solid.
    fn load_opacity(&self) -> io::Result<Option<String>> {
        Ok(None)
    }
    fn save_opacity(&self, _words: &str) -> io::Result<()> {
        Ok(())
    }
}

/// Whether `row` is what a store keeps for the row of tabs, or for the opacity: a few words of lower-case letters, digits and `-`.
fn row_words(row: &str) -> bool {
    let word = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b' ';
    !row.is_empty() && row.len() <= 256 && row.bytes().all(word)
}

fn sites_words(words: &str) -> io::Result<&str> {
    let kept = Sites::from_words(words).is_some();
    kept.then_some(words)
        .ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

fn switch_word(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// The value of `effect`, `frames`, `shell` or `tip` as it is kept: `on` or `off`.
fn switch_value(value: &str) -> Option<bool> {
    match value.trim().trim_matches('"') {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// A store in memory: what tests use, and what Xiu falls back to with nowhere to keep it.
#[derive(Debug, Default)]
pub struct MemoryStore {
    kept: Mutex<Option<WindowPlace>>,
    scheme: Mutex<Option<String>>,
    row: Mutex<Option<String>>,
    tabs: Mutex<Option<RowAt>>,
    right_click: Mutex<Option<RightClick>>,
    frames: Mutex<Option<bool>>,
    ask_quit: Mutex<Option<bool>>,
    new_tabs: Mutex<Option<NewTabs>>,
    recent: Mutex<Option<String>>,
    places: Mutex<Option<String>>,
    sites: Mutex<Option<String>>,
    opacity: Mutex<Option<String>>,
    tip_ended: Mutex<bool>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl PlaceStore for MemoryStore {
    fn load_tip(&self) -> io::Result<Option<bool>> {
        let ended = *self.tip_ended.lock().unwrap_or_else(|e| e.into_inner());
        Ok(ended.then_some(false))
    }

    fn end_tip(&self) -> io::Result<()> {
        *self.tip_ended.lock().unwrap_or_else(|e| e.into_inner()) = true;
        Ok(())
    }

    fn load_opacity(&self) -> io::Result<Option<String>> {
        let kept = self.opacity.lock().unwrap_or_else(|e| e.into_inner());
        Ok(kept.clone())
    }

    fn save_opacity(&self, words: &str) -> io::Result<()> {
        if !row_words(words) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        *self.opacity.lock().unwrap_or_else(|e| e.into_inner()) = Some(words.into());
        Ok(())
    }

    fn load_tabs(&self) -> io::Result<Option<RowAt>> {
        Ok(*self.tabs.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn save_tabs(&self, at: RowAt) -> io::Result<()> {
        *self.tabs.lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
        Ok(())
    }

    fn load_right_click(&self) -> io::Result<Option<RightClick>> {
        Ok(*self.right_click.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn save_right_click(&self, to: RightClick) -> io::Result<()> {
        *self.right_click.lock().unwrap_or_else(|e| e.into_inner()) = Some(to);
        Ok(())
    }

    fn load_frames(&self) -> io::Result<Option<bool>> {
        Ok(*self.frames.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn save_frames(&self, on: bool) -> io::Result<()> {
        *self.frames.lock().unwrap_or_else(|e| e.into_inner()) = Some(on);
        Ok(())
    }

    fn load_ask_quit(&self) -> io::Result<Option<bool>> {
        Ok(*self.ask_quit.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn save_ask_quit(&self, on: bool) -> io::Result<()> {
        *self.ask_quit.lock().unwrap_or_else(|e| e.into_inner()) = Some(on);
        Ok(())
    }

    fn load_new_tabs(&self) -> io::Result<Option<NewTabs>> {
        Ok(*self.new_tabs.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn save_new_tabs(&self, to: NewTabs) -> io::Result<()> {
        *self.new_tabs.lock().unwrap_or_else(|e| e.into_inner()) = Some(to);
        Ok(())
    }

    fn load_recent(&self) -> io::Result<Option<String>> {
        let kept = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        Ok(kept.clone())
    }

    fn save_recent(&self, words: &str) -> io::Result<()> {
        if !recent::is_kept(words) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        *self.recent.lock().unwrap_or_else(|e| e.into_inner()) = Some(words.into());
        Ok(())
    }

    fn load_places(&self) -> io::Result<Option<String>> {
        let kept = self.places.lock().unwrap_or_else(|e| e.into_inner());
        Ok(kept.clone())
    }

    fn save_places(&self, words: &str) -> io::Result<()> {
        if !recent::is_kept(words) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        *self.places.lock().unwrap_or_else(|e| e.into_inner()) = Some(words.into());
        Ok(())
    }

    fn load_sites(&self) -> io::Result<Option<String>> {
        let kept = self.sites.lock().unwrap_or_else(|e| e.into_inner());
        Ok(kept.clone())
    }

    fn save_sites(&self, words: &str) -> io::Result<()> {
        let words = sites_words(words)?;
        *self.sites.lock().unwrap_or_else(|e| e.into_inner()) = Some(words.into());
        Ok(())
    }

    fn load_row(&self) -> io::Result<Option<String>> {
        Ok(self.row.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn save_row(&self, row: &str) -> io::Result<()> {
        if !row_words(row) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        *self.row.lock().unwrap_or_else(|e| e.into_inner()) = Some(row.into());
        Ok(())
    }

    fn load_scheme(&self) -> io::Result<Option<String>> {
        Ok(self
            .scheme
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    fn save_scheme(&self, name: &str) -> io::Result<()> {
        *self.scheme.lock().unwrap_or_else(|e| e.into_inner()) = Some(name.into());
        Ok(())
    }

    fn load(&self) -> io::Result<Option<WindowPlace>> {
        Ok(*self.kept.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn save(&self, place: &WindowPlace) -> io::Result<()> {
        *self.kept.lock().unwrap_or_else(|e| e.into_inner()) = Some(*place);
        Ok(())
    }
}

/// A store in a folder: `window.toml` there, a few `key = value` lines.
#[derive(Debug, Clone)]
pub struct FolderStore {
    folder: PathBuf,
    wayland: bool,
}

impl FolderStore {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        FolderStore {
            folder: folder.into(),
            wayland: false,
        }
    }

    pub fn file(&self) -> PathBuf {
        self.folder.join(if self.wayland {
            "window-wayland.toml"
        } else {
            STATE_FILE
        })
    }
}

/// The file's text for a place.
pub fn place_to_text(place: &WindowPlace) -> String {
    format!(
        "# Liminal Xiu: where its window was last left (this OS account's)\n\
         x = {}\ny = {}\nw = {}\nh = {}\nmaximised = {}\ndpi = {}\n",
        place.x, place.y, place.w, place.h, place.maximised, place.dpi
    )
}

/// A place from the file's text; `None` when any of its values is missing or unreadable (without
/// `dpi`, say: the window then opens afresh).
pub fn place_from_text(text: &str) -> Option<WindowPlace> {
    parse_place(text, false)
}

fn parse_place(text: &str, wayland: bool) -> Option<WindowPlace> {
    let (mut x, mut y, mut w, mut h, mut maximised, mut dpi) = (None, None, None, None, None, None);
    for line in whole_lines(text) {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once('=')?;
        let value = value.trim();
        match key.trim() {
            "x" => x = value.parse::<i32>().ok(),
            "y" => y = value.parse::<i32>().ok(),
            "w" => w = value.parse::<u32>().ok(),
            "h" => h = value.parse::<u32>().ok(),
            "maximised" => maximised = value.parse::<bool>().ok(),
            "dpi" => dpi = value.parse::<u32>().ok().filter(|d| *d > 0),
            _ => {}
        }
    }
    if wayland {
        return Some(WindowPlace {
            x: 0,
            y: 0,
            w: w.filter(|n| *n > 0)?,
            h: h.filter(|n| *n > 0)?,
            maximised: maximised?,
            dpi: crate::geometry::BASE_DPI,
        });
    }
    Some(WindowPlace {
        x: x?,
        y: y?,
        w: w?,
        h: h?,
        maximised: maximised?,
        dpi: dpi?,
    })
}

fn wayland_text(place: WindowPlace) -> String {
    let logical = |n: u32| {
        (f64::from(n) / crate::geometry::scale_of(place.dpi))
            .round()
            .max(1.) as u32
    };
    format!(
        "w = {}\nh = {}\nmaximised = {}\n",
        logical(place.w),
        logical(place.h),
        place.maximised
    )
}

pub fn wayland_store(location: Option<StateLocation>) -> Box<dyn PlaceStore> {
    match location {
        Some(StateLocation::Folder(folder)) => Box::new(FolderStore {
            folder,
            wayland: true,
        }),
        _ => Box::new(MemoryStore::new()),
    }
}

/// The lines that have their end: the last of a file that was cut off can hold part of a value (a DPI of 14, not 144).
fn whole_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'))
}

fn scheme_line(line: &str) -> Option<&str> {
    value_line(line, "scheme")
}

fn value_line<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (key, value) = line.split_once('=')?;
    (key.trim() == name).then(|| value.trim().trim_matches('"'))
}

impl FolderStore {
    const MAX_BYTES: usize = 64 * 1024;

    fn read_state(&self) -> io::Result<Option<String>> {
        let file = match fs::File::open(self.file()) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let mut text = String::new();
        file.take(Self::MAX_BYTES as u64 + 1)
            .read_to_string(&mut text)?;
        if text.len() > Self::MAX_BYTES || text.contains('\0') {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if text.starts_with('\u{feff}') {
            text.remove(0);
        }
        Ok(Some(text))
    }

    // A missing file may be created. Never replace an existing one with
    // only the prefix we could parse, even on a scheme-only change.
    fn editable_state(&self) -> io::Result<String> {
        let Some(text) = self.read_state()? else {
            return Ok(String::new());
        };
        let mut placement = false;
        if !text.ends_with('\n') {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for line in text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let (key, _) = line.split_once('=').ok_or(io::ErrorKind::InvalidData)?;
            placement |= place_key(key.trim());
        }
        if placement && parse_place(&text, self.wayland).is_none() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(text)
    }

    fn load_words(&self, name: &str) -> io::Result<Option<String>> {
        let text = self.read_state()?.unwrap_or_default();
        let kept = whole_lines(&text).find_map(|line| value_line(line, name));
        Ok(kept.filter(|words| row_words(words)).map(str::to_owned))
    }

    /// The switch `name`, a line that somebody may have typed in, and often the last one without its end: it is read
    /// all the same (a value that was cut off is neither `on` nor `off`).
    fn load_switch(&self, name: &str) -> io::Result<Option<bool>> {
        let text = self.read_state()?.unwrap_or_default();
        let kept = text.lines().find_map(|line| value_line(line, name));
        Ok(kept.and_then(switch_value))
    }

    /// Puts `name = "words"` in the place of the line of that name. The others stay.
    fn save_words(&self, name: &str, words: &str) -> io::Result<()> {
        if !row_words(words) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.save_checked(name, words)
    }

    /// The same for words that were looked at: none of them ends the line or the quotes.
    fn save_checked(&self, name: &str, words: &str) -> io::Result<()> {
        let mut text = String::new();
        let kept = self.editable_state()?;
        for line in whole_lines(&kept).filter(|line| value_line(line, name).is_none()) {
            text.push_str(line);
            text.push('\n');
        }
        text.push_str(&format!("{name} = \"{words}\"\n"));
        self.write_state(text, None)
    }

    fn write_state(&self, mut text: String, scheme: Option<&str>) -> io::Result<()> {
        if let Some(name) = scheme {
            if name.is_empty()
                || name.len() > 32
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            text.push_str(&format!("scheme = \"{name}\"\n"));
        }
        if text.len() > Self::MAX_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        fs::create_dir_all(&self.folder)?;
        let file = self.file();
        let fresh = file.with_extension("toml.new");
        fs::write(&fresh, text)?;
        fs::rename(fresh, file)
    }
}

fn place_key(key: &str) -> bool {
    matches!(key, "x" | "y" | "w" | "h" | "maximised" | "dpi")
}

impl PlaceStore for FolderStore {
    fn load_tabs(&self) -> io::Result<Option<RowAt>> {
        // Somebody may have typed the line in, as with `effect` below.
        let text = self.read_state()?.unwrap_or_default();
        Ok(text
            .lines()
            .find_map(|line| value_line(line, "tabs"))
            .and_then(RowAt::named))
    }

    fn save_tabs(&self, at: RowAt) -> io::Result<()> {
        let mut text = String::new();
        for line in
            whole_lines(&self.editable_state()?).filter(|line| value_line(line, "tabs").is_none())
        {
            text.push_str(line);
            text.push('\n');
        }
        text.push_str(&format!("tabs = \"{}\"\n", at.name()));
        self.write_state(text, None)
    }

    fn load_right_click(&self) -> io::Result<Option<RightClick>> {
        let text = self.read_state()?.unwrap_or_default();
        Ok(text
            .lines()
            .find_map(|line| value_line(line, "right-click"))
            .and_then(RightClick::named))
    }

    fn save_right_click(&self, to: RightClick) -> io::Result<()> {
        self.save_words("right-click", to.name())
    }

    fn load_frames(&self) -> io::Result<Option<bool>> {
        self.load_switch("frames")
    }

    fn save_frames(&self, on: bool) -> io::Result<()> {
        self.save_words("frames", switch_word(on))
    }

    fn load_ask_quit(&self) -> io::Result<Option<bool>> {
        self.load_switch("ask-quit")
    }

    fn save_ask_quit(&self, on: bool) -> io::Result<()> {
        self.save_words("ask-quit", switch_word(on))
    }

    fn load_new_tabs(&self) -> io::Result<Option<NewTabs>> {
        let text = self.read_state()?.unwrap_or_default();
        Ok(text
            .lines()
            .find_map(|line| value_line(line, "new-tabs"))
            .and_then(NewTabs::named))
    }

    fn save_new_tabs(&self, to: NewTabs) -> io::Result<()> {
        self.save_words("new-tabs", to.name())
    }

    fn load_recent(&self) -> io::Result<Option<String>> {
        let text = self.read_state()?.unwrap_or_default();
        let kept = whole_lines(&text).find_map(|line| value_line(line, "recent"));
        Ok(kept
            .filter(|words| recent::is_kept(words))
            .map(str::to_owned))
    }

    fn save_recent(&self, words: &str) -> io::Result<()> {
        if !recent::is_kept(words) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.save_checked("recent", words)
    }

    fn load_places(&self) -> io::Result<Option<String>> {
        let text = self.read_state()?.unwrap_or_default();
        let kept = whole_lines(&text).find_map(|line| value_line(line, "places"));
        Ok(kept
            .filter(|words| recent::is_kept(words))
            .map(str::to_owned))
    }

    fn save_places(&self, words: &str) -> io::Result<()> {
        if !recent::is_kept(words) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.save_checked("places", words)
    }

    fn load_sites(&self) -> io::Result<Option<String>> {
        let text = self.read_state()?.unwrap_or_default();
        let kept = whole_lines(&text).find_map(|line| value_line(line, "sites"));
        Ok(kept
            .filter(|words| sites_words(words).is_ok())
            .map(str::to_owned))
    }

    fn save_sites(&self, words: &str) -> io::Result<()> {
        self.save_checked("sites", sites_words(words)?)
    }

    fn load_row(&self) -> io::Result<Option<String>> {
        self.load_words("row")
    }

    fn save_row(&self, row: &str) -> io::Result<()> {
        self.save_words("row", row)
    }

    fn load_opacity(&self) -> io::Result<Option<String>> {
        self.load_words("opacity")
    }

    fn save_opacity(&self, words: &str) -> io::Result<()> {
        self.save_words("opacity", words)
    }

    fn load_effect(&self) -> io::Result<Option<bool>> {
        self.load_switch("effect")
    }

    fn load_shell(&self) -> io::Result<Option<bool>> {
        self.load_switch("shell")
    }

    fn load_tip(&self) -> io::Result<Option<bool>> {
        self.load_switch("tip")
    }

    fn end_tip(&self) -> io::Result<()> {
        self.save_words("tip", "off")
    }

    fn load_scheme(&self) -> io::Result<Option<String>> {
        let text = self.read_state()?.unwrap_or_default();
        Ok(whole_lines(&text).find_map(scheme_line).map(str::to_owned))
    }

    fn save_scheme(&self, name: &str) -> io::Result<()> {
        let mut text = String::new();
        for line in whole_lines(&self.editable_state()?).filter(|line| scheme_line(line).is_none())
        {
            text.push_str(line);
            text.push('\n');
        }
        self.write_state(text, Some(name))
    }

    fn load(&self) -> io::Result<Option<WindowPlace>> {
        match self.read_state()? {
            Some(text) => {
                let place = parse_place(&text, self.wayland);
                if place.is_none() {
                    log::warn!("{} is unreadable: opening afresh", self.file().display());
                }
                Ok(place)
            }
            None => Ok(None),
        }
    }

    fn save(&self, place: &WindowPlace) -> io::Result<()> {
        let mut text = if self.wayland {
            wayland_text(*place)
        } else {
            place_to_text(place)
        };
        for line in whole_lines(&self.editable_state()?) {
            if let Some((key, _)) = line.split_once('=')
                && !place_key(key.trim())
                && !key.trim_start().starts_with('#')
            {
                text.push_str(line);
                text.push('\n');
            }
        }
        self.write_state(text, None)
    }
}

/// The registry value's text for a place: `x,y,w,h,maximised,dpi`, maximised as 0 or 1.
pub fn place_to_value(place: &WindowPlace) -> String {
    format!(
        "{},{},{},{},{},{}",
        place.x,
        place.y,
        place.w,
        place.h,
        u8::from(place.maximised),
        place.dpi
    )
}

/// A place from the registry value's text; `None` unless it is exactly six fields, each a plain
/// number of its kind (no spaces, no signs on sizes, maximised 0 or 1, a DPI above 0).
pub fn place_from_value(value: &str) -> Option<WindowPlace> {
    let fields: Vec<&str> = value.split(',').collect();
    let [x, y, w, h, maximised, dpi] = fields[..] else {
        return None;
    };
    let plain = |s: &str| {
        let digits = s.strip_prefix('-').unwrap_or(s);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    };
    if ![x, y, w, h, maximised, dpi].iter().all(|f| plain(f)) {
        return None;
    }
    Some(WindowPlace {
        x: x.parse().ok()?,
        y: y.parse().ok()?,
        w: w.parse().ok()?,
        h: h.parse().ok()?,
        maximised: match maximised {
            "0" => false,
            "1" => true,
            _ => return None,
        },
        dpi: dpi.parse().ok().filter(|d: &u32| *d > 0)?,
    })
}

/// The registry key the place is kept under, as [`RegistryStore`] needs it: one string value
/// read and written whole. HKCU\Software\Liminal\Xiu on Windows; an in-memory stand-in in tests.
pub trait Registry {
    /// The string value `name`, or `None` when there is none.
    fn read_string(&self, name: &str) -> io::Result<Option<String>>;
    /// Sets the string value `name` to `value` in one write.
    fn write_string(&self, name: &str, value: &str) -> io::Result<()>;
}

/// A store in the registry: the whole place in the one value [`REGISTRY_VALUE`], so a save is a
/// single write, never part of a place beside part of another.
#[derive(Debug)]
pub struct RegistryStore<R: Registry> {
    registry: R,
}

impl<R: Registry> RegistryStore<R> {
    pub fn new(registry: R) -> Self {
        RegistryStore { registry }
    }

    fn load_switch(&self, name: &str) -> io::Result<Option<bool>> {
        let kept = self.registry.read_string(name)?;
        Ok(kept.as_deref().and_then(switch_value))
    }
}

impl<R: Registry> PlaceStore for RegistryStore<R> {
    fn load_tabs(&self) -> io::Result<Option<RowAt>> {
        let kept = self.registry.read_string("tabs")?;
        Ok(kept.as_deref().and_then(RowAt::named))
    }

    fn save_tabs(&self, at: RowAt) -> io::Result<()> {
        self.registry.write_string("tabs", at.name())
    }

    fn load_right_click(&self) -> io::Result<Option<RightClick>> {
        let kept = self.registry.read_string("right-click")?;
        Ok(kept.as_deref().and_then(RightClick::named))
    }

    fn save_right_click(&self, to: RightClick) -> io::Result<()> {
        self.registry.write_string("right-click", to.name())
    }

    fn load_frames(&self) -> io::Result<Option<bool>> {
        self.load_switch("frames")
    }

    fn save_frames(&self, on: bool) -> io::Result<()> {
        self.registry.write_string("frames", switch_word(on))
    }

    fn load_ask_quit(&self) -> io::Result<Option<bool>> {
        self.load_switch("ask-quit")
    }

    fn save_ask_quit(&self, on: bool) -> io::Result<()> {
        self.registry.write_string("ask-quit", switch_word(on))
    }

    fn load_new_tabs(&self) -> io::Result<Option<NewTabs>> {
        let kept = self.registry.read_string("new-tabs")?;
        Ok(kept.as_deref().and_then(NewTabs::named))
    }

    fn save_new_tabs(&self, to: NewTabs) -> io::Result<()> {
        self.registry.write_string("new-tabs", to.name())
    }

    fn load_recent(&self) -> io::Result<Option<String>> {
        let kept = self.registry.read_string("recent")?;
        Ok(kept.filter(|words| recent::is_kept(words)))
    }

    fn save_recent(&self, words: &str) -> io::Result<()> {
        if !recent::is_kept(words) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.registry.write_string("recent", words)
    }

    fn load_places(&self) -> io::Result<Option<String>> {
        let kept = self.registry.read_string("places")?;
        Ok(kept.filter(|words| recent::is_kept(words)))
    }

    fn save_places(&self, words: &str) -> io::Result<()> {
        if !recent::is_kept(words) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.registry.write_string("places", words)
    }

    fn load_sites(&self) -> io::Result<Option<String>> {
        let kept = self.registry.read_string("sites")?;
        Ok(kept.filter(|words| sites_words(words).is_ok()))
    }

    fn save_sites(&self, words: &str) -> io::Result<()> {
        self.registry.write_string("sites", sites_words(words)?)
    }

    fn load_row(&self) -> io::Result<Option<String>> {
        let kept = self.registry.read_string("row")?;
        Ok(kept.filter(|row| row_words(row)))
    }

    fn save_row(&self, row: &str) -> io::Result<()> {
        if !row_words(row) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.registry.write_string("row", row)
    }

    fn load_opacity(&self) -> io::Result<Option<String>> {
        let kept = self.registry.read_string("opacity")?;
        Ok(kept.filter(|words| row_words(words)))
    }

    fn save_opacity(&self, words: &str) -> io::Result<()> {
        if !row_words(words) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.registry.write_string("opacity", words)
    }

    fn load_effect(&self) -> io::Result<Option<bool>> {
        self.load_switch("effect")
    }

    fn load_shell(&self) -> io::Result<Option<bool>> {
        self.load_switch("shell")
    }

    fn load_tip(&self) -> io::Result<Option<bool>> {
        self.load_switch("tip")
    }

    fn end_tip(&self) -> io::Result<()> {
        self.registry.write_string("tip", "off")
    }

    fn load_scheme(&self) -> io::Result<Option<String>> {
        self.registry.read_string("scheme")
    }

    fn save_scheme(&self, name: &str) -> io::Result<()> {
        self.registry.write_string("scheme", name)
    }

    fn load(&self) -> io::Result<Option<WindowPlace>> {
        let Some(value) = self.registry.read_string(REGISTRY_VALUE)? else {
            return Ok(None);
        };
        let place = place_from_value(&value);
        if place.is_none() {
            log::warn!("the kept place {value:?} is unreadable: opening afresh");
        }
        Ok(place)
    }

    fn save(&self, place: &WindowPlace) -> io::Result<()> {
        self.registry
            .write_string(REGISTRY_VALUE, &place_to_value(place))
    }
}

/// Where the window's place is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateLocation {
    /// A folder (`LIMINAL_XIU_STATE`, or the XDG state folder's `liminal-xiu`).
    Folder(PathBuf),
    /// HKCU\Software\Liminal\Xiu (Windows).
    Registry,
}

/// Where the place is kept, from the environment (`env` looks a variable up). `None` when there
/// is nowhere (no LIMINAL_XIU_STATE, not Windows, and neither XDG_STATE_HOME nor HOME).
pub fn state_location(env: impl Fn(&str) -> Option<OsString>) -> Option<StateLocation> {
    if let Some(folder) = env(STATE_ENV).filter(|v| !v.is_empty()) {
        return Some(StateLocation::Folder(PathBuf::from(folder)));
    }
    if cfg!(windows) {
        return Some(StateLocation::Registry);
    }
    xdg_state_folder(&env).map(StateLocation::Folder)
}

/// `$XDG_STATE_HOME/liminal-xiu`, or `$HOME/.local/state/liminal-xiu` when XDG_STATE_HOME is
/// unset or not absolute (as the XDG base directory specification says).
pub fn xdg_state_folder(env: &impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(xdg) = env("XDG_STATE_HOME").map(PathBuf::from)
        && xdg.is_absolute()
    {
        return Some(xdg.join("liminal-xiu"));
    }
    let home = env("HOME").filter(|v| !v.is_empty())?;
    Some(Path::new(&home).join(".local/state/liminal-xiu"))
}

/// The store for a location (`None`: in memory, so nothing is kept).
pub fn open_store(location: Option<StateLocation>) -> Box<dyn PlaceStore> {
    match location {
        Some(StateLocation::Folder(folder)) => Box::new(FolderStore::new(folder)),
        #[cfg(windows)]
        Some(StateLocation::Registry) => Box::new(RegistryStore::new(hkcu::XiuKey)),
        #[cfg(not(windows))]
        Some(StateLocation::Registry) => Box::new(MemoryStore::new()),
        None => Box::new(MemoryStore::new()),
    }
}

#[cfg(windows)]
mod hkcu {
    //! HKCU\Software\Liminal\Xiu itself: REG_SZ values read and written whole. Never used by
    //! tests (they use an in-memory [`Registry`]).
    use super::{REGISTRY_KEY, Registry};
    use std::io;
    use std::ptr;
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
        RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW,
    };

    pub struct XiuKey;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn check(code: WIN32_ERROR) -> io::Result<()> {
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code as i32))
        }
    }

    impl Registry for XiuKey {
        fn read_string(&self, name: &str) -> io::Result<Option<String>> {
            let key = wide(REGISTRY_KEY);
            let name = wide(name);
            let mut buffer: Vec<u16> = vec![0; 64];
            loop {
                let mut size = (buffer.len() * 2) as u32;
                // SAFETY: the strings are NUL-terminated UTF-16 and live across the call; the
                // buffer is valid for writes of `size` bytes.
                let code = unsafe {
                    RegGetValueW(
                        HKEY_CURRENT_USER,
                        key.as_ptr(),
                        name.as_ptr(),
                        RRF_RT_REG_SZ,
                        ptr::null_mut(),
                        buffer.as_mut_ptr().cast(),
                        &mut size,
                    )
                };
                if code == ERROR_FILE_NOT_FOUND {
                    return Ok(None);
                }
                if code == ERROR_MORE_DATA && buffer.len() < 4096 {
                    buffer.resize((size as usize).div_ceil(2) + 1, 0);
                    continue;
                }
                check(code)?;
                let chars = (size as usize / 2).min(buffer.len());
                let text = &buffer[..chars];
                let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
                return Ok(Some(String::from_utf16_lossy(&text[..end])));
            }
        }

        fn write_string(&self, name: &str, value: &str) -> io::Result<()> {
            let key_name = wide(REGISTRY_KEY);
            let mut key: HKEY = ptr::null_mut();
            // SAFETY: the key name is NUL-terminated UTF-16; `key` receives the opened handle.
            check(unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    key_name.as_ptr(),
                    0,
                    ptr::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_READ | KEY_WRITE,
                    ptr::null(),
                    &mut key,
                    ptr::null_mut(),
                )
            })?;
            let name = wide(name);
            let data = wide(value);
            // SAFETY: `key` is open for writing; the name is NUL-terminated; the data is the
            // value's UTF-16 with its terminating NUL, its length in bytes.
            let code = unsafe {
                RegSetValueExW(
                    key,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            };
            // SAFETY: `key` was opened above and is closed once.
            unsafe { RegCloseKey(key) };
            check(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn wayland_only_persists_logical_size_and_maximised() {
        let text = wayland_text(WindowPlace {
            x: -1100,
            y: 75,
            w: 1500,
            h: 900,
            dpi: 144,
            maximised: true,
        });
        assert_eq!(text, "w = 1000\nh = 600\nmaximised = true\n");
        assert_eq!(
            parse_place(&text, true),
            Some(WindowPlace {
                x: 0,
                y: 0,
                w: 1000,
                h: 600,
                dpi: 96,
                maximised: true
            })
        );
        assert_eq!(place_from_text(&text), None);
        assert_eq!(parse_place("w = 100\nh = 200", true), None);
    }

    fn place() -> WindowPlace {
        WindowPlace {
            x: -1500,
            y: 42,
            w: 1280,
            h: 800,
            maximised: true,
            dpi: 144,
        }
    }

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |k| map.get(k).cloned()
    }

    /// A fresh folder under the system's temp folder, removed when dropped.
    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "xiu-state-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&path);
            TempFolder(path)
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The registry key in memory: its string values, each write noted, a write refused on ask.
    #[derive(Default)]
    struct InMemoryRegistry {
        values: RefCell<HashMap<String, String>>,
        writes: RefCell<Vec<(String, String)>>,
        refuse_writes: bool,
    }

    impl Registry for InMemoryRegistry {
        fn read_string(&self, name: &str) -> io::Result<Option<String>> {
            Ok(self.values.borrow().get(name).cloned())
        }

        fn write_string(&self, name: &str, value: &str) -> io::Result<()> {
            if self.refuse_writes {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "refused"));
            }
            self.writes.borrow_mut().push((name.into(), value.into()));
            self.values.borrow_mut().insert(name.into(), value.into());
            Ok(())
        }
    }

    #[test]
    fn window_moves_and_demo_changes_preserve_each_other() {
        let temp = TempFolder::new();
        let folder = FolderStore::new(&temp.0);
        let registry = RegistryStore::new(InMemoryRegistry::default());
        for store in [&folder as &dyn PlaceStore, &registry] {
            assert_eq!(store.load_scheme().unwrap(), None);
            store.save_scheme("ball").unwrap();
            store.save(&place()).unwrap();
            assert_eq!(store.load_scheme().unwrap().as_deref(), Some("ball"));
            store.save_scheme("none").unwrap();
            assert_eq!(store.load_scheme().unwrap().as_deref(), Some("none"));
            assert_eq!(store.load().unwrap(), Some(place()));
        }
    }

    #[test]
    fn the_rows_setting_is_kept_beside_the_place_and_the_scheme_in_every_store() {
        let temp = TempFolder::new();
        let folder = FolderStore::new(&temp.0);
        let registry = RegistryStore::new(InMemoryRegistry::default());
        let memory = MemoryStore::new();
        for store in [&folder as &dyn PlaceStore, &registry, &memory] {
            assert_eq!(store.load_row().unwrap(), None);
            store.save_row("classic load date time host").unwrap();
            store.save(&place()).unwrap();
            store.save_scheme("ball").unwrap();
            assert_eq!(
                store.load_row().unwrap().as_deref(),
                Some("classic load date time host")
            );
            // the newest is the one kept, and neither of the others is touched by it
            store.save_row("vivid").unwrap();
            assert_eq!(store.load_row().unwrap().as_deref(), Some("vivid"));
            assert_eq!(store.load_scheme().unwrap().as_deref(), Some("ball"));
            assert_eq!(store.load().unwrap(), Some(place()));
            // Only a few lower-case words are kept: nothing that could be more than a list of names.
            let long = "a".repeat(257);
            for bad in [
                "",
                "Vivid",
                "vivid\nx = 1",
                "vivid \"host\"",
                "a=b",
                long.as_str(),
            ] {
                assert!(store.save_row(bad).is_err(), "{bad:?}");
            }
            assert_eq!(store.load_row().unwrap().as_deref(), Some("vivid"));
        }
        // The file has one line for it, and what is there that is no such list is not taken for one.
        let text = fs::read_to_string(folder.file()).unwrap();
        assert_eq!(text.matches("row = ").count(), 1);
        assert!(text.contains("row = \"vivid\"\n") && text.contains("scheme = \"ball\"\n"));
        fs::write(folder.file(), text.replace("\"vivid\"", "\"VIVID; x\"")).unwrap();
        assert_eq!(folder.load_row().unwrap(), None);
        assert_eq!(folder.load_scheme().unwrap().as_deref(), Some("ball"));
        let kept = InMemoryRegistry::default();
        kept.values
            .borrow_mut()
            .insert("row".into(), "Not\u{1b}Words".into());
        assert_eq!(RegistryStore::new(kept).load_row().unwrap(), None);
        // A store that keeps no such setting has none, and takes one without keeping it.
        struct Bare;
        impl PlaceStore for Bare {
            fn load(&self) -> io::Result<Option<WindowPlace>> {
                Ok(None)
            }
            fn save(&self, _: &WindowPlace) -> io::Result<()> {
                Ok(())
            }
            fn load_scheme(&self) -> io::Result<Option<String>> {
                Ok(None)
            }
            fn save_scheme(&self, _: &str) -> io::Result<()> {
                Ok(())
            }
        }
        Bare.save_row("vivid").unwrap();
        assert_eq!(Bare.load_row().unwrap(), None);
    }

    #[test]
    fn the_place_of_the_row_and_the_opacity_are_kept_beside_the_rest_in_every_store() {
        let temp = TempFolder::new();
        let folder = FolderStore::new(&temp.0);
        let registry = RegistryStore::new(InMemoryRegistry::default());
        let memory = MemoryStore::new();
        for store in [&folder as &dyn PlaceStore, &registry, &memory] {
            assert_eq!(store.load_tabs().unwrap(), None);
            assert_eq!(store.load_opacity().unwrap(), None);
            assert_eq!(store.load_right_click().unwrap(), None);
            store.save_right_click(RightClick::Menu).unwrap();
            store.save_right_click(RightClick::Program).unwrap();
            assert_eq!(store.load_frames().unwrap(), None);
            store.save_frames(true).unwrap();
            assert_eq!(store.load_frames().unwrap(), Some(true));
            store.save_frames(false).unwrap();
            assert_eq!(store.load_ask_quit().unwrap(), None);
            store.save_ask_quit(false).unwrap();
            store.save_ask_quit(true).unwrap();
            assert_eq!(store.load_new_tabs().unwrap(), None);
            assert_eq!(store.load_recent().unwrap(), None);
            store.save_new_tabs(NewTabs::Page).unwrap();
            store.save_new_tabs(NewTabs::Default).unwrap();
            store.save_recent("on").unwrap();
            store.save_recent("on p:Work%20A f:C:%5ca").unwrap();
            assert!(store.save_recent("on\"\nx = 1").is_err());
            assert_eq!(store.load_places().unwrap(), None);
            store.save_places(":/a%20b :C%3a/").unwrap();
            assert!(store.save_places(":/a\"\nx = 1").is_err());
            store.save_opacity("70 cells").unwrap();
            store.save_tabs(RowAt::Bottom).unwrap();
            store.save_tabs(RowAt::Top).unwrap();
            store.save_row("vivid").unwrap();
            store.save(&place()).unwrap();
            store.save_scheme("ball").unwrap();
            assert_eq!(store.load_tabs().unwrap(), Some(RowAt::Top));
            assert_eq!(store.load_opacity().unwrap().as_deref(), Some("70 cells"));
            store.save_opacity("85").unwrap();
            assert!(store.save_opacity("85\nx = 1").is_err());
            store.save_tabs(RowAt::Bottom).unwrap();
            assert_eq!(store.load_tabs().unwrap(), Some(RowAt::Bottom));
            assert_eq!(store.load_opacity().unwrap().as_deref(), Some("85"));
            let right = store.load_right_click().unwrap();
            assert_eq!(right, Some(RightClick::Program));
            assert_eq!(store.load_frames().unwrap(), Some(false));
            assert_eq!(store.load_ask_quit().unwrap(), Some(true));
            assert_eq!(store.load_new_tabs().unwrap(), Some(NewTabs::Default));
            let recent = store.load_recent().unwrap();
            assert_eq!(recent.as_deref(), Some("on p:Work%20A f:C:%5ca"));
            let places = store.load_places().unwrap();
            assert_eq!(places.as_deref(), Some(":/a%20b :C%3a/"));
            assert_eq!(store.load_row().unwrap().as_deref(), Some("vivid"));
            assert_eq!(store.load_scheme().unwrap().as_deref(), Some("ball"));
            assert_eq!(store.load().unwrap(), Some(place()));
        }
        let text = fs::read_to_string(folder.file()).unwrap();
        assert_eq!(text.matches("opacity = ").count(), 1);
        assert_eq!(text.matches("\ntabs = ").count(), 1);
        assert_eq!(text.matches("new-tabs = ").count(), 1);
        assert_eq!(text.matches("right-click = ").count(), 1);
        assert_eq!(text.matches("frames = ").count(), 1);
        assert_eq!(text.matches("recent = ").count(), 1);
        // As somebody types it in, and a word that is no place.
        for (line, at) in [
            ("tabs = top", Some(RowAt::Top)),
            ("tabs = \"bottom\"\n", Some(RowAt::Bottom)),
            ("tabs = left\n", None),
        ] {
            fs::write(folder.file(), line).unwrap();
            assert_eq!(folder.load_tabs().unwrap(), at, "{line:?}");
        }
        for (line, to) in [
            ("right-click = program", Some(RightClick::Program)),
            ("right-click = \"menu\"\n", Some(RightClick::Menu)),
            ("right-click = both\n", None),
        ] {
            fs::write(folder.file(), line).unwrap();
            assert_eq!(folder.load_right_click().unwrap(), to, "{line:?}");
        }
    }

    /// The list decides which addresses Xiu fetches itself, so nothing but hosts comes out of a store.
    #[test]
    fn the_sites_are_kept_beside_the_rest_in_every_store_and_only_as_hosts() {
        let temp = TempFolder::new();
        let folder = FolderStore::new(&temp.0);
        let registry = RegistryStore::new(InMemoryRegistry::default());
        let memory = MemoryStore::new();
        for store in [&folder as &dyn PlaceStore, &registry, &memory] {
            assert_eq!(store.load_sites().unwrap(), None);
            store.save_sites("a.test b.test").unwrap();
            store.save(&place()).unwrap();
            assert_eq!(
                store.load_sites().unwrap().as_deref(),
                Some("a.test b.test")
            );
            // Emptied is not the same as never kept.
            store.save_sites("-").unwrap();
            assert_eq!(store.load_sites().unwrap().as_deref(), Some("-"));
            for bad in ["", "a.test\"\nx = 1", "http://a.test", "ada@a.test"] {
                assert!(store.save_sites(bad).is_err(), "{bad:?}");
            }
            assert_eq!(store.load().unwrap(), Some(place()));
        }
        let text = fs::read_to_string(folder.file()).unwrap();
        fs::write(folder.file(), text.replace("\"-\"", "\"a.test/x\"")).unwrap();
        assert_eq!(folder.load_sites().unwrap(), None);
        registry.registry.write_string("sites", "a.test/x").unwrap();
        assert_eq!(registry.load_sites().unwrap(), None);
    }

    #[test]
    fn the_effect_is_read_beside_the_place_and_the_scheme_and_kept_by_both() {
        let temp = TempFolder::new();
        let folder = FolderStore::new(&temp.0);
        assert_eq!(folder.load_effect().unwrap(), None, "nothing kept: on");
        fs::create_dir_all(&temp.0).unwrap();
        fs::write(folder.file(), "effect = \"off\"\n").unwrap();
        assert_eq!(folder.load_effect().unwrap(), Some(false));
        // a move of the window and a change of the scheme keep it
        folder.save(&place()).unwrap();
        folder.save_scheme("ball").unwrap();
        assert_eq!(folder.load_effect().unwrap(), Some(false));
        assert_eq!(folder.load().unwrap(), Some(place()));
        assert_eq!(folder.load_scheme().unwrap().as_deref(), Some("ball"));
        fs::write(folder.file(), "effect = on\n").unwrap();
        assert_eq!(folder.load_effect().unwrap(), Some(true));
        // typed in as the last line, without its end, and in Windows' line ends
        fs::write(folder.file(), "scheme = \"ball\"\neffect = \"off\"").unwrap();
        assert_eq!(folder.load_effect().unwrap(), Some(false));
        fs::write(folder.file(), "effect = \"off\"\r\nscheme = \"ball\"\r\n").unwrap();
        assert_eq!(folder.load_effect().unwrap(), Some(false));
        fs::write(folder.file(), "effect = \"of").unwrap();
        assert_eq!(folder.load_effect().unwrap(), None, "cut off: on");
        fs::write(folder.file(), "effect = \"sometimes\"\n").unwrap();
        assert_eq!(
            folder.load_effect().unwrap(),
            None,
            "neither on nor off: on"
        );
        let registry = InMemoryRegistry::default();
        assert_eq!(RegistryStore::new(registry).load_effect().unwrap(), None);
        let registry = InMemoryRegistry::default();
        registry
            .values
            .borrow_mut()
            .insert("effect".into(), "off".into());
        assert_eq!(
            RegistryStore::new(registry).load_effect().unwrap(),
            Some(false)
        );
        assert_eq!(MemoryStore::new().load_effect().unwrap(), None);
    }

    #[test]
    fn the_shell_at_the_start_and_the_end_of_its_tip_are_kept_beside_the_rest() {
        let temp = TempFolder::new();
        let folder = FolderStore::new(&temp.0);
        let registry = RegistryStore::new(InMemoryRegistry::default());
        let memory = MemoryStore::new();
        for store in [&folder as &dyn PlaceStore, &registry, &memory] {
            // what was kept before there was such a setting says nothing of it
            store.save(&place()).unwrap();
            store.save_scheme("ball").unwrap();
            assert_eq!(store.load_shell().unwrap(), None);
            assert_eq!(store.load_tip().unwrap(), None);
            store.end_tip().unwrap();
            store.end_tip().unwrap();
            assert_eq!(store.load_tip().unwrap(), Some(false));
            assert_eq!(store.load().unwrap(), Some(place()));
            assert_eq!(store.load_scheme().unwrap().as_deref(), Some("ball"));
        }
        let text = fs::read_to_string(folder.file()).unwrap();
        assert_eq!(text.matches("tip = ").count(), 1);
        for (line, shell) in [
            ("shell = \"on\"", Some(true)),
            ("shell = off\r\n", Some(false)),
            ("shell = perhaps\n", None),
        ] {
            fs::write(folder.file(), format!("{text}{line}")).unwrap();
            assert_eq!(folder.load_shell().unwrap(), shell, "{line:?}");
            assert_eq!(folder.load_tip().unwrap(), Some(false));
        }
        registry.registry.write_string("shell", "on").unwrap();
        assert_eq!(registry.load_shell().unwrap(), Some(true));
    }

    #[test]
    fn the_memory_store_keeps_a_place_and_gives_it_back() {
        let store = MemoryStore::new();
        assert_eq!(store.load().unwrap(), None);
        store.save(&place()).unwrap();
        assert_eq!(store.load().unwrap(), Some(place()));
        let moved = WindowPlace {
            x: 3,
            maximised: false,
            ..place()
        };
        store.save(&moved).unwrap();
        assert_eq!(store.load().unwrap(), Some(moved));
    }

    #[test]
    fn liminal_xiu_state_names_the_folder_the_place_is_kept_in() {
        let temp = TempFolder::new();
        let env = env_of(&[
            (STATE_ENV, temp.0.to_str().unwrap()),
            ("XDG_STATE_HOME", "/elsewhere"),
            ("HOME", "/home/someone"),
        ]);
        let location = state_location(env);
        assert_eq!(location, Some(StateLocation::Folder(temp.0.clone())));
        let store = open_store(location);
        assert_eq!(store.load().unwrap(), None, "nothing kept yet");
        store.save(&place()).unwrap();
        assert!(temp.0.join(STATE_FILE).is_file());
        // a new store on the same folder (the next run) finds it
        let again = open_store(state_location(env_of(&[(
            STATE_ENV,
            temp.0.to_str().unwrap(),
        )])));
        assert_eq!(again.load().unwrap(), Some(place()));
        assert!(!temp.0.join("window.toml.new").exists());
    }

    #[test]
    fn without_liminal_xiu_state_the_os_place_is_used() {
        let env = env_of(&[("XDG_STATE_HOME", "/xdg/state"), ("HOME", "/home/someone")]);
        if cfg!(windows) {
            assert_eq!(state_location(env), Some(StateLocation::Registry));
        } else {
            assert_eq!(
                state_location(env),
                Some(StateLocation::Folder(PathBuf::from(
                    "/xdg/state/liminal-xiu"
                )))
            );
        }
        // an empty LIMINAL_XIU_STATE is as good as none
        let empty = env_of(&[(STATE_ENV, ""), ("HOME", "/home/someone")]);
        assert_ne!(
            state_location(empty),
            Some(StateLocation::Folder("".into()))
        );
    }

    #[cfg(unix)] // "/xdg/state" is not an absolute path on Windows, where XDG is not used
    #[test]
    fn the_xdg_state_folder_follows_the_specification() {
        let xdg = env_of(&[("XDG_STATE_HOME", "/xdg/state"), ("HOME", "/home/someone")]);
        assert_eq!(
            xdg_state_folder(&xdg),
            Some(PathBuf::from("/xdg/state/liminal-xiu"))
        );
        // a relative XDG_STATE_HOME is ignored
        let relative = env_of(&[("XDG_STATE_HOME", "state"), ("HOME", "/home/someone")]);
        assert_eq!(
            xdg_state_folder(&relative),
            Some(Path::new("/home/someone").join(".local/state/liminal-xiu"))
        );
        assert_eq!(xdg_state_folder(&env_of(&[])), None);
    }

    #[test]
    fn the_file_round_trips_and_refuses_a_half_written_one() {
        let text = place_to_text(&place());
        assert!(text.contains("x = -1500") && text.contains("maximised = true"));
        assert!(text.contains("dpi = 144"));
        assert_eq!(place_from_text(&text), Some(place()));
        assert_eq!(place_from_text("x = 1\ny = 2\nw = 3\n"), None);
        assert_eq!(
            place_from_text("x = 1\ny = 2\nw = -3\nh = 4\nmaximised = false\ndpi = 96"),
            None
        );
        // kept before the DPI was: opens afresh once
        assert_eq!(
            place_from_text("x = 1\ny = 2\nw = 3\nh = 4\nmaximised = false"),
            None
        );
    }

    #[test]
    fn an_unreadable_file_opens_afresh() {
        let temp = TempFolder::new();
        fs::create_dir_all(&temp.0).unwrap();
        fs::write(temp.0.join(STATE_FILE), "garbage").unwrap();
        assert_eq!(FolderStore::new(&temp.0).load().unwrap(), None);
    }

    #[test]
    fn a_file_cut_off_or_no_longer_text_is_never_replaced_with_defaults() {
        let temp = TempFolder::new();
        for wayland in [false, true] {
            let mut store = FolderStore::new(&temp.0);
            store.wayland = wayland;
            store.save(&place()).unwrap();
            store.save_scheme("ball").unwrap();
            let kept = store.load().unwrap().unwrap();
            let whole = fs::read(store.file()).unwrap();
            for cut in 0..whole.len() {
                fs::write(store.file(), &whole[..cut]).unwrap();
                let place = store.load().unwrap();
                assert!(place.is_none_or(|p| p == kept), "{cut}: {place:?}");
                assert_eq!(store.load_scheme().unwrap(), None, "{cut}");
            }
            for broken in [
                &[0xff, 0xfe, b'\n'][..],
                &[0; 64],
                b"x = \xc3",
                b"",
                b"w = 7\n",
                b"scheme = \"ba",
                &vec![b'x'; FolderStore::MAX_BYTES + 1],
            ] {
                fs::write(store.file(), broken).unwrap();
                assert!(!matches!(store.load(), Ok(Some(_))));
                assert!(store.save(&place()).is_err());
                assert!(store.save_scheme("ball").is_err());
                assert_eq!(fs::read(store.file()).unwrap(), broken);
            }
        }
    }

    #[test]
    fn a_window_file_over_the_limit_is_not_read_in_part() {
        let temp = TempFolder::new();
        let store = FolderStore::new(&temp.0);
        fs::create_dir_all(&temp.0).unwrap();
        let mut text = String::from("scheme = \"ball\"\n");
        text.push_str(&"#\n".repeat(FolderStore::MAX_BYTES / 2));
        fs::write(store.file(), &text).unwrap();
        assert!(store.load_scheme().is_err());
        assert!(store.save_scheme("none").is_err());
        assert_eq!(fs::read_to_string(store.file()).unwrap(), text);
    }

    #[test]
    fn a_bom_and_unknown_window_keys_survive_both_edits() {
        let temp = TempFolder::new();
        let store = FolderStore::new(&temp.0);
        fs::create_dir_all(&temp.0).unwrap();
        fs::write(store.file(), "\u{feff}scheme = \"ball\"\nfuture = \"ok\"\n").unwrap();
        assert_eq!(store.load_scheme().unwrap().as_deref(), Some("ball"));
        store.save(&place()).unwrap();
        store.save_scheme("none").unwrap();
        assert!(
            fs::read_to_string(store.file())
                .unwrap()
                .contains("future = \"ok\"\n")
        );
        assert_eq!(store.load().unwrap(), Some(place()));
    }

    #[test]
    fn a_write_that_fails_or_was_cut_off_leaves_the_file_kept_before() {
        let temp = TempFolder::new();
        let store = FolderStore::new(&temp.0);
        store.save(&place()).unwrap();
        let moved = WindowPlace { x: 7, ..place() };
        let fresh = temp.0.join("window.toml.new");
        // a folder in the way of the new file refuses the write on both systems
        fs::create_dir(&fresh).unwrap();
        assert!(store.save(&moved).is_err() && store.save_scheme("ball").is_err());
        assert_eq!(store.load().unwrap(), Some(place()));
        fs::remove_dir(&fresh).unwrap();
        // what a run that was ended half way left there is no hindrance
        fs::write(&fresh, "x = 7\ny").unwrap();
        assert_eq!(store.load().unwrap(), Some(place()));
        store.save(&moved).unwrap();
        assert_eq!(store.load().unwrap(), Some(moved));
        assert!(!fresh.exists());
    }

    #[test]
    fn the_registry_value_round_trips_a_whole_place() {
        assert_eq!(place_to_value(&place()), "-1500,42,1280,800,1,144");
        assert_eq!(place_from_value("-1500,42,1280,800,1,144"), Some(place()));
        for v in [-32000, -1, 0, 1920, i32::MIN, i32::MAX] {
            let p = WindowPlace {
                x: v,
                y: v,
                maximised: false,
                ..place()
            };
            assert_eq!(place_from_value(&place_to_value(&p)), Some(p));
        }
    }

    #[test]
    fn a_partial_or_mixed_registry_value_is_refused() {
        for bad in [
            "",
            "-1500,42,1280,800,1", // a field short (written before the DPI, or cut off)
            "-1500,42,1280,800,1,144,9", // a field over
            "-1500,42,1280,-800,1,144", // a negative size
            "-1500,42,1280,800,2,144", // maximised neither 0 nor 1
            "-1500,42,1280,800,true,144",
            "-1500,42,1280,800,1,0", // no DPI
            "-1500, 42,1280,800,1,144",
            "+1,42,1280,800,1,144",
            "-1500,42,12a0,800,1,144",
            "-1500,42,99999999999,800,1,144",
            "-,42,1280,800,1,144",
        ] {
            assert_eq!(place_from_value(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_registry_store_keeps_the_place_in_one_write() {
        let store = RegistryStore::new(InMemoryRegistry::default());
        assert_eq!(store.load().unwrap(), None, "nothing kept yet");
        store.save(&place()).unwrap();
        assert_eq!(
            *store.registry.writes.borrow(),
            vec![(
                REGISTRY_VALUE.to_string(),
                "-1500,42,1280,800,1,144".to_string()
            )],
            "the whole place in one value, written once"
        );
        assert_eq!(store.load().unwrap(), Some(place()));
        let moved = WindowPlace {
            x: 7,
            maximised: false,
            ..place()
        };
        store.save(&moved).unwrap();
        assert_eq!(store.load().unwrap(), Some(moved));
        assert_eq!(store.registry.writes.borrow().len(), 2);
    }

    #[test]
    fn a_refused_registry_write_leaves_the_place_kept_before() {
        let registry = InMemoryRegistry::default();
        registry
            .values
            .borrow_mut()
            .insert(REGISTRY_VALUE.into(), place_to_value(&place()));
        let store = RegistryStore::new(InMemoryRegistry {
            refuse_writes: true,
            ..registry
        });
        let moved = WindowPlace { x: 7, ..place() };
        assert!(store.save(&moved).is_err());
        assert_eq!(store.load().unwrap(), Some(place()));
    }

    #[test]
    fn an_unreadable_registry_value_opens_afresh() {
        let registry = InMemoryRegistry::default();
        registry
            .values
            .borrow_mut()
            .insert(REGISTRY_VALUE.into(), "-1500,42,1280".into());
        assert_eq!(RegistryStore::new(registry).load().unwrap(), None);
    }

    #[test]
    fn nowhere_to_keep_it_falls_back_to_memory() {
        let store = open_store(None);
        store.save(&place()).unwrap();
        assert_eq!(store.load().unwrap(), Some(place()));
    }
}

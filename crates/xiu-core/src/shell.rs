//! Xiu's text shell, without a window: the banner, the prompt and the line typed at it, the
//! lines shown before (the scrollback), the built-in commands, and what the grid shows of all of
//! it ([`Shell::view`]). The window hands it keys and draws its view; everything here is plain
//! Rust, tested without a window.

use std::borrow::Cow;
use std::cell::{Ref, RefCell};
use std::collections::VecDeque;

use crate::line::{History, LineEditor};
use crate::text::{grapheme_width, wrap, wrap_rows_only};
use crate::title::APP_TITLE;
use unicode_segmentation::UnicodeSegmentation;

/// What the prompt shows before the line typed: Liminal's sign.
pub const PROMPT: &str = "λ ";

/// The most lines the scrollback keeps; the oldest goes first.
pub const SCROLLBACK_LINES: usize = 5000;

/// The most characters the line at the prompt holds: what is typed or pasted past it is not taken,
/// and a line says so.
pub const MAX_LINE_CHARS: usize = 4096;

/// The most characters one paste brings: the rest is not taken, and a line says so.
pub const MAX_PASTE_CHARS: usize = 65_536;

/// A tab in pasted text becomes spaces to the next multiple of this many columns of its line.
pub const TAB_COLUMNS: usize = 8;

/// What `scheme list` says beside the default choice.
pub use xiu_command::DEFAULT_MARK;

mod commands;
pub use commands::{commands, help_lines, register_keyboard};

/// A window-local subscription to one profile's appearance. It follows
/// renames, expires on deletion and grants no access to a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleId(u64);

/// Where a command comes from. Only a hand may decide what a profile starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// Another program, through `xiu`. Also whatever does not say what it is.
    Outside,
    /// The line, or a part of it, was pasted.
    Pasted,
    /// Typed at the prompt and entered there, or chosen in the settings.
    Hand,
}

/// What the shell says about itself and where it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellInfo {
    /// Xiu's version, as it is shown.
    pub version: String,
    /// The renderer drawing it ("Vulkan", "OpenGL").
    pub renderer: String,
    /// The graphics adapter the renderer runs on, when it says.
    pub adapter: String,
    /// The OS account it runs as.
    pub account: String,
}

/// The kind of a line, for its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    /// The first line: "Liminal 修 <version>" (the renderer is the `backend` command's).
    Banner,
    /// A line as it was entered at the prompt.
    Input,
    /// What a command printed.
    Output,
    /// What went wrong (an unknown command).
    Error,
}

/// One line of the scrollback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub kind: LineKind,
}

/// A key the shell acts on (the window maps its keyboard to these).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// Text typed (one character, or what an input method committed).
    Text(String),
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Enter,
    Up,
    Down,
    PageUp,
    PageDown,
}

/// What follows a key or a scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Nothing changed.
    None,
    /// What is shown changed: draw again.
    Redraw,
    /// `exit` was entered: close the window.
    Exit,
}

/// One row of the grid as shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewRow {
    pub text: String,
    pub kind: LineKind,
}

/// Where the cursor is drawn: its row and column on the grid, and how many columns it covers (2
/// on a wide character).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    pub width: usize,
}

/// A stretch of a row that is underlined: the text an input method is composing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Underline {
    pub row: usize,
    pub col: usize,
    pub width: usize,
}

/// What the grid shows: its rows from the top (no more than the grid has, fewer when there is
/// less to show), the cursor when it is in sight, and the stretches underlined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub rows: Vec<ViewRow>,
    pub cursor: Option<Cursor>,
    pub underlines: Vec<Underline>,
}

/// The shell.
#[derive(Clone, Debug)]
pub struct Shell {
    info: ShellInfo,
    lines: VecDeque<Line>,
    editor: LineEditor,
    history: History,
    /// The text an input method is composing at the cursor, not yet typed.
    preedit: String,
    /// The input method's caret, a byte offset in `preedit`.
    preedit_caret: usize,
    /// How many rows the view is scrolled back from the bottom.
    scroll: usize,
    /// The grid's size, in columns and rows.
    grid: (usize, usize),
    /// Whether the moving lines behind the text are drawn (`mystify`; on unless turned off).
    animation: bool,
    /// Whether the shell's text is shown (the overlay; the circle, its shortcut or the
    /// `overlay` command switch it). While it is hidden nothing reaches the shell: no key, no
    /// text, no composition, no scroll; shown again it is as it was. Hidden at start
    /// ([`crate::overlay::SHOWN_AT_START`]): the circle or the shortcut shows it.
    overlay: bool,
    /// Counts each change to the scrollback, and to the prompt's line (its text, cursor,
    /// composition, or the session closing): the rows wrapped for each are kept until it moves.
    scrollback_changes: u64,
    /// Counts each `clear` of the scrollback, and lines pushed since the last clear, so `rows`
    /// can incrementally wrap only new lines and drop evicted ones without re-wrapping all lines.
    scrollback_clears: u64,
    scrollback_pushed: u64,
    input_changes: u64,
    /// Monotonic counter bumped on every state change that can affect [`Shell::view`].
    view_generation: u64,
    /// Whether "the line is full" was said for the line being typed.
    full_said: bool,
    /// The background schemes the app draws from (`scheme list`): each one's name and what it
    /// draws, in the app's order; and the one drawn (`scheme set`, saved by the app).
    schemes: Vec<(String, String)>,
    scheme: Option<String>,
    scheme_changed: bool,
    /// The row of tabs (`row`): the plug-ins that the app has for its right side and its sets of colours, each in
    /// the app's order; the plug-ins that stand there, in their order, and the set in use (saved by the app).
    row_plugins: Vec<String>,
    row_colour_sets: Vec<String>,
    row: Vec<String>,
    row_colours: usize,
    row_changed: bool,
    /// How see-through the window is (`opacity`, saved by the app), and in the app's words why
    /// the system does not let it be so and why nothing behind it is blurred.
    opacity: xiu_command::Opacity,
    opacity_changed: bool,
    opacity_limits: (Option<String>, Option<String>),
    /// Where the row stands (`row at`), and whether that is still to be saved.
    row_at: crate::controls::RowAt,
    row_at_changed: bool,
    right_click: crate::controls::RightClick,
    right_click_changed: bool,
    /// Whether the window shows its frames a second (`frames`).
    frames: bool,
    frames_changed: bool,
    /// What a new tab is (`new-tabs`), and what was opened last (`recent`).
    new_tabs: crate::controls::NewTabs,
    new_tabs_changed: bool,
    /// Whether closing the window asks about the programs in its tabs.
    asks_to_quit: bool,
    asks_to_quit_changed: bool,
    sites: Option<crate::sites::Sites>,
    sites_changed: bool,
    recents: crate::recent::Recents,
    recents_changed: bool,
    /// The change was about the places that are off the page.
    off_changed: bool,
    /// Consumed once by the window, regardless of the input path.
    requested_title: Option<String>,
    requested_times: Option<bool>,
    requested_scene: Option<crate::scene::Scene>,
    tabs: Vec<xiu_command::TabInfo>,
    console_info: Option<xiu_command::TabInfo>,
    requested_tabs: VecDeque<xiu_command::TabRequest>,
    profiles: crate::profiles::Profiles,
    profiles_changed: bool,
    /// Who enters the line that runs now.
    origin: Origin,
    /// The line at the prompt holds something that came all at once.
    pasted: bool,
    /// Changes of profiles that wait for an answer in the window, in their order.
    asked: Vec<Vec<String>>,
    asking_paused: bool,
    offers: Option<Vec<crate::profiles::Offer>>,
    offers_wanted: bool,
    consoles: Vec<(ConsoleId, String)>,
    last_console: u64,
    rows: RefCell<Rows>,
}

/// Every row there is to show, wrapped to the grid's width, kept between frames: the
/// scrollback's rows incrementally wrap newly pushed lines and drop evicted ones (re-wrapping all
/// only on a width change or clear), the prompt's until it changes, both until the width changes.
/// A frame with nothing changed wraps nothing.
#[derive(Clone, Debug, Default)]
struct Rows {
    scrollback_for: Option<(u64, usize)>,
    scrollback_cols: Option<usize>,
    scrollback_clears: u64,
    /// Half-open pushed-line sequence `[start..end)` currently wrapped in `scrollback` and
    /// `scrollback_counts`.
    scrollback_start: u64,
    scrollback_end: u64,
    /// Number of wrapped rows produced for each line in `[scrollback_start..scrollback_end)`.
    scrollback_counts: VecDeque<usize>,
    scrollback: VecDeque<ViewRow>,
    input_for: Option<(u64, usize)>,
    input: Vec<ViewRow>,
    /// The cursor and the underlines, their rows counted from the prompt's first row.
    cursor: Option<Cursor>,
    underlines: Vec<Underline>,
    #[cfg(test)]
    scrollback_lines_wrapped: usize,
}

fn wrap_scrollback_line(rows: &mut Rows, line: &Line, cols: usize) {
    let kind = line.kind;
    let count = wrap_rows_only(&line.text, cols, |text| {
        rows.scrollback.push_back(ViewRow { text, kind });
    });
    rows.scrollback_counts.push_back(count);
    #[cfg(test)]
    {
        rows.scrollback_lines_wrapped += 1;
    }
}

impl Shell {
    /// A shell with its banner and a prompt, its text hidden until the overlay is shown
    /// ([`crate::overlay::SHOWN_AT_START`]).
    pub fn new(info: ShellInfo) -> Self {
        let mut shell = Shell {
            lines: VecDeque::new(),
            editor: LineEditor::new(),
            history: History::new(),
            preedit: String::new(),
            preedit_caret: 0,
            scroll: 0,
            grid: (80, 24),
            animation: true,
            overlay: crate::overlay::SHOWN_AT_START,
            scrollback_changes: 0,
            scrollback_clears: 0,
            scrollback_pushed: 0,
            input_changes: 0,
            view_generation: 0,
            full_said: false,
            schemes: Vec::new(),
            scheme: None,
            scheme_changed: false,
            row_plugins: Vec::new(),
            row_colour_sets: Vec::new(),
            row: Vec::new(),
            row_colours: 0,
            row_changed: false,
            opacity: xiu_command::Opacity::SOLID,
            opacity_changed: false,
            opacity_limits: (None, None),
            row_at: Default::default(),
            row_at_changed: false,
            right_click: Default::default(),
            right_click_changed: false,
            frames: false,
            frames_changed: false,
            new_tabs: Default::default(),
            new_tabs_changed: false,
            asks_to_quit: false,
            asks_to_quit_changed: false,
            sites: None,
            sites_changed: false,
            recents: Default::default(),
            recents_changed: false,
            off_changed: false,
            requested_title: None,
            requested_times: None,
            requested_scene: None,
            tabs: Vec::new(),
            console_info: None,
            requested_tabs: VecDeque::new(),
            profiles: crate::profiles::Profiles::default(),
            profiles_changed: false,
            origin: Origin::Outside,
            pasted: false,
            asked: Vec::new(),
            asking_paused: false,
            offers: None,
            offers_wanted: false,
            consoles: Vec::new(),
            last_console: 0,
            rows: RefCell::new(Rows::default()),
            info,
        };
        shell.push(banner(&shell.info), LineKind::Banner);
        shell
    }

    pub fn info(&self) -> &ShellInfo {
        &self.info
    }

    pub fn lines(&self) -> impl Iterator<Item = &Line> {
        self.lines.iter()
    }

    /// The line at the prompt and its cursor's byte offset.
    pub fn input(&self) -> (&str, usize) {
        (self.editor.text(), self.editor.cursor())
    }

    pub fn select_input(&mut self, range: std::ops::Range<usize>) -> bool {
        if !self.overlay || !self.editor.select_bytes(range) {
            return false;
        }
        self.edited();
        true
    }

    /// The selected bytes of the line being typed; empty at the cursor when there are none.
    pub fn input_selection(&self) -> std::ops::Range<usize> {
        self.editor.selection()
    }

    /// The first row in sight, how many are in sight and how many there are.
    pub fn reach(&self) -> (usize, usize, usize) {
        let rows = self.rows();
        let total = rows.scrollback.len() + rows.input.len();
        let hidden = total.saturating_sub(self.grid.1);
        (hidden - self.scroll.min(hidden), total - hidden, total)
    }

    /// Monotonic generation counter for [`Shell::view`]: bumped on every state change that can
    /// alter what `view()` returns, and constant across unchanged idle frames.
    pub fn view_generation(&self) -> u64 {
        self.view_generation
    }

    /// The background schemes the app draws from, each one's name and what it draws, in its order,
    /// and the one it draws now: what `scheme list` lists and `scheme set` chooses from. A
    /// `current` that is not among them is taken as none.
    pub fn set_schemes(&mut self, schemes: &[(&str, &str)], current: Option<&str>) {
        self.schemes = schemes
            .iter()
            .map(|(name, what)| (name.to_string(), what.to_string()))
            .collect();
        self.scheme_changed = false;
        self.scheme = current
            .filter(|c| schemes.iter().any(|(name, _)| name == c))
            .map(str::to_string);
    }

    /// The scheme to draw behind the text (`scheme set` changes it); none when the app gave none.
    pub fn scheme(&self) -> Option<&str> {
        self.scheme.as_deref()
    }

    /// What the app has for the row of tabs: the plug-ins for its right side and its sets of colours, and what
    /// was `kept` of the person's choice, as [`Shell::take_row_change`] gave it. Without that, or when it names
    /// what the app does not have, all plug-ins stand there in the app's order, in the first set of colours.
    pub fn set_row(&mut self, plugins: &[&str], colour_sets: &[&str], kept: Option<&str>) {
        self.row_plugins = plugins.iter().map(|name| name.to_string()).collect();
        self.row_colour_sets = colour_sets.iter().map(|name| name.to_string()).collect();
        self.row_changed = false;
        let mut words = kept.unwrap_or_default().split_whitespace();
        let colours = words
            .next()
            .and_then(|kept| colour_sets.iter().position(|set| *set == kept));
        let row: Vec<String> = words.map(str::to_string).collect();
        match colours {
            Some(colours) if self.row_known(&row) => (self.row, self.row_colours) = (row, colours),
            _ => (self.row, self.row_colours) = (self.row_plugins.clone(), 0),
        }
    }

    fn row_known(&self, row: &[String]) -> bool {
        let mut seen = Vec::new();
        row.iter().all(|name| {
            let fresh = !seen.contains(&name);
            seen.push(name);
            fresh && self.row_plugins.contains(name)
        })
    }

    /// The plug-ins at the right of the row of tabs in their order, and the name of the row's set of colours
    /// (empty when the app gave none).
    pub fn row(&self) -> (&[String], &str) {
        let colours = self.row_colour_sets.get(self.row_colours);
        (&self.row, colours.map_or("", String::as_str))
    }

    /// The row's setting to keep after an explicit, valid command: the set of colours, then the plug-ins.
    pub fn take_row_change(&mut self) -> Option<String> {
        std::mem::take(&mut self.row_changed).then(|| {
            let (row, colours) = self.row();
            std::iter::once(colours)
                .chain(row.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" ")
        })
    }

    /// How see-through the window is, as [`Shell::take_opacity_change`] gave it to keep. Solid
    /// without that, or when it cannot be read.
    pub fn restore_opacity(&mut self, kept: Option<&str>) {
        self.opacity = kept
            .and_then(xiu_command::Opacity::from_words)
            .unwrap_or_default();
        self.opacity_changed = false;
    }

    /// The opacity to keep after it was changed.
    pub fn take_opacity_change(&mut self) -> Option<String> {
        std::mem::take(&mut self.opacity_changed).then(|| self.opacity.words())
    }

    /// Why the window stays solid whatever is chosen, and why nothing behind it is blurred.
    pub fn set_opacity_limits(&mut self, solid: Option<&str>, sharp: Option<&str>) {
        let (is_solid, is_sharp) = &self.opacity_limits;
        if (is_solid.as_deref(), is_sharp.as_deref()) != (solid, sharp) {
            self.opacity_limits = (solid.map(str::to_owned), sharp.map(str::to_owned));
        }
    }

    /// Where the row of tabs stands in the window.
    pub fn row_at(&self) -> crate::controls::RowAt {
        self.row_at
    }

    /// The place that was kept, which is nothing new to keep.
    pub fn set_row_at(&mut self, at: crate::controls::RowAt) {
        self.row_at = at;
        self.row_at_changed = false;
    }

    /// The place that a person chose, in the settings or with `row at`.
    pub fn choose_row_at(&mut self, at: crate::controls::RowAt) {
        self.row_at = at;
        self.row_at_changed = true;
    }

    /// The row's place to keep after somebody chose one.
    pub fn take_row_at_change(&mut self) -> Option<crate::controls::RowAt> {
        std::mem::take(&mut self.row_at_changed).then_some(self.row_at)
    }

    /// Whose a right click is over a program that takes the mouse.
    pub fn right_click(&self) -> crate::controls::RightClick {
        self.right_click
    }

    /// What was kept, which is nothing new to keep.
    pub fn set_right_click(&mut self, to: crate::controls::RightClick) {
        self.right_click = to;
        self.right_click_changed = false;
    }

    /// What a person chose, in the settings or with `right-click`.
    pub fn choose_right_click(&mut self, to: crate::controls::RightClick) {
        self.right_click = to;
        self.right_click_changed = true;
    }

    /// What to keep after somebody chose.
    pub fn take_right_click_change(&mut self) -> Option<crate::controls::RightClick> {
        std::mem::take(&mut self.right_click_changed).then_some(self.right_click)
    }

    /// Whether the window shows its frames a second.
    pub fn frames(&self) -> bool {
        self.frames
    }

    /// What was kept, which is nothing new to keep.
    pub fn set_frames(&mut self, on: bool) {
        self.frames = on;
        self.frames_changed = false;
    }

    /// What a person chose, in the window's menu or with `frames`.
    pub fn choose_frames(&mut self, on: bool) {
        self.frames = on;
        self.frames_changed = true;
    }

    pub fn take_frames_change(&mut self) -> Option<bool> {
        std::mem::take(&mut self.frames_changed).then_some(self.frames)
    }

    /// What a new tab is.
    pub fn new_tabs(&self) -> crate::controls::NewTabs {
        self.new_tabs
    }

    /// What was kept, which is nothing new to keep.
    pub fn set_new_tabs(&mut self, to: crate::controls::NewTabs) {
        self.new_tabs = to;
        self.new_tabs_changed = false;
    }

    /// What a person chose, on the page itself, in the settings or with `new-tabs`.
    pub fn choose_new_tabs(&mut self, to: crate::controls::NewTabs) {
        self.new_tabs = to;
        self.new_tabs_changed = true;
    }

    pub fn take_new_tabs_change(&mut self) -> Option<crate::controls::NewTabs> {
        std::mem::take(&mut self.new_tabs_changed).then_some(self.new_tabs)
    }

    /// Whether closing the window asks about the programs that run in its tabs. As Xiu comes it does not.
    pub fn asks_to_quit(&self) -> bool {
        self.asks_to_quit
    }

    /// What was kept, which is nothing new to keep.
    pub fn set_asks_to_quit(&mut self, on: bool) {
        self.asks_to_quit = on;
        self.asks_to_quit_changed = false;
    }

    /// What a person chose in the settings. There is no command for it: a program in a tab could give that.
    pub fn choose_asks_to_quit(&mut self, on: bool) {
        self.asks_to_quit = on;
        self.asks_to_quit_changed = true;
    }

    pub fn take_asks_to_quit_change(&mut self) -> Option<bool> {
        std::mem::take(&mut self.asks_to_quit_changed).then_some(self.asks_to_quit)
    }

    /// The sites that Xiu shows itself. `None` in a Xiu without pages.
    pub fn sites(&self) -> Option<&crate::sites::Sites> {
        self.sites.as_ref()
    }

    /// What was kept, which is nothing new to keep. Without it, or when it cannot be read, the list is as Xiu comes.
    pub fn restore_sites(&mut self, kept: Option<&str>) {
        let kept = kept.and_then(crate::sites::Sites::from_words);
        self.sites = Some(kept.unwrap_or_default());
        self.sites_changed = false;
    }

    /// The list that a person typed in the settings. There is no command for it: a program in a tab could give that.
    pub fn choose_sites(&mut self, typed: &str) -> Result<(), &'static str> {
        self.sites = Some(crate::sites::Sites::typed(typed)?);
        self.sites_changed = true;
        Ok(())
    }

    /// The words to keep after somebody changed the list.
    pub fn take_sites_change(&mut self) -> Option<String> {
        let changed = std::mem::take(&mut self.sites_changed);
        self.sites.as_ref().filter(|_| changed).map(|s| s.words())
    }

    /// The last sessions that were opened by hand.
    pub fn recents(&self) -> &crate::recent::Recents {
        &self.recents
    }

    /// What was kept, which is nothing new to keep.
    pub fn restore_recents(&mut self, kept: Option<&str>) {
        self.recents = kept.map_or_else(Default::default, crate::recent::Recents::from_words);
        self.recents_changed = false;
    }

    /// Somebody opened `recent` by hand.
    pub fn opened_by_hand(&mut self, recent: crate::recent::Recent) {
        self.recents_changed |= self.recents.add(recent);
    }

    pub fn clear_recents(&mut self) {
        self.recents.clear();
        self.recents_changed = true;
    }

    /// Takes `place` off the page of a new tab, or puts all of them back where it is none.
    pub fn take_off_page(&mut self, place: Option<&str>) {
        self.off_changed = true;
        self.recents_changed |= match place {
            Some(place) => self.recents.take_off(place),
            None => {
                self.recents.put_back();
                true
            }
        };
    }

    /// Switched off, they are forgotten and no more are kept.
    pub fn keep_recents(&mut self, on: bool) {
        self.recents.switch(on);
        self.recents_changed = true;
    }

    /// Whether the list changed, but not the places that are off the page. Those that are kept count then, because
    /// another window may have changed them: see [`Shell::follow_off`].
    pub fn follows_off(&self) -> bool {
        self.recents_changed && !self.off_changed
    }

    /// The places that are off the page are those of what is `kept`.
    pub fn follow_off(&mut self, kept: &str) {
        let kept = crate::recent::Recents::from_words(kept);
        self.recents.take_over_off(&kept);
    }

    /// The list to keep after it changed.
    pub fn take_recents_change(&mut self) -> Option<String> {
        self.off_changed = false;
        std::mem::take(&mut self.recents_changed).then(|| self.recents.words())
    }

    /// Native window preference to save after an explicit, valid command.
    pub fn take_scheme_change(&mut self) -> Option<&str> {
        std::mem::take(&mut self.scheme_changed).then(|| self.scheme.as_deref().unwrap_or("none"))
    }

    /// Whether the animation behind the text runs ([`crate::mystify`]).
    pub fn animation(&self) -> bool {
        self.animation
    }

    /// Turns the animation on or off (`--no-animation`, the `mystify` command).
    pub fn set_animation(&mut self, on: bool) {
        self.animation = on;
    }

    /// Whether the shell's text is shown ([`crate::overlay`]).
    pub fn overlay(&self) -> bool {
        self.overlay
    }

    /// Shows or hides the shell's text; Redraw when that changed. Hiding drops what an input
    /// method was composing (as Enter does): it is never typed while hidden, and its underline is
    /// not left behind. The line being typed, the cursor, the scroll and the history stay.
    pub fn set_overlay(&mut self, shown: bool) -> Effect {
        if shown == self.overlay {
            return Effect::None;
        }
        self.overlay = shown;
        if !shown && !self.preedit.is_empty() {
            self.input_changes += 1;
            self.preedit.clear();
            self.preedit_caret = 0;
        }
        self.view_generation += 1;
        Effect::Redraw
    }

    /// Shows the shell's text if it is hidden, else hides it (the circle, its shortcut).
    pub fn toggle_overlay(&mut self) -> Effect {
        self.set_overlay(!self.overlay)
    }

    /// How far the view is scrolled back, within what there is now (a line dropped from the
    /// scrollback's top can leave less).
    pub fn scrolled(&self) -> usize {
        self.scroll.min(self.max_scroll())
    }

    /// Tells the shell the grid's size (at least one column and one row). The same size again
    /// (every frame asks) does nothing.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let grid = (cols.max(1), rows.max(1));
        if grid == self.grid {
            return;
        }
        self.grid = grid;
        self.scroll = self.scroll.min(self.max_scroll());
        self.view_generation += 1;
    }

    pub fn grid(&self) -> (usize, usize) {
        self.grid
    }

    /// Modified movement and deletion in the root field. Keep the same
    /// redraw and scroll rules as ordinary editing keys.
    pub fn edit_key(&mut self, name: &str, control: bool, shift: bool) -> bool {
        if !self.overlay || !self.editor.key(name, control, shift) {
            return false;
        }
        self.edited();
        true
    }

    fn edited(&mut self) {
        self.pasted &= !self.editor.text().is_empty();
        self.input_changes += 1;
        self.scroll = 0;
        self.view_generation += 1;
    }

    /// Acts on a key; none while the overlay is hidden.
    pub fn key(&mut self, key: Key) -> Effect {
        if !self.overlay {
            return Effect::None;
        }
        match key {
            Key::PageUp => return self.scroll_by(self.page() as isize),
            Key::PageDown => return self.scroll_by(-(self.page() as isize)),
            _ => {}
        }
        self.input_changes += 1;
        let changed = match key {
            Key::Text(text) => return self.type_text(&text),
            Key::Backspace => self.editor.backspace(),
            Key::Delete => self.editor.delete(),
            Key::Left => self.editor.left(),
            Key::Right => self.editor.right(),
            Key::Home => self.editor.home(),
            Key::End => self.editor.end(),
            Key::Up => match self.history.up(self.editor.text()) {
                Some(line) => {
                    let line = line.to_string();
                    self.editor.set(&line);
                    true
                }
                None => false,
            },
            Key::Down => match self.history.down() {
                Some(line) => {
                    let line = line.to_string();
                    self.editor.set(&line);
                    true
                }
                None => false,
            },
            Key::Enter => {
                self.scroll = 0;
                return self.enter();
            }
            Key::PageUp | Key::PageDown => unreachable!("handled above"),
        };
        self.pasted &= !self.editor.text().is_empty();
        if changed {
            // typing brings the prompt back in sight
            self.scroll = 0;
            self.view_generation += 1;
            Effect::Redraw
        } else {
            Effect::None
        }
    }

    /// Types `text` at the cursor, as far as the line holds ([`MAX_LINE_CHARS`]); what does not
    /// fit is not taken, and the first time on this line a line says so.
    fn type_text(&mut self, text: &str) -> Effect {
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        let room = self.editor.room(MAX_LINE_CHARS);
        let fits = cut_at_grapheme(&clean, room);
        self.editor.insert(fits);
        let mut changed = !fits.is_empty();
        if fits.len() < clean.len() && !self.full_said {
            self.full_said = true;
            self.push(
                format!("the line is full: it holds {MAX_LINE_CHARS} characters, and the rest was not typed"),
                LineKind::Error,
            );
            changed = true;
        }
        if changed {
            self.scroll = 0;
            self.view_generation += 1;
            Effect::Redraw
        } else {
            Effect::None
        }
    }

    /// Types text that came all at once (a paste, an input method's
    /// commit): each complete line is typed and entered, as if Enter followed it, and the last
    /// line, not ended, is left typed at the prompt. Line ends are `\n`, `\r\n` or `\r`. An
    /// `exit` among the lines ends it there (the window closes; the rest is not typed).
    ///
    /// No more than [`MAX_PASTE_CHARS`] characters are taken (a line says so when there were
    /// more), and a tab becomes spaces to the next of every [`TAB_COLUMNS`] columns of its line.
    pub fn paste(&mut self, text: &str) -> Effect {
        if !self.overlay {
            return Effect::None;
        }
        let total = text.chars().count();
        let text = cut_at_grapheme(text, MAX_PASTE_CHARS);
        let mut effect = self.paste_lines(text);
        if total > MAX_PASTE_CHARS {
            self.push(
                format!("pasted {total} characters: only the first {MAX_PASTE_CHARS} were taken"),
                LineKind::Error,
            );
            if effect == Effect::None {
                effect = Effect::Redraw;
            }
        }
        effect
    }

    fn paste_lines(&mut self, text: &str) -> Effect {
        let mut effect = Effect::None;
        let mut lines = split_lines(text).peekable();
        while let Some(line) = lines.next() {
            let ended = lines.peek().is_some();
            let typed = self.key(Key::Text(expand_tabs(line).into_owned()));
            self.pasted |= !line.is_empty() || ended;
            if typed != Effect::None {
                effect = Effect::Redraw;
            }
            if ended {
                match self.key(Key::Enter) {
                    Effect::Exit => return Effect::Exit,
                    Effect::Redraw => effect = Effect::Redraw,
                    Effect::None => {}
                }
            }
        }
        effect
    }

    /// Sets the text an input method is composing (empty: none), shown underlined at the cursor.
    pub fn set_preedit(&mut self, text: &str) -> Effect {
        self.set_preedit_at(text, text.len())
    }

    /// As [`set_preedit`](Self::set_preedit), with the input method's own caret at the byte
    /// offset `caret` of `text`: the shell's cursor stands there.
    pub fn set_preedit_at(&mut self, text: &str, caret: usize) -> Effect {
        let shown = |c: &char| !c.is_control();
        let clean: String = text.chars().filter(shown).collect();
        let at = text
            .char_indices()
            .take_while(|(i, _)| *i < caret)
            .map(|(_, c)| c)
            .filter(shown)
            .map(char::len_utf8)
            .sum();
        if !self.overlay || (&clean, at) == (&self.preedit, self.preedit_caret) {
            return Effect::None;
        }
        self.input_changes += 1;
        self.preedit = clean;
        self.preedit_caret = at;
        self.scroll = 0;
        self.view_generation += 1;
        Effect::Redraw
    }

    /// Scrolls the view back (positive) or forward (negative) by `rows`, within what there is;
    /// not while the overlay is hidden.
    pub fn scroll_by(&mut self, rows: isize) -> Effect {
        if !self.overlay {
            return Effect::None;
        }
        let max = self.max_scroll();
        // from where the view is: the scrollback may have lost rows at its top since
        self.scroll = self.scroll.min(max);
        let to = if rows >= 0 {
            self.scroll.saturating_add(rows as usize).min(max)
        } else {
            self.scroll.saturating_sub(rows.unsigned_abs())
        };
        if to == self.scroll {
            return Effect::None;
        }
        self.scroll = to;
        self.view_generation += 1;
        Effect::Redraw
    }

    /// What PageUp and PageDown move by: the grid's rows less one, so a row stays in sight.
    fn page(&self) -> usize {
        self.grid.1.saturating_sub(1).max(1)
    }

    fn push(&mut self, text: String, kind: LineKind) {
        self.scrollback_changes += 1;
        self.scrollback_pushed += 1;
        self.view_generation += 1;
        if self.lines.len() == SCROLLBACK_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(Line { text, kind });
    }

    /// Enters the line at the prompt: it is kept in the scrollback and the history, and run.
    fn enter(&mut self) -> Effect {
        // what an input method was composing is dropped, as a terminal does
        self.preedit.clear();
        self.preedit_caret = 0;
        self.full_said = false;
        let line = self.editor.take();
        self.push(format!("{PROMPT}{line}"), LineKind::Input);
        self.history.push(&line);
        self.origin = if std::mem::take(&mut self.pasted) {
            Origin::Pasted
        } else {
            Origin::Hand
        };
        let effect = self.run(&line);
        self.origin = Origin::Outside;
        effect
    }

    /// The prompt's line as shown: the prompt, the text before the cursor, what an input method
    /// is composing, the rest; with the byte ranges of the composed text and of the cursor.
    fn prompt_line(&self) -> (String, std::ops::Range<usize>, usize) {
        let (before, after) = self.editor.display_parts();
        let shown = format!("{PROMPT}{before}{}{after}", self.preedit);
        let preedit_start = PROMPT.len() + before.len();
        let preedit = preedit_start..preedit_start + self.preedit.len();
        let cursor = preedit_start + self.preedit_caret;
        (shown, preedit, cursor)
    }

    /// The rows wrapped to the grid's width, made again only for what changed since.
    fn rows(&self) -> Ref<'_, Rows> {
        {
            let mut guard = self.rows.borrow_mut();
            let rows = &mut *guard;
            let cols = self.grid.0;
            if rows.scrollback_for != Some((self.scrollback_changes, cols)) {
                let line_count = self.lines.len() as u64;
                let first_seq = self.scrollback_pushed - line_count;
                let last_seq = self.scrollback_pushed;
                let can_incremental = rows.scrollback_cols == Some(cols)
                    && rows.scrollback_clears == self.scrollback_clears
                    && first_seq >= rows.scrollback_start
                    && first_seq <= rows.scrollback_end
                    && last_seq >= rows.scrollback_end;
                if can_incremental {
                    let evicted = (first_seq - rows.scrollback_start) as usize;
                    for _ in 0..evicted {
                        if let Some(count) = rows.scrollback_counts.pop_front() {
                            for _ in 0..count {
                                rows.scrollback.pop_front();
                            }
                        }
                    }
                    rows.scrollback_start = first_seq;
                    let already_wrapped = (rows.scrollback_end - first_seq) as usize;
                    for line in self.lines.iter().skip(already_wrapped) {
                        wrap_scrollback_line(rows, line, cols);
                    }
                    rows.scrollback_end = last_seq;
                } else {
                    rows.scrollback.clear();
                    rows.scrollback_counts.clear();
                    for line in &self.lines {
                        wrap_scrollback_line(rows, line, cols);
                    }
                    rows.scrollback_cols = Some(cols);
                    rows.scrollback_clears = self.scrollback_clears;
                    rows.scrollback_start = first_seq;
                    rows.scrollback_end = last_seq;
                }
                rows.scrollback_for = Some((self.scrollback_changes, cols));
            }
            if rows.input_for != Some((self.input_changes, cols)) {
                let (input, cursor, underlines) = self.input_rows(cols);
                rows.input = input;
                rows.cursor = cursor;
                rows.underlines = underlines;
                rows.input_for = Some((self.input_changes, cols));
            }
        }
        self.rows.borrow()
    }

    /// The prompt's rows, wrapped to `cols`, with the cursor's and the underlines' places among
    /// them (rows counted from the prompt's first).
    fn input_rows(&self, cols: usize) -> (Vec<ViewRow>, Option<Cursor>, Vec<Underline>) {
        let (shown, preedit, cursor_at) = self.prompt_line();
        let wrapped = wrap(&shown, cols);
        let mut underlines = Vec::new();
        for p in &wrapped.placed {
            if p.start >= preedit.start && p.end <= preedit.end {
                underlines.push(Underline {
                    row: p.row,
                    col: p.col,
                    width: p.width,
                });
            }
        }
        // on the grapheme the cursor stands at; else (at the line's end, or where no grapheme
        // starts: a combining mark typed first joins the prompt's trailing space) where the
        // text before the cursor ends, which is where the next insert is drawn
        let cursor = match wrapped.placed.iter().find(|p| p.start == cursor_at) {
            Some(p) => Cursor {
                row: p.row,
                col: p.col,
                width: p.width,
            },
            None => {
                // at the end the whole line's end is known already: no second wrapping
                let (row, col) = if cursor_at == shown.len() {
                    wrapped.end
                } else {
                    wrap(&shown[..cursor_at], cols).end
                };
                Cursor { row, col, width: 1 }
            }
        };
        let input_rows = wrapped.rows.len().max(wrapped.end.0 + 1);
        let mut texts = wrapped.rows.into_iter();
        let rows = (0..input_rows)
            .map(|_| ViewRow {
                text: texts.next().unwrap_or_default(),
                kind: LineKind::Input,
            })
            .collect();
        (rows, Some(cursor), underlines)
    }

    fn max_scroll(&self) -> usize {
        let rows = self.rows();
        (rows.scrollback.len() + rows.input.len()).saturating_sub(self.grid.1)
    }

    /// What the grid shows now: the last rows that fit, less what it is scrolled back by;
    /// nothing while the overlay is hidden.
    pub fn view(&self) -> View {
        if !self.overlay {
            return View {
                rows: Vec::new(),
                cursor: None,
                underlines: Vec::new(),
            };
        }
        let rows = self.rows();
        let above = rows.scrollback.len();
        let total = above + rows.input.len();
        let height = self.grid.1;
        let scroll = self.scroll.min(total.saturating_sub(height));
        let end = total - scroll;
        let start = end.saturating_sub(height);
        let in_sight = |row: usize| (start..end).contains(&row).then(|| row - start);
        View {
            cursor: rows
                .cursor
                .and_then(|c| in_sight(above + c.row).map(|row| Cursor { row, ..c })),
            underlines: rows
                .underlines
                .iter()
                .filter_map(|u| in_sight(above + u.row).map(|row| Underline { row, ..*u }))
                .collect(),
            rows: (start..end)
                .map(|i| {
                    if i < above {
                        rows.scrollback[i].clone()
                    } else {
                        rows.input[i - above].clone()
                    }
                })
                .collect(),
        }
    }
}

/// The longest start of `text` of whole graphemes holding no more than `max` characters: a cap
/// never splits a cluster (a flag, a decomposed Hangul syllable, an emoji joined by ZWJ), so no
/// half of one is typed or joins what follows the cursor.
pub fn cut_at_grapheme(text: &str, max: usize) -> &str {
    let mut chars = 0;
    let mut end = 0;
    for (i, g) in text.grapheme_indices(true) {
        chars += g.chars().count();
        if chars > max {
            break;
        }
        end = i + g.len();
    }
    &text[..end]
}

/// A pasted line with each tab turned into spaces, to the next of every [`TAB_COLUMNS`] columns
/// of the line (wide characters counted as two).
pub fn expand_tabs(line: &str) -> Cow<'_, str> {
    if !line.contains('\t') {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len() + TAB_COLUMNS);
    let mut col = 0;
    for g in line.graphemes(true) {
        if g == "\t" {
            let spaces = TAB_COLUMNS - col % TAB_COLUMNS;
            out.extend(std::iter::repeat_n(' ', spaces));
            col += spaces;
        } else {
            out.push_str(g);
            col += grapheme_width(g);
        }
    }
    Cow::Owned(out)
}

/// `text` cut at its line ends (`\r\n`, `\n` or `\r`): a text ending in one gives an empty
/// last line, so every line before it counts as ended.
pub fn split_lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        match text.find(['\r', '\n']) {
            Some(i) => {
                let skip = if text[i..].starts_with("\r\n") { 2 } else { 1 };
                rest = Some(&text[i + skip..]);
                Some(&text[..i])
            }
            None => {
                rest = None;
                Some(text)
            }
        }
    })
}

/// The first line: "Liminal 修" and the version; which renderer draws it is what `backend`
/// answers.
pub fn banner(info: &ShellInfo) -> String {
    format!("{APP_TITLE} {}", info.version)
}

/// The OS account, from the environment as each OS sets it (Windows: USERNAME; elsewhere USER,
/// then LOGNAME); "unknown" when none is set. The window asks the OS itself first.
pub fn account_from_env(get: impl Fn(&str) -> Option<String>) -> String {
    let names: &[&str] = if cfg!(windows) {
        &["USERNAME"]
    } else {
        &["USER", "LOGNAME"]
    };
    names
        .iter()
        .filter_map(|n| get(n))
        .map(|v| v.trim().to_string())
        .find(|v| !v.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> ShellInfo {
        ShellInfo {
            version: "0.22.0".into(),
            renderer: "Vulkan".into(),
            adapter: "NVIDIA GeForce RTX 5090".into(),
            account: "robin".into(),
        }
    }

    /// A shell with its text shown, as after a click on the circle.
    fn shell() -> Shell {
        let mut s = Shell::new(info());
        s.set_overlay(true);
        s.resize(40, 10);
        s
    }

    fn type_line(s: &mut Shell, text: &str) -> Effect {
        s.key(Key::Text(text.into()));
        s.key(Key::Enter)
    }

    fn shown(s: &Shell) -> Vec<String> {
        s.view().rows.into_iter().map(|r| r.text).collect()
    }

    fn outputs(s: &Shell) -> Vec<String> {
        s.lines()
            .filter(|l| l.kind != LineKind::Input)
            .map(|l| l.text.clone())
            .collect()
    }

    #[test]
    fn the_first_line_is_the_banner_then_a_prompt() {
        let s = shell();
        let v = s.view();
        assert_eq!(v.rows[0].text, "Liminal 修 0.22.0");
        assert_eq!(v.rows[0].kind, LineKind::Banner);
        assert_eq!(v.rows[1].text, PROMPT);
        assert_eq!(v.rows.len(), 2);
        assert_eq!(
            v.cursor,
            Some(Cursor {
                row: 1,
                col: 2,
                width: 1
            })
        );
    }

    #[test]
    fn the_banner_is_the_same_whatever_draws_it() {
        // `backend` names the renderer
        for renderer in ["Vulkan", "OpenGL"] {
            let mut i = info();
            i.renderer = renderer.into();
            assert_eq!(banner(&i), "Liminal 修 0.22.0");
        }
    }

    #[test]
    fn typed_text_shows_at_the_prompt_with_the_cursor_after_it() {
        let mut s = shell();
        assert_eq!(s.key(Key::Text("echo 修".into())), Effect::Redraw);
        let v = s.view();
        assert_eq!(v.rows[1].text, "λ echo 修");
        // λ, space, "echo " (5) and 修 (2 columns): the cursor at column 9
        assert_eq!(
            v.cursor,
            Some(Cursor {
                row: 1,
                col: 9,
                width: 1
            })
        );
        // on 修 the cursor covers its two columns
        s.key(Key::Left);
        assert_eq!(
            s.view().cursor,
            Some(Cursor {
                row: 1,
                col: 7,
                width: 2
            })
        );
    }

    #[test]
    fn a_combining_mark_typed_first_keeps_the_cursor_where_the_next_insert_lands() {
        // the mark joins the prompt's trailing space ("λ" then " \u{301}" then "x"): no grapheme
        // of the shown line starts where the typed line starts
        let mut s = shell();
        s.key(Key::Text("\u{301}x".into()));
        s.key(Key::Home);
        assert_eq!(s.input(), ("\u{301}x", 0));
        let at_start = Some(Cursor {
            row: 1,
            col: 2,
            width: 1,
        });
        assert_eq!(s.view().cursor, at_start);
        // and a letter typed there is drawn at that cell
        s.key(Key::Text("a".into()));
        assert_eq!(s.view().rows[1].text, "λ a\u{301}x");
        let typed = wrap(&s.view().rows[1].text, 40);
        assert_eq!(
            (typed.placed[2].col, typed.placed[2].start),
            (2, PROMPT.len())
        );
    }

    #[test]
    fn a_paste_enters_each_complete_line_and_keeps_the_last_one_typed() {
        let mut s = shell();
        assert_eq!(s.paste("echo one\r\necho 修\nech"), Effect::Redraw);
        assert_eq!(outputs(&s)[1..], ["one", "修"]);
        assert_eq!(s.input(), ("ech", 3));
        // at the cursor, with what was typed before it
        s.key(Key::Home);
        s.paste("> ");
        assert_eq!(s.input().0, "> ech");
        // a paste ending in a line end leaves nothing typed
        let mut s = shell();
        s.paste("echo a\recho b\n");
        assert_eq!(outputs(&s)[1..], ["a", "b"]);
        assert_eq!(s.input(), ("", 0));
        // nothing, or control characters alone, change nothing
        assert_eq!(shell().paste(""), Effect::None);
        assert_eq!(shell().paste("\u{7}"), Effect::None);
        // a tab alone is spaces now
        let mut s = shell();
        s.paste("\t");
        assert_eq!(s.input().0, " ".repeat(TAB_COLUMNS));
    }

    #[test]
    fn exit_in_a_paste_stops_it() {
        let mut s = shell();
        assert_eq!(s.paste("echo first\nexit\necho never\n"), Effect::Exit);
        assert!(s.lines().all(|l| !l.text.contains("never")));
    }

    #[test]
    fn a_paste_takes_no_more_than_its_limit_and_says_so() {
        let mut s = shell();
        let big = "x".repeat(MAX_PASTE_CHARS + 10);
        assert_eq!(s.paste(&big), Effect::Redraw);
        let said = s
            .lines()
            .filter(|l| l.kind == LineKind::Error)
            .map(|l| l.text.clone());
        let said: Vec<String> = said.collect();
        assert!(
            said.iter()
                .any(|t| t.contains(&format!("pasted {} characters", MAX_PASTE_CHARS + 10))),
            "{said:?}"
        );
        // the line itself holds no more than its own limit
        assert_eq!(s.input().0.chars().count(), MAX_LINE_CHARS);
        // what comes after the limit is never typed, nor its lines entered
        let mut s = shell();
        s.paste(&format!("{}\necho beyond\n", "x".repeat(MAX_PASTE_CHARS)));
        assert!(s.lines().all(|l| l.text != "beyond"));
        assert_eq!(s.input().0.chars().count(), MAX_LINE_CHARS);
        // a paste within the limit says nothing of it
        let mut s = shell();
        s.paste("echo fine\n");
        assert!(s.lines().all(|l| l.kind != LineKind::Error));
    }

    #[test]
    fn the_line_at_the_prompt_holds_no_more_than_its_limit_and_says_so_once() {
        let mut s = shell();
        s.key(Key::Text("y".repeat(MAX_LINE_CHARS - 1)));
        assert_eq!(s.key(Key::Text("ab".into())), Effect::Redraw);
        assert_eq!(s.input().0.chars().count(), MAX_LINE_CHARS);
        assert!(s.input().0.ends_with('a'));
        assert_eq!(s.key(Key::Text("c".into())), Effect::None);
        let full = |s: &Shell| {
            s.lines()
                .filter(|l| l.text.starts_with("the line is full"))
                .count()
        };
        assert_eq!(full(&s), 1);
        // a new line may be full again, and is said again
        s.key(Key::Enter);
        s.key(Key::Text("z".repeat(MAX_LINE_CHARS + 1)));
        assert_eq!(full(&s), 2);
    }

    #[test]
    fn a_cap_takes_whole_graphemes_only() {
        let flag = "🇯🇵"; // two regional indicators, one grapheme
        assert_eq!(cut_at_grapheme(&format!("ab{flag}"), 3), "ab");
        assert_eq!(
            cut_at_grapheme(&format!("ab{flag}"), 4),
            format!("ab{flag}")
        );
        let hangul = "\u{1112}\u{1161}\u{11AB}"; // 한, decomposed: three characters
        assert_eq!(cut_at_grapheme(&format!("x{hangul}"), 3), "x");
        let family = "👨\u{200D}👩"; // joined by ZWJ
        assert_eq!(cut_at_grapheme(&format!("x{family}"), 3), "x");
        assert_eq!(cut_at_grapheme("", 3), "");
        assert_eq!(cut_at_grapheme("abc", 0), "");
    }

    #[test]
    fn root_selection_is_visible_and_replacement_reclaims_capacity() {
        let mut s = shell();
        s.key(Key::Text("修 e\u{301}lan".into()));
        assert!(s.edit_key("ArrowLeft", true, true));
        assert!(s.prompt_line().0.ends_with("修 ⟦e\u{301}lan⟧"));
        assert_eq!(s.input(), ("修 e\u{301}lan", 4));
        assert_eq!(s.key(Key::Text("界".into())), Effect::Redraw);
        assert_eq!(s.input().0, "修 界");
        s.edit_key("a", true, false);
        s.key(Key::Text("x".repeat(MAX_LINE_CHARS)));
        assert_eq!(s.input().0.len(), MAX_LINE_CHARS);
        s.edit_key("a", true, false);
        assert_eq!(s.key(Key::Text("y".repeat(MAX_LINE_CHARS))), Effect::Redraw);
        assert_eq!(s.input().0, "y".repeat(MAX_LINE_CHARS));
    }

    #[test]
    fn the_line_limit_never_types_half_a_grapheme() {
        for cluster in ["🇯🇵", "\u{1112}\u{1161}\u{11AB}", "👨\u{200D}👩"] {
            let mut s = shell();
            s.key(Key::Text("y".repeat(MAX_LINE_CHARS - 1)));
            s.key(Key::Text(cluster.into()));
            assert_eq!(s.input().0, "y".repeat(MAX_LINE_CHARS - 1), "{cluster:?}");
            // typed before text already there, nothing of it joins that text either
            let mut s = shell();
            s.key(Key::Text(format!("{}e", "y".repeat(MAX_LINE_CHARS - 2))));
            s.key(Key::Left);
            s.key(Key::Text(format!("z{cluster}")));
            assert!(s.input().0.ends_with("yze"), "{cluster:?}");
        }
    }

    #[test]
    fn a_scroll_left_past_what_there_is_moves_from_where_the_view_is() {
        let mut s = shell();
        for i in 0..30 {
            type_line(&mut s, &format!("echo {i}"));
        }
        let max = s.max_scroll();
        // as when lines dropped from the scrollback's top left the scroll above the most there is
        s.scroll = max + 50;
        assert_eq!(s.scrolled(), max);
        assert_eq!(s.key(Key::PageDown), Effect::Redraw);
        assert_eq!(s.scrolled(), max - (s.grid.1 - 1));
    }

    #[test]
    fn pasted_tabs_become_spaces_to_the_next_tab_stop() {
        assert_eq!(expand_tabs("a\tb"), "a       b");
        assert_eq!(expand_tabs("\tx"), "        x");
        assert_eq!(expand_tabs("修\tz"), "修      z");
        assert_eq!(expand_tabs("12345678\t9"), "12345678        9");
        assert!(matches!(expand_tabs("plain"), Cow::Borrowed(_)));
        let mut s = shell();
        s.paste("echo\tone\ttwo\n");
        // "echo" then spaces to column 8, "one" then spaces to column 16; echo drops one space
        assert_eq!(outputs(&s)[1], "   one     two");
    }

    #[test]
    fn rows_are_wrapped_again_only_when_something_changed() {
        let mut s = shell();
        let first = s.view();
        let wrapped_for = |s: &Shell| {
            let rows = s.rows.borrow();
            (rows.scrollback_for, rows.input_for)
        };
        let before = wrapped_for(&s);
        // a frame asks for the same size and the view again: nothing is wrapped again
        s.resize(40, 10);
        assert_eq!(s.view(), first);
        assert_eq!(wrapped_for(&s), before);
        // typing wraps the prompt again, not the scrollback
        s.key(Key::Text("x".into()));
        let _ = s.view();
        let after = wrapped_for(&s);
        assert_eq!(after.0, before.0);
        assert_ne!(after.1, before.1);
        // a line entered, a narrower grid: each wraps again what it changed
        type_line(&mut s, "echo z");
        let _ = s.view();
        assert_ne!(wrapped_for(&s).0, after.0);
        s.resize(10, 10);
        assert_eq!(s.view().rows[0].text, "Liminal 修");
    }

    #[test]
    fn lines_are_cut_at_every_kind_of_line_end() {
        fn cut(t: &str) -> Vec<&str> {
            split_lines(t).collect()
        }
        assert_eq!(cut("a"), ["a"]);
        assert_eq!(cut(""), [""]);
        assert_eq!(cut("a\r\nb\rc\nd"), ["a", "b", "c", "d"]);
        assert_eq!(cut("a\n"), ["a", ""]);
        assert_eq!(cut("\n\n"), ["", "", ""]);
        assert_eq!(cut("a\r\n"), ["a", ""]);
    }

    #[test]
    fn the_row_of_tabs_is_set_by_name_and_only_a_valid_change_is_given_to_keep() {
        let plugins = ["load", "date", "time", "host"];
        let sets = ["classic", "vivid"];
        let is = |s: &Shell| {
            let (row, colours) = s.row();
            format!("{} / {colours}", row.join(" "))
        };
        // A shell that was told nothing has no row to set.
        let mut s = shell();
        assert_eq!(is(&s), " / ");
        type_line(&mut s, "row set time");
        assert_eq!(s.take_row_change(), None);
        // As the app comes: every plug-in in its order, in the first set of colours.
        s.set_row(&plugins, &sets, None);
        assert_eq!(is(&s), "load date time host / classic");
        assert_eq!(s.take_row_change(), None);
        type_line(&mut s, "row");
        assert_eq!(s.take_row_change(), None, "asking changes nothing");
        type_line(&mut s, "row set host time");
        assert_eq!(is(&s), "host time / classic");
        assert_eq!(s.take_row_change().as_deref(), Some("classic host time"));
        assert_eq!(s.take_row_change(), None, "a change is given once");
        type_line(&mut s, "row colours vivid");
        assert_eq!(s.take_row_change().as_deref(), Some("vivid host time"));
        // An unknown name, a name twice or colours that do not exist change nothing.
        for refused in [
            "row set host weather",
            "row set host host",
            "row colours neon",
            "row set",
        ] {
            type_line(&mut s, refused);
            assert_eq!(
                (is(&s).as_str(), s.take_row_change()),
                ("host time / vivid", None)
            );
        }
        type_line(&mut s, "row set none");
        assert_eq!(is(&s), " / vivid");
        assert_eq!(s.take_row_change().as_deref(), Some("vivid"));
        assert_eq!(
            outputs(&s).last().map(String::as_str),
            Some("row: none (at: bottom, colours: vivid)")
        );
        // Its place is a setting of its own.
        use crate::controls::RowAt;
        assert_eq!((s.row_at(), s.take_row_at_change()), (RowAt::Bottom, None));
        type_line(&mut s, "row at top");
        assert_eq!(s.row_at(), RowAt::Top);
        assert_eq!(s.take_row_at_change(), Some(RowAt::Top));
        assert_eq!((s.take_row_at_change(), s.take_row_change()), (None, None));
        type_line(&mut s, "row at left");
        assert_eq!((s.row_at(), s.take_row_at_change()), (RowAt::Top, None));
        s.set_row_at(RowAt::Bottom);
        assert_eq!((s.row_at(), s.take_row_at_change()), (RowAt::Bottom, None));
        use crate::controls::RightClick::{Menu, Program};
        for (line, is, kept) in [
            ("right-click", Menu, None),
            ("right-click program", Program, Some(Program)),
            ("right-click both", Program, None),
            ("right-click menu", Menu, Some(Menu)),
        ] {
            type_line(&mut s, line);
            assert_eq!((s.right_click(), s.take_right_click_change()), (is, kept));
        }
        s.choose_right_click(Menu);
        s.set_right_click(Program);
        assert_eq!(s.right_click(), Program);
        assert_eq!(s.take_right_click_change(), None);
        // Off as Xiu comes, and only a choice is kept: asking how it is is none.
        for (line, is, kept) in [
            ("frames", false, None),
            ("frames on", true, Some(true)),
            ("frames 60", true, None),
            ("frames off", false, Some(false)),
        ] {
            type_line(&mut s, line);
            assert_eq!((s.frames(), s.take_frames_change()), (is, kept), "{line}");
        }
        s.choose_frames(false);
        s.set_frames(true);
        assert_eq!((s.frames(), s.take_frames_change()), (true, None));
        use crate::controls::NewTabs;
        for (line, is, kept) in [
            ("new-tabs", NewTabs::Page, None),
            ("new-tabs default", NewTabs::Default, Some(NewTabs::Default)),
            ("new-tabs both", NewTabs::Default, None),
            ("new-tabs page", NewTabs::Page, Some(NewTabs::Page)),
        ] {
            type_line(&mut s, line);
            assert_eq!((s.new_tabs(), s.take_new_tabs_change()), (is, kept));
        }
        s.choose_new_tabs(NewTabs::Page);
        s.set_new_tabs(NewTabs::Default);
        assert_eq!(
            (s.new_tabs(), s.take_new_tabs_change()),
            (NewTabs::Default, None)
        );
        // The last sessions are counted there and not named: a program of another tab may ask.
        s.restore_recents(Some("on p:work p:play"));
        assert_eq!(s.take_recents_change(), None);
        type_line(&mut s, "recent");
        assert_eq!(s.lines().last().unwrap().text, "recent: on (2 kept)");
        s.opened_by_hand(crate::recent::Recent::Profile("work".into()));
        assert_eq!(s.take_recents_change(), None);
        s.opened_by_hand(crate::recent::Recent::Profile("play".into()));
        assert_eq!(s.take_recents_change().as_deref(), Some("on p:play p:work"));
        for (line, kept) in [
            ("recent clear", Some("on")),
            ("recent off", Some("off")),
            ("recent both", None),
            ("recent on", Some("on")),
        ] {
            type_line(&mut s, line);
            assert_eq!(s.take_recents_change().as_deref(), kept, "{line}");
        }
        // What was kept is taken whole or not at all.
        for (kept, row) in [
            ("vivid host time", "host time / vivid"),
            ("classic", " / classic"),
            ("vivid", " / vivid"),
            ("classic host weather", "load date time host / classic"),
            ("neon host", "load date time host / classic"),
            ("host time", "load date time host / classic"),
            ("vivid host host", "load date time host / classic"),
            ("", "load date time host / classic"),
        ] {
            s.set_row(&plugins, &sets, Some(kept));
            assert_eq!(is(&s), row, "{kept:?}");
            assert_eq!(s.take_row_change(), None);
        }
    }

    #[test]
    fn mystify_is_on_unless_turned_off_and_switches_with_on_off_or_nothing() {
        let mut s = shell();
        assert!(s.animation());
        assert_eq!(type_line(&mut s, "mystify"), Effect::Redraw);
        assert!(!s.animation());
        type_line(&mut s, "mystify");
        assert!(s.animation());
        type_line(&mut s, "mystify off");
        assert!(!s.animation());
        type_line(&mut s, "mystify off");
        assert!(!s.animation());
        type_line(&mut s, "mystify on");
        assert!(s.animation());
        type_line(&mut s, "mystify sideways");
        assert!(s.animation());
        assert_eq!(
            outputs(&s)[1..],
            [
                "mystify: off",
                "mystify: on",
                "mystify: off",
                "mystify: off",
                "mystify: on",
                "usage: mystify [on|off]"
            ]
        );
        s.set_animation(false);
        assert!(!s.animation());
    }

    #[test]
    fn scheme_names_lists_and_selects_demos() {
        let mut s = shell();
        s.set_schemes(
            &[
                ("mystify", "lines, and a ball in a box"),
                ("plasma", "colours"),
            ],
            Some("mystify"),
        );
        assert_eq!(s.scheme(), Some("mystify"));
        assert_eq!(type_line(&mut s, "scheme"), Effect::Redraw);
        type_line(&mut s, "scheme list");
        assert_eq!(type_line(&mut s, "scheme set plasma"), Effect::Redraw);
        assert_eq!(s.scheme(), Some("plasma"));
        type_line(&mut s, "scheme list");
        // a name as listed, in any case
        type_line(&mut s, "  scheme   set   MYSTIFY ");
        assert_eq!(s.scheme(), Some("mystify"));
        // while the animation is off, a word on why nothing shows
        type_line(&mut s, "mystify off");
        type_line(&mut s, "scheme");
        assert_eq!(
            outputs(&s)[1..],
            [
                "scheme: mystify",
                "  none     (default)",
                "* mystify  lines, and a ball in a box",
                "  plasma   colours",
                "scheme: plasma",
                "  none     (default)",
                "  mystify  lines, and a ball in a box",
                "* plasma   colours",
                "scheme: mystify",
                "mystify: off",
                "scheme: mystify (the animation is off: mystify on shows it)",
            ]
        );
    }

    #[test]
    fn scheme_list_marks_none_as_default_and_set_switches_both_ways() {
        // Listing order is independent of the selection.
        let mut s = shell();
        s.set_schemes(
            &[
                ("ball", "a soccer ball in a cube"),
                ("mystify", "Mystify's lines"),
            ],
            Some("ball"),
        );
        assert_eq!(s.scheme(), Some("ball"));
        type_line(&mut s, "scheme list");
        assert_eq!(type_line(&mut s, "scheme set mystify"), Effect::Redraw);
        assert_eq!(s.scheme(), Some("mystify"));
        type_line(&mut s, "scheme list");
        assert_eq!(type_line(&mut s, "scheme set ball"), Effect::Redraw);
        assert_eq!(s.scheme(), Some("ball"));
        // setting the one drawn again changes nothing
        type_line(&mut s, "scheme set ball");
        assert_eq!(s.scheme(), Some("ball"));
        assert_eq!(
            outputs(&s)[1..],
            [
                "  none     (default)",
                "* ball     a soccer ball in a cube",
                "  mystify  Mystify's lines",
                "scheme: mystify",
                "  none     (default)",
                "  ball     a soccer ball in a cube",
                "* mystify  Mystify's lines",
                "scheme: ball",
                "scheme: ball",
            ]
        );
        // the default is said whichever is drawn, and only beside none
        let said: Vec<String> = s
            .lines()
            .filter(|l| l.text.contains(DEFAULT_MARK))
            .map(|l| l.text.clone())
            .collect();
        assert_eq!(said.len(), 2);
        assert!(said.iter().all(|l| l.contains("none")));
    }

    #[test]
    fn scheme_refuses_what_it_cannot_do_and_keeps_the_one_drawn() {
        let mut s = shell();
        s.set_schemes(&[("mystify", "lines")], Some("mystify"));
        for line in [
            "scheme set nothing",
            "scheme set",
            "scheme sideways",
            "scheme set a b",
            "scheme list all",
        ] {
            assert_eq!(type_line(&mut s, line), Effect::Redraw);
        }
        assert_eq!(s.scheme(), Some("mystify"));
        let errors: Vec<String> = s
            .lines()
            .filter(|l| l.kind == LineKind::Error)
            .map(|l| l.text.clone())
            .collect();
        assert_eq!(
            errors,
            [
                "scheme: no scheme called nothing (scheme list lists them)",
                "usage: scheme set NAME|none",
                "scheme: unknown verb; say list or set",
                "usage: scheme [list|set NAME|none]",
                "usage: scheme set NAME|none",
                "usage: scheme list",
            ]
        );
        // none given by the app: nothing to list or to set
        let mut bare = shell();
        assert_eq!(bare.scheme(), None);
        type_line(&mut bare, "scheme");
        type_line(&mut bare, "scheme list");
        type_line(&mut bare, "scheme set mystify");
        assert_eq!(
            outputs(&bare)[1..],
            [
                "scheme: none (this Xiu has no schemes)",
                "no schemes: nothing is drawn behind the text",
                "scheme: no scheme called mystify (scheme list lists them)",
            ]
        );
        // a current one the app does not list is none
        bare.set_schemes(&[("mystify", "lines")], Some("other"));
        assert_eq!(bare.scheme(), None);
    }

    #[test]
    fn help_lists_scheme() {
        let mut s = shell();
        type_line(&mut s, "help");
        assert!(
            outputs(&s)
                .iter()
                .any(|l| l.starts_with("scheme ") && l.contains("set NAME")),
            "{:?}",
            outputs(&s)
        );
    }

    #[test]
    fn echo_prints_what_follows_it_cjk_and_mixed() {
        let mut s = shell();
        assert_eq!(
            type_line(&mut s, "echo 修 mixed Ascii と 한글"),
            Effect::Redraw
        );
        assert_eq!(outputs(&s)[1], "修 mixed Ascii と 한글");
        type_line(&mut s, "echo");
        assert_eq!(outputs(&s)[2], "");
        type_line(&mut s, "echo  two  spaces ");
        assert_eq!(outputs(&s)[3], " two  spaces");
        let input = s.lines().find(|l| l.kind == LineKind::Input).unwrap();
        assert_eq!(input.text, "λ echo 修 mixed Ascii と 한글");
    }

    #[test]
    fn version_backend_and_whoami_answer_from_the_info() {
        let mut s = shell();
        type_line(&mut s, "version");
        type_line(&mut s, "backend");
        type_line(&mut s, "whoami");
        assert_eq!(
            outputs(&s)[1..],
            [
                "Liminal 修 0.22.0",
                "Vulkan · NVIDIA GeForce RTX 5090",
                "robin"
            ]
        );
        // an adapter that gives no name is left out
        let mut unnamed = Shell::new(ShellInfo {
            renderer: "OpenGL".into(),
            adapter: String::new(),
            ..info()
        });
        unnamed.set_overlay(true);
        type_line(&mut unnamed, "backend");
        assert_eq!(outputs(&unnamed)[1..], ["OpenGL"]);
    }

    #[test]
    fn help_lists_every_command() {
        let mut s = shell();
        type_line(&mut s, "help");
        let listed = outputs(&s);
        for name in [
            "help", "clear", "echo", "backend", "version", "whoami", "scheme", "mystify",
            "overlay", "scene", "exit",
        ] {
            assert!(
                listed.iter().any(|l| l.starts_with(name)),
                "{name}: {listed:?}"
            );
        }
    }

    #[test]
    fn an_unknown_command_gives_one_line() {
        let mut s = shell();
        type_line(&mut s, "frobnicate now");
        let errors: Vec<&Line> = s.lines().filter(|l| l.kind == LineKind::Error).collect();
        assert_eq!(errors.len(), 1);
        assert_eq!(
            errors[0].text,
            "frobnicate: unknown command (help lists the commands)"
        );
        // an empty line prints nothing and is no error
        type_line(&mut s, "   ");
        assert_eq!(s.lines().filter(|l| l.kind == LineKind::Error).count(), 1);
    }

    #[test]
    fn clear_empties_the_screen() {
        let mut s = shell();
        type_line(&mut s, "echo a");
        type_line(&mut s, "clear");
        assert_eq!(s.lines().count(), 0);
        assert_eq!(shown(&s), [PROMPT]);
    }

    #[test]
    fn exit_closes_the_window() {
        let mut s = shell();
        assert_eq!(type_line(&mut s, "  exit  "), Effect::Exit);
    }

    #[test]
    fn a_new_shell_starts_with_its_text_hidden_and_nothing_typed_reaches_it_until_shown() {
        let mut s = Shell::new(info());
        s.resize(40, 10);
        assert!(!s.overlay());
        let hidden = s.view();
        assert!(hidden.rows.is_empty() && hidden.cursor.is_none());
        // typed, pasted, composed, scrolled, and `overlay on` itself: nothing of it arrives
        assert_eq!(type_line(&mut s, "overlay on"), Effect::None);
        assert_eq!(
            s.paste(
                "echo pasted
"
            ),
            Effect::None
        );
        assert_eq!(s.set_preedit("修"), Effect::None);
        assert_eq!(s.scroll_by(-3), Effect::None);
        assert!(!s.overlay() && s.input() == ("", 0));
        // the circle (or the shortcut) shows the banner and the prompt as they are
        assert_eq!(s.toggle_overlay(), Effect::Redraw);
        let shown = s.view();
        assert!(shown.rows[0].text.starts_with("Liminal 修 0.22.0"));
        assert_eq!(shown.rows.last().unwrap().text, PROMPT);
        assert!(shown.cursor.is_some());
        let mut fresh = Shell::new(info());
        fresh.resize(40, 10);
        fresh.set_overlay(true);
        assert_eq!(shown, fresh.view(), "as if nothing had been typed");
    }

    #[test]
    fn overlay_off_hides_the_text_and_on_toggle_or_nothing_switch_it() {
        let mut s = shell();
        assert!(s.overlay());
        assert_eq!(type_line(&mut s, "overlay off"), Effect::Redraw);
        assert!(!s.overlay());
        let v = s.view();
        assert!(v.rows.is_empty() && v.cursor.is_none() && v.underlines.is_empty());
        // shown again by the circle or the shortcut (the command cannot be typed while hidden)
        assert_eq!(s.toggle_overlay(), Effect::Redraw);
        assert_eq!(type_line(&mut s, "overlay"), Effect::Redraw);
        assert!(!s.overlay());
        s.set_overlay(true);
        type_line(&mut s, "overlay toggle");
        assert!(!s.overlay());
        s.toggle_overlay();
        type_line(&mut s, "overlay on");
        assert!(s.overlay());
        type_line(&mut s, "overlay sideways");
        assert!(s.overlay());
        assert_eq!(
            outputs(&s)[1..],
            [
                "overlay: off",
                "overlay: off",
                "overlay: off",
                "overlay: on",
                "usage: overlay [on|off|toggle]"
            ]
        );
        assert_eq!(s.set_overlay(true), Effect::None, "no change, no redraw");
    }

    #[test]
    fn while_the_overlay_is_hidden_nothing_reaches_the_shell_and_shown_again_it_is_as_it_was() {
        let mut s = shell();
        for i in 0..20 {
            type_line(&mut s, &format!("echo {i}"));
        }
        type_line(&mut s, "echo kept");
        s.key(Key::Text("half a lin".into()));
        s.key(Key::Left);
        s.scroll_by(3);
        let (before_view, before_input, before_scroll) =
            (s.view(), s.input().0.to_string(), s.scrolled());
        let before_lines: Vec<Line> = s.lines().cloned().collect();
        assert_eq!(s.input().1, "half a li".len());

        assert_eq!(s.toggle_overlay(), Effect::Redraw);
        // keys, text, pastes, a composition and the wheel: none of them does anything
        for key in [
            Key::Text("x".into()),
            Key::Backspace,
            Key::Delete,
            Key::Left,
            Key::Right,
            Key::Home,
            Key::End,
            Key::Up,
            Key::Down,
            Key::PageUp,
            Key::PageDown,
            Key::Enter,
        ] {
            assert_eq!(s.key(key.clone()), Effect::None, "{key:?}");
        }
        assert_eq!(s.paste("overlay on\nexit\n"), Effect::None);
        // a paste past the limit says nothing either (no line about it in the scrollback)
        assert_eq!(s.paste(&"x".repeat(MAX_PASTE_CHARS + 1)), Effect::None);
        assert_eq!(s.set_preedit("修"), Effect::None);
        assert_eq!(s.scroll_by(-5), Effect::None);
        assert_eq!(s.scroll_by(5), Effect::None);
        assert!(!s.overlay());

        assert_eq!(s.toggle_overlay(), Effect::Redraw);
        assert_eq!(s.view(), before_view);
        assert_eq!(s.input(), (before_input.as_str(), "half a li".len()));
        assert_eq!(s.scrolled(), before_scroll);
        assert_eq!(s.lines().cloned().collect::<Vec<_>>(), before_lines);
        // the history is as it was: Up brings back the last line entered
        s.key(Key::Up);
        assert_eq!(s.input().0, "echo kept");
    }

    #[test]
    fn hiding_the_overlay_drops_a_composition_and_keeps_the_line() {
        let mut s = shell();
        s.key(Key::Text("ab".into()));
        s.set_preedit("しゅ");
        assert_eq!(s.view().underlines.len(), 2);
        s.set_overlay(false);
        s.set_overlay(true);
        let v = s.view();
        assert!(v.underlines.is_empty());
        assert_eq!(v.rows.last().unwrap().text, format!("{PROMPT}ab"));
        assert_eq!(s.input(), ("ab", 2));
    }

    #[test]
    fn the_cursor_stands_at_the_input_methods_caret_and_stays_on_the_grid() {
        let mut s = shell();
        s.key(Key::Text("ab".into()));
        s.key(Key::Left);
        let start = PROMPT.chars().count() + 1;
        let at = |s: &Shell| s.view().cursor.map(|c| (c.row, c.col, c.width)).unwrap();
        let (row, _, _) = at(&s);
        for (caret, col, width) in [(0, 0, 2), (3, 2, 1), (4, 3, 2), (7, 5, 1)] {
            assert_eq!(s.set_preedit_at("修x語", caret), Effect::Redraw);
            assert_eq!(at(&s), (row, start + col, width), "byte {caret}");
            assert_eq!(s.view().rows[row].text, format!("{PROMPT}a修x語b"));
            assert_eq!(s.set_preedit_at("修x語", caret), Effect::None);
        }
        // a caret at the right edge, and one past it, are a cell of the grid
        s.resize(start + 4, 6);
        for caret in [0, 3, 4, 7] {
            s.set_preedit_at("修x語", caret);
            let (row, col, width) = at(&s);
            assert!(
                row < 6 && col + width <= start + 4,
                "byte {caret}: {row},{col}"
            );
        }
        s.set_preedit("");
        assert_eq!(s.input(), ("ab", 1));
    }

    #[test]
    fn up_and_down_bring_back_entered_lines() {
        let mut s = shell();
        type_line(&mut s, "echo one");
        type_line(&mut s, "echo 修");
        s.key(Key::Text("draft".into()));
        s.key(Key::Up);
        assert_eq!(s.input().0, "echo 修");
        s.key(Key::Up);
        assert_eq!(s.input().0, "echo one");
        assert_eq!(s.key(Key::Up), Effect::None);
        s.key(Key::Down);
        s.key(Key::Down);
        assert_eq!(s.input(), ("draft", 5));
    }

    #[test]
    fn a_long_line_wraps_and_the_cursor_follows_it() {
        let mut s = shell();
        s.resize(10, 10);
        // the banner wraps too: cleared, the prompt is the first row
        assert_eq!(shown(&s), ["Liminal 修", " 0.22.0", PROMPT]);
        type_line(&mut s, "clear");
        // "λ " + 8 characters fill the first row exactly: the cursor starts the next one
        s.key(Key::Text("abcdefgh".into()));
        let v = s.view();
        assert_eq!(v.rows[0].text, "λ abcdefgh");
        assert_eq!(v.rows[1].text, "");
        assert_eq!(
            v.cursor,
            Some(Cursor {
                row: 1,
                col: 0,
                width: 1
            })
        );
        // a wide character that does not fit at the end of a row moves to the next
        s.key(Key::Backspace);
        s.key(Key::Text("修".into()));
        let v = s.view();
        assert_eq!(v.rows[0].text, "λ abcdefg");
        assert_eq!(v.rows[1].text, "修");
        assert_eq!(
            v.cursor,
            Some(Cursor {
                row: 1,
                col: 2,
                width: 1
            })
        );
    }

    #[test]
    fn the_view_shows_the_last_rows_and_scrolls_back() {
        let mut s = shell();
        s.resize(40, 4);
        for i in 0..10 {
            type_line(&mut s, &format!("echo {i}"));
        }
        // the last four rows: "λ echo 9", "9", the prompt... and the row before them
        assert_eq!(shown(&s), ["8", "λ echo 9", "9", PROMPT]);
        assert_eq!(s.view().cursor.map(|c| c.row), Some(3));
        assert_eq!(s.scroll_by(2), Effect::Redraw);
        assert_eq!(shown(&s), ["7", "λ echo 8", "8", "λ echo 9"]);
        assert_eq!(s.view().cursor, None);
        // PageUp moves by the rows less one, PageDown back
        assert_eq!(s.key(Key::PageUp), Effect::Redraw);
        assert_eq!(s.scrolled(), 5);
        s.key(Key::PageDown);
        assert_eq!(s.scrolled(), 2);
        // never past the top or below the bottom
        s.scroll_by(1000);
        assert_eq!(shown(&s)[0], "Liminal 修 0.22.0");
        assert_eq!(s.scroll_by(1), Effect::None);
        s.scroll_by(-1000);
        assert_eq!(s.scrolled(), 0);
        assert_eq!(s.scroll_by(-1), Effect::None);
        // typing brings the prompt back
        s.scroll_by(3);
        s.key(Key::Text("x".into()));
        assert_eq!(s.scrolled(), 0);
    }

    #[test]
    fn reach_says_which_rows_the_view_shows() {
        let mut s = shell();
        assert_eq!(s.reach(), (0, 2, 2));
        for _ in 0..10 {
            s.key(Key::Text("echo x".into()));
            s.key(Key::Enter);
        }
        let (first, shown, total) = s.reach();
        assert_eq!((shown, first + shown), (10, total));
        assert_eq!(s.view().rows.len(), shown);
        s.scroll_by(3);
        assert_eq!(s.reach(), (first - 3, shown, total));
        s.scroll_by(isize::MAX);
        assert_eq!(s.reach(), (0, shown, total));
        s.key(Key::Text("ab".into()));
        s.edit_key("ArrowLeft", false, true);
        assert_eq!(s.input_selection(), 1..2);
    }

    #[test]
    fn a_smaller_grid_keeps_the_scroll_within_what_there_is() {
        let mut s = shell();
        s.resize(40, 3);
        for i in 0..5 {
            type_line(&mut s, &format!("echo {i}"));
        }
        s.scroll_by(1000);
        let top = s.scrolled();
        s.resize(40, 30);
        assert_eq!(s.scrolled(), 0, "everything fits: nothing to scroll");
        assert!(top > 0);
    }

    #[test]
    fn the_scrollback_keeps_the_newest_lines() {
        let mut s = shell();
        for i in 0..SCROLLBACK_LINES {
            type_line(&mut s, &format!("echo {i}"));
        }
        assert_eq!(s.lines().count(), SCROLLBACK_LINES);
        assert_eq!(
            s.lines().last().unwrap().text,
            format!("{}", SCROLLBACK_LINES - 1)
        );
    }

    #[test]
    fn composed_text_shows_underlined_at_the_cursor_and_enter_drops_it() {
        let mut s = shell();
        s.key(Key::Text("ab".into()));
        s.key(Key::Left);
        assert_eq!(s.set_preedit("しゅう"), Effect::Redraw);
        let v = s.view();
        assert_eq!(v.rows[1].text, "λ aしゅうb");
        assert_eq!(
            v.underlines,
            [
                Underline {
                    row: 1,
                    col: 3,
                    width: 2
                },
                Underline {
                    row: 1,
                    col: 5,
                    width: 2
                },
                Underline {
                    row: 1,
                    col: 7,
                    width: 2
                },
            ]
        );
        assert_eq!(
            v.cursor,
            Some(Cursor {
                row: 1,
                col: 9,
                width: 1
            })
        );
        // committed, it is typed at the cursor and the composing ends
        s.set_preedit("");
        s.key(Key::Text("修".into()));
        assert_eq!(s.input().0, "a修b");
        assert!(s.view().underlines.is_empty());
        s.set_preedit("x");
        s.key(Key::Enter);
        assert!(s.view().underlines.is_empty());
        assert_eq!(
            s.lines().last().unwrap().text,
            "a修b: unknown command (help lists the commands)"
        );
    }

    #[test]
    fn the_account_comes_from_the_environment() {
        let name = if cfg!(windows) { "USERNAME" } else { "USER" };
        let get = |k: &str| (k == name).then(|| " robin ".to_string());
        assert_eq!(account_from_env(get), "robin");
        assert_eq!(account_from_env(|_| None), "unknown");
        assert_eq!(account_from_env(|_| Some("  ".into())), "unknown");
    }

    #[test]
    fn pushing_one_line_onto_a_5000_line_shell_wraps_one_line() {
        let mut s = shell();
        s.resize(200, 60);
        // Shell::new already pushed the banner; fill to exactly SCROLLBACK_LINES (5,000).
        for i in 1..SCROLLBACK_LINES {
            s.push(format!("scrollback line {i:04}"), LineKind::Output);
        }
        assert_eq!(s.lines().count(), SCROLLBACK_LINES);

        // Warm the wrapped row cache once (the banner was already wrapped at 200 cols by resize).
        let before_warm = s.rows.borrow().scrollback_lines_wrapped;
        let _ = s.view();
        assert_eq!(
            s.rows.borrow().scrollback_lines_wrapped - before_warm,
            SCROLLBACK_LINES - 1
        );

        // Idle view() calls wrap zero scrollback lines.
        let warmed = s.rows.borrow().scrollback_lines_wrapped;
        let _ = s.view();
        assert_eq!(s.rows.borrow().scrollback_lines_wrapped, warmed);

        // Pushing 1 line onto a full 5,000-line Shell wraps exactly 1 line, not all 5,000.
        let before = s.rows.borrow().scrollback_lines_wrapped;
        s.push("newest line after 5000".into(), LineKind::Output);
        assert_eq!(s.lines().count(), SCROLLBACK_LINES);
        let view = s.view();
        assert_eq!(s.rows.borrow().scrollback_lines_wrapped - before, 1);
        assert_eq!(
            view.rows[view.rows.len() - 2].text,
            "newest line after 5000"
        );

        // Pushing a multi-row CJK/ASCII wrapping line also wraps only that 1 line and drops
        // the exact evicted row count from the front.
        let before = s.rows.borrow().scrollback_lines_wrapped;
        let long_line = format!("{}修end", "a".repeat(250));
        s.push(long_line, LineKind::Error);
        let _ = s.view();
        assert_eq!(s.rows.borrow().scrollback_lines_wrapped - before, 1);

        // Batching 5 pushes before calling view() wraps only those 5 lines.
        let before = s.rows.borrow().scrollback_lines_wrapped;
        for i in 0..5 {
            s.push(format!("batch {i}"), LineKind::Output);
        }
        let _ = s.view();
        assert_eq!(s.rows.borrow().scrollback_lines_wrapped - before, 5);

        // Every cached wrapped row matches a fresh wrap of `s.lines()` exactly.
        let expected: Vec<ViewRow> = s
            .lines()
            .flat_map(|line| {
                let kind = line.kind;
                wrap(&line.text, 200)
                    .rows
                    .into_iter()
                    .map(move |text| ViewRow { text, kind })
            })
            .collect();
        let cached: Vec<ViewRow> = s.rows.borrow().scrollback.iter().cloned().collect();
        assert_eq!(cached, expected);

        // Clear resets scrollback cleanly and a subsequent push wraps only 1 line.
        type_line(&mut s, "clear");
        let _ = s.view();
        assert!(s.rows.borrow().scrollback.is_empty());
        let before = s.rows.borrow().scrollback_lines_wrapped;
        s.push("after clear".into(), LineKind::Output);
        let _ = s.view();
        assert_eq!(s.rows.borrow().scrollback_lines_wrapped - before, 1);
        assert_eq!(s.rows.borrow().scrollback.len(), 1);
        assert_eq!(s.rows.borrow().scrollback[0].text, "after clear");
    }

    #[test]
    fn width_change_rewraps_everything_and_matches_a_fresh_wrap_exactly() {
        let mut s = shell();
        s.resize(40, 20);
        let samples = [
            ("short ascii", LineKind::Output),
            ("a修b修c修d修e修f", LineKind::Output),
            ("e\u{301}e\u{301}e\u{301} flag 🇯🇵 end", LineKind::Input),
            ("", LineKind::Output),
            (
                "a long line that wraps across several rows when the grid narrows to ten columns",
                LineKind::Error,
            ),
        ];
        // Fill past SCROLLBACK_LINES so incremental wrapping and front eviction both run first.
        for i in 0..SCROLLBACK_LINES {
            let (text, kind) = samples[i % samples.len()];
            s.push(format!("{i:04}:{text}"), kind);
        }
        let _ = s.view();
        for i in 0..25 {
            let (text, kind) = samples[i % samples.len()];
            s.push(format!("extra-{i}:{text}"), kind);
            let _ = s.view();
        }
        assert_eq!(s.lines().count(), SCROLLBACK_LINES);

        let check_against_fresh = |s: &Shell, cols: usize, height: usize| {
            let expected_rows: Vec<ViewRow> = s
                .lines()
                .flat_map(|line| {
                    let kind = line.kind;
                    wrap(&line.text, cols)
                        .rows
                        .into_iter()
                        .map(move |text| ViewRow { text, kind })
                })
                .collect();
            let cached_rows: Vec<ViewRow> = s.rows.borrow().scrollback.iter().cloned().collect();
            assert_eq!(cached_rows, expected_rows, "scrollback rows at cols={cols}");

            let mut fresh = shell();
            type_line(&mut fresh, "clear");
            for line in s.lines() {
                fresh.push(line.text.clone(), line.kind);
            }
            fresh.resize(cols, height);
            assert_eq!(s.view(), fresh.view(), "view mismatch at {cols}x{height}");
        };

        // Narrowing width rewraps all 5,000 lines and matches a fresh wrap exactly.
        let before = s.rows.borrow().scrollback_lines_wrapped;
        s.resize(10, 20);
        let _ = s.view();
        assert_eq!(
            s.rows.borrow().scrollback_lines_wrapped - before,
            SCROLLBACK_LINES
        );
        check_against_fresh(&s, 10, 20);

        // Widening width rewraps all 5,000 lines again and matches a fresh wrap exactly.
        let before = s.rows.borrow().scrollback_lines_wrapped;
        s.resize(80, 20);
        let _ = s.view();
        assert_eq!(
            s.rows.borrow().scrollback_lines_wrapped - before,
            SCROLLBACK_LINES
        );
        check_against_fresh(&s, 80, 20);

        // Changing height alone does not rewrap any scrollback lines.
        let before = s.rows.borrow().scrollback_lines_wrapped;
        s.resize(80, 30);
        let _ = s.view();
        assert_eq!(s.rows.borrow().scrollback_lines_wrapped - before, 0);
        check_against_fresh(&s, 80, 30);
    }

    #[test]
    fn view_generation_bumps_on_visible_changes_and_stays_constant_when_idle() {
        let mut s = shell();
        let g0 = s.view_generation();
        // Idle view(), same-size resize, animation/scheme metadata, and no-op operations keep
        // the generation constant.
        let _ = s.view();
        let _ = s.view();
        s.resize(40, 10);
        s.set_animation(false);
        s.set_schemes(&[("mystify", "lines")], Some("mystify"));
        assert_eq!(s.set_overlay(true), Effect::None);
        assert_eq!(s.scroll_by(0), Effect::None);
        assert_eq!(s.key(Key::Backspace), Effect::None);
        assert_eq!(s.view_generation(), g0);

        // Every visible mutation bumps view_generation.
        let mut prev = g0;
        let mut assert_bumped = |s: &Shell, what: &str| {
            let now = s.view_generation();
            assert!(
                now > prev,
                "{what}: expected generation > {prev}, got {now}"
            );
            prev = now;
        };

        assert_eq!(s.key(Key::Text("abc".into())), Effect::Redraw);
        assert_bumped(&s, "type text");
        assert_eq!(s.key(Key::Left), Effect::Redraw);
        assert_bumped(&s, "cursor left");
        assert_eq!(s.set_preedit("修"), Effect::Redraw);
        assert_bumped(&s, "set preedit");
        assert_eq!(s.set_preedit(""), Effect::Redraw);
        assert_bumped(&s, "clear preedit");
        assert_eq!(s.key(Key::Enter), Effect::Redraw);
        assert_bumped(&s, "enter");

        for i in 0..20 {
            s.push(format!("line {i}"), LineKind::Output);
            assert_bumped(&s, "push");
        }
        assert_eq!(s.scroll_by(3), Effect::Redraw);
        assert_bumped(&s, "scroll_by");
        s.resize(40, 12);
        assert_bumped(&s, "height resize");
        s.resize(50, 12);
        assert_bumped(&s, "width resize");
        assert_eq!(s.toggle_overlay(), Effect::Redraw);
        assert_bumped(&s, "hide overlay");
        assert_eq!(s.toggle_overlay(), Effect::Redraw);
        assert_bumped(&s, "show overlay");
        assert_eq!(type_line(&mut s, "clear"), Effect::Redraw);
        assert_bumped(&s, "clear");
    }
}

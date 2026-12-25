//! The emulator: bytes in, a screen out. [`Term`] owns the parser, the OSC reader in front of it and the state
//! ([`Core`]); the window feeds it a tab's output and reads its screen, its replies (for the pty) and its
//! events (for the chrome).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use crate::cell::{Cell, Color, Pen};
use crate::grid::Grid;
use crate::osc::{OscReader, Progress};
use crate::scrollback::{BYTES_MAX, Budget, ROWS_MAX, Scrollback};
use crate::select::Selection;
use crate::tables::{Clusters, Extras, Links};
use crate::width::Widths;

/// The reply queue's cap: replies past it are dropped and counted.
pub const REPLIES_MAX: usize = 64 << 10;
/// The window's event queue's cap, in events and in bytes.
pub const EVENTS_MAX: usize = 256;
pub const EVENTS_BYTES_MAX: usize = 1 << 20;
/// REP's work budget: the cells it may write for each byte read. What a read leaves unspent is carried to the next, at
/// most one screen of it, so small reads earn no more than large ones.
pub const REP_CELLS_PER_BYTE: usize = 16;
/// The title stack's depth (CSI 22 and 23 t).
pub const TITLE_STACK_MAX: usize = 10;
/// A title's cap in bytes.
pub const TITLE_MAX: usize = 1024;

pub(crate) struct SavedTitle {
    pub(crate) icon: Option<String>,
    pub(crate) window: Option<String>,
}
/// The unsupported sequences kept, by shape.
pub const SHAPES_MAX: usize = 256;
/// A DCS payload kept (DECRQSS, XTGETTCAP).
pub const DCS_MAX: usize = 4 << 10;
/// The smallest screen, and the largest, which is the limit for a console.
pub const MIN_COLS: usize = 2;
pub const MIN_ROWS: usize = 1;
pub const MAX_COLS: usize = 1000;
pub const MAX_ROWS: usize = 500;

/// What runs the tab's pty, for the rules that differ (widths and resizing).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TabKind {
    /// A Linux pty: the program's widths, reflow both ways.
    #[default]
    Program,
    /// Windows' inbox ConPTY: conhost's widths; on a resize the screen and the scrollback reflow together, anchored at
    /// the cursor's row, and rows never come back from the scrollback.
    ConptyInbox,
}

impl TabKind {
    fn widths(self, ambiguous_wide: bool) -> Widths {
        match self {
            Self::Program => Widths::Program { ambiguous_wide },
            Self::ConptyInbox => Widths::Conhost,
        }
    }
}

/// The cursor's shape (DECSCUSR).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// Colours from Xiu's theme: the 16-colour palette and the defaults. 16-255 are xterm's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub ansi: [[u8; 3]; 16],
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub cursor: [u8; 3],
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            ansi: [
                [0, 0, 0],
                [205, 49, 49],
                [13, 188, 121],
                [229, 229, 16],
                [36, 114, 200],
                [188, 63, 188],
                [17, 168, 205],
                [229, 229, 229],
                [102, 102, 102],
                [241, 76, 76],
                [35, 209, 139],
                [245, 245, 67],
                [59, 142, 234],
                [214, 112, 214],
                [41, 184, 219],
                [255, 255, 255],
            ],
            fg: [196, 196, 196],
            bg: [0, 0, 0],
            cursor: [220, 220, 220],
        }
    }
}

/// xterm's 256-colour palette over a theme's 16.
pub fn palette(theme: &Theme) -> [[u8; 3]; 256] {
    let mut p = [[0u8; 3]; 256];
    p[..16].copy_from_slice(&theme.ansi);
    let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
    for i in 0..216 {
        p[16 + i] = [level(i / 36), level((i / 6) % 6), level(i % 6)];
    }
    for i in 0..24 {
        let v = (8 + i * 10) as u8;
        p[232 + i] = [v, v, v];
    }
    p
}

/// A tab's emulator, as the window makes it.
#[derive(Clone, Debug)]
pub struct Config {
    pub cols: usize,
    pub rows: usize,
    pub kind: TabKind,
    /// The profile's CJK setting: ambiguous characters, and plane 16, two columns. Not on inbox ConPTY tabs.
    pub ambiguous_wide: bool,
    /// Extra word characters alongside Unicode alphanumerics. None keeps Xiu's default word boundaries.
    pub select_by_word_characters: Option<String>,
    /// Keep DEC mode 2027 permanently set for a producer that lays out grapheme clusters (Xiu's line shell).
    /// A pty starts with the mode reset and can change it with DECSET/DECRST.
    pub grapheme_always_on: bool,
    pub scrollback_rows: usize,
    pub scrollback_bytes: usize,
    /// The total over all tabs, shared.
    pub budget: Option<Arc<Budget>>,
    pub theme: Theme,
    /// The profile's cursor; programs set the shape (DECSCUSR), the blink stays the profile's unless
    /// `programs_may_blink`.
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    pub programs_may_blink: bool,
    /// Programs may write the clipboard: XTGETTCAP says so (`Ms`). The write itself is the window's.
    pub clipboard_writes: bool,
    /// Xiu's version, for XTVERSION only (DA2 is a fixed constant).
    pub version: String,
    /// Answer checksums of the screen (DECRQCRA). Cell by cell they tell a program what stands there, also from
    /// before it started, so only tests set this: no preference, profile or escape sequence does.
    pub screen_checksums: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            cols: 80,
            rows: 24,
            kind: TabKind::Program,
            ambiguous_wide: false,
            select_by_word_characters: None,
            grapheme_always_on: false,
            scrollback_rows: ROWS_MAX,
            scrollback_bytes: BYTES_MAX,
            budget: None,
            theme: Theme::default(),
            cursor_shape: CursorShape::Block,
            cursor_blink: true,
            programs_may_blink: false,
            clipboard_writes: false,
            version: env!("CARGO_PKG_VERSION").to_string(),
            screen_checksums: false,
        }
    }
}

/// The graphic character sets available for G0 through G3.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Charset {
    #[default]
    Ascii,
    Graphics,
    British,
    Dutch,
    Finnish,
    French,
    FrenchCanadian,
    German,
    Italian,
    NorwegianDanish,
    Spanish,
    Swedish,
    Swiss,
}

/// The cursor: its place, xterm's pending wrap, the pen and the character sets.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    /// xterm's last-column state (`xenl`): the next printed character wraps first.
    pub pending: bool,
    pub pen: Pen,
    /// G0 and G1.
    pub g: [Charset; 2],
    /// G2 and G3.
    pub g2_g3: [Charset; 2],
    /// The locking shift in GL: 0 (SI), 1 (SO), 2 (LS2) or 3 (LS3).
    pub gl: usize,
}

impl Cursor {
    pub(crate) fn charset(&self, slot: usize) -> Charset {
        if slot < 2 {
            self.g[slot]
        } else {
            self.g2_g3[slot - 2]
        }
    }

    pub(crate) fn designate_charset(&mut self, slot: usize, charset: Charset) {
        if slot < 2 {
            self.g[slot] = charset;
        } else {
            self.g2_g3[slot - 2] = charset;
        }
    }
}

/// What DECSC (and 1048) keep, one per screen: as xterm's, the pending wrap and origin mode too.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Saved {
    pub cursor: Cursor,
    pub origin: bool,
}

/// Mouse reporting (modes 9, 1000, 1002, 1003).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, PartialOrd, Ord)]
pub enum MouseMode {
    #[default]
    Off,
    /// 9: presses only, no modifiers.
    X10,
    /// 1000: presses and releases.
    Press,
    /// 1002: and motion with a button held.
    Button,
    /// 1003: and all motion.
    Any,
}

/// The modes DECSET, DECRST, SM and RM change.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Modes {
    pub app_cursor: bool,
    pub reverse: bool,
    pub origin: bool,
    pub autowrap: bool,
    /// Mode 12 as the program set it; the blink shown is the profile's unless it lets programs choose.
    pub blink: bool,
    pub cursor_visible: bool,
    pub app_keypad: bool,
    pub backspace_bs: bool,
    /// One mouse mode, as xterm keeps it: setting 9, 1000, 1002 or 1003 replaces the others, and resetting any of
    /// them turns reporting off.
    pub mouse_mode: MouseMode,
    pub sgr_mouse: bool,
    /// DEC 1016 selects SGR text-area pixels independently of tracking.
    pub pixel_mouse: bool,
    pub focus: bool,
    pub alt_scroll: bool,
    pub bracketed_paste: bool,
    /// DEC 9001, negotiated by this session's ConPTY. Unavailable to ordinary PTYs.
    pub win32_input: bool,
    pub sync: bool,
    /// DEC mode 2027: print extended grapheme clusters as single cells.
    pub grapheme: bool,
    pub insert: bool,
    pub newline: bool,
    /// DECANM reset: VT52 mode, left by `ESC <` (xterm's VT52 emulation).
    pub vt52: bool,
    /// DECNRCM (DEC 42) enables national replacement characters.
    pub nrcs: bool,
    /// DECLRMM (DEC 69): `CSI Pl ; Pr s` sets the left and right margins instead of saving the cursor.
    pub lrmm: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Modes {
            app_cursor: false,
            reverse: false,
            origin: false,
            autowrap: true,
            blink: false,
            cursor_visible: true,
            app_keypad: false,
            backspace_bs: false,
            mouse_mode: MouseMode::Off,
            sgr_mouse: false,
            pixel_mouse: false,
            focus: false,
            // on at start and after RIS
            alt_scroll: true,
            bracketed_paste: false,
            win32_input: false,
            sync: false,
            grapheme: false,
            insert: false,
            newline: false,
            vt52: false,
            nrcs: false,
            lrmm: false,
        }
    }
}

impl Modes {
    pub fn mouse(&self) -> MouseMode {
        self.mouse_mode
    }

    /// DECSET or DECRST of a mouse mode.
    pub(crate) fn set_mouse(&mut self, mode: MouseMode, on: bool) {
        self.mouse_mode = if on { mode } else { MouseMode::Off };
    }
}

/// What the window learns from the stream, in order (at most [`EVENTS_MAX`] waiting).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The title changed (cleaned).
    Title(String),
    Bell,
    /// Untrusted requests. Only the viewer policy can deliver these.
    Viewer(ViewerAction),
}

/// A request carries data only. No terminal escape opens a link by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewerAction {
    /// A viewer selected an OSC 8 hyperlink.
    Open(String),
    /// Only a desktop viewer may issue this after judging a local file URI.
    Reveal(String),
    /// OSC 52 write, after decoding and cleaning.
    Clipboard(String),
    /// OSC 7 report. This is never evidence of a usable cwd.
    Folder(String),
}

impl Event {
    /// What it holds, for the queue's cap.
    pub fn bytes(&self) -> usize {
        std::mem::size_of::<Event>()
            + match self {
                Event::Title(s)
                | Event::Viewer(
                    ViewerAction::Clipboard(s)
                    | ViewerAction::Folder(s)
                    | ViewerAction::Open(s)
                    | ViewerAction::Reveal(s),
                ) => s.len(),
                Event::Bell => 0,
            }
    }
}

/// What `term.cap` counts: everything a cap or a refusal stopped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub osc_capped: u64,
    pub osc_cancelled: u64,
    pub dcs_capped: u64,
    pub marks_dropped: u64,
    pub clusters_full: u64,
    pub links_full: u64,
    pub extras_full: u64,
    pub replies_dropped: u64,
    pub events_dropped: u64,
    pub clipboard_reads_refused: u64,
    pub scrollback_evicted: u64,
    pub rep_clamped: u64,
    /// Screen-wide work cut short by the work budget REP shares (DECALN's fill, and the rows of SU, SD, IL and DL past
    /// the first): counted, never silent.
    pub work_clamped: u64,
    pub shapes_overflow: u64,
    /// Scans of both screens to collect a full cluster or link table.
    pub cluster_scans: u64,
    pub link_scans: u64,
    pub extra_scans: u64,
    /// Clipboard writes and titles a newer one replaced while waiting.
    pub events_replaced: u64,
    /// Controls taken out of OSC 52 text.
    pub clipboard_controls_removed: u64,
}

/// When a full table may be scanned again. A scan of both screens frees what nothing holds; when it freed an eighth of
/// the table it has paid for itself and the next full table scans again at once. When it freed less, the table is full
/// of live entries and the next scan waits for [`ScanGate::BYTES`] of input: until then a further entry is dropped and
/// counted, so a stream of marks or links costs at most one scan per 8 KiB.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScanGate {
    credit: usize,
    paid: bool,
}

impl ScanGate {
    pub(crate) const BYTES: usize = 8 << 10;

    fn new() -> ScanGate {
        ScanGate {
            credit: 0,
            paid: true,
        }
    }

    /// Input read: credit towards the next scan.
    pub(crate) fn feed(&mut self, n: usize) {
        self.credit = (self.credit + n).min(Self::BYTES);
    }

    pub(crate) fn open(&self) -> bool {
        self.paid || self.credit >= Self::BYTES
    }

    pub(crate) fn scanned(&mut self, paid: bool) {
        self.credit = 0;
        self.paid = paid;
    }
}

/// What a tab holds in memory, each part counted where it is kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    /// The scrollback's charge, the size the caps and the shared total go by.
    pub history: usize,
    /// The scrollback's own tables, which its rows' cap bounds.
    pub history_index: usize,
    /// Both screens' cells.
    pub cells: usize,
    pub clusters: usize,
    pub links: usize,
}

/// An unsupported sequence by its shape only, never its bytes: the introducer (`[`, `]`, `P` or ESC's own 0x1B), the
/// private marker, the first intermediate, the final byte, the number of parameters, and for an OSC its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Shape {
    pub intro: u8,
    pub private: u8,
    pub inter: u8,
    pub fin: u8,
    pub params: u8,
    pub num: u32,
}

/// A DCS being received.
#[derive(Debug)]
pub(crate) enum Dcs {
    /// DECRQSS (`$ q`)
    Rqss(Vec<u8>),
    /// XTGETTCAP (`+ q`)
    Getcap(Vec<u8>),
    Ignored,
}

/// The emulator's state; [`Term`] puts the parser in front of it.
pub struct Core {
    pub(crate) keyboard: crate::keyboard::Session,
    pub(crate) cfg: Config,
    pub(crate) widths: Widths,
    pub(crate) cols: usize,
    pub(crate) rows: usize,
    pub(crate) primary: Grid,
    pub(crate) alt: Grid,
    pub(crate) alt_on: bool,
    /// kitty's keyboard flags and stack, the primary screen's then the alternate's.
    pub(crate) kitty: [crate::input::KittyKeys; 2],
    pub(crate) sb: Scrollback,
    pub(crate) cur: Cursor,
    /// SS2 or SS3, consumed by the next printable character.
    pub(crate) single_shift: Option<usize>,
    /// The primary screen's cursor while the alternate screen is shown: kept at every switch, so a resize rewraps
    /// the primary screen around it under 47 and 1047 as under 1049.
    pub(crate) primary_cur: Cursor,
    /// Logical cursor and pre-resize row offset while an unmarked editor awaits its redraw.
    pub(crate) editor_resize: Option<(Cursor, usize)>,
    /// [primary, alternate]
    pub(crate) saved: [Saved; 2],
    pub(crate) top: usize,
    pub(crate) bottom: usize,
    /// DECSLRM's left and right margins, inclusive; the whole width unless DECLRMM set them.
    pub(crate) left: usize,
    pub(crate) right: usize,
    /// DECSACE: 2 selects exact rectangles, other values select a stream.
    pub(crate) attr_extent: u16,
    pub(crate) modes: Modes,
    pub(crate) sync_epoch: u64,
    pub(crate) tabs: Vec<bool>,
    pub(crate) title: String,
    pub(crate) icon_title: String,
    pub(crate) title_stack: Vec<SavedTitle>,
    pub(crate) palette: Box<[[u8; 3]; 256]>,
    /// The theme's palette, kept so RIS copies it only when a program changed the palette: a stream of RIS costs
    /// little.
    pub(crate) theme_palette: Box<[[u8; 3]; 256]>,
    pub(crate) fg: [u8; 3],
    pub(crate) osc_bg: Option<[u8; 3]>,
    pub(crate) cursor_color: [u8; 3],
    pub(crate) special_colors: [Option<[u8; 3]>; 5],
    pub(crate) extra_dynamic_colors: [Option<[u8; 3]>; 7],
    pub(crate) cursor_shape: Option<CursorShape>,
    pub(crate) cursor_blink_set: Option<bool>,
    /// The blink the program chose last, by DECSCUSR (None: the profile's) or by mode 12.
    pub(crate) blink_last: Option<bool>,
    /// DECSCUSR's last value, for DECRQSS
    pub(crate) decscusr: u16,
    pub(crate) replies: Vec<u8>,
    pub(crate) keyboard_replies: Vec<std::ops::Range<usize>>,
    pub(crate) reply_owner: Option<Arc<()>>,
    pub(crate) events: VecDeque<Event>,
    /// The bytes the waiting events hold.
    pub(crate) events_bytes: usize,
    pub(crate) counts: Counts,
    pub(crate) shapes: BTreeMap<Shape, u64>,
    pub(crate) clusters: Clusters,
    pub(crate) extras: Extras,
    pub(crate) links: Links,
    pub(crate) cluster_gate: ScanGate,
    pub(crate) link_gate: ScanGate,
    pub(crate) extra_gate: ScanGate,
    /// The cells REP may still write: earned by the bytes read, at most one screen carried from one `advance` to the
    /// next; a new tab starts with one screen. The screen-wide sequences share it: DECALN pays for its fill, and SU,
    /// SD, IL and DL for the rows they move. ED is never cut and spends none of it (`erase_display`).
    pub(crate) work_budget: usize,
    pub(crate) damage: u32,
    /// The generation at which every row of the screen last changed at once (a scroll, a switch of screens).
    pub(crate) screen_damage: u32,
    pub(crate) screen_revision: u32,
    pub(crate) now: u64,
    pub(crate) last_char: Option<char>,
    /// What a print at the last column without autowrap did, for the marks that come right behind it.
    pub(crate) edge: crate::screen::Edge,
    /// Start column of the grapheme that the next scalar may extend on the cursor's row.
    pub(crate) grapheme_col: Option<usize>,
    pub(crate) grapheme_backup: Option<Box<crate::screen::GraphemeBackup>>,
    /// Segmentation context after the cell reached its storage cap. Empty in ordinary printing.
    pub(crate) grapheme_tail: String,
    /// REP's last grapheme (scalar or cluster-table key, and its width), independent of cursor movement.
    pub(crate) last_cluster: Option<(u32, usize)>,
    pub(crate) dcs: Option<Dcs>,
    pub(crate) selection: Option<Selection>,
    /// Original rows of a block after reflow, in reading order.
    pub(crate) selection_segments: Vec<Selection>,
    pub(crate) folder: Option<String>,
    pub(crate) prompt_mark: Option<char>,
    /// OSC 133 prompt, command and output boundaries, separately per screen.
    pub(crate) shell_marks: [[Option<crate::select::Point>; 3]; 2],
    pub(crate) progress: Option<Progress>,
    pub(crate) palette_dirty: bool,
    /// The cell's size in pixels, for XTWINOPS 14 and 16 (the window sets it).
    pub(crate) cell_px: (u32, u32),
    /// VT52 escape state: 0 ground, 1 after ESC, 2 after ESC Y, 3 after its row byte (kept in `vt52_row`).
    pub(crate) vt52_esc: u8,
    pub(crate) vt52_row: u8,
    /// Ground-state ASCII span routing counters, for tests that pin the fast path.
    #[cfg(test)]
    pub(crate) ascii_span_calls: u64,
    #[cfg(test)]
    pub(crate) ascii_span_bytes: u64,
}

/// A tab's emulator.
pub struct Term {
    parser: vte::Parser,
    pub(crate) reader: OscReader,
    pub(crate) core: Core,
    /// How far a `CSI ? Pm l` (DECRST, perhaps DECANM's reset) has come, across reads: 0 none, 1 ESC, 2 `ESC [`,
    /// 3 in its parameters.
    rst: u8,
}

impl Core {
    fn new(mut cfg: Config) -> Core {
        cfg.cols = cfg.cols.clamp(MIN_COLS, MAX_COLS);
        cfg.rows = cfg.rows.clamp(MIN_ROWS, MAX_ROWS);
        let widths = cfg.kind.widths(cfg.ambiguous_wide);
        let (cols, rows) = (cfg.cols, cfg.rows);
        let sb = Scrollback::new(
            cfg.scrollback_rows,
            cfg.scrollback_bytes,
            cfg.budget.clone(),
        );
        let theme = cfg.theme.clone();
        Core {
            keyboard: Default::default(),
            widths,
            cols,
            rows,
            primary: Grid::new(cols, rows),
            alt: Grid::new(cols, rows),
            alt_on: false,
            kitty: Default::default(),
            sb,
            cur: Cursor::default(),
            single_shift: None,
            editor_resize: None,
            primary_cur: Cursor::default(),
            saved: [Saved::default(); 2],
            top: 0,
            bottom: rows - 1,
            attr_extent: 0,
            left: 0,
            right: cols - 1,
            sync_epoch: 0,
            modes: Modes {
                grapheme: cfg.grapheme_always_on,
                ..Modes::default()
            },
            tabs: default_tabs(cols),
            title: String::new(),
            icon_title: String::new(),
            title_stack: Vec::new(),
            palette: Box::new(palette(&theme)),
            theme_palette: Box::new(palette(&theme)),
            fg: theme.fg,
            osc_bg: None,
            cursor_color: theme.cursor,
            special_colors: [None; 5],
            extra_dynamic_colors: [None; 7],
            cursor_shape: None,
            cursor_blink_set: None,
            blink_last: None,
            decscusr: 0,
            replies: Vec::new(),
            keyboard_replies: Vec::new(),
            reply_owner: None,
            events: VecDeque::new(),
            events_bytes: 0,
            counts: Counts::default(),
            shapes: BTreeMap::new(),
            clusters: Clusters::default(),
            extras: Extras::default(),
            links: Links::default(),
            cluster_gate: ScanGate::new(),
            link_gate: ScanGate::new(),
            extra_gate: ScanGate::new(),
            work_budget: cols * rows,
            damage: 1,
            screen_damage: 1,
            screen_revision: 1,
            now: 0,
            last_char: None,
            edge: Default::default(),
            grapheme_col: None,
            grapheme_backup: None,
            grapheme_tail: String::new(),
            last_cluster: None,
            dcs: None,
            selection: None,
            selection_segments: Vec::new(),
            folder: None,
            prompt_mark: None,
            shell_marks: Default::default(),
            progress: None,
            palette_dirty: false,
            cell_px: (10, 20),
            vt52_esc: 0,
            vt52_row: 0,
            #[cfg(test)]
            ascii_span_calls: 0,
            #[cfg(test)]
            ascii_span_bytes: 0,
            cfg,
        }
    }

    pub(crate) fn grid(&self) -> &Grid {
        if self.alt_on {
            &self.alt
        } else {
            &self.primary
        }
    }

    pub(crate) fn grid_mut(&mut self) -> &mut Grid {
        if self.alt_on {
            &mut self.alt
        } else {
            &mut self.primary
        }
    }

    pub(crate) fn blank(&self) -> Cell {
        Cell::erased(self.cur.pen.bg)
    }

    /// A reply for the pty: queued, or dropped and counted past [`REPLIES_MAX`].
    pub(crate) fn reply(&mut self, bytes: &[u8]) {
        if self.replies.len() + bytes.len() > REPLIES_MAX {
            self.counts.replies_dropped += 1;
        } else {
            self.replies.extend_from_slice(bytes);
        }
    }

    /// An event for the window: a clipboard write or a title replaces the one of its kind still waiting (the window
    /// takes at most one write a second and shows the last title), and the queue is capped in events and in bytes, past
    /// which events are dropped and counted.
    pub(crate) fn event(&mut self, e: Event) {
        let same = |w: &Event| {
            matches!(
                (w, &e),
                (
                    Event::Viewer(ViewerAction::Clipboard(_)),
                    Event::Viewer(ViewerAction::Clipboard(_))
                ) | (Event::Title(_), Event::Title(_))
            )
        };
        if let Some(i) = self.events.iter().position(same) {
            let old = self.events.remove(i).map_or(0, |w| w.bytes());
            self.events_bytes -= old;
            self.counts.events_replaced += 1;
        }
        if self.events.len() >= EVENTS_MAX || self.events_bytes + e.bytes() > EVENTS_BYTES_MAX {
            self.counts.events_dropped += 1;
        } else {
            self.events_bytes += e.bytes();
            self.events.push_back(e);
        }
    }

    pub(crate) fn unsupported(&mut self, shape: Shape) {
        if let Some(n) = self.shapes.get_mut(&shape) {
            *n += 1;
        } else if self.shapes.len() >= SHAPES_MAX {
            self.counts.shapes_overflow += 1;
        } else {
            self.shapes.insert(shape, 1);
        }
    }

    /// What `n` bytes of input pay for: credit towards a scan of a full table, and REP's cells,
    /// [`REP_CELLS_PER_BYTE`] a byte on top of what the reads before left, at most one screen of it: a stream of `x CSI
    /// 65535 b` in reads of one sequence each earns what it does in one read.
    fn budget_input(&mut self, n: usize) {
        self.cluster_gate.feed(n);
        self.link_gate.feed(n);
        self.extra_gate.feed(n);
        self.work_budget = self
            .work_budget
            .min(self.rows.saturating_mul(self.cols))
            .saturating_add(n.saturating_mul(REP_CELLS_PER_BYTE));
    }

    /// The end of a read: rows erased to another blank during it are written now, once each, so the
    /// window's copy, and everything outside the read, sees every row as it is.
    pub(crate) fn settle(&mut self) {
        self.primary.settle();
        self.alt.settle();
        self.discard_evicted_selection();
    }

    fn discard_evicted_selection(&mut self) {
        if self
            .selection
            .is_some_and(|s| !s.alt && s.ordered().0.line < self.sb.first_abs())
        {
            self.selection = None;
        }
    }

    /// The absolute line of a primary screen row (the scrollback's numbering).
    pub(crate) fn abs_row(&self, row: usize) -> u64 {
        self.sb.first_abs() + self.sb.len() as u64 + row as u64
    }
}

pub(crate) fn default_tabs(cols: usize) -> Vec<bool> {
    (0..cols).map(|c| c % 8 == 0 && c > 0).collect()
}

/// [`default_tabs`] in place, keeping the vector's room (RIS, many a second).
pub(crate) fn reset_tabs(tabs: &mut Vec<bool>, cols: usize) {
    tabs.clear();
    tabs.extend((0..cols).map(|c| c % 8 == 0 && c > 0));
}

impl Term {
    pub fn new(cfg: Config) -> Term {
        Term {
            parser: vte::Parser::new(),
            reader: OscReader::new(),
            core: Core::new(cfg),
            rst: 0,
        }
    }

    /// The replacement transport starts with its own capabilities and no negotiation or pending
    /// input from the old session. Keep the saved layout and archive the screen, even after an
    /// incomplete OSC.
    pub fn restart_session(&mut self, kind: TabKind) {
        self.parser = vte::Parser::new();
        self.reader = OscReader::new();
        self.core.dcs = None;
        self.core.replies.clear();
        self.core.keyboard_replies.clear();
        self.core.reply_owner = None;
        self.core.events.clear();
        self.core.events_bytes = 0;
        self.core.folder = None;
        self.core.prompt_mark = None;
        self.core.modes.vt52 = false;
        self.core.vt52_esc = 0;
        self.rst = 0;
        self.advance(b"\x1b[2J\x1bc");
        self.core.cfg.kind = kind;
        self.core.cfg.clipboard_writes = false;
        self.core.widths = kind.widths(self.core.cfg.ambiguous_wide);
    }

    /// A sound terminal in the place of one that panicked half way through its input, and may fail again whoever
    /// reads it: a new one of the same settings, size, title and keyboard, with the text of the old one, as far as
    /// that can still be read. Its colours, modes and other screen are gone.
    pub fn rebuilt(mut self) -> Term {
        use crate::select::NoSubst;
        use std::panic::{AssertUnwindSafe, catch_unwind};
        /// The lines of text kept at most.
        const KEPT: u64 = 2000;
        let c = &mut self.core;
        let mut cfg = c.cfg.clone();
        (cfg.cols, cfg.rows) = (c.cols, c.rows);
        let (damage, cell_px) = (c.damage, c.cell_px);
        let keyboard = std::mem::take(&mut c.keyboard);
        let title = std::mem::take(&mut c.title);
        let mut text = String::new();
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let end = self.core.abs_row(self.core.rows);
            for line in end.saturating_sub(KEPT).max(self.core.sb.first_abs())..end {
                if !self.row_text(line, 0..self.core.cols, &NoSubst, &mut text) {
                    text.push_str("\r\n");
                }
            }
        }));
        // before the new one takes its share of the history's budget
        let _ = catch_unwind(AssertUnwindSafe(|| drop(self)));
        let mut term = Term::filled(cfg, |term| {
            // later than all that was drawn, so nothing is taken for drawn already
            term.core.damage = damage;
            term.advance(text.trim_end().as_bytes());
        });
        term.core.damage = term.core.damage.max(damage);
        term.core.keyboard = keyboard;
        term.core.title = title;
        term.core.cell_px = cell_px;
        term
    }

    /// A new terminal with what `fill` writes, or an empty one when that panics: the text a terminal failed on can
    /// fail again.
    pub(crate) fn filled(cfg: Config, fill: impl FnOnce(&mut Term)) -> Term {
        let mut term = Term::new(cfg.clone());
        let filled = std::panic::AssertUnwindSafe(|| fill(&mut term));
        if std::panic::catch_unwind(filled).is_err() {
            term = Term::new(cfg);
        }
        term
    }

    /// Feeds a tab's output.
    pub fn advance(&mut self, bytes: &[u8]) {
        let _parse = xiu_perf::span("term.parse");
        let c = &mut self.core;
        c.damage = c.damage.wrapping_add(1).max(1);
        c.resume_after_resize(bytes);
        c.budget_input(bytes.len());
        let gone = c.sb.apply_budget();
        c.counts.scrollback_evicted += gone as u64;
        let mut rest = bytes;
        while !rest.is_empty() {
            let n = if self.core.modes.vt52 {
                self.advance_vt52(rest)
            } else {
                // stop after each DECRST to see whether VT52 began, so no byte after it reaches the ANSI parser
                let n = self.decrst_end(rest).unwrap_or(rest.len());
                self.reader
                    .advance(&mut self.parser, &mut self.core, &rest[..n]);
                n
            };
            rest = &rest[n..];
        }
        self.core.settle();
    }

    /// Where the first `CSI ? Pm l` in `bytes` ends, if one does; the state carries over to the next read.
    fn decrst_end(&mut self, bytes: &[u8]) -> Option<usize> {
        let mut i = 0;
        while i < bytes.len() {
            if self.rst == 0 {
                i += memchr::memchr(0x1b, &bytes[i..])?;
            }
            let b = bytes[i];
            i += 1;
            self.rst = match (self.rst, b) {
                (_, 0x1b) => 1,
                (1, b'[') => 2,
                (2, b'?') => 3,
                (3, b'0'..=b'9' | b';') => 3,
                (3, b'l') => {
                    self.rst = 0;
                    return Some(i);
                }
                _ => 0,
            };
        }
        None
    }

    /// VT52 mode (xterm's DECANM reset): returns how many bytes it took, stopping after `ESC <`. Everything but ESC
    /// and its sequences goes to `vte` in its ground state (printables, UTF-8 and C0 controls as in ANSI mode).
    fn advance_vt52(&mut self, bytes: &[u8]) -> usize {
        let c = &mut self.core;
        let mut i = 0;
        while i < bytes.len() {
            if c.vt52_esc == 0 {
                let end = memchr::memchr(0x1b, &bytes[i..]).map_or(bytes.len(), |j| i + j);
                if end > i {
                    self.parser.advance(c, &bytes[i..end]);
                    i = end;
                    continue;
                }
                c.end_grapheme();
                c.vt52_esc = 1;
                i += 1;
                continue;
            }
            let b = bytes[i];
            i += 1;
            match c.vt52_esc {
                2 => {
                    c.vt52_row = b;
                    c.vt52_esc = 3;
                }
                3 => {
                    c.vt52_esc = 0;
                    let row = c.vt52_row.saturating_sub(32) as usize;
                    c.goto(row, b.saturating_sub(32) as usize);
                }
                _ => {
                    c.vt52_esc = 0;
                    if c.vt52_escape(b) {
                        return i;
                    }
                }
            }
        }
        i
    }

    /// The bench's comparison only (the OSC reader's cost): the bytes straight into `vte`, no reader in front. Never a
    /// tab's: OSC strings are then dropped.
    #[doc(hidden)]
    pub fn advance_vte_only(&mut self, bytes: &[u8]) {
        self.core.damage = self.core.damage.wrapping_add(1).max(1);
        self.core.resume_after_resize(bytes);
        self.core.budget_input(bytes.len());
        self.parser.advance(&mut self.core, bytes);
        self.core.settle();
    }

    /// Feeds output that arrived at `now` (the owner's clock; rows keep it).
    pub fn advance_at(&mut self, now: u64, bytes: &[u8]) {
        self.core.now = now;
        self.advance(bytes);
    }

    /// Lets scrollback rows go if the shared total asked this tab to; the window calls it for every tab now and then.
    pub fn apply_budget(&mut self) {
        let c = &mut self.core;
        let gone = c.sb.apply_budget();
        c.counts.scrollback_evicted += gone as u64;
        c.discard_evicted_selection();
    }

    /// Retired readers may still own the terminal after the window drops a tab.
    pub fn leave_history_budget(&mut self) {
        self.core.cfg.budget = None;
        self.core.sb.leave_budget();
    }

    pub fn oldest_history_time(&self) -> Option<u64> {
        self.core.sb.budget_front()
    }

    /// Recheck the candidate under the tab lock. Output may have displaced it.
    pub fn evict_history_row(&mut self, time: u64) -> bool {
        let c = &mut self.core;
        if c.sb.budget_front() != Some(time) || !c.sb.evict_oldest() {
            return false;
        }
        c.counts.scrollback_evicted += 1;
        c.discard_evicted_selection();
        true
    }

    pub fn memory(&self) -> Memory {
        let c = &self.core;
        Memory {
            history: c.sb.charge(),
            history_index: c.sb.index_bytes(),
            cells: c.primary.bytes() + c.alt.bytes(),
            clusters: c.clusters.held(),
            links: c.links.held(),
        }
    }

    pub fn cols(&self) -> usize {
        self.core.cols
    }

    pub fn rows(&self) -> usize {
        self.core.rows
    }

    pub fn cursor(&self) -> &Cursor {
        &self.core.cur
    }

    pub fn modes(&self) -> &Modes {
        &self.core.modes
    }

    /// Identifies the active synchronized update, even if its reset and the
    /// next set were parsed before the view could observe either separately.
    pub fn synchronized_update(&self) -> Option<u64> {
        self.core.modes.sync.then_some(self.core.sync_epoch)
    }

    pub fn alt_screen(&self) -> bool {
        self.core.alt_on
    }

    /// A row of the visible screen (longer than the width when a double row keeps a clipped tail).
    pub fn row(&self, i: usize) -> &crate::grid::Row {
        self.core.grid().row(i)
    }

    /// Row `i`'s DEC line size (ESC # 3, 4, 5, 6): a double row shows its first half of the columns, each cell drawn
    /// two wide.
    pub fn line_size(&self, i: usize) -> crate::grid::LineSize {
        self.core.grid().line_size(i)
    }

    /// Scrollback row `i`'s DEC line size (0 the oldest, as [`Scrollback::get`]): a double row keeps its size there
    /// and draws as on the screen. Single past the end.
    pub fn history_line_size(&self, i: usize) -> crate::grid::LineSize {
        self.core
            .sb
            .get(i)
            .map_or(crate::grid::LineSize::Single, |r| r.line_size())
    }

    pub fn row_cells(&self, i: usize) -> &[Cell] {
        &self.core.grid().row(i).cells[..self.core.cols]
    }

    pub fn scrollback(&self) -> &Scrollback {
        &self.core.sb
    }

    pub fn title(&self) -> &str {
        &self.core.title
    }

    pub fn icon_title(&self) -> &str {
        &self.core.icon_title
    }

    /// Raw OSC 7 metadata for display only. Apply viewer policy before use.
    pub fn folder(&self) -> Option<&str> {
        self.core.folder.as_deref()
    }

    pub fn prompt_mark(&self) -> Option<char> {
        self.core.prompt_mark
    }

    /// The most recent OSC 9;4 progress report, if visible.
    pub fn progress(&self) -> Option<Progress> {
        self.core.progress
    }

    /// The generation of the last change: a row whose `damage` is newer than what the window drew needs drawing.
    pub fn generation(&self) -> u32 {
        self.core.damage
    }

    /// The generation at which the whole screen last changed at once (a scroll moves every row): a row needs drawing
    /// when this or its own `damage` is newer than what the window drew.
    pub fn screen_damage(&self) -> u32 {
        self.core.screen_damage
    }

    /// Whole-grid cell invalidation, excluding upward scrolls that preserve the rows' absolute lines.
    pub fn screen_revision(&self) -> u32 {
        self.core.screen_revision
    }

    /// The bytes to write to the pty, in order.
    pub fn take_replies(&mut self) -> Vec<u8> {
        self.core.keyboard_replies.clear();
        std::mem::take(&mut self.core.replies)
    }

    /// Transfer replies to an asynchronous writer. Keep keyboard records
    /// revocable until dispatch, even when mixed with ordinary replies.
    pub fn drain_replies(&mut self, mut send: impl FnMut(Vec<u8>, Option<std::sync::Weak<()>>)) {
        let core = &mut self.core;
        let bytes = std::mem::take(&mut core.replies);
        if core.keyboard_replies.is_empty() {
            if !bytes.is_empty() {
                send(bytes, None);
            }
            return;
        }
        let owner = Arc::downgrade(core.reply_owner.get_or_insert_with(Arc::default));
        if let [range] = core.keyboard_replies.as_slice()
            && range.len() == bytes.len()
        {
            core.keyboard_replies.clear();
            send(bytes, Some(owner));
            return;
        }
        let mut start = 0;
        for range in core.keyboard_replies.drain(..) {
            if start < range.start {
                send(bytes[start..range.start].to_vec(), None);
            }
            start = range.end;
            send(bytes[range].to_vec(), Some(owner.clone()));
        }
        if start < bytes.len() {
            send(bytes[start..].to_vec(), None);
        }
    }

    /// Called for an explicit viewer gesture on the visible grid. Queue the
    /// address on the same bounded channel as clipboard and cwd requests.
    pub fn request_open_link(&mut self, row: usize, col: usize) {
        if row >= self.rows() || col >= self.cols() {
            return;
        }
        let id = self.cell_extra(&self.row_cells(row)[col]).link;
        if let Some(link) = self.core.links.get(id) {
            self.core
                .event(Event::Viewer(ViewerAction::Open(link.uri.to_string())));
        }
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        self.core.events_bytes = 0;
        self.core.events.drain(..).collect()
    }

    /// Consent and focus are prospective. Discard the coalesced write waiting
    /// for the UI, leaving all other events and their byte budget intact.
    pub fn discard_pending_clipboard(&mut self) {
        let c = &mut self.core;
        if let Some(i) = c
            .events
            .iter()
            .position(|e| matches!(e, Event::Viewer(ViewerAction::Clipboard(_))))
            && let Some(write) = c.events.remove(i)
        {
            c.events_bytes -= write.bytes();
        }
    }

    /// The user's answer for clipboard writes from now on.
    pub fn allow_clipboard(&mut self, on: bool) {
        self.discard_pending_clipboard();
        self.core.cfg.clipboard_writes = on;
    }

    pub fn counts(&self) -> &Counts {
        &self.core.counts
    }

    /// The unsupported sequences seen, by shape, with their counts (`term.unsupported`).
    pub fn unsupported(&self) -> impl Iterator<Item = (&Shape, &u64)> {
        self.core.shapes.iter()
    }

    /// Whether a colour changed since the last call (OSC 4, 104, 10 to 12, 110 to 112, DECSCNM, RIS): the renderer
    /// takes it and redraws with the new colours.
    pub fn take_palette_dirty(&mut self) -> bool {
        std::mem::take(&mut self.core.palette_dirty)
    }

    /// The resolved colour of an index (OSC 4 may have changed it).
    pub fn palette(&self, i: u8) -> [u8; 3] {
        self.core.palette[i as usize]
    }

    pub fn default_colors(&self) -> ([u8; 3], [u8; 3], [u8; 3]) {
        (self.core.fg, self.core.background(), self.core.cursor_color)
    }

    /// An OSC 11 background covers even a scheme using the theme's own colour.
    pub fn background_override(&self) -> Option<[u8; 3]> {
        self.core.osc_bg
    }

    /// The cursor's shape and whether it blinks, as the profile and the program say.
    pub fn cursor_style(&self) -> (CursorShape, bool) {
        let c = &self.core;
        let shape = c.cursor_shape.unwrap_or(c.cfg.cursor_shape);
        let blink = if c.cfg.programs_may_blink {
            // the later of DECSCUSR and mode 12 decides
            c.blink_last.unwrap_or(c.cfg.cursor_blink)
        } else {
            c.cfg.cursor_blink
        };
        (shape, blink)
    }

    /// The text of one cell (a cluster in full).
    pub fn cell_text(&self, cell: &Cell, out: &mut String) {
        crate::select::push_cell(&self.core.clusters, cell, out);
    }

    /// The underline colour and link of a cell from this terminal.
    pub fn cell_extra(&self, cell: &Cell) -> crate::tables::Extra {
        self.core.extras.get(cell.extra)
    }

    /// The pixels of one cell, for XTWINOPS 14 and 16.
    pub fn set_cell_pixels(&mut self, w: u32, h: u32) {
        self.core.cell_px = (w.max(1), h.max(1));
    }

    /// The input modes the encoders need.
    pub fn input_modes(&self) -> crate::input::InputModes {
        let m = &self.core.modes;
        crate::input::InputModes {
            app_cursor: m.app_cursor,
            app_keypad: m.app_keypad,
            backspace_bs: m.backspace_bs,
            newline: m.newline,
            bracketed_paste: m.bracketed_paste,
            mouse: m.mouse(),
            sgr_mouse: m.sgr_mouse,
            pixel_mouse: m.pixel_mouse,
            focus: m.focus,
            alt_scroll: m.alt_scroll,
            alt_screen: self.core.alt_on,
            vt52: m.vt52,
            kitty: self.core.kitty[self.core.alt_on as usize].flags,
        }
    }

    pub fn widths(&self) -> Widths {
        self.core.widths
    }

    pub fn color_of(&self, c: Color, fg: bool) -> [u8; 3] {
        match c.kind() {
            crate::cell::ColorKind::Default => {
                if fg {
                    self.core.fg
                } else {
                    self.core.background()
                }
            }
            crate::cell::ColorKind::Indexed(i) => self.core.palette[i as usize],
            crate::cell::ColorKind::Rgb(rgb) => rgb,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discarding_queued_clipboard_preserves_other_events_and_budget() {
        let mut term = Term::new(Config::default());
        term.advance(b"\x1b]2;name\x07\x1b]52;c;YQ==\x07\x07\x1b]52;c;Yg==\x07");
        term.discard_pending_clipboard();
        term.discard_pending_clipboard();
        let remaining = [Event::Title("name".into()), Event::Bell];
        assert_eq!(
            term.core.events_bytes,
            remaining.iter().map(Event::bytes).sum::<usize>()
        );
        assert_eq!(term.take_events(), remaining);
        term.advance(b"\x1b]52;c;Yw==\x07");
        assert_eq!(
            term.take_events(),
            [Event::Viewer(ViewerAction::Clipboard("c".into()))]
        );
    }

    #[test]
    fn cell_extra_reads_the_cells_underline_colour_and_link() {
        let mut term = Term::new(Config::default());
        term.advance(b"\x1b]8;;https://example.org\x07\x1b[58;2;4;5;6mX\x1b]8;;\x07\x1b[59mY");
        let row = term.row_cells(0);
        let extra = term.cell_extra(&row[0]);
        assert_eq!(extra.ul, Color::rgb(4, 5, 6));
        assert_ne!(extra.link, 0);
        assert_eq!(
            term.cell_extra(&row[1]),
            crate::tables::Extra {
                ul: Color::DEFAULT,
                link: 0
            }
        );
    }
}

//! The symbols in the upper-left corner, which are the window's controls: a red circle, a green
//! triangle, a blue square and a yellow X, about the size of macOS's window buttons.
//!
//! - Four symbols on one row ([`Symbol`]), each in a 12 px box, their centres 20 px apart (macOS's
//!   spacing for 12 px buttons with an 8 px gap): at 14, 34, 54 and 74 across, 14 down. Each is
//!   drawn as the red circle is (xiu-render's `toggle`). Their targets meet at the midpoints
//!   between neighbouring centres ([`SPLITS_X_PX`]) and never overlap.
//! - The circle (red) shows or hides the shell's text ([`crate::overlay`]): red while it is shown,
//!   grey while it is hidden.
//! - The triangle (green) minimises the window, the square (blue) maximises it or restores it while
//!   it is maximised, and the X (yellow) closes it, through Xiu's own clean exit (as the OS's close
//!   request does): Windows' minimise, maximise (restore) and close, in macOS's corner. A click
//!   does not change a symbol's colour.
//! - [`Look`]: the triangle, the square or the X under the mouse brightens where a press there
//!   would act (the targets keep their size); while the window is maximised the square draws a
//!   restore mark, two offset squares, and one square again once restored. The circle always looks
//!   the same.
//! - The window has no OS frame: it is moved by dragging its top strip outside the symbols
//!   ([`Zone::Drag`], a double click there maximises or restores, as Windows does: two presses
//!   close together on the screen, the window's own move counted, [`Pointer::window_at`]), and
//!   resized from a border a few pixels wide along its edges ([`Zone::Resize`], none while it is
//!   maximised), with the OS's sizing cursors.
//!
//! Everything here is plain Rust, tested without a window: where each symbol is at a surface's size and scale ([`Layout`]), which part a point is on
//! ([`Layout::zone`]), and what the pointer (a mouse, a pen, a finger) does ([`Pointer`]): the
//! action for the window to take, the cursor to show, and how each symbol looks ([`Chrome`], what
//! xiu-render draws). Sizes are logical pixels at scale 1; every place is in physical pixels. Ctrl+Shift+F6 enters the row. Escape returns to the
//! previous input owner. The circle also has its direct overlay shortcut.

use crate::menu::MenuKey;
use crate::overlay::{self, Circle, scale_of};

/// The space between two neighbouring symbols' centres at scale 1: macOS's centre-to-centre
/// spacing for 12 px buttons with an 8 px gap.
pub const SYMBOL_SPACING_PX: f64 = 20.0;

/// How far the triangle's centre is from the surface's left edge at scale 1: 20 px right of the
/// circle's. Its box (12 px), its row (14 from the top) and its target's side are the circle's.
pub const TRIANGLE_CENTRE_X_PX: f64 = overlay::CENTRE_X_PX + SYMBOL_SPACING_PX;

/// How far the square's centre is from the surface's left edge at scale 1: 20 px right of the
/// triangle's.
pub const SQUARE_CENTRE_X_PX: f64 = TRIANGLE_CENTRE_X_PX + SYMBOL_SPACING_PX;

/// How far the X's centre is from the surface's left edge at scale 1: 20 px right of the square's.
pub const CROSS_CENTRE_X_PX: f64 = SQUARE_CENTRE_X_PX + SYMBOL_SPACING_PX;

/// Where one symbol's target ends and the next one's begins at scale 1, left to right: halfway
/// between their centres (24, 44 and 64), so no two targets overlap and a click between two goes
/// to the nearer. The first is [`overlay::SPLIT_X_PX`].
pub const SPLITS_X_PX: [f64; 3] = [
    overlay::SPLIT_X_PX,
    (TRIANGLE_CENTRE_X_PX + SQUARE_CENTRE_X_PX) / 2.0,
    (SQUARE_CENTRE_X_PX + CROSS_CENTRE_X_PX) / 2.0,
];

/// A symbol in the upper-left corner, left to right. The last three minimise, maximise or restore,
/// and close the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Symbol {
    /// Red: shows or hides the shell's text ([`crate::overlay`]).
    Circle,
    /// Green: minimises the window.
    Triangle,
    /// Blue: maximises the window, or restores it while maximised.
    Square,
    /// Yellow: closes the window through Xiu's own clean exit.
    Cross,
    /// Opens the window command menu from its labelled target.
    Menu,
}

impl Symbol {
    /// The four, left to right.
    pub const ALL: [Symbol; 4] = [
        Symbol::Circle,
        Symbol::Triangle,
        Symbol::Square,
        Symbol::Cross,
    ];

    /// All interactive targets, including the wider, labelled Menu button.
    pub const TARGETS: [Symbol; 5] = [
        Self::Circle,
        Self::Triangle,
        Self::Square,
        Self::Cross,
        Self::Menu,
    ];

    /// Its place among [`Symbol::ALL`].
    pub fn index(self) -> usize {
        match self {
            Symbol::Circle => 0,
            Symbol::Triangle => 1,
            Symbol::Square => 2,
            Symbol::Cross => 3,
            Symbol::Menu => 4,
        }
    }

    /// How far its centre is from the surface's left edge at scale 1.
    pub fn centre_x_px(self) -> f64 {
        match self {
            Symbol::Circle => overlay::CENTRE_X_PX,
            Symbol::Triangle => TRIANGLE_CENTRE_X_PX,
            Symbol::Square => SQUARE_CENTRE_X_PX,
            Symbol::Cross => CROSS_CENTRE_X_PX,
            Symbol::Menu => 116.0,
        }
    }

    /// What a click or a tap on it asks the window to do.
    pub fn action(self) -> Action {
        match self {
            Symbol::Circle => Action::ToggleOverlay,
            Symbol::Triangle => Action::Minimise,
            Symbol::Square => Action::MaximiseRestore,
            Symbol::Cross => Action::Close,
            Symbol::Menu => Action::Menu,
        }
    }

    /// Its name in English, for tests and messages.
    pub fn name(self) -> &'static str {
        match self {
            Symbol::Circle => "circle",
            Symbol::Triangle => "triangle",
            Symbol::Square => "square",
            Symbol::Cross => "cross",
            Symbol::Menu => "Menu",
        }
    }
}

/// `sym`'s box and target on a surface at `scale`: its centre on the row 14 px down, half its
/// 12 px box as the radius (the circle's own), and its 30 px target cut at the splits beside it
/// ([`SPLITS_X_PX`]); the first one's reaches the surface's left edge, the last one's is cut by
/// nothing on its right (its own side: to 89 at scale 1).
pub fn symbol(sym: Symbol, scale: f64) -> Circle {
    let s = scale_of(scale);
    if sym == Symbol::Menu {
        return Circle {
            x: sym.centre_x_px() * s,
            y: 16.5 * s,
            r: 6.0 * s,
            half: 12.5 * s,
            half_width: 22.0 * s,
            min_x: 0.,
            max_x: f64::INFINITY,
        };
    }
    let i = sym.index();
    Circle {
        x: sym.centre_x_px() * s,
        y: overlay::CENTRE_Y_PX * s,
        r: overlay::DIAMETER_PX / 2.0 * s,
        half: overlay::TARGET_PX / 2.0 * s,
        half_width: overlay::TARGET_PX / 2.0 * s,
        min_x: if i == 0 { 0.0 } else { SPLITS_X_PX[i - 1] * s },
        max_x: if i + 1 < Symbol::ALL.len() {
            SPLITS_X_PX[i] * s
        } else {
            f64::INFINITY
        },
    }
}

/// Where the last symbol's target ends at scale 1 (89): the top strip moves the window right of it.
pub const SYMBOLS_END_X_PX: f64 = CROSS_CENTRE_X_PX + overlay::TARGET_PX / 2.0;

/// Bounds of the Menu label and its click/tap target, beside the four window controls.
pub fn menu_target(scale: f64) -> (f64, f64, f64, f64) {
    symbol(Symbol::Menu, scale).target()
}

/// The width of the border, inside the window's edges, that resizes it at scale 1 (while the
/// window is not maximised). The symbols and the text are all further in.
pub const RESIZE_BORDER_PX: f64 = 4.0;
/// How far from a corner, along each edge, the border resizes diagonally at scale 1.
pub const RESIZE_CORNER_PX: f64 = 12.0;
/// The height of the top strip that moves the window at scale 1: a Windows 11 title
/// bar's. The symbols' targets in it are theirs.
pub const DRAG_STRIP_PX: f64 = 32.0;
/// The window's smallest inner size at scale 1: the symbols' targets (to 89) and a
/// stretch of the top strip right of them to move the window by, and a row of text under them.
pub const MIN_SIZE_PX: (f64, f64) = (240.0, 100.0);

/// Two presses on the top strip this close in time make a double click (Windows' default; the OS's
/// own setting is read where there is one).
pub const DOUBLE_CLICK_MS: f64 = 500.0;
/// ... and this close in place: the sides of the rectangle, centred on the first press, the second
/// must land in at scale 1 (Windows' SM_CXDOUBLECLK across and SM_CYDOUBLECLK down, both 4 by
/// default).
pub const DOUBLE_CLICK_PX: f64 = 4.0;

/// A finger held this long (milliseconds) or longer on the triangle, the square or the X is a long
/// press, not a tap: its lift does nothing. A long press is a right click, and a right click on a
/// symbol does nothing. The circle is not timed: a finger lifted on it toggles the text however
/// long it was held. A pen comes as a finger (winit 0.30 sends Windows' pen input as `Touch`,
/// without its barrel button), so a pen pressed with its barrel button still taps.
pub const HOLD_MS: f64 = 500.0;

/// An edge or a corner the window is resized from (winit's `ResizeDirection`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

/// The part of the surface a point is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// The shell's own: a press there is not the symbols'.
    Content,
    /// A symbol's target.
    Symbol(Symbol),
    /// The top strip, outside the symbols: it moves the window.
    Drag,
    /// The border along the edges: it resizes the window (while not maximised).
    Resize(Edge),
}

/// Where everything is now: the surface's size and scale, and whether the window is maximised
/// (`restore`: the square restores, and there is no resizing border).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub size: (u32, u32),
    pub scale: f64,
    pub restore: bool,
}

impl Default for Layout {
    /// As Xiu starts: not maximised; its size and scale given when the window has them.
    fn default() -> Self {
        Layout {
            size: (0, 0),
            scale: 1.0,
            restore: false,
        }
    }
}

impl Layout {
    /// A symbol's box and target.
    pub fn symbol(&self, sym: Symbol) -> Circle {
        symbol(sym, self.scale)
    }

    /// The symbols that the keys can stand on, left to right.
    pub fn stops() -> impl Iterator<Item = Option<Stop>> {
        Symbol::TARGETS
            .into_iter()
            .map(|sym| Some(Stop::Control(sym)))
    }

    /// What xiu-render draws now, the shell's text `overlay` shown or not.
    pub fn chrome(&self, overlay: bool) -> Chrome {
        Chrome {
            overlay,
            restore: self.restore,
            hover: None,
            focus: None,
        }
    }

    /// The edge or corner the point (`x`, `y`) resizes the window from, if any: while
    /// not maximised, within [`RESIZE_BORDER_PX`] of an edge (diagonally within
    /// [`RESIZE_CORNER_PX`] of a corner).
    pub fn edge(&self, x: f64, y: f64) -> Option<Edge> {
        if self.restore {
            return None;
        }
        let s = scale_of(self.scale);
        let (w, h) = (f64::from(self.size.0), f64::from(self.size.1));
        let (b, c) = (RESIZE_BORDER_PX * s, RESIZE_CORNER_PX * s);
        let (left, right, top, bottom) = (x < b, x >= w - b, y < b, y >= h - b);
        if !(left || right || top || bottom) {
            return None;
        }
        let north = top || ((left || right) && y < c);
        let south = bottom || ((left || right) && y >= h - c);
        let west = left || ((top || bottom) && x < c);
        let east = right || ((top || bottom) && x >= w - c);
        Some(match (north, south, west, east) {
            (true, _, true, _) => Edge::NorthWest,
            (true, _, _, true) => Edge::NorthEast,
            (_, true, true, _) => Edge::SouthWest,
            (_, true, _, true) => Edge::SouthEast,
            (true, ..) => Edge::North,
            (_, true, ..) => Edge::South,
            (_, _, true, _) => Edge::West,
            _ => Edge::East,
        })
    }

    /// The part the point (`x`, `y`), in physical pixels, is on: the resizing border first, then
    /// the symbols, the top strip, and else the shell's. A point off the surface is the shell's
    /// (nothing).
    pub fn zone(&self, x: f64, y: f64) -> Zone {
        let (w, h) = (f64::from(self.size.0), f64::from(self.size.1));
        if !(0.0..w).contains(&x) || !(0.0..h).contains(&y) {
            return Zone::Content;
        }
        if let Some(edge) = self.edge(x, y) {
            return Zone::Resize(edge);
        }
        if let Some(sym) = Symbol::TARGETS
            .into_iter()
            .find(|sym| self.symbol(*sym).hit(x, y))
        {
            return Zone::Symbol(sym);
        }
        if y < DRAG_STRIP_PX * scale_of(self.scale) {
            return Zone::Drag;
        }
        Zone::Content
    }
}

/// How a symbol is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Look {
    /// In its colour: the circle while the shell's text is shown; the triangle, the square and
    /// the X always.
    On,
    /// In its colour, brighter: the triangle, the square or the X under the mouse, where a press
    /// there would act.
    Hover,
    /// The circle's grey, filled as always: the shell's text is hidden (the circle still acts).
    Off,
}

/// What xiu-render draws over the scheme: the circle red or grey as the shell's text is shown or
/// not; the triangle, the square and the X each coloured, brighter under the mouse; the square as
/// a restore mark while the window is maximised.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chrome {
    /// The shell's text shown: the circle red.
    pub overlay: bool,
    /// The window is maximised: the square draws the restore mark, two offset squares.
    pub restore: bool,
    /// The triangle, the square or the X under the mouse where a press there would act: drawn
    /// brighter. Never the circle.
    pub hover: Option<Symbol>,
    /// Keyboard focus is independent of hover and the circle's on/off state.
    pub focus: Option<Symbol>,
}

/// Where the row of tabs stands: on the last line of the window, or right under its title.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowAt {
    #[default]
    Bottom,
    Top,
}

impl RowAt {
    /// As a person writes it and as it is kept.
    pub fn name(self) -> &'static str {
        match self {
            RowAt::Bottom => "bottom",
            RowAt::Top => "top",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [RowAt::Bottom, RowAt::Top]
            .into_iter()
            .find(|at| at.name() == name)
    }

    pub fn other(self) -> Self {
        match self {
            RowAt::Bottom => RowAt::Top,
            RowAt::Top => RowAt::Bottom,
        }
    }
}

/// What a right click on the text does while the program in front takes the mouse. `Shift` with
/// it does the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RightClick {
    #[default]
    Menu,
    Program,
}

impl RightClick {
    pub const ALL: [Self; 2] = [Self::Menu, Self::Program];

    /// As a person writes it and as it is kept.
    pub fn name(self) -> &'static str {
        match self {
            Self::Menu => "menu",
            Self::Program => "program",
        }
    }

    /// As the settings show it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Menu => "Menu",
            Self::Program => "To the program",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|to| to.name() == name)
    }

    pub fn other(self) -> Self {
        match self {
            Self::Menu => Self::Program,
            Self::Program => Self::Menu,
        }
    }
}

/// What a new tab is: the page on which one picks a session, or at once the default profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NewTabs {
    #[default]
    Page,
    Default,
}

impl NewTabs {
    pub const ALL: [Self; 2] = [Self::Page, Self::Default];

    /// As a person writes it and as it is kept.
    pub fn name(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Default => "default",
        }
    }

    /// As the settings show it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Page => "Session options",
            Self::Default => "Default profile",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|to| to.name() == name)
    }

    pub fn other(self) -> Self {
        match self {
            Self::Page => Self::Default,
            Self::Default => Self::Page,
        }
    }
}

/// A place in the window that the keys can stand on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Control(Symbol),
    /// The tab with this number, or λ, the button of the console, for zero.
    Tab(u64),
    CloseTab(u64),
    NewTab,
    /// A block at the right of the row, by its place among them. The pointer rests there; the keys never stand on it.
    Plugin(usize),
}

/// The window keeps its previous input owner underneath the row. While
/// a menu is open it gets keys first, leaving focus on its opener.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Focus(Option<Stop>);

impl Focus {
    pub fn current(self) -> Option<Stop> {
        self.0
    }

    pub fn symbol(self) -> Option<Symbol> {
        match self.0 {
            Some(Stop::Control(symbol)) => Some(symbol),
            _ => None,
        }
    }

    pub fn enter(&mut self) {
        self.0 = Some(Stop::Control(Symbol::Circle));
    }

    /// Goes to a symbol, as the arrows do.
    pub fn go(&mut self, sym: Symbol) {
        self.0 = Some(Stop::Control(sym));
    }

    /// `ring` is what can be used now, in the order of the screen. None in it is an open field,
    /// which has the keys while the focus is on nothing else. Tab goes round all of it, the other
    /// keys stay on the controls or on the bars. Returns the stop that was pressed.
    pub fn key(&mut self, ring: &[Option<Stop>], key: MenuKey) -> Option<Stop> {
        let at = ring.iter().position(|stop| *stop == self.0);
        match (key, at) {
            (MenuKey::Escape, _) => self.0 = None,
            (_, None) if self.0.is_some() => self.enter(),
            (MenuKey::Enter | MenuKey::Space, _) => return self.0,
            (_, Some(at)) => {
                let all = matches!(key, MenuKey::Tab | MenuKey::BackTab);
                let row = |i: usize| matches!(ring[i], Some(Stop::Control(_)));
                let there = |i| all || row(i) == row(at);
                if let Some(i) = key.destination(at, ring.len(), ring.len(), there) {
                    self.0 = ring[i];
                }
            }
            _ => {}
        }
        None
    }
}

impl Chrome {
    /// As Xiu starts, the shell's text `overlay` shown or not.
    pub fn at_start(overlay: bool) -> Self {
        Layout::default().chrome(overlay)
    }

    /// Whether `sym` is drawn coloured (the circle in its grey while the text is hidden).
    pub fn lit(&self, sym: Symbol) -> bool {
        sym != Symbol::Circle || self.overlay
    }

    /// How `sym` is drawn: the circle red or its grey, as always; the triangle, the square and the
    /// X in their colours (brighter under the mouse).
    pub fn look(&self, sym: Symbol) -> Look {
        match (sym, self.lit(sym)) {
            (_, false) => Look::Off,
            (Symbol::Circle, true) => Look::On,
            (_, true) if self.hover == Some(sym) => Look::Hover,
            (_, true) => Look::On,
        }
    }
}

/// What the window is to do after a pointer event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Toggle the host menu.
    Menu,
    /// Show or hide the shell's text (the circle).
    ToggleOverlay,
    /// Minimise the window (the triangle).
    Minimise,
    /// Maximise, or restore when maximised: the square, or a double click on the top strip.
    MaximiseRestore,
    /// Close the window, as its OS close request does (Xiu's own clean exit): the X.
    Close,
    /// Let the OS move the window with the pointer (winit's drag_window).
    Drag,
    /// Let the OS resize the window from this edge (winit's drag_resize_window).
    Resize(Edge),
}

/// The pointer's look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
    /// The arrow: on the shell's text and the top strip.
    Default,
    /// The hand: on a symbol (the circle, grey while the text is hidden, still acts).
    Hand,
    /// The OS's sizing arrows for an edge.
    Resize(Edge),
}

/// What a pointer event did: an action to take, the cursor to show when it changed, and whether
/// the chrome looks different (a frame to draw).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub action: Option<Action>,
    pub cursor: Option<Cursor>,
    pub redraw: bool,
}

/// What a double click is: how close in time (milliseconds) and in place (the width `px` and the
/// height `py` of a rectangle, logical pixels) the second press must be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DoubleClick {
    pub ms: f64,
    pub px: f64,
    pub py: f64,
}

impl Default for DoubleClick {
    fn default() -> Self {
        DoubleClick {
            ms: DOUBLE_CLICK_MS,
            px: DOUBLE_CLICK_PX,
            py: DOUBLE_CLICK_PX,
        }
    }
}

impl DoubleClick {
    /// The OS's own setting as it reads it (Windows: GetDoubleClickTime, and SM_CXDOUBLECLK and
    /// SM_CYDOUBLECLK at 96 DPI); a value that is not there (0, or below) keeps Xiu's default.
    pub fn from_os(ms: u32, width: i32, height: i32) -> Self {
        let d = DoubleClick::default();
        let or = |v: i32, default: f64| if v > 0 { f64::from(v) } else { default };
        DoubleClick {
            ms: if ms > 0 { f64::from(ms) } else { d.ms },
            px: or(width, d.px),
            py: or(height, d.py),
        }
    }
}

/// The pointer over the symbols, the top strip and the border: where the mouse is, the symbol a held press began on,
/// the finger that touched one, and the last press on the top strip (for a double click). A click acts when the button
/// is pressed and released on the same symbol (a press that slides off and is released elsewhere does nothing, as with
/// any button); a tap likewise, one finger at a time (a long press on the triangle, the square or the X does nothing:
/// [`HOLD_MS`]). A press on the top strip moves the window and one on the border resizes it, at once (the OS takes the
/// pointer). A press elsewhere is not the symbols': the window gives the shell its focus.
#[derive(Clone, Debug)]
pub struct Pointer {
    pub focus: Focus,
    layout: Layout,
    double: DoubleClick,
    /// The mouse's last place, in physical pixels; none until it moved over the surface, or after
    /// it left.
    at: Option<(f64, f64)>,
    /// A press of the main button began on this symbol.
    armed: Option<Action>,
    /// The main button is held: pressed over the surface (anywhere: a symbol, the strip, the
    /// border or the shell's text) and not yet released, nor given up by the mouse leaving.
    down: bool,
    /// The finger whose touch began on a symbol, that symbol, and when (milliseconds).
    finger: Option<(u64, Action, f64)>,
    /// The last press on the top strip: when (milliseconds) and where on the screen (the press
    /// plus [`Pointer::origin`] then).
    last_drag: Option<(f64, f64, f64)>,
    defer_drag: bool,
    /// Where the window is on the screen, in physical pixels (winit's outer position, at open and
    /// at each `Moved`; 0,0 where it is never told).
    origin: (f64, f64),
}

impl Pointer {
    pub fn new(layout: Layout, double: DoubleClick) -> Self {
        Pointer {
            focus: Focus::default(),
            layout,
            double,
            at: None,
            armed: None,
            down: false,
            finger: None,
            last_drag: None,
            defer_drag: false,
            origin: (0.0, 0.0),
        }
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Whether a press or a finger that began on a symbol is held now (its release decides).
    pub fn held(&self) -> bool {
        self.armed.is_some() || self.finger.is_some()
    }

    /// The part the mouse is over now.
    pub fn zone(&self) -> Zone {
        self.at
            .map_or(Zone::Content, |(x, y)| self.layout.zone(x, y))
    }

    /// The cursor the pointer has now.
    pub fn cursor(&self) -> Cursor {
        match self.zone() {
            Zone::Symbol(_) => Cursor::Hand,
            Zone::Resize(edge) => Cursor::Resize(edge),
            _ => Cursor::Default,
        }
    }

    /// The triangle, the square or the X the mouse is over, where a press there would act: the main
    /// button not held, or held from a press that began on that same symbol (a press held from
    /// anywhere else, another symbol, the strip or the shell's text, ends with a release that does
    /// nothing there). Never the circle, which looks the same under the mouse.
    pub fn hover(&self) -> Option<Symbol> {
        match self.zone() {
            Zone::Symbol(sym)
                if sym != Symbol::Circle && (!self.down || self.armed == Some(sym.action())) =>
            {
                Some(sym)
            }
            _ => None,
        }
    }

    /// What to draw now, the shell's text `overlay` shown or not: the layout's, with the symbol
    /// under the mouse brighter.
    pub fn chrome(&self, overlay: bool) -> Chrome {
        Chrome {
            hover: self.hover(),
            focus: self.focus.symbol(),
            ..self.layout.chrome(overlay)
        }
    }

    fn state(&self) -> (Cursor, Chrome) {
        (self.cursor(), self.chrome(false))
    }

    fn outcome(&self, before: (Cursor, Chrome), action: Option<Action>) -> Outcome {
        let (cursor, chrome) = self.state();
        Outcome {
            action,
            cursor: (cursor != before.0).then_some(cursor),
            redraw: chrome != before.1,
        }
    }

    fn relayout(&mut self, change: impl FnOnce(&mut Layout)) -> Outcome {
        let before = self.state();
        change(&mut self.layout);
        self.outcome(before, None)
    }

    /// The surface's size changed.
    pub fn set_size(&mut self, size: (u32, u32)) -> Outcome {
        self.relayout(|l| l.size = size)
    }

    /// The surface's scale changed (another monitor).
    pub fn set_scale(&mut self, scale: f64) -> Outcome {
        self.relayout(|l| l.scale = scale_of(scale))
    }

    /// The window was maximised or restored: no resizing border while maximised, and the square
    /// draws its restore mark.
    pub fn set_restore(&mut self, restore: bool) -> Outcome {
        self.relayout(|l| l.restore = restore)
    }

    /// The window is at (`x`, `y`) on the screen, in physical pixels (at open, and each
    /// time it moved: dragged by its strip, snapped, moved by the OS). Two presses on the strip
    /// are compared where they are on the screen, as Windows compares them: the window's own
    /// pixels stay the same under a pointer that drags the window along, so a press, a drag and a
    /// press again where the pointer let go are as far apart as the window moved (another drag),
    /// while a first click that wobbled a pixel, and moved the window that pixel, is still the
    /// first of a double click.
    pub fn window_at(&mut self, x: f64, y: f64) -> Outcome {
        self.origin = (x, y);
        Outcome::default()
    }

    /// The action a click or tap ending in this zone can invoke.
    fn button_action(&self, zone: Zone) -> Option<Action> {
        match zone {
            Zone::Symbol(sym) => Some(sym.action()),
            _ => None,
        }
    }

    /// On Linux, starting a compositor move can consume the release or
    /// reposition the window. Wait until the pointer leaves the click box.
    pub fn defer_strip_drag(&mut self) {
        self.defer_drag = true;
    }

    /// The mouse moved to (`x`, `y`), in physical pixels.
    pub fn moved(&mut self, x: f64, y: f64) -> Outcome {
        let before = self.state();
        self.at = Some((x, y));
        if self.defer_drag
            && self.down
            && let Some((_, x0, y0)) = self.last_drag
            && !self.repeat_click(0., (x0, y0), (x + self.origin.0, y + self.origin.1))
        {
            self.last_drag = None;
            return self.outcome(before, Some(Action::Drag));
        }
        self.outcome(before, None)
    }

    /// The mouse left the surface: a press that began on a symbol is given up.
    pub fn left(&mut self) -> Outcome {
        let before = self.state();
        // X11 may deliver LeaveNotify before motion crosses the click box.
        let drag = self.defer_drag && self.down && self.last_drag.take().is_some();
        self.at = None;
        self.armed = None;
        self.down = false;
        self.outcome(before, drag.then_some(Action::Drag))
    }

    /// Whether a press at (`x`, `y`) at `now` is the second of a double click on the top strip:
    /// close enough in time and, on the screen, in place to the last press there.
    fn completes_double(&self, x: f64, y: f64, now: f64) -> bool {
        let at = (x + self.origin.0, y + self.origin.1);
        self.last_drag
            .is_some_and(|(t0, x0, y0)| self.repeat_click(now - t0, (x0, y0), at))
    }

    /// Native terminal multi-clicks use the same OS time and DPI-scaled
    /// rectangle as the title strip. Both positions are physical pixels.
    pub fn repeat_click(&self, elapsed: f64, old: (f64, f64), at: (f64, f64)) -> bool {
        let s = scale_of(self.layout.scale);
        let (half_x, half_y) = (self.double.px * s / 2.0, self.double.py * s / 2.0);
        (0.0..=self.double.ms).contains(&elapsed)
            && (at.0 - old.0).abs() <= half_x
            && (at.1 - old.1).abs() <= half_y
    }

    /// The main button was pressed where the mouse is, `now` milliseconds into the window's clock:
    /// on a symbol it is armed; on the top strip the window is moved, or maximised or restored when
    /// it is the second press of a double click there; on the border it is resized. The second
    /// press of a strip's double click that lands on the triangle's, the square's or the X's target
    /// (the X's meets the strip at 89 px with no gap) is still the strip's: it maximises or
    /// restores, and never arms the symbol. The circle's is the circle's: it arms the circle.
    pub fn pressed(&mut self, now: f64) -> Outcome {
        let before = self.state();
        self.focus = Focus::default();
        self.armed = None;
        self.down = true;
        let Some((x, y)) = self.at else {
            return self.outcome(before, None);
        };
        let mut action = None;
        let mut strip_press = None;
        match self.layout.zone(x, y) {
            Zone::Symbol(Symbol::Triangle | Symbol::Square | Symbol::Cross)
                if self.completes_double(x, y, now) =>
            {
                action = Some(Action::MaximiseRestore);
            }
            zone @ Zone::Symbol(_) => self.armed = self.button_action(zone),
            Zone::Drag => {
                if self.completes_double(x, y, now) {
                    action = Some(Action::MaximiseRestore);
                } else {
                    action = (!self.defer_drag).then_some(Action::Drag);
                    strip_press = Some((now, x + self.origin.0, y + self.origin.1));
                }
            }
            Zone::Resize(edge) => action = Some(Action::Resize(edge)),
            Zone::Content => {}
        }
        // a double click is two presses on the strip in a row: any other press starts again
        self.last_drag = strip_press;
        self.outcome(before, action)
    }

    /// The main button was released where the mouse is: a press that began on a symbol and ends
    /// on it acts.
    pub fn released(&mut self) -> Outcome {
        let before = self.state();
        self.down = false;
        let began = self.armed.take();
        let ends = self.button_action(self.zone());
        let action = began.filter(|button| Some(*button) == ends);
        self.outcome(before, action)
    }

    /// A finger touched the surface at (`x`, `y`), `now` milliseconds into the window's clock: one
    /// that lands on a symbol is followed, unless another finger is followed already. A
    /// finger does not move or resize the window.
    pub fn touch_started(&mut self, finger: u64, x: f64, y: f64, now: f64) -> Outcome {
        let before = self.state();
        self.focus = Focus::default();
        if self.finger.is_none()
            && let Some(sym) = self.button_action(self.layout.zone(x, y))
        {
            self.finger = Some((finger, sym, now));
        }
        self.outcome(before, None)
    }

    /// A finger was lifted at (`x`, `y`), `now` milliseconds into the window's clock: the followed
    /// one lifted on its symbol acts, if it was a tap. On the triangle, the square and the X a
    /// finger held [`HOLD_MS`] or longer is a long press (a right click, which does nothing there)
    /// and does nothing; so does a lift the clock puts before its touch. The circle is not timed.
    pub fn touch_ended(&mut self, finger: u64, x: f64, y: f64, now: f64) -> Outcome {
        let before = self.state();
        let Some((id, sym, began)) = self.finger else {
            return self.outcome(before, None);
        };
        if id != finger {
            return self.outcome(before, None);
        }
        self.finger = None;
        let tap = sym == Action::ToggleOverlay || (0.0..HOLD_MS).contains(&(now - began));
        let action =
            (tap && self.button_action(self.layout.zone(x, y)) == Some(sym)).then_some(sym);
        self.outcome(before, action)
    }

    /// A touch was cancelled (the system took it: a gesture, a palm): the followed finger is no
    /// longer followed, and nothing acts.
    pub fn touch_cancelled(&mut self, finger: u64) -> Outcome {
        let before = self.state();
        if self.finger.is_some_and(|(id, ..)| id == finger) {
            self.finger = None;
        }
        self.outcome(before, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{circle, text_top_px};

    #[test]
    fn keyboard_visits_the_controls_in_both_directions() {
        use MenuKey::*;
        use Symbol::*;
        let ring: Vec<_> = Layout::stops().collect();
        let mut focus = Focus::default();
        assert_eq!(focus.key(&ring, Tab), None);
        assert_eq!(focus.current(), None);
        focus.enter();
        for (next, back) in [(Tab, BackTab), (Right, Left), (Down, Up)] {
            for sym in Symbol::TARGETS {
                assert_eq!(focus.symbol(), Some(sym));
                for press in [Enter, Space] {
                    assert_eq!(focus.key(&ring, press), Some(Stop::Control(sym)));
                }
                assert_eq!(focus.key(&ring, next), None);
            }
            for sym in Symbol::TARGETS.into_iter().rev() {
                focus.key(&ring, back);
                assert_eq!(focus.symbol(), Some(sym));
            }
        }
        for (key, sym) in [
            (End, Menu),
            (Home, Circle),
            (PageDown, Menu),
            (PageUp, Circle),
        ] {
            focus.key(&ring, key);
            assert_eq!(focus.symbol(), Some(sym));
        }
        focus.key(&ring, Escape);
        assert_eq!(focus.current(), None);
        assert_eq!(focus.key(&ring, Enter), None);
    }

    #[test]
    fn focus_goes_to_the_symbol_asked_for() {
        let mut focus = Focus::default();
        for sym in Symbol::TARGETS {
            focus.go(sym);
            assert_eq!(focus.symbol(), Some(sym));
        }
    }

    #[test]
    fn tab_goes_round_everything_and_the_arrows_stay_in_their_row() {
        use MenuKey::*;
        let mut ring: Vec<_> = Layout::stops().collect();
        ring.extend([None, Some(Stop::Tab(0)), Some(Stop::NewTab)]);
        let mut focus = Focus::default();
        // From the open field on, and back to it.
        for next in ring[6..].iter().chain(&ring[..6]) {
            assert_eq!(focus.key(&ring, Tab), None);
            assert_eq!(focus.current(), *next);
        }
        for back in ring[..5].iter().rev() {
            focus.key(&ring, BackTab);
            assert_eq!(focus.current(), *back);
        }
        for (key, stop) in [
            (Left, ring[4]),
            (Right, ring[0]),
            (End, ring[4]),
            (Tab, None),
            (Tab, ring[6]),
            (End, ring[7]),
            (Right, None),
        ] {
            focus.key(&ring, key);
            assert_eq!(focus.current(), stop, "{key:?}");
        }
    }

    const SCALES: [f64; 3] = [1.0, 1.25, 2.0];
    const SIZE: (u32, u32) = (1280, 720);

    fn layout(scale: f64, restore: bool) -> Layout {
        let s = scale_of(scale);
        Layout {
            size: (
                (f64::from(SIZE.0) * s).round() as u32,
                (f64::from(SIZE.1) * s).round() as u32,
            ),
            scale,
            restore,
        }
    }

    fn pointer(scale: f64) -> Pointer {
        Pointer::new(layout(scale, false), DoubleClick::default())
    }

    fn click(p: &mut Pointer, (x, y): (f64, f64), now: f64) -> Option<Action> {
        p.moved(x, y);
        let down = p.pressed(now);
        if down.action.is_some() {
            return down.action;
        }
        p.released().action
    }

    fn tap(p: &mut Pointer, finger: u64, (x, y): (f64, f64)) -> Option<Action> {
        p.touch_started(finger, x, y, 0.0);
        p.touch_ended(finger, x, y, 100.0).action
    }

    fn centre(sym: Symbol, s: f64) -> (f64, f64) {
        let c = symbol(sym, s);
        (c.x, c.y)
    }

    /// What a click on each symbol does, left to right: the text shown or hidden, minimise,
    /// maximise or restore, close.
    const WANTED: [Option<Action>; 4] = [
        Some(Action::ToggleOverlay),
        Some(Action::Minimise),
        Some(Action::MaximiseRestore),
        Some(Action::Close),
    ];

    #[test]
    fn the_triangle_is_the_circle_s_size_on_its_row_20_px_to_its_right() {
        for s in SCALES {
            let (red, tri) = (circle(s), symbol(Symbol::Triangle, s));
            assert!((tri.r * 2.0 - 12.0 * s).abs() < 1e-9, "{s}");
            assert!((tri.x - 34.0 * s).abs() < 1e-9, "{s}");
            assert!((tri.y - 14.0 * s).abs() < 1e-9 && tri.y == red.y, "{s}");
            // an 8 px gap between the two boxes' edges, as macOS's buttons
            assert!(((tri.x - tri.r) - (red.x + red.r) - 8.0 * s).abs() < 1e-9);
            // its target: from the midpoint to the circle (24) to the one to the square (44),
            // 0 to 29
            let (l, t, r, b) = tri.target();
            assert!((l - 24.0 * s).abs() < 1e-9 && t == 0.0, "{s}: {l},{t}");
            assert!(
                (r - 44.0 * s).abs() < 1e-9 && (b - 29.0 * s).abs() < 1e-9,
                "{s}"
            );
            assert!(f64::from(text_top_px(s)) >= b, "{s}: the text below it");
        }
    }

    /// The symbols, left to right: circle, triangle, square, X, all of the same size.
    #[test]
    fn the_four_symbols_sit_in_12_px_boxes_20_px_apart_on_the_dots_row() {
        assert_eq!(
            Symbol::ALL.map(Symbol::centre_x_px),
            [14.0, 34.0, 54.0, 74.0]
        );
        assert_eq!(SPLITS_X_PX, [24.0, 44.0, 64.0]);
        assert_eq!(SYMBOLS_END_X_PX, 89.0);
        assert_eq!(
            Symbol::ALL.map(Symbol::name),
            ["circle", "triangle", "square", "cross"]
        );
        // left to right, each target its own: (left, right) at scale 1
        let spans = [(0.0, 24.0), (24.0, 44.0), (44.0, 64.0), (64.0, 89.0)];
        for s in [1.0, 1.25, 1.5, 2.0] {
            for (sym, (left, right)) in Symbol::ALL.into_iter().zip(spans) {
                let c = symbol(sym, s);
                assert_eq!(
                    sym.index(),
                    Symbol::ALL.iter().position(|o| *o == sym).unwrap()
                );
                assert!((c.r * 2.0 - 12.0 * s).abs() < 1e-9, "{s} {sym:?}");
                assert!((c.y - 14.0 * s).abs() < 1e-9, "{s} {sym:?}");
                let want_x = 14.0 + 20.0 * sym.index() as f64;
                assert!((c.x - want_x * s).abs() < 1e-9, "{s} {sym:?}: {}", c.x);
                if sym.index() > 0 {
                    let before = symbol(Symbol::ALL[sym.index() - 1], s);
                    assert!((c.x - before.x - 20.0 * s).abs() < 1e-9, "{s} {sym:?}");
                    assert!(((c.x - c.r) - (before.x + before.r) - 8.0 * s).abs() < 1e-9);
                }
                assert!((c.half * 2.0 - 30.0 * s).abs() < 1e-9, "{s} {sym:?}");
                let (l, t, r, b) = c.target();
                assert!((l - left * s).abs() < 1e-9, "{s} {sym:?}: left {l}");
                assert!((r - right * s).abs() < 1e-9, "{s} {sym:?}: right {r}");
                assert!(t == 0.0 && (b - 29.0 * s).abs() < 1e-9, "{s} {sym:?}");
                assert!(
                    l <= c.x - c.r && c.x + c.r < r && c.y + c.r < b,
                    "{s} {sym:?}"
                );
                assert!(f64::from(text_top_px(s)) >= b, "{s} {sym:?}");
                assert_eq!(
                    Layout {
                        scale: s,
                        ..Layout::default()
                    }
                    .symbol(sym),
                    c
                );
            }
            assert_eq!(symbol(Symbol::Circle, s), circle(s), "{s}");
        }
        // a scale that is not a number is taken as 1
        assert_eq!(symbol(Symbol::Cross, f64::NAN), symbol(Symbol::Cross, 1.0));
    }

    #[test]
    fn the_four_targets_meet_at_the_midpoints_and_never_overlap() {
        for s in [1.0, 1.25, 1.5, 2.0] {
            let all = Symbol::ALL.map(|sym| symbol(sym, s));
            for pair in all.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                assert_eq!(a.target().2, b.target().0, "{s}: they meet");
                assert!(
                    (a.target().2 - (a.x + b.x) / 2.0).abs() < 1e-9,
                    "{s}: the midpoint"
                );
                let split = a.target().2;
                assert!(a.hit(split - 0.01, a.y) && !b.hit(split - 0.01, a.y), "{s}");
                assert!(b.hit(split, a.y) && !a.hit(split, a.y), "{s}");
            }
            let step = 0.25;
            let mut y = 0.0;
            while y < 32.0 * s {
                let mut x = 0.0;
                while x < 100.0 * s {
                    let hits: Vec<usize> = (0..4).filter(|i| all[*i].hit(x, y)).collect();
                    assert!(hits.len() <= 1, "{s}: {x},{y} hits {hits:?}");
                    for (i, c) in all.iter().enumerate() {
                        if (x - c.x).abs() <= c.r && (y - c.y).abs() <= c.r {
                            assert_eq!(hits, vec![i], "{s}: {x},{y} in box {i}");
                        }
                    }
                    x += step;
                }
                y += step;
            }
        }
    }

    /// The last three symbols do what a window's own buttons do: minimise, maximise or restore,
    /// close. The circle does something else, it shows or hides the text.
    #[test]
    fn a_click_or_a_tap_on_each_symbol_does_its_window_s_action() {
        for s in [1.0, 1.5, 2.0] {
            assert_eq!(WANTED, Symbol::ALL.map(|sym| Some(sym.action())));
            for (sym, want) in Symbol::ALL.into_iter().zip(WANTED) {
                let mut p = pointer(s);
                let at = centre(sym, s);
                // the hand over each, the symbol held while pressed, its action on the release
                p.moved(at.0, at.1);
                assert_eq!(p.cursor(), Cursor::Hand, "{s} {sym:?}");
                assert_eq!(p.zone(), Zone::Symbol(sym), "{s} {sym:?}");
                let down = p.pressed(0.0);
                assert_eq!(down.action, None, "{s} {sym:?}: nothing until the release");
                assert!(p.held(), "{s} {sym:?}");
                assert_eq!(p.released().action, want, "{s} {sym:?}");
                assert!(!p.held());
                // a tap, and a click anywhere in its target (by its left edge, clear of the
                // resizing border)
                assert_eq!(tap(&mut p, 7, at), want, "{s} {sym:?}: a tap");
                let left = p.layout().symbol(sym).target().0 + 4.5 * s;
                assert_eq!(click(&mut p, (left, 5.0 * s), 0.0), want, "{s} {sym:?}");
                // maximised, the square restores: the same action, the window decides which
                p.set_restore(true);
                assert_eq!(click(&mut p, at, 0.0), want, "{s} {sym:?}: maximised");
            }
        }
    }

    #[test]
    fn only_the_circle_turns_grey_as_the_text_is_hidden() {
        for overlay in [false, true] {
            let c = Chrome::at_start(overlay);
            assert_eq!(
                Symbol::ALL.map(|sym| c.lit(sym)),
                [overlay, true, true, true]
            );
            let circle = if overlay { Look::On } else { Look::Off };
            assert_eq!(
                Symbol::ALL.map(|sym| c.look(sym)),
                [circle, Look::On, Look::On, Look::On]
            );
            assert!(!c.restore, "as Xiu starts");
        }
    }

    #[test]
    fn a_click_never_changes_a_symbol_s_colour_or_anything_else_drawn() {
        // only the pointer over a symbol and the window maximised change what is drawn, never a
        // press or a release
        for s in [1.0, 2.0] {
            let mut p = pointer(s);
            let start = p.chrome(true);
            for (i, sym) in Symbol::ALL.into_iter().cycle().take(8).enumerate() {
                let at = centre(sym, s);
                p.moved(at.0, at.1);
                let over = p.chrome(true);
                let down = p.pressed(1000.0 * i as f64);
                let up = p.released();
                assert!(!down.redraw && !up.redraw, "{s} {sym:?}");
                assert_eq!(p.chrome(true), over, "{s} {sym:?}");
                let lit = |c: Chrome| Symbol::ALL.map(|sym| c.lit(sym));
                assert_eq!(lit(over), lit(start), "{s} {sym:?}");
                assert_eq!(
                    Chrome {
                        hover: None,
                        ..over
                    },
                    start
                );
            }
        }
    }

    /// The targets keep their size, and the symbol under the pointer brightens when a press there
    /// would act: the triangle, the square or the X, the mouse over its target (the X's near-miss
    /// corner too), no press held from elsewhere. Never the circle, the strip or a finger. Each
    /// change draws a frame.
    #[test]
    fn the_symbol_under_the_mouse_brightens_only_where_a_press_would_act() {
        for s in SCALES {
            let mut p = pointer(s);
            p.moved(600.0 * s, 300.0 * s);
            for sym in Symbol::ALL {
                let at = format!("{s} {sym:?}");
                let lights = sym != Symbol::Circle;
                let (x, y) = centre(sym, s);
                let on = p.moved(x, y);
                assert_eq!(p.hover(), lights.then_some(sym), "{at}");
                assert_eq!(on.redraw, lights, "{at}: a frame when it lights");
                let look = p.chrome(true).look(sym);
                let want_look = if lights { Look::Hover } else { Look::On };
                assert_eq!(look, want_look, "{at}");
                // the others as they were
                for other in Symbol::ALL.into_iter().filter(|o| *o != sym) {
                    assert_ne!(p.chrome(true).look(other), Look::Hover, "{at} {other:?}");
                }
                // off it again: a frame where it was lit
                let off = p.moved(600.0 * s, 300.0 * s);
                assert_eq!(p.hover(), None, "{at}");
                assert_eq!(off.redraw, lights, "{at}");
            }
            // the near-miss corners: the X's target's far corner and the triangle's left edge
            let mut p = pointer(s);
            p.moved(86.0 * s, 26.0 * s);
            assert_eq!(p.hover(), Some(Symbol::Cross), "{s}: the X's target");
            p.moved(24.5 * s, 14.0 * s);
            assert_eq!(
                p.hover(),
                Some(Symbol::Triangle),
                "{s}: the triangle's target"
            );
            p.moved(23.5 * s, 14.0 * s);
            assert_eq!(p.hover(), None, "{s}: the circle's");
            p.moved(95.0 * s, 14.0 * s);
            assert_eq!(p.hover(), Some(Symbol::Menu), "{s}: Menu's left edge");
            p.moved(140.0 * s, 14.0 * s);
            assert_eq!(p.hover(), None, "{s}: the strip");
            // a press held from the triangle: the square does not light (its release there does
            // nothing), the triangle again does
            let (tri, sq) = (centre(Symbol::Triangle, s), centre(Symbol::Square, s));
            p.moved(tri.0, tri.1);
            p.pressed(0.0);
            assert_eq!(p.hover(), Some(Symbol::Triangle));
            assert!(p.moved(sq.0, sq.1).redraw);
            assert_eq!(p.hover(), None, "{s}: held from the triangle");
            p.moved(tri.0, tri.1);
            assert_eq!(p.hover(), Some(Symbol::Triangle));
            assert_eq!(p.released().action, Some(Action::Minimise));
            assert_eq!(p.hover(), Some(Symbol::Triangle), "still under the mouse");
            // the mouse leaving the surface puts it out
            let left = p.left();
            assert!(left.redraw && p.hover().is_none() && p.chrome(true).hover.is_none());
            // a finger never lights one
            let x = centre(Symbol::Cross, s);
            let t = p.touch_started(1, x.0, x.1, 0.0);
            assert!(!t.redraw && p.chrome(true).hover.is_none());
            assert_eq!(
                p.touch_ended(1, x.0, x.1, 100.0).action,
                Some(Action::Close)
            );
            assert!(p.chrome(true).hover.is_none());
        }
    }

    /// A press held from the shell's text (or the strip) and carried over the triangle, the square
    /// or the X lights nothing and draws no frame, since its release there does nothing; once
    /// released the symbol under the mouse lights. At every scale; the mouse leaving gives the held
    /// button up as well.
    #[test]
    fn a_press_held_from_the_text_lights_no_symbol_until_it_is_released() {
        for s in SCALES {
            let target = Symbol::Cross;
            let at = format!("{s} {target:?}");
            let (x, y) = centre(target, s);
            let mut p = pointer(s);
            p.moved(300.0 * s, 300.0 * s);
            assert_eq!(p.pressed(0.0).action, None, "{at}: the text's press");
            let over = p.moved(x, y);
            assert_eq!(p.hover(), None, "{at}: held from the text");
            assert!(!over.redraw, "{at}: no frame");
            assert_ne!(p.chrome(true).look(target), Look::Hover, "{at}");
            let up = p.released();
            assert_eq!(up.action, None, "{at}: its release does nothing");
            assert!(up.redraw, "{at}: a frame as it lights");
            assert_eq!(p.hover(), Some(target), "{at}: released, it lights");
            // the same press given up by the mouse leaving: the next visit lights
            p.moved(300.0 * s, 300.0 * s);
            p.pressed(1000.0);
            p.left();
            assert!(p.moved(x, y).redraw, "{at}: after a leave");
            assert_eq!(p.hover(), Some(target), "{at}: after a leave");
            // a press on the strip (it moves the window; the release still comes)
            let mut p = pointer(s);
            p.moved(200.0 * s, 10.0 * s);
            assert_eq!(p.pressed(0.0).action, Some(Action::Drag), "{s}");
            let x = centre(Symbol::Cross, s);
            p.moved(x.0, x.1);
            assert_eq!(p.hover(), None, "{s}: held from the strip");
            p.released();
            assert_eq!(p.hover(), Some(Symbol::Cross), "{s}");
        }
    }

    /// While the window is maximised the square draws a restore mark, and one square again once
    /// restored; each change draws a frame.
    #[test]
    fn the_square_shows_restore_while_maximised_and_one_square_after() {
        for s in SCALES {
            let mut p = pointer(s);
            assert!(!p.chrome(true).restore, "{s}: as Xiu starts");
            let max = p.set_restore(true);
            assert!(max.redraw, "{s}: drawn at once");
            assert!(p.chrome(true).restore && p.chrome(false).restore);
            // the rest drawn as before
            let c = p.chrome(true);
            assert_eq!(
                Chrome {
                    restore: false,
                    ..c
                },
                Layout::default().chrome(true)
            );
            assert!(!p.set_restore(true).redraw, "{s}: no change");
            let back = p.set_restore(false);
            assert!(back.redraw && !p.chrome(true).restore, "{s}");
        }
        let l = Layout {
            restore: true,
            ..Layout::default()
        };
        assert!(l.chrome(false).restore);
        assert!(!Chrome::at_start(true).restore);
    }

    /// The hand shows only where a press acts: over all of a symbol's target, maximised or not, at
    /// every scale. The hand and the hover light go together on the three controls.
    #[test]
    fn the_pointer_is_the_hand_all_over_a_symbol_s_target() {
        for s in SCALES {
            for restore in [false, true] {
                let mut p = pointer(s);
                p.set_restore(restore);
                for sym in Symbol::ALL {
                    let c = p.layout().symbol(sym);
                    // its centre and its target's lower corners (inside the border)
                    let (l, _, r, b) = c.target();
                    let l = l.max(RESIZE_BORDER_PX * s);
                    for (x, y) in [(c.x, c.y), (l + 0.5, b - 0.5), (r - 0.5, b - 0.5)] {
                        let at = format!("{s} {restore} {sym:?} {x},{y}");
                        p.moved(x, y);
                        assert_eq!(p.cursor(), Cursor::Hand, "{at}");
                        if sym != Symbol::Circle {
                            assert_eq!(p.chrome(true).look(sym), Look::Hover, "{at}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_caption_buttons_are_gone_and_their_corner_is_the_strip_s() {
        // where Windows 11 has close, maximise and minimise (46 x 32 each, flush top-right)
        for s in SCALES {
            let l = layout(s, false);
            let w = f64::from(l.size.0);
            for from_right in [23.0, 69.0, 115.0] {
                for y in [8.0, 16.0, 31.0] {
                    let z = l.zone(w - from_right * s, y * s);
                    assert_eq!(z, Zone::Drag, "{s} {from_right} {y}");
                }
            }
        }
    }

    #[test]
    fn menu_takes_a_click_or_tap_beside_the_controls() {
        assert_eq!(
            Symbol::TARGETS.map(Symbol::name),
            ["circle", "triangle", "square", "cross", "Menu"]
        );
        for s in SCALES {
            let mut p = pointer(s);
            let (left, top, right, bottom) = menu_target(s);
            let at = ((left + right) / 2.0, (top + bottom) / 2.0);
            assert_eq!(
                (left, top, right, bottom),
                (94. * s, 4. * s, 138. * s, 29. * s)
            );
            assert_eq!(p.layout().zone(at.0, at.1), Zone::Symbol(Symbol::Menu));
            assert!(left > symbol(Symbol::Cross, s).target().2);
            assert_eq!(click(&mut p, at, 0.0), Some(Action::Menu));
            assert_eq!(p.cursor(), Cursor::Hand);
            assert_eq!(p.chrome(true).hover, Some(Symbol::Menu));
            assert_eq!(tap(&mut p, 12, at), Some(Action::Menu));
            p.pressed(1000.0);
            p.moved(right + 1.0, at.1);
            assert_eq!(p.released().action, None);
        }
    }

    #[test]
    fn the_top_strip_starts_right_of_the_last_target() {
        for s in [1.0, 1.25, 1.5, 2.0] {
            let l = layout(s, false);
            let end = SYMBOLS_END_X_PX * s;
            assert_eq!(symbol(Symbol::Cross, s).target().2, end, "{s}");
            for y in [0.5 * s, 14.0 * s, 28.5 * s] {
                if l.edge(end - 0.01, y).is_some() {
                    continue;
                }
                assert_eq!(
                    l.zone(end - 0.01, y),
                    Zone::Symbol(Symbol::Cross),
                    "{s} {y}"
                );
                assert_eq!(l.zone(end, y), Zone::Drag, "{s} {y}");
                assert_eq!(
                    l.zone(end + 20.0 * s, y),
                    Zone::Symbol(Symbol::Menu),
                    "{s} {y}"
                );
            }
            // every point left of the end, on the targets' rows, is a symbol's: none is the strip
            let mut x = 4.0 * s;
            while x < end {
                assert!(matches!(l.zone(x, 14.0 * s), Zone::Symbol(_)), "{s}: {x}");
                x += 0.5;
            }
            // below the targets, in the strip still: the strip's
            assert_eq!(l.zone(74.0 * s, 30.0 * s), Zone::Drag, "{s}");
            // the symbols' zones, left to right
            for sym in Symbol::ALL {
                let (x, y) = centre(sym, s);
                assert_eq!(l.zone(x, y), Zone::Symbol(sym), "{s} {sym:?}");
            }
        }
    }

    #[test]
    fn the_smallest_window_has_the_symbols_and_a_strip_beside_them() {
        // what it needs: the symbols' targets, then a stretch of strip to move the window by (at
        // least 100 px) before the top-right corner's diagonal resize
        assert_eq!(MIN_SIZE_PX, (240.0, 100.0));
        assert!(MIN_SIZE_PX.0 - SYMBOLS_END_X_PX - RESIZE_CORNER_PX >= 100.0);
        assert!(MIN_SIZE_PX.1 > f64::from(text_top_px(1.0)) + DRAG_STRIP_PX);
        let mut s: f64 = 1.0;
        while s <= 4.0 {
            let size = (
                (MIN_SIZE_PX.0 * s).ceil() as u32,
                (MIN_SIZE_PX.1 * s).ceil() as u32,
            );
            let l = Layout {
                size,
                scale: s,
                ..Layout::default()
            };
            let end = l.symbol(Symbol::Cross).target().2;
            assert_eq!(
                l.zone(end - 0.5, 14.0 * s),
                Zone::Symbol(Symbol::Cross),
                "{s}"
            );
            assert_eq!(l.zone(end, 14.0 * s), Zone::Drag, "{s}");
            assert_eq!(
                l.zone(f64::from(size.0) - 20.0 * s, 14.0 * s),
                Zone::Drag,
                "{s}"
            );
            s += 0.25;
        }
    }

    #[test]
    fn the_border_resizes_from_each_edge_and_corner_while_not_maximised() {
        for s in SCALES {
            let l = layout(s, false);
            let (w, h) = (f64::from(l.size.0), f64::from(l.size.1));
            let b = 4.0 * s;
            let at = |x: f64, y: f64| l.zone(x, y);
            assert_eq!(at(w / 2.0, 0.0), Zone::Resize(Edge::North), "{s}");
            assert_eq!(at(w / 2.0, b - 0.5), Zone::Resize(Edge::North), "{s}");
            assert_eq!(at(w / 2.0, h - 1.0), Zone::Resize(Edge::South), "{s}");
            assert_eq!(at(0.0, h / 2.0), Zone::Resize(Edge::West), "{s}");
            assert_eq!(at(w - 1.0, h / 2.0), Zone::Resize(Edge::East), "{s}");
            assert_eq!(at(0.0, 0.0), Zone::Resize(Edge::NorthWest), "{s}");
            assert_eq!(at(w - 1.0, 0.0), Zone::Resize(Edge::NorthEast), "{s}");
            assert_eq!(at(0.0, h - 1.0), Zone::Resize(Edge::SouthWest), "{s}");
            assert_eq!(at(w - 1.0, h - 1.0), Zone::Resize(Edge::SouthEast), "{s}");
            assert_eq!(at(11.0 * s, 0.0), Zone::Resize(Edge::NorthWest), "{s}");
            assert_eq!(at(0.0, 11.0 * s), Zone::Resize(Edge::NorthWest), "{s}");
            assert_eq!(at(13.0 * s, h - 1.0), Zone::Resize(Edge::South), "{s}");
            assert_eq!(at(w - 1.0, 13.0 * s), Zone::Resize(Edge::East), "{s}");
            assert!(!matches!(at(w / 2.0, b + 0.5), Zone::Resize(_)), "{s}");
            assert!(!matches!(at(b + 0.5, h / 2.0), Zone::Resize(_)), "{s}");
            assert_eq!(at(w / 2.0, h / 2.0), Zone::Content, "{s}");
            assert_eq!(at(-1.0, h / 2.0), Zone::Content);
            assert_eq!(at(w, h / 2.0), Zone::Content);
            // the symbols' boxes are never in the border
            for sym in Symbol::ALL {
                let c = l.symbol(sym);
                for (x, y) in [(c.x - c.r, c.y), (c.x, c.y - c.r), (c.x + c.r - 0.01, c.y)] {
                    assert!(l.edge(x, y).is_none(), "{s}: {x},{y}");
                }
            }
            // maximised: no border at all
            let other = layout(s, true);
            for (x, y) in [(0.0, 0.0), (w / 2.0, h - 1.0), (w - 1.0, h / 2.0)] {
                assert!(
                    !matches!(other.zone(x, y), Zone::Resize(_)),
                    "{s} {other:?}"
                );
            }
        }
    }

    #[test]
    fn the_top_strip_moves_the_window_outside_the_symbols() {
        for s in SCALES {
            let l = layout(s, false);
            let w = f64::from(l.size.0);
            assert_eq!(l.zone(w / 2.0, 10.0 * s), Zone::Drag, "{s}");
            assert_eq!(l.zone(w / 2.0, 31.5 * s), Zone::Drag, "{s}");
            assert_eq!(l.zone(w / 2.0, 32.0 * s), Zone::Content, "{s}: below it");
            assert_eq!(l.zone(14.0 * s, 14.0 * s), Zone::Symbol(Symbol::Circle));
            assert_eq!(l.zone(34.0 * s, 14.0 * s), Zone::Symbol(Symbol::Triangle));
            // under the targets, in the strip still
            assert_eq!(l.zone(14.0 * s, 30.0 * s), Zone::Drag, "{s}");
        }
    }

    #[test]
    fn a_click_on_the_red_circle_shows_or_hides_the_text_at_every_scale() {
        for s in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            let mut p = pointer(s);
            let c = circle(s);
            for at in [(c.x, c.y), (23.5 * s, 28.5 * s), (c.x, 5.0 * s)] {
                p.moved(at.0, at.1);
                p.pressed(0.0);
                assert!(p.held(), "{s} {at:?}");
                let up = p.released();
                assert_eq!(up.action, Some(Action::ToggleOverlay), "{s} {at:?}");
                assert!(!p.held());
            }
            for at in [
                (c.x, 29.0 * s + 1.0),
                (c.x, f64::from(text_top_px(s)) + 2.0),
                (500.0 * s, 300.0 * s),
            ] {
                let want = (at.1 < 32.0 * s).then_some(Action::Drag);
                assert_eq!(click(&mut p, at, 0.0), want, "{s} {at:?}");
            }
        }
    }

    #[test]
    fn a_press_that_slides_off_its_symbol_or_onto_another_does_nothing() {
        for s in SCALES {
            let mut p = pointer(s);
            let (sq, x) = (centre(Symbol::Square, s), centre(Symbol::Cross, s));
            // pressed on the square, released on the X
            p.moved(sq.0, sq.1);
            p.pressed(0.0);
            p.moved(x.0, x.1);
            assert_eq!(p.released().action, None, "{s}");
            // pressed on the X, released on the text
            p.pressed(0.0);
            p.moved(500.0 * s, 300.0 * s);
            assert_eq!(p.released().action, None, "{s}");
            // pressed on the text, released on the X
            p.pressed(0.0);
            p.moved(x.0, x.1);
            assert_eq!(p.released().action, None, "{s}");
            // slid off and back: it acts
            p.pressed(0.0);
            p.moved(500.0 * s, 300.0 * s);
            p.moved(x.0, x.1);
            assert_eq!(p.released().action, Some(Action::Close), "{s}");
            // a finger lifted off its symbol
            p.touch_started(4, sq.0, sq.1, 0.0);
            assert_eq!(p.touch_ended(4, x.0, x.1, 100.0).action, None, "{s}");
        }
    }

    #[test]
    fn the_pointer_shows_the_hand_on_a_symbol_and_sizing_arrows_on_the_border() {
        for s in SCALES {
            let mut p = pointer(s);
            let l = *p.layout();
            assert_eq!(
                p.moved(500.0 * s, 300.0 * s).cursor,
                None,
                "the arrow already"
            );
            assert_eq!(p.moved(14.0 * s, 14.0 * s).cursor, Some(Cursor::Hand));
            // from one symbol to the next: the hand stays
            for sym in Symbol::ALL {
                let (x, y) = centre(sym, s);
                assert_eq!(p.moved(x, y).cursor, None, "{s} {sym:?}");
            }
            // the strip right of them: the arrow
            assert_eq!(p.moved(300.0 * s, 14.0 * s).cursor, Some(Cursor::Default));
            assert_eq!(
                p.moved(f64::from(l.size.0) - 1.0, 0.0).cursor,
                Some(Cursor::Resize(Edge::NorthEast))
            );
            assert_eq!(
                p.moved(0.0, f64::from(l.size.1) / 2.0).cursor,
                Some(Cursor::Resize(Edge::West))
            );
            assert_eq!(p.moved(1.0, f64::from(l.size.1) / 2.0).cursor, None);
            p.moved(14.0 * s, 14.0 * s);
            assert_eq!(p.left().cursor, Some(Cursor::Default));
            assert_eq!(p.left().cursor, None);
        }
    }

    #[test]
    fn linux_leave_starts_only_a_pending_strip_drag() {
        let mut p = pointer(1.);
        p.defer_strip_drag();
        p.moved(600., 10.);
        assert_eq!(p.pressed(0.).action, None);
        assert_eq!(p.left().action, Some(Action::Drag));
        assert_eq!(p.left().action, None);
        p.moved(600., 10.);
        assert_eq!(p.pressed(100.).action, None);
        p.released();
        assert_eq!(p.pressed(200.).action, Some(Action::MaximiseRestore));
        assert_eq!(p.left().action, None);
        p.moved(600., 10.);
        p.pressed(300.);
        assert_eq!(p.moved(615., 10.).action, Some(Action::Drag));
        assert_eq!(p.left().action, None);
    }

    #[test]
    fn linux_waits_for_motion_and_forgets_a_real_drag_even_without_moved() {
        for s in SCALES {
            let mut p = pointer(s);
            p.defer_strip_drag();
            p.moved(600. * s, 10. * s);
            assert_eq!(p.pressed(0.).action, None);
            assert_eq!(p.moved(601. * s, 10. * s).action, None);
            p.released();
            assert_eq!(p.pressed(100.).action, Some(Action::MaximiseRestore));
            p.released();
            assert_eq!(p.pressed(200.).action, None);
            assert_eq!(p.moved(607. * s, 10. * s).action, Some(Action::Drag));
            assert_eq!(p.moved(601. * s, 10. * s).action, None);
            p.released();
            assert_eq!(p.pressed(300.).action, None);
        }
    }

    #[test]
    fn a_press_on_the_strip_moves_the_window_and_a_double_click_maximises() {
        for s in SCALES {
            let mut p = pointer(s);
            let at = (600.0 * s, 10.0 * s);
            p.moved(at.0, at.1);
            assert_eq!(p.pressed(1000.0).action, Some(Action::Drag));
            assert_eq!(p.released().action, None);
            // the second press within the time and the square: maximise or restore, no drag
            p.moved(at.0 + 1.5 * s, at.1 - 1.5 * s);
            assert_eq!(p.pressed(1400.0).action, Some(Action::MaximiseRestore));
            p.released();
            // a third press starts again: a drag
            assert_eq!(p.pressed(1500.0).action, Some(Action::Drag));
            // too late
            assert_eq!(p.pressed(2001.0).action, Some(Action::Drag));
            assert_eq!(p.pressed(2501.0).action, Some(Action::MaximiseRestore));
            // too far
            p.moved(at.0, at.1);
            assert_eq!(p.pressed(3000.0).action, Some(Action::Drag));
            p.moved(at.0 + 2.5 * s, at.1);
            assert_eq!(p.pressed(3100.0).action, Some(Action::Drag));
            // a press elsewhere between the two
            p.moved(at.0, at.1);
            assert_eq!(p.pressed(4000.0).action, Some(Action::Drag));
            p.moved(500.0 * s, 300.0 * s);
            p.pressed(4100.0);
            p.moved(at.0, at.1);
            assert_eq!(p.pressed(4200.0).action, Some(Action::Drag));
            // a clock that went back is no double click
            assert_eq!(p.pressed(4100.0).action, Some(Action::Drag));
            // a press on a symbol between two strip presses starts again too
            p.pressed(5000.0);
            p.released();
            let x = centre(Symbol::Cross, s);
            p.moved(x.0, x.1);
            p.pressed(5100.0);
            p.left();
            p.moved(at.0, at.1);
            assert_eq!(p.pressed(5200.0).action, Some(Action::Drag), "{s}");
            // the OS's own setting
            let mut slow = Pointer::new(layout(s, false), DoubleClick::from_os(900, 4, 4));
            slow.moved(at.0, at.1);
            slow.pressed(0.0);
            assert_eq!(slow.pressed(800.0).action, Some(Action::MaximiseRestore));
            // the width across and the height down, each its own (SM_CXDOUBLECLK, SM_CYDOUBLECLK)
            let tall = DoubleClick::from_os(500, 4, 12);
            for (dx, dy, double) in [
                (0.0, 5.5, true),
                (0.0, -5.0, true),
                (0.0, 6.5, false),
                (2.0, 0.0, true),
                (2.5, 0.0, false),
            ] {
                let mut p = Pointer::new(layout(s, false), tall);
                p.moved(at.0, at.1);
                p.pressed(0.0);
                p.moved(at.0 + dx * s, at.1 + dy * s);
                let want = if double {
                    Action::MaximiseRestore
                } else {
                    Action::Drag
                };
                assert_eq!(p.pressed(100.0).action, Some(want), "{s} {dx},{dy}");
            }
        }
    }

    #[test]
    fn the_os_s_double_click_setting_is_taken_where_it_reads_one() {
        assert_eq!(DoubleClick::from_os(0, 0, 0), DoubleClick::default());
        assert_eq!(DoubleClick::from_os(0, -1, -4), DoubleClick::default());
        assert_eq!(
            DoubleClick::from_os(700, 6, 10),
            DoubleClick {
                ms: 700.0,
                px: 6.0,
                py: 10.0
            }
        );
        let d = DoubleClick::from_os(0, 8, 0);
        assert_eq!((d.ms, d.px, d.py), (DOUBLE_CLICK_MS, 8.0, DOUBLE_CLICK_PX));
        let d = DoubleClick::from_os(400, 0, 9);
        assert_eq!((d.ms, d.px, d.py), (400.0, DOUBLE_CLICK_PX, 9.0));
    }

    #[test]
    fn two_presses_on_the_strip_are_compared_where_they_are_on_the_screen() {
        for s in SCALES {
            let mut p = pointer(s);
            let at = (600.0 * s, 10.0 * s);
            let origin = (300.0, 200.0);
            p.window_at(origin.0, origin.1);
            // a press on the strip drags the window along under the pointer: the pointer is where
            // it was in the window's own pixels when the button is let go, 200 px across the screen
            p.moved(at.0, at.1);
            assert_eq!(p.pressed(0.0).action, Some(Action::Drag));
            for dx in [50.0, 120.0, 200.0] {
                assert_eq!(p.window_at(origin.0 + dx, origin.1), Outcome::default());
            }
            assert_eq!(p.released().action, None);
            // pressed again where it let go, soon after: another drag, not a maximise
            assert_eq!(p.pressed(400.0).action, Some(Action::Drag));
            // and that press is the first of a double click again, if the window stays
            p.released();
            assert_eq!(p.pressed(700.0).action, Some(Action::MaximiseRestore));
            p.released();
            // a move between a press and its second press, without the pointer's own move
            assert_eq!(p.pressed(2000.0).action, Some(Action::Drag));
            p.released();
            p.window_at(origin.0 + 200.0, origin.1 + 40.0);
            assert_eq!(p.pressed(2100.0).action, Some(Action::Drag));
            p.released();
            // the first click wobbled a pixel while held: the OS's move loop moved the window that
            // pixel and the pointer stayed put in it; Windows sees a double click, and so does Xiu
            for (wx, wy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (1.0, -1.0)] {
                let mut w = pointer(s);
                w.window_at(origin.0, origin.1);
                w.moved(at.0, at.1);
                assert_eq!(w.pressed(5000.0).action, Some(Action::Drag), "{s}");
                w.window_at(origin.0 + wx, origin.1 + wy);
                w.released();
                assert_eq!(
                    w.pressed(5300.0).action,
                    Some(Action::MaximiseRestore),
                    "{s}: a wobble of {wx},{wy}"
                );
            }
            // the window's move and the pointer's own in the window add up
            let mut w = pointer(s);
            w.window_at(origin.0, origin.1);
            w.moved(at.0, at.1);
            w.pressed(0.0);
            w.window_at(origin.0 + 1.5 * s, origin.1);
            w.moved(at.0 + 1.5 * s, at.1);
            assert_eq!(
                w.pressed(100.0).action,
                Some(Action::Drag),
                "{s}: 3 px apart"
            );
            let mut w = pointer(s);
            w.window_at(origin.0, origin.1);
            w.moved(at.0, at.1);
            w.pressed(0.0);
            w.window_at(origin.0 + 2.0 * s, origin.1);
            w.moved(at.0 - 2.0 * s, at.1);
            assert_eq!(
                w.pressed(100.0).action,
                Some(Action::MaximiseRestore),
                "{s}: the same place"
            );
            // a move does nothing else: no redraw, no cursor, the symbols as they were
            let mut q = pointer(s);
            let x = centre(Symbol::Cross, s);
            q.moved(x.0, x.1);
            let before = q.chrome(true);
            assert_eq!(q.window_at(-1200.0, 35.0), Outcome::default());
            assert_eq!(q.chrome(true), before);
            assert_eq!(q.zone(), Zone::Symbol(Symbol::Cross));
            assert_eq!(click(&mut q, x, 3000.0), Some(Action::Close));
        }
    }

    #[test]
    fn a_press_on_the_border_resizes_and_a_maximised_window_has_none() {
        for s in SCALES {
            let mut p = pointer(s);
            let (w, h) = (f64::from(p.layout().size.0), f64::from(p.layout().size.1));
            p.moved(w - 1.0, h - 1.0);
            assert_eq!(p.pressed(0.0).action, Some(Action::Resize(Edge::SouthEast)));
            assert_eq!(p.released().action, None);
            p.moved(w - 1.0, 1.0);
            assert_eq!(p.pressed(0.0).action, Some(Action::Resize(Edge::NorthEast)));
            // maximised: the corner is the strip's, its cursor the arrow; the square drawn again as
            // the restore mark
            let out = p.set_restore(true);
            assert_eq!(out.cursor, Some(Cursor::Default), "{s}");
            assert!(out.redraw, "{s}: the square shows restore");
            assert_eq!(p.zone(), Zone::Drag);
            assert_eq!(p.pressed(0.0).action, Some(Action::Drag));
            let back = p.set_restore(false);
            assert_eq!(back.cursor, Some(Cursor::Resize(Edge::NorthEast)));
        }
    }

    #[test]
    fn a_new_scale_moves_the_targets_under_a_still_pointer_and_a_resize_does_not() {
        // at scale 1 a pointer at 140,14 is on the strip, right of the X's target (to 89); at
        // scale 2 the X's target is 128 to 178 and the same pointer is on it
        let mut p = pointer(1.0);
        p.moved(140.0, 14.0);
        assert_eq!(p.zone(), Zone::Drag);
        assert_eq!(p.set_scale(2.0).cursor, Some(Cursor::Hand));
        assert_eq!(p.zone(), Zone::Symbol(Symbol::Cross));
        assert_eq!(
            p.set_size((SIZE.0 + 200, SIZE.1)),
            Outcome::default(),
            "the symbols do not move with the width"
        );
        assert_eq!(p.zone(), Zone::Symbol(Symbol::Cross));
        let mut q = pointer(1.0);
        q.moved(30.0, 40.0);
        assert_eq!(q.zone(), Zone::Content);
        assert_eq!(q.set_scale(2.0).cursor, Some(Cursor::Hand));
        assert_eq!(q.zone(), Zone::Symbol(Symbol::Circle));
        assert_eq!(q.set_scale(f64::NAN).cursor, Some(Cursor::Default));
    }

    #[test]
    fn a_press_before_the_mouse_moved_or_after_it_left_is_nowhere() {
        let mut fresh = pointer(1.0);
        assert_eq!(fresh.pressed(0.0), Outcome::default());
        assert!(!fresh.held());
        assert_eq!(fresh.released(), Outcome::default());
        // pressed on a symbol, the mouse left the surface, came back and was released on it
        let mut p = pointer(1.0);
        let x = centre(Symbol::Cross, 1.0);
        p.moved(x.0, x.1);
        p.pressed(0.0);
        p.left();
        p.moved(x.0, x.1);
        assert_eq!(p.released().action, None);
    }

    #[test]
    fn a_tap_acts_on_its_symbol_one_finger_at_a_time_and_never_moves_the_window() {
        for s in SCALES {
            let mut p = pointer(s);
            let red = circle(s);
            // past the circle's edge, in the target: a finger hits, as the mouse does
            let (x, y) = (red.x + red.r + 2.0 * s, red.y);
            p.touch_started(1, x, y, 0.0);
            assert!(p.held(), "{s}");
            // a second finger on the X is not followed: its lift does nothing
            let cross = centre(Symbol::Cross, s);
            p.touch_started(2, cross.0, cross.1, 0.0);
            assert_eq!(p.touch_ended(2, cross.0, cross.1, 100.0).action, None);
            assert_eq!(
                p.touch_ended(1, red.x, red.y, 100.0).action,
                Some(Action::ToggleOverlay)
            );
            assert!(!p.held());
            // the X, the square and the triangle by a finger
            assert_eq!(tap(&mut p, 3, cross), Some(Action::Close), "{s}");
            assert_eq!(
                tap(&mut p, 3, centre(Symbol::Square, s)),
                Some(Action::MaximiseRestore)
            );
            assert_eq!(
                tap(&mut p, 3, centre(Symbol::Triangle, s)),
                Some(Action::Minimise)
            );
            // the strip and the border: a finger does not move or resize the window
            for (tx, ty) in [(600.0 * s, 10.0 * s), (0.0, 300.0 * s)] {
                assert_eq!(p.touch_started(5, tx, ty, 0.0), Outcome::default());
                assert!(!p.held());
                assert_eq!(p.touch_ended(5, tx, ty, 100.0), Outcome::default());
            }
            // a cancelled touch acts on nothing and frees the symbols for the next
            p.touch_started(6, red.x, red.y, 0.0);
            assert_eq!(p.touch_cancelled(6), Outcome::default());
            assert_eq!(p.touch_ended(6, red.x, red.y, 100.0).action, None);
            assert_eq!(tap(&mut p, 7, (red.x, red.y)), Some(Action::ToggleOverlay));
        }
    }

    /// A long press is a right click, and a right click on a symbol does nothing, so a finger held
    /// on the triangle, the square or the X for [`HOLD_MS`] (500 ms) or longer does nothing when it
    /// lifts; 499 ms is still a tap. The circle is not timed.
    #[test]
    fn a_long_press_on_the_triangle_the_square_or_the_x_does_nothing_and_a_tap_acts() {
        assert_eq!(HOLD_MS, 500.0);
        for s in SCALES {
            for (sym, want) in Symbol::ALL.into_iter().zip(WANTED) {
                let at = centre(sym, s);
                let held_for = |start: f64, held: f64| {
                    let mut p = pointer(s);
                    p.touch_started(9, at.0, at.1, start);
                    p.touch_ended(9, at.0, at.1, start + held).action
                };
                let timed = sym != Symbol::Circle;
                for start in [0.0, 12_345.5] {
                    let ctx = format!("{s} {sym:?} {start}");
                    assert_eq!(held_for(start, 0.0), want, "{ctx}: at once");
                    assert_eq!(held_for(start, 499.0), want, "{ctx}: 499 ms");
                    let long = if timed { None } else { want };
                    assert_eq!(held_for(start, 500.0), long, "{ctx}: 500 ms");
                    assert_eq!(held_for(start, 5000.0), long, "{ctx}: 5 s");
                    // a lift the clock puts before its touch is no tap either
                    assert_eq!(held_for(start, -1.0), long, "{ctx}: the clock back");
                }
            }
        }
        // after a long press nothing is held, and the next tap acts
        let mut p = pointer(1.0);
        let x = centre(Symbol::Cross, 1.0);
        p.touch_started(1, x.0, x.1, 1000.0);
        assert!(p.held());
        assert_eq!(p.touch_ended(1, x.0, x.1, 1600.0).action, None);
        assert!(!p.held());
        p.touch_started(2, x.0, x.1, 2000.0);
        assert_eq!(
            p.touch_ended(2, x.0, x.1, 2100.0).action,
            Some(Action::Close)
        );
        // a mouse button is not timed: a click held long still acts, as Windows' own buttons
        let mut m = pointer(1.0);
        m.moved(x.0, x.1);
        m.pressed(0.0);
        assert_eq!(m.released().action, Some(Action::Close));
    }

    /// The X's target (64 to 89) meets the top strip with no gap, so the second press of a double
    /// click on the strip could land on the X; it is the strip's double click, and its release does
    /// nothing.
    #[test]
    fn a_strip_double_click_whose_second_press_lands_on_the_x_maximises_and_never_closes() {
        for s in SCALES {
            let end = SYMBOLS_END_X_PX * s;
            let y = 10.0 * s;
            for (first, second) in [
                (end + 1.0 * s, end - 1.0 * s),
                (end, end - 0.01),
                (end + 0.5 * s, end - 1.5 * s),
            ] {
                let mut p = pointer(s);
                p.moved(first, y);
                assert_eq!(p.pressed(0.0).action, Some(Action::Drag), "{s} {first}");
                assert_eq!(p.released().action, None);
                p.moved(second, y);
                assert_eq!(p.zone(), Zone::Symbol(Symbol::Cross), "{s} {second}");
                assert_eq!(
                    p.pressed(150.0).action,
                    Some(Action::MaximiseRestore),
                    "{s} {first} -> {second}"
                );
                assert!(!p.held(), "{s}: the X is not armed");
                assert_eq!(p.released().action, None, "{s}: and nothing closes");
                // a third press there starts again: it arms the X, as any click on it
                assert_eq!(p.pressed(200.0).action, None);
                assert_eq!(p.released().action, Some(Action::Close), "{s}");
            }
            // too far, or too late, or with no press on the strip before: the X's own click
            for (first, second, later) in [
                (Some(end + 1.0 * s), end - 3.5 * s, 150.0),
                (Some(end + 1.0 * s), end - 1.0 * s, 501.0),
                (None, end - 1.0 * s, 150.0),
            ] {
                let mut p = pointer(s);
                if let Some(first) = first {
                    p.moved(first, y);
                    p.pressed(0.0);
                    p.released();
                }
                p.moved(second, y);
                assert_eq!(p.pressed(later).action, None, "{s} {first:?} {second}");
                assert_eq!(p.released().action, Some(Action::Close), "{s} {second}");
            }
        }
    }

    /// The top strip runs under the symbols' targets (y 29 to 32 at scale 1), so a strip press at
    /// (14, 30) and a second press 150 ms later at (14, 28), on the circle's target, are within a
    /// double click. The circle does what it always does: the second press arms it and its release
    /// shows or hides the text; the window is neither maximised nor restored. On the triangle and
    /// the square that second press is still the strip's double click.
    #[test]
    fn a_strip_double_click_whose_second_press_lands_on_the_circle_toggles_the_text() {
        for s in SCALES {
            let mut p = pointer(s);
            p.moved(14.0 * s, 30.0 * s);
            assert_eq!(p.zone(), Zone::Drag, "{s}");
            assert_eq!(p.pressed(0.0).action, Some(Action::Drag), "{s}");
            assert_eq!(p.released().action, None, "{s}");
            p.moved(14.0 * s, 28.0 * s);
            assert_eq!(p.zone(), Zone::Symbol(Symbol::Circle), "{s}");
            assert_eq!(
                p.pressed(150.0).action,
                None,
                "{s}: the circle armed, no maximise or restore"
            );
            assert!(p.held(), "{s}: the circle is armed");
            assert_eq!(
                p.released().action,
                Some(Action::ToggleOverlay),
                "{s}: the text toggled"
            );
            // the strip's double click starts again after the circle's click
            p.moved(14.0 * s, 30.0 * s);
            assert_eq!(p.pressed(200.0).action, Some(Action::Drag), "{s}");
            p.released();
            for sym in [Symbol::Triangle, Symbol::Square] {
                let x = sym.centre_x_px() * s;
                let mut p = pointer(s);
                p.moved(x, 30.0 * s);
                assert_eq!(p.pressed(0.0).action, Some(Action::Drag), "{s} {sym:?}");
                p.released();
                p.moved(x, 28.0 * s);
                assert_eq!(p.zone(), Zone::Symbol(sym), "{s} {sym:?}");
                assert_eq!(
                    p.pressed(150.0).action,
                    Some(Action::MaximiseRestore),
                    "{s} {sym:?}"
                );
                assert_eq!(p.released().action, None, "{s} {sym:?}");
            }
        }
    }
}

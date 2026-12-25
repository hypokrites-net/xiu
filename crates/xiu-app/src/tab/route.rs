//! The native terminal's own keys. The emulator resolves every program edge; shortcut
//! classification must never advance its key composer.

use crate::keyboard::Stroke;
use crate::tab::scroll::Motion;
use winit::keyboard::ModifiersState;
use xiu_core::controls::Symbol;
use xiu_core::grid::FontKey;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Unix,
}

impl Platform {
    pub fn native() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }
}

#[derive(Clone, Copy)]
pub struct KeyContext {
    pub platform: Platform,
    pub shown: bool,
    /// A tab or the console is in front, and not Root.
    pub tab_front: bool,
    pub page: bool,
    pub exclusive: bool,
    pub alternate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKey {
    Root,
    Page,
    Program,
    ResetScene,
    Font(FontKey),
    /// One step more of the window's ground, or one less.
    Opacity {
        more: bool,
    },
    Toggle,
    Switch,
    Select(usize),
    /// To the window's own terminal, which has no tab.
    Console,
    /// To Root, Xiu's own command line, and back from there.
    Commands,
    NewTab,
    Address,
    Paste,
    Copy,
    /// Enter or drive keyboard mark mode.
    Mark,
    /// The menu that a right click opens.
    Menu,
    Find,
    Close,
    /// A symbol at the top left, pressed by the key of its own.
    Control(Symbol),
    Widget,
    InterruptPaste,
    Scroll(Motion),
    Consumed,
}

enum Position {
    Letter(&'static str, &'static str),
    Logical(&'static str),
    Physical(&'static str),
    /// A key by the name that the layout gives it, held with nothing else. Where the layout has
    /// no name for a key, the key at that place is it.
    Alone(&'static str),
}

impl Position {
    fn matches(&self, key: &Stroke) -> bool {
        match self {
            Self::Letter(letter, code) => super::shortcut_letter(
                (key.logical.chars().count() == 1).then_some(key.logical.as_str()),
                key.code == *code,
                letter,
            ),
            Self::Logical(logical) => key.logical == *logical,
            Self::Physical(code) => key.code == *code,
            // AltGr is no modifier of winit's on Linux.
            Self::Alone(name) => {
                !key.altgr
                    && (key.logical == *name || (key.logical.is_empty() && key.code == *name))
            }
        }
    }
}

impl Stroke {
    /// Use the same Latin-layout and physical-key fallback inside the find bar.
    pub(crate) fn shortcut_letter(&self, letter: &'static str, code: &'static str) -> bool {
        Position::Letter(letter, code).matches(self)
    }

    /// The symbol at the top left that this key presses, whoever has the keys.
    pub(crate) fn symbol(&self) -> Option<Symbol> {
        OWN_KEYS
            .iter()
            .find_map(|(mods, position, action, _)| match action {
                TabKey::Control(symbol) if self.mods == *mods && position.matches(self) => {
                    Some(*symbol)
                }
                _ => None,
            })
    }
}

enum Scope {
    Always,
    OnWindows,
    SelectionOnWindows,
    PrimaryScreen,
}

use Position::{Alone, Letter, Logical, Physical};
use Scope::{Always, OnWindows, PrimaryScreen, SelectionOnWindows};
use TabKey::{Close, Consumed, Copy as CopySelection, Paste, Switch, Toggle};

const CTRL: ModifiersState = ModifiersState::CONTROL;
const SHIFT: ModifiersState = ModifiersState::SHIFT;
const BOTH: ModifiersState = CTRL.union(SHIFT);
const NONE: ModifiersState = ModifiersState::empty();
const CTRL_ALT: ModifiersState = CTRL.union(ModifiersState::ALT);

const OWN_KEYS: &[(ModifiersState, Position, TabKey, Scope)] = &[
    (
        BOTH,
        Physical(xiu_core::overlay::SHORTCUT_CODE),
        Toggle,
        Always,
    ),
    (CTRL, Logical("Tab"), Switch, Always),
    (BOTH, Logical("Tab"), Switch, Always),
    (CTRL, Physical("Digit1"), TabKey::Select(1), Always),
    (CTRL, Physical("Digit2"), TabKey::Select(2), Always),
    (CTRL, Physical("Digit3"), TabKey::Select(3), Always),
    (CTRL, Physical("Digit4"), TabKey::Select(4), Always),
    (CTRL, Physical("Digit5"), TabKey::Select(5), Always),
    (CTRL, Physical("Digit6"), TabKey::Select(6), Always),
    (CTRL, Physical("Digit7"), TabKey::Select(7), Always),
    (CTRL, Physical("Digit8"), TabKey::Select(8), Always),
    (CTRL, Physical("Digit9"), TabKey::Select(9), Always),
    // With Shift in place of Alt it is the oldest line, as in other terminals.
    (CTRL_ALT, Logical("Home"), TabKey::Console, Always),
    (BOTH, Letter("x", "KeyX"), TabKey::Commands, Always),
    (BOTH, Physical("Digit0"), TabKey::ResetScene, Always),
    (BOTH, Letter("w", "KeyW"), Close, Always),
    (BOTH, Letter("v", "KeyV"), Paste, Always),
    (SHIFT, Logical("Insert"), Paste, Always),
    (CTRL, Letter("v", "KeyV"), Paste, OnWindows),
    (BOTH, Letter("c", "KeyC"), CopySelection, Always),
    (CTRL, Logical("Insert"), CopySelection, Always),
    (CTRL, Letter("c", "KeyC"), CopySelection, SelectionOnWindows),
    (BOTH, Letter("m", "KeyM"), TabKey::Mark, Always),
    // A full-screen program has a menu of its own under these.
    (SHIFT, Logical("F10"), TabKey::Menu, PrimaryScreen),
    (
        ModifiersState::empty(),
        Logical("ContextMenu"),
        TabKey::Menu,
        PrimaryScreen,
    ),
    (
        SHIFT,
        Logical("PageUp"),
        TabKey::Scroll(Motion::PageUp),
        PrimaryScreen,
    ),
    (
        SHIFT,
        Logical("PageDown"),
        TabKey::Scroll(Motion::PageDown),
        PrimaryScreen,
    ),
    (
        BOTH,
        Logical("ArrowUp"),
        TabKey::Scroll(Motion::Lines(1)),
        PrimaryScreen,
    ),
    (
        BOTH,
        Logical("ArrowDown"),
        TabKey::Scroll(Motion::Lines(-1)),
        PrimaryScreen,
    ),
    (
        BOTH,
        Logical("Home"),
        TabKey::Scroll(Motion::Top),
        PrimaryScreen,
    ),
    (
        BOTH,
        Logical("End"),
        TabKey::Scroll(Motion::Bottom),
        PrimaryScreen,
    ),
    (BOTH, Letter("f", "KeyF"), TabKey::Find, Always),
    (BOTH, Letter("t", "KeyT"), TabKey::NewTab, Always),
    (CTRL, Logical("="), TabKey::Font(FontKey::Larger), Always),
    (CTRL, Logical("-"), TabKey::Font(FontKey::Smaller), Always),
    (CTRL, Logical("0"), TabKey::Font(FontKey::Reset), Always),
    (
        BOTH,
        Logical("PageUp"),
        TabKey::Opacity { more: true },
        Always,
    ),
    (
        BOTH,
        Logical("PageDown"),
        TabKey::Opacity { more: false },
        Always,
    ),
    // The four symbols at the top left, from left to right.
    (NONE, Alone("F13"), TabKey::Control(Symbol::Circle), Always),
    (
        NONE,
        Alone("F14"),
        TabKey::Control(Symbol::Triangle),
        Always,
    ),
    (NONE, Alone("F15"), TabKey::Control(Symbol::Square), Always),
    (NONE, Alone("F16"), TabKey::Control(Symbol::Cross), Always),
];

/// Only Windows Ctrl+C needs to query the live selection. Other shortcuts
/// need neither a terminal lock nor the contents of the selection.
pub fn route_tab_key(key: &Stroke, ctx: KeyContext, has_selection: impl Fn() -> bool) -> TabKey {
    if ctx.shown && ctx.page {
        return TabKey::Page;
    }
    if ctx.shown && ctx.tab_front && ctx.exclusive {
        return TabKey::Program;
    }
    let own = OWN_KEYS.iter().find_map(|(mods, position, action, scope)| {
        if key.mods != *mods || key.logical == "Process" || !position.matches(key) {
            return None;
        }
        let matches = match scope {
            Always => true,
            OnWindows => ctx.platform == Platform::Windows,
            SelectionOnWindows => ctx.platform == Platform::Windows && has_selection(),
            PrimaryScreen => !ctx.alternate,
        };
        matches.then_some(*action)
    });
    let once = |action| {
        if key.pressed && !key.repeat {
            action
        } else {
            Consumed
        }
    };
    if own == Some(Toggle) {
        return once(Toggle);
    }
    // A symbol can be clicked over hidden text too. A scan of the keys in Root reads its key.
    if let Some(control @ TabKey::Control(_)) = own
        && (!ctx.shown || !ctx.exclusive)
    {
        return once(control);
    }
    // The row of tabs stays while the text is hidden, and so do its keys. No other key goes anywhere, whoever would
    // have it with the text shown.
    if !ctx.shown {
        return match own {
            Some(
                action @ (TabKey::Select(_)
                | TabKey::Console
                | TabKey::Commands
                | TabKey::NewTab
                | Close
                | Switch),
            ) => once(action),
            _ => Consumed,
        };
    }
    if !ctx.exclusive
        && let Some(
            action @ (TabKey::Select(_)
            | TabKey::Console
            | TabKey::Commands
            | TabKey::NewTab
            | Close),
        ) = own
    {
        return once(action);
    }
    if own == Some(Switch) {
        return once(Switch);
    }
    // The window's own, in Root as in a tab.
    if !ctx.exclusive
        && let Some(action @ (TabKey::ResetScene | TabKey::Opacity { .. })) = own
    {
        return once(action);
    }
    if !ctx.tab_front {
        return TabKey::Root;
    }
    own.map_or(TabKey::Program, once)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiu_term::{Config, Term};

    fn key(code: &str, logical: &str, mods: ModifiersState) -> Stroke {
        Stroke {
            unshifted: None,
            code: code.into(),
            logical: logical.into(),
            text: (logical.chars().count() == 1).then(|| logical.into()),
            scan: None,
            pressed: true,
            repeat: false,
            mods,
            altgr: false,
            caps: false,
            numlock: None,
        }
    }

    fn tab(platform: Platform) -> KeyContext {
        KeyContext {
            platform,
            shown: true,
            tab_front: true,
            page: false,
            exclusive: false,
            alternate: false,
        }
    }

    #[test]
    fn owned_shortcuts_have_named_commands() {
        use xiu_core::shell::commands;
        let names = commands();
        let mut missing = Vec::new();
        for (_, _, key, _) in OWN_KEYS {
            let name = match key {
                TabKey::ResetScene => "scene",
                TabKey::Font(_) => "zoom",
                TabKey::Opacity { .. } => "opacity",
                Toggle | TabKey::Control(Symbol::Circle) => "overlay",
                // The other three are the buttons of a window, as a frame of the system has them.
                TabKey::Control(_) => continue,
                Switch | TabKey::Select(_) | Close => "tab",
                TabKey::Console => "console",
                TabKey::Commands => "root",
                TabKey::NewTab => "new-tab",
                Paste => "paste",
                CopySelection => "copy",
                TabKey::Mark => "mark",
                // Each of its rows has a command of its own.
                TabKey::Menu => continue,
                TabKey::Find => "find",
                TabKey::Scroll(_) => "scroll",
                _ => "",
            };
            if !names.iter().any(|(path, _)| *path == name) {
                missing.push(key);
            }
        }
        assert!(missing.is_empty(), "missing shortcut commands: {missing:?}");
    }

    #[test]
    fn the_console_and_the_commands_of_xiu_have_keys_that_take_none_from_scrolling() {
        let tab = tab(Platform::native());
        let route = |k: &Stroke, ctx| route_tab_key(k, ctx, || false);
        let home = key("Home", "Home", CTRL_ALT);
        let commands = key("KeyX", "X", BOTH);
        let root = KeyContext {
            tab_front: false,
            ..tab
        };
        // Also over a full-screen program, and in Root.
        let alternate = KeyContext {
            alternate: true,
            ..tab
        };
        for ctx in [tab, root, alternate] {
            assert_eq!(route(&home, ctx), TabKey::Console);
            assert_eq!(route(&commands, ctx), TabKey::Commands);
        }
        // A program that was given the keyboard has them all, but not while its text is hidden.
        let exclusive = KeyContext {
            exclusive: true,
            ..tab
        };
        let hidden = KeyContext {
            shown: false,
            ..exclusive
        };
        for (key, own) in [(&home, TabKey::Console), (&commands, TabKey::Commands)] {
            assert_eq!(route(key, exclusive), TabKey::Program);
            assert_eq!(route(key, hidden), own);
        }
        let top = key("Home", "Home", BOTH);
        assert_eq!(route(&top, tab), TabKey::Scroll(Motion::Top));
        for (code, logical, mods) in [("Home", "Home", CTRL), ("KeyX", "x", CTRL)] {
            assert_eq!(route(&key(code, logical, mods), tab), TabKey::Program);
        }
    }

    const SYMBOL_KEYS: [(&str, Symbol); 4] = [
        ("F13", Symbol::Circle),
        ("F14", Symbol::Triangle),
        ("F15", Symbol::Square),
        ("F16", Symbol::Cross),
    ];

    #[test]
    fn f13_to_f16_alone_press_the_four_symbols_once_where_a_click_reaches_them() {
        let tab = tab(Platform::native());
        let root = KeyContext {
            tab_front: false,
            ..tab
        };
        let hidden = KeyContext {
            shown: false,
            ..tab
        };
        let route = |k: &Stroke, ctx| route_tab_key(k, ctx, || false);
        // From left to right, as they stand in the window.
        assert_eq!(SYMBOL_KEYS.map(|(_, symbol)| symbol), Symbol::ALL);
        for (name, symbol) in SYMBOL_KEYS {
            let control = TabKey::Control(symbol);
            let plain = key(name, name, NONE);
            assert_eq!(plain.symbol(), Some(symbol));
            // A tab, a program that fills the screen, Root, hidden text (a page is seen then), and
            // hidden text while Root reads the keys.
            for ctx in [
                tab,
                KeyContext {
                    alternate: true,
                    ..tab
                },
                root,
                hidden,
                KeyContext {
                    exclusive: true,
                    ..hidden
                },
            ] {
                assert_eq!(route(&plain, ctx), control, "{name}");
                // A held key acts once, and its end is nobody's.
                let mut again = key(name, name, NONE);
                again.repeat = true;
                assert_eq!(route(&again, ctx), Consumed, "{name} held");
                again.repeat = false;
                again.pressed = false;
                assert_eq!(route(&again, ctx), Consumed, "{name} let go");
            }
            // With anything else held it is the key that it was before.
            let alt = ModifiersState::ALT;
            for mods in [SHIFT, CTRL, BOTH, alt, ModifiersState::SUPER, CTRL | alt] {
                let held = key(name, name, mods);
                assert_eq!(held.symbol(), None, "{name} {mods:?}");
                assert_eq!(route(&held, tab), TabKey::Program, "{name} {mods:?}");
                assert_eq!(route(&held, root), TabKey::Root, "{name} {mods:?}");
                assert_eq!(route(&held, hidden), Consumed, "{name} {mods:?}");
            }
            let mut altgr = key(name, name, NONE);
            altgr.altgr = true;
            assert_eq!(
                (altgr.symbol(), route(&altgr, tab)),
                (None, TabKey::Program)
            );
            // The program that has the whole keyboard gets it, a scan of the keys in Root reads
            // it, and so do the settings.
            for (ctx, theirs) in [
                (tab, TabKey::Program),
                (root, TabKey::Root),
                (KeyContext { page: true, ..tab }, TabKey::Page),
            ] {
                let ctx = KeyContext {
                    exclusive: true,
                    ..ctx
                };
                assert_eq!(route(&plain, ctx), theirs, "{name}");
            }
            assert_eq!(
                route(&plain, KeyContext { page: true, ..tab }),
                TabKey::Page
            );
        }
    }

    #[test]
    fn a_symbol_s_key_goes_by_its_name_and_by_its_place_where_the_layout_names_none() {
        let ctx = tab(Platform::Unix);
        let route = |code, logical| route_tab_key(&key(code, logical, NONE), ctx, || false);
        let circle = TabKey::Control(Symbol::Circle);
        // Windows, and a Linux layout that calls the key F13.
        assert_eq!(route("F13", "F13"), circle);
        // The name wins over the place: a layout that makes another key F13.
        assert_eq!(route("CapsLock", "F13"), circle);
        assert_eq!(route("F14", "F13"), circle);
        // The usual layouts of Linux call the key XF86Tools, and F14 to F16 XF86Launch5 to 7.
        // winit has no names for those, so the place counts.
        for (name, symbol) in SYMBOL_KEYS {
            assert_eq!(route(name, ""), TabKey::Control(symbol), "{name}");
        }
        // A key that the layout names otherwise is that key (XF86Reload on some keyboards' F16).
        assert_eq!(route("F16", "BrowserRefresh"), TabKey::Program);
        // No name at another place is no key of a symbol.
        for code in ["F12", "F17", "Unidentified"] {
            assert_eq!(route(code, ""), TabKey::Program, "{code}");
        }
        assert_eq!(route("F12", "F12"), TabKey::Program);
        assert_eq!(route("F17", "F17"), TabKey::Program);
    }

    #[test]
    fn ctrl_shift_and_the_key_left_of_1_is_the_overlay_s_shortcut_on_any_layout() {
        let ctx = tab(Platform::native());
        let route = |code, logical, mods| route_tab_key(&key(code, logical, mods), ctx, || false);
        // German: the key left of 1 is a dead key (^)
        for logical in ["~", "dead ^"] {
            assert_eq!(route("Backquote", logical, BOTH), Toggle);
        }
        let more = [ModifiersState::ALT, ModifiersState::SUPER].map(|held| BOTH | held);
        for mods in [CTRL, SHIFT].into_iter().chain(more) {
            assert_ne!(route("Backquote", "~", mods), Toggle, "{mods:?}");
        }
        assert_ne!(route("KeyO", "O", BOTH), Toggle);
        // a key the input method has (on a JIS keyboard that key is 半角/全角) is not it
        assert_ne!(route("Backquote", "Process", BOTH), Toggle);
    }

    #[test]
    fn scene_reset_cannot_repeat_or_steal_ctrl_zero_process_or_exclusive_keys() {
        let tab = tab(Platform::Windows);
        for ctx in [
            tab,
            KeyContext {
                tab_front: false,
                ..tab
            },
        ] {
            let route = |k: &Stroke, context| route_tab_key(k, context, || false);
            let mut reset = key("Digit0", ")", BOTH);
            let fallback = if ctx.tab_front {
                TabKey::Program
            } else {
                TabKey::Root
            };
            assert_eq!(route(&reset, ctx), TabKey::ResetScene);
            assert_eq!(
                route(
                    &reset,
                    KeyContext {
                        exclusive: true,
                        ..ctx
                    }
                ),
                fallback
            );
            assert_eq!(
                route(&reset, KeyContext { page: true, ..ctx }),
                TabKey::Page
            );
            assert_eq!(route(&key("Digit0", "Process", BOTH), ctx), fallback);
            assert_ne!(route(&key("Digit0", "0", CTRL), ctx), TabKey::ResetScene);
            reset.repeat = true;
            assert_eq!(route(&reset, ctx), Consumed);
            reset.repeat = false;
            reset.pressed = false;
            assert_eq!(route(&reset, ctx), Consumed);
        }
    }

    #[test]
    fn the_keys_of_the_opacity_act_once_in_root_and_in_any_tab() {
        let tab = tab(Platform::native());
        let route = |k: &Stroke, ctx| route_tab_key(k, ctx, || false);
        for (name, more) in [("PageUp", true), ("PageDown", false)] {
            let mut k = key(name, name, BOTH);
            let root = KeyContext {
                tab_front: false,
                ..tab
            };
            let full_screen = KeyContext {
                alternate: true,
                ..tab
            };
            for ctx in [tab, root, full_screen] {
                assert_eq!(route(&k, ctx), TabKey::Opacity { more }, "{name}");
            }
            for (ctx, theirs) in [
                (KeyContext { page: true, ..tab }, TabKey::Page),
                (
                    KeyContext {
                        exclusive: true,
                        ..tab
                    },
                    TabKey::Program,
                ),
                (
                    KeyContext {
                        exclusive: true,
                        ..root
                    },
                    TabKey::Root,
                ),
                (
                    KeyContext {
                        shown: false,
                        ..tab
                    },
                    Consumed,
                ),
            ] {
                assert_eq!(route(&k, ctx), theirs, "{name}");
            }
            k.repeat = true;
            assert_eq!(route(&k, tab), Consumed);
            // With Shift alone it scrolls, as ever, and with Ctrl alone it is the program's.
            assert!(matches!(
                route(&key(name, name, SHIFT), tab),
                TabKey::Scroll(_)
            ));
            assert_eq!(route(&key(name, name, CTRL), tab), TabKey::Program);
        }
    }

    #[test]
    fn paste_copy_and_reserved_keys_follow_the_layout_and_platform() {
        for platform in [Platform::Unix, Platform::Windows] {
            let ctx = tab(platform);
            let route =
                |code, logical, mods| route_tab_key(&key(code, logical, mods), ctx, || false);
            for (code, logical, mods, action) in [
                ("KeyV", "V", BOTH, Paste),
                ("KeyV", "м", BOTH, Paste),
                ("Period", "v", BOTH, Paste),
                ("KeyV", "k", BOTH, TabKey::Program),
                ("Insert", "Insert", SHIFT, Paste),
                ("KeyC", "C", BOTH, CopySelection),
                ("Insert", "Insert", CTRL, CopySelection),
                ("KeyC", "c", CTRL, TabKey::Program),
                ("KeyW", "W", BOTH, Close),
                ("KeyT", "T", BOTH, TabKey::NewTab),
                ("KeyF", "F", BOTH, TabKey::Find),
                ("KeyF", "а", BOTH, TabKey::Find),
                ("Period", "f", BOTH, TabKey::Find),
                ("KeyF", "k", BOTH, TabKey::Program),
                ("Equal", "=", CTRL, TabKey::Font(FontKey::Larger)),
                ("Minus", "-", CTRL, TabKey::Font(FontKey::Smaller)),
                ("Digit0", "0", CTRL, TabKey::Font(FontKey::Reset)),
                ("Minus", "_", BOTH, TabKey::Program),
            ] {
                assert_eq!(route(code, logical, mods), action);
            }
            let (paste, copy) = if platform == Platform::Windows {
                (Paste, CopySelection)
            } else {
                (TabKey::Program, TabKey::Program)
            };
            assert_eq!(route("KeyV", "v", CTRL), paste);
            assert_eq!(route_tab_key(&key("KeyC", "с", CTRL), ctx, || true), copy);
            for (name, mods, motion) in [
                ("PageUp", SHIFT, Motion::PageUp),
                ("PageDown", SHIFT, Motion::PageDown),
                ("ArrowUp", BOTH, Motion::Lines(1)),
                ("ArrowDown", BOTH, Motion::Lines(-1)),
                ("Home", BOTH, Motion::Top),
                ("End", BOTH, Motion::Bottom),
            ]
            .map(|(name, mods, motion)| (name, mods, TabKey::Scroll(motion)))
            .into_iter()
            .chain([
                ("F10", SHIFT, TabKey::Menu),
                ("ContextMenu", ModifiersState::empty(), TabKey::Menu),
            ]) {
                let k = key(name, name, mods);
                assert_eq!(route_tab_key(&k, ctx, || false), motion);
                assert_eq!(
                    route_tab_key(
                        &k,
                        KeyContext {
                            alternate: true,
                            ..ctx
                        },
                        || false
                    ),
                    TabKey::Program
                );
            }
        }
    }

    #[test]
    fn font_keys_only_fire_once_for_the_visible_nonexclusive_child() {
        let ctx = tab(Platform::Windows);
        for (code, logical) in [("Equal", "="), ("Minus", "-"), ("Digit0", "0")] {
            let mut k = key(code, logical, CTRL);
            let route = |k: &Stroke, ctx| route_tab_key(k, ctx, || false);
            assert_eq!(
                route(
                    &k,
                    KeyContext {
                        tab_front: false,
                        ..ctx
                    }
                ),
                TabKey::Root
            );
            assert_eq!(route(&k, KeyContext { page: true, ..ctx }), TabKey::Page);
            assert_eq!(
                route(
                    &k,
                    KeyContext {
                        exclusive: true,
                        ..ctx
                    }
                ),
                TabKey::Program
            );
            assert_eq!(
                route(
                    &k,
                    KeyContext {
                        shown: false,
                        ..ctx
                    }
                ),
                Consumed
            );
            assert_eq!(route(&key(code, "Process", CTRL), ctx), TabKey::Program);
            k.repeat = true;
            assert_eq!(route(&k, ctx), Consumed);
            k.repeat = false;
            k.pressed = false;
            assert_eq!(route(&k, ctx), Consumed);
        }
    }

    #[test]
    fn visibility_capture_and_front_choose_the_recipient_before_the_editor() {
        let tab = tab(Platform::Windows);
        let root = KeyContext {
            tab_front: false,
            ..tab
        };
        let hidden = KeyContext {
            shown: false,
            ..tab
        };
        let route = |ctx, key: &Stroke| route_tab_key(key, ctx, || false);
        let mut toggle = key("Backquote", "dead ^", BOTH);
        let plain = key("KeyQ", "q", ModifiersState::empty());
        for ctx in [tab, root, hidden] {
            assert_eq!(route(ctx, &toggle), Toggle);
        }
        toggle.repeat = true;
        assert_eq!(route(tab, &toggle), Consumed);
        toggle.repeat = false;
        toggle.logical = "Process".into();
        assert_eq!(route(hidden, &toggle), Consumed);
        assert_eq!(route(hidden, &plain), Consumed);
        assert_eq!(route(root, &plain), TabKey::Root);
        assert_eq!(
            route(KeyContext { page: true, ..tab }, &plain),
            TabKey::Page
        );
        for mods in [CTRL, BOTH] {
            let mut switch = key("Tab", "Tab", mods);
            assert_eq!(route(root, &switch), Switch);
            assert_eq!(route(tab, &switch), Switch);
            assert_eq!(route(hidden, &switch), Switch);
            assert_eq!(
                route(
                    KeyContext {
                        exclusive: true,
                        ..tab
                    },
                    &switch
                ),
                TabKey::Program
            );
            assert_eq!(
                route(KeyContext { page: true, ..root }, &switch),
                TabKey::Page
            );
            switch.pressed = false;
            assert_eq!(route(root, &switch), Consumed);
        }
        let close = key("KeyW", "w", BOTH);
        assert_eq!(route(root, &close), Close);
        let scan = KeyContext {
            exclusive: true,
            ..root
        };
        assert_eq!(route(scan, &close), TabKey::Root);
    }

    /// Hidden text: the keys of the row go on working, once for each press, and every other key goes nowhere, in Root,
    /// in a tab and where a program was given the whole keyboard.
    #[test]
    fn while_the_text_is_hidden_the_keys_of_the_row_work_and_no_other_reaches_a_shell() {
        let shown = tab(Platform::Windows);
        for (tab_front, exclusive, alternate) in [
            (true, false, false),
            (true, true, true),
            (false, false, false),
            (false, true, false),
        ] {
            let ctx = KeyContext {
                shown: false,
                tab_front,
                exclusive,
                alternate,
                ..shown
            };
            let route = |k: &Stroke| route_tab_key(k, ctx, || true);
            for (mut k, own) in [
                (key("Digit1", "1", CTRL), TabKey::Select(1)),
                (key("Digit9", "9", CTRL), TabKey::Select(9)),
                (key("Home", "Home", CTRL_ALT), TabKey::Console),
                (key("KeyX", "X", BOTH), TabKey::Commands),
                (key("KeyT", "T", BOTH), TabKey::NewTab),
                (key("KeyW", "W", BOTH), Close),
                (key("Tab", "Tab", CTRL), Switch),
                (key("Tab", "Tab", BOTH), Switch),
            ] {
                assert_eq!(route(&k), own);
                k.repeat = true;
                assert_eq!(route(&k), Consumed, "{own:?} held");
                k.repeat = false;
                k.pressed = false;
                assert_eq!(route(&k), Consumed, "{own:?} let go");
            }
            for (code, logical, mods) in [
                ("KeyQ", "q", NONE),
                ("Enter", "Enter", NONE),
                ("Tab", "Tab", NONE),
                ("KeyC", "c", CTRL),
                ("KeyV", "v", CTRL),
                ("KeyV", "V", BOTH),
                ("Insert", "Insert", SHIFT),
                ("KeyF", "F", BOTH),
                ("Digit0", "0", CTRL),
                ("Digit0", ")", BOTH),
                ("PageUp", "PageUp", SHIFT),
                ("PageUp", "PageUp", BOTH),
            ] {
                assert_eq!(route(&key(code, logical, mods)), Consumed, "{logical}");
            }
        }
    }

    #[test]
    fn program_edges_use_the_emulators_single_encoder() {
        let ctx = tab(Platform::Unix);
        let mods = ModifiersState::empty();
        let mut term = Term::new(Config::default());
        term.keyboard_owner(true);
        term.advance(b"\x1b=");
        let mut program = |key: Stroke| {
            assert_eq!(route_tab_key(&key, ctx, || false), TabKey::Program);
            term.pty_key(1, &key.raw())
        };
        assert_eq!(program(key("KeyV", "v", CTRL)), [0x16]);
        assert_eq!(program(key("KeyC", "c", CTRL)), [0x03]);
        assert_eq!(program(key("KeyZ", "я", CTRL)), [0x1a]);
        assert_eq!(program(key("F10", "F10", mods)), b"\x1b[21~");
        let mut alt = key("AltLeft", "Alt", ModifiersState::ALT);
        assert!(program(alt).is_empty());
        alt = key("AltLeft", "Alt", mods);
        alt.pressed = false;
        assert!(program(alt).is_empty());
        assert_eq!(program(key("KeyA", "a", mods)), b"a");
        let mut altgr = key("KeyQ", "@", CTRL | ModifiersState::ALT);
        altgr.altgr = true;
        assert_eq!(program(altgr), b"@");
        let mut digit = key("Numpad1", "1", mods);
        digit.numlock = Some(true);
        assert_eq!(program(digit), b"1");
        let mut end = key("Numpad1", "End", mods);
        end.numlock = Some(false);
        assert_eq!(program(end), b"\x1b[F");
        let mut repeat = key("KeyA", "a", mods);
        repeat.repeat = true;
        assert_eq!(program(repeat), b"a");
        let mut up = key("KeyA", "a", mods);
        up.pressed = false;
        assert!(program(up).is_empty());
    }
}

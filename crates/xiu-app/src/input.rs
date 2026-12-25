//! The keyboard, an input method, the wheel and the pointer, as the shell, the overlay's circle and
//! the window's controls (the triangle, the square and the X beside it) take them.

use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::keyboard::{Key as WinitKey, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, ResizeDirection};
use xiu_core::controls::{Cursor, Edge, Outcome, Pointer};
use xiu_core::shell::{Effect, Key, Shell};

#[path = "tab/route.rs"]
mod tab_keys;
pub use tab_keys::{KeyContext, Platform, TabKey, route_tab_key};

/// A Latin layout may move a shortcut's letter. Use the physical position
/// only when the host did not supply an ASCII character for this key.
fn shortcut_letter(logical: Option<&str>, physical_matches: bool, letter: &str) -> bool {
    match logical {
        Some(s) if s.is_ascii() => s.eq_ignore_ascii_case(letter),
        _ => physical_matches,
    }
}

/// How many rows one notch of the wheel scrolls.
pub const ROWS_PER_NOTCH: f64 = 3.0;

/// The shell's key for a key pressed: its logical key and the text it typed (winit's
/// `KeyEvent::logical_key` and `text`), with the modifiers held. Ctrl or Alt with a character
/// types nothing (they are shortcuts).
pub fn shell_key(logical: &WinitKey, text: Option<&str>, modifiers: ModifiersState) -> Option<Key> {
    let key = match logical {
        WinitKey::Named(NamedKey::Backspace) => Key::Backspace,
        WinitKey::Named(NamedKey::Delete) => Key::Delete,
        WinitKey::Named(NamedKey::ArrowLeft) => Key::Left,
        WinitKey::Named(NamedKey::ArrowRight) => Key::Right,
        WinitKey::Named(NamedKey::ArrowUp) => Key::Up,
        WinitKey::Named(NamedKey::ArrowDown) => Key::Down,
        WinitKey::Named(NamedKey::Home) => Key::Home,
        WinitKey::Named(NamedKey::End) => Key::End,
        WinitKey::Named(NamedKey::PageUp) => Key::PageUp,
        WinitKey::Named(NamedKey::PageDown) => Key::PageDown,
        WinitKey::Named(NamedKey::Enter) => Key::Enter,
        _ => {
            if modifiers.control_key() || modifiers.alt_key() {
                // AltGr reads as Ctrl+Alt on Windows and types a character: let that through
                if !(modifiers.control_key() && modifiers.alt_key()) {
                    return None;
                }
            }
            let typed = text.or(match logical {
                WinitKey::Character(c) => Some(c.as_str()),
                WinitKey::Named(NamedKey::Space) => Some(" "),
                _ => None,
            })?;
            if typed.is_empty() || typed.chars().all(char::is_control) {
                return None;
            }
            Key::Text(typed.to_string())
        }
    };
    Some(key)
}

/// Whether a key pressed pastes: Ctrl+V, or Shift+Insert (with no other modifier). The V is
/// also the key where V is on a US keyboard (its physical key): on a layout of another script
/// the logical key is that layout's letter.
pub fn is_paste(logical: &WinitKey, physical: PhysicalKey, modifiers: ModifiersState) -> bool {
    let only = |held: ModifiersState| modifiers == held;
    // a Latin layout's own V wherever it is (Dvorak's V is not on the V key); the V key only
    // when the layout gives no ASCII letter there (Cyrillic, Greek...)
    let v = shortcut_letter(
        match logical {
            WinitKey::Character(s) => Some(s),
            _ => None,
        },
        physical == PhysicalKey::Code(KeyCode::KeyV),
        "v",
    );
    (v && only(ModifiersState::CONTROL))
        || (matches!(logical, WinitKey::Named(NamedKey::Insert)) && only(ModifiersState::SHIFT))
}

/// What a pointer event (the mouse moving, leaving, its main button, a finger) does to the symbols,
/// the window's controls, its top strip and its border (`xiu_core::controls`), `now` milliseconds
/// into the window's clock (for a double click, and to tell a finger's tap from its long press,
/// [`xiu_core::controls::HOLD_MS`]); none for an event that is not the pointer's.
/// Positions are in physical pixels. Where the window is on the screen
/// is the pointer's too: two presses on the strip are compared on the screen
/// ([`Pointer::window_at`]).
pub fn pointer(p: &mut Pointer, event: &WindowEvent, now: f64) -> Option<Outcome> {
    let outcome = match event {
        WindowEvent::Moved(at) => p.window_at(f64::from(at.x), f64::from(at.y)),
        WindowEvent::CursorMoved { position, .. } => p.moved(position.x, position.y),
        WindowEvent::CursorLeft { .. } => p.left(),
        WindowEvent::MouseInput {
            state,
            button: MouseButton::Left,
            ..
        } => match state {
            ElementState::Pressed => p.pressed(now),
            ElementState::Released => p.released(),
        },
        WindowEvent::Touch(t) => {
            let (x, y) = (t.location.x, t.location.y);
            match t.phase {
                TouchPhase::Started => p.touch_started(t.id, x, y, now),
                TouchPhase::Ended => p.touch_ended(t.id, x, y, now),
                TouchPhase::Cancelled => p.touch_cancelled(t.id),
                TouchPhase::Moved => Outcome::default(),
            }
        }
        _ => return None,
    };
    Some(outcome)
}

/// Map only buttons the terminal protocol can distinguish. Releases are
/// matched to a reported press by the window, after chrome has routed them.
pub fn terminal_button(button: MouseButton) -> Option<xiu_term::input::MouseButton> {
    use xiu_term::input::MouseButton as Button;
    Some(match button {
        MouseButton::Left => Button::Left,
        MouseButton::Middle => Button::Middle,
        MouseButton::Right => Button::Right,
        _ => return None,
    })
}

/// winit's cursor for the pointer's look: the hand over a symbol that acts, the OS's sizing arrows
/// on the border, the arrow elsewhere (a symbol that cannot act too).
pub fn cursor_icon(cursor: Cursor) -> CursorIcon {
    match cursor {
        Cursor::Default => CursorIcon::Default,
        Cursor::Hand => CursorIcon::Pointer,
        Cursor::Resize(Edge::North | Edge::South) => CursorIcon::NsResize,
        Cursor::Resize(Edge::East | Edge::West) => CursorIcon::EwResize,
        Cursor::Resize(Edge::NorthWest | Edge::SouthEast) => CursorIcon::NwseResize,
        Cursor::Resize(Edge::NorthEast | Edge::SouthWest) => CursorIcon::NeswResize,
    }
}

/// winit's direction for an edge the window is resized from.
pub fn direction(edge: Edge) -> ResizeDirection {
    match edge {
        Edge::North => ResizeDirection::North,
        Edge::South => ResizeDirection::South,
        Edge::East => ResizeDirection::East,
        Edge::West => ResizeDirection::West,
        Edge::NorthEast => ResizeDirection::NorthEast,
        Edge::NorthWest => ResizeDirection::NorthWest,
        Edge::SouthEast => ResizeDirection::SouthEast,
        Edge::SouthWest => ResizeDirection::SouthWest,
    }
}

/// The caret in a preedit, in bytes. winit gives the caret as an empty range and a clause being
/// converted as a whole one: candidates replace the clause, so they belong at its start. Without
/// a range the input method hides its caret, and the text's end stands in for it.
pub fn preedit_caret(text: &str, range: Option<(usize, usize)>) -> usize {
    let at = range.map_or(text.len(), |(start, _)| start.min(text.len()));
    (0..=at)
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0)
}

/// What an input method's event does to the shell: text composed is shown underlined until it
/// is committed, and then typed.
pub fn ime(shell: &mut Shell, event: &Ime) -> Effect {
    match event {
        Ime::Preedit(text, range) => shell.set_preedit_at(text, preedit_caret(text, *range)),
        Ime::Commit(text) => {
            let shown = shell.set_preedit("");
            match shell.key(Key::Text(text.clone())) {
                Effect::None => shown,
                other => other,
            }
        }
        Ime::Enabled => Effect::None,
        Ime::Disabled => shell.set_preedit(""),
    }
}

/// Collects the wheel's movement into whole rows (a touchpad gives pixels a little at a time):
/// the rows to scroll back (positive) or forward (negative) now, the rest kept for the next.
#[derive(Debug, Default)]
pub struct Wheel {
    rest: f64,
}

impl Wheel {
    /// Ctrl+wheel uses fractional physical lines directly. Leave any partial
    /// scrolling notch in the program's accumulator for its next event.
    pub fn scene_lines(delta: MouseScrollDelta, height: u32) -> f64 {
        match delta {
            MouseScrollDelta::LineDelta(_, y) => f64::from(y),
            MouseScrollDelta::PixelDelta(p) => p.y / f64::from(height.max(1)),
        }
    }

    pub fn columns(&mut self, delta: MouseScrollDelta, width: u32) -> isize {
        let vertical = match delta {
            MouseScrollDelta::LineDelta(x, _) => MouseScrollDelta::LineDelta(0., x),
            MouseScrollDelta::PixelDelta(p) => {
                MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(0., p.x))
            }
        };
        self.rows(vertical, width)
    }

    pub fn rows(&mut self, delta: MouseScrollDelta, row_height: u32) -> isize {
        let rows = match delta {
            MouseScrollDelta::LineDelta(_, y) => f64::from(y) * ROWS_PER_NOTCH,
            MouseScrollDelta::PixelDelta(p) => p.y / f64::from(row_height.max(1)),
        };
        let total = self.rest + rows;
        let whole = total.trunc();
        self.rest = total - whole;
        whole as isize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_v_and_shift_insert_paste_and_nothing_else_does() {
        let v = WinitKey::Character("v".into());
        let big_v = WinitKey::Character("V".into());
        let insert = WinitKey::Named(NamedKey::Insert);
        let key_v = PhysicalKey::Code(KeyCode::KeyV);
        let ins = PhysicalKey::Code(KeyCode::Insert);
        let ctrl = ModifiersState::CONTROL;
        assert!(is_paste(&v, key_v, ctrl));
        assert!(is_paste(&big_v, key_v, ctrl));
        assert!(is_paste(&insert, ins, ModifiersState::SHIFT));
        assert!(!is_paste(&v, key_v, ModifiersState::empty()));
        assert!(!is_paste(&v, key_v, ctrl | ModifiersState::ALT));
        assert!(!is_paste(&v, key_v, ctrl | ModifiersState::SHIFT));
        assert!(!is_paste(&insert, ins, ModifiersState::empty()));
        assert!(!is_paste(&insert, ins, ctrl));
        let c = WinitKey::Character("c".into());
        assert!(!is_paste(&c, PhysicalKey::Code(KeyCode::KeyC), ctrl));
    }

    #[test]
    fn ctrl_and_the_v_key_paste_on_a_layout_of_another_script() {
        // Russian: the V key's letter is м
        let em = WinitKey::Character("м".into());
        let key_v = PhysicalKey::Code(KeyCode::KeyV);
        assert!(is_paste(&em, key_v, ModifiersState::CONTROL));
        assert!(!is_paste(&em, key_v, ModifiersState::empty()));
        let key_m = PhysicalKey::Code(KeyCode::KeyM);
        assert!(!is_paste(&em, key_m, ModifiersState::CONTROL));
    }

    #[test]
    fn on_a_latin_layout_that_moves_v_its_own_v_pastes_and_the_v_key_does_not() {
        // Dvorak: the V key gives k, and v is where the US keyboard has the period
        let k = WinitKey::Character("k".into());
        let v = WinitKey::Character("v".into());
        let ctrl = ModifiersState::CONTROL;
        assert!(!is_paste(&k, PhysicalKey::Code(KeyCode::KeyV), ctrl));
        assert!(is_paste(&v, PhysicalKey::Code(KeyCode::Period), ctrl));
    }
    use winit::dpi::PhysicalPosition;
    use winit::event::{DeviceId, Force, Touch};
    use xiu_core::controls::{Action, DoubleClick, Layout};
    use xiu_core::overlay;
    use xiu_core::shell::ShellInfo;

    #[test]
    fn the_overlay_s_shortcut_types_nothing_at_the_prompt() {
        let both = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert_eq!(
            shell_key(&WinitKey::Character("~".into()), Some("~"), both),
            None
        );
    }

    fn device() -> DeviceId {
        // a placeholder id for events made in a test
        DeviceId::dummy()
    }

    fn moved(x: f64, y: f64) -> WindowEvent {
        WindowEvent::CursorMoved {
            device_id: device(),
            position: PhysicalPosition::new(x, y),
        }
    }

    fn button(state: ElementState, button: MouseButton) -> WindowEvent {
        WindowEvent::MouseInput {
            device_id: device(),
            state,
            button,
        }
    }

    fn touch(phase: TouchPhase, id: u64, x: f64, y: f64) -> WindowEvent {
        WindowEvent::Touch(Touch {
            device_id: device(),
            phase,
            location: PhysicalPosition::new(x, y),
            force: None::<Force>,
            id,
        })
    }

    fn native(scale: f64) -> Pointer {
        let layout = Layout {
            size: (
                (1280.0 * scale).round() as u32,
                (720.0 * scale).round() as u32,
            ),
            scale,
            ..Layout::default()
        };
        Pointer::new(layout, DoubleClick::default())
    }

    #[test]
    fn a_left_click_on_the_circle_toggles_the_overlay_and_a_click_elsewhere_does_not() {
        for scale in [1.0, 1.5, 2.0] {
            let c = overlay::circle(scale);
            let mut s = shell();
            let mut t = native(scale);
            let click = |s: &mut Shell, t: &mut Pointer, x: f64, y: f64, b: MouseButton| {
                pointer(t, &moved(x, y), 0.0);
                pointer(t, &button(ElementState::Pressed, b), 0.0);
                // a button other than the main one is not the circle's at all
                let up = pointer(t, &button(ElementState::Released, b), 0.0);
                assert_eq!(up.is_some(), b == MouseButton::Left);
                if up.is_some_and(|o| o.action == Some(Action::ToggleOverlay)) {
                    s.toggle_overlay();
                }
            };
            click(&mut s, &mut t, c.x, c.y, MouseButton::Left);
            assert!(!s.overlay(), "{scale}");
            // the right button, and the left one on the text, do nothing to it
            click(&mut s, &mut t, c.x, c.y, MouseButton::Right);
            click(
                &mut s,
                &mut t,
                300.0 * scale,
                200.0 * scale,
                MouseButton::Left,
            );
            assert!(!s.overlay(), "{scale}");
            click(&mut s, &mut t, c.x + c.r * 0.5, c.y, MouseButton::Left);
            assert!(s.overlay(), "{scale}");
        }
    }

    #[test]
    fn a_click_or_a_tap_on_the_triangle_the_square_and_the_x_minimises_maximises_and_closes() {
        // minimise, maximise or restore, close; through winit's own events
        use xiu_core::controls::{Symbol, symbol};
        for scale in [1.0, 1.5, 2.0] {
            let press = button(ElementState::Pressed, MouseButton::Left);
            let release = button(ElementState::Released, MouseButton::Left);
            let want = [
                (Symbol::Triangle, Action::Minimise, (34.0, 14.0)),
                (Symbol::Square, Action::MaximiseRestore, (54.0, 14.0)),
                (Symbol::Cross, Action::Close, (74.0, 14.0)),
            ];
            for (sym, action, (x, y)) in want {
                let mut t = native(scale);
                let start = t.chrome(false);
                let c = symbol(sym, scale);
                assert_eq!((c.x, c.y), (x * scale, y * scale), "{scale} {sym:?}");
                pointer(&mut t, &moved(c.x, c.y), 0.0);
                assert_eq!(t.cursor(), Cursor::Hand, "{scale} {sym:?}");
                pointer(&mut t, &press, 0.0);
                let up = pointer(&mut t, &release, 10.0).unwrap();
                assert_eq!(up.action, Some(action), "{scale} {sym:?}");
                assert!(!up.redraw, "{scale} {sym:?}: its colour stays");
                // the right button does nothing to it
                pointer(
                    &mut t,
                    &button(ElementState::Pressed, MouseButton::Right),
                    20.0,
                );
                assert_eq!(
                    pointer(
                        &mut t,
                        &button(ElementState::Released, MouseButton::Right),
                        30.0
                    ),
                    None
                );
                // a tap
                pointer(&mut t, &touch(TouchPhase::Started, 3, c.x, c.y), 40.0);
                let up = pointer(&mut t, &touch(TouchPhase::Ended, 3, c.x, c.y), 50.0).unwrap();
                assert_eq!(up.action, Some(action), "{scale} {sym:?}");
                // drawn the same but for the mouse over it, brighter
                let now = t.chrome(false);
                assert_eq!(now.hover, Some(sym), "{scale} {sym:?}");
                let unlit = xiu_core::controls::Chrome { hover: None, ..now };
                assert_eq!(unlit, start, "{scale} {sym:?}: drawn the same");
            }
        }
    }

    #[test]
    fn a_tap_on_the_circle_toggles_it_and_the_cursor_is_reported_once() {
        let mut t = native(2.0);
        let c = overlay::circle(2.0);
        assert!(pointer(&mut t, &touch(TouchPhase::Started, 4, c.x, c.y), 0.0).is_some());
        assert!(t.held());
        pointer(&mut t, &touch(TouchPhase::Moved, 4, c.x + 2.0, c.y), 0.0);
        assert_eq!(
            pointer(&mut t, &touch(TouchPhase::Ended, 4, c.x + 2.0, c.y), 0.0)
                .unwrap()
                .action,
            Some(Action::ToggleOverlay)
        );
        assert_eq!(
            pointer(&mut t, &moved(c.x, c.y), 0.0).unwrap().cursor,
            Some(Cursor::Hand)
        );
        assert_eq!(
            pointer(&mut t, &moved(c.x, c.y + 1.0), 0.0).unwrap().cursor,
            None
        );
        let left = WindowEvent::CursorLeft {
            device_id: device(),
        };
        assert_eq!(
            pointer(&mut t, &left, 0.0).unwrap().cursor,
            Some(Cursor::Default)
        );
        assert_eq!(pointer(&mut t, &WindowEvent::Focused(true), 0.0), None);
    }

    #[test]
    fn the_x_closes_and_a_double_click_on_the_strip_maximises() {
        let mut t = native(1.0);
        let at = |x: f64, y: f64| moved(x, y);
        let press = button(ElementState::Pressed, MouseButton::Left);
        let release = button(ElementState::Released, MouseButton::Left);
        // the X's centre, as the controls place it (74,14 at scale 1)
        let x = xiu_core::controls::symbol(xiu_core::controls::Symbol::Cross, 1.0);
        assert_eq!((x.x, x.y), (74.0, 14.0));
        pointer(&mut t, &at(x.x, x.y), 0.0);
        pointer(&mut t, &press, 0.0);
        assert_eq!(
            pointer(&mut t, &release, 10.0).unwrap().action,
            Some(Action::Close)
        );
        // where Windows 11's close button was, the strip
        pointer(&mut t, &at(1257.0, 16.0), 20.0);
        assert_eq!(
            pointer(&mut t, &press, 30.0).unwrap().action,
            Some(Action::Drag)
        );
        pointer(&mut t, &release, 40.0);
        // the strip: the window's clock decides the double click
        pointer(&mut t, &at(600.0, 10.0), 50.0);
        assert_eq!(
            pointer(&mut t, &press, 1000.0).unwrap().action,
            Some(Action::Drag)
        );
        pointer(&mut t, &release, 1050.0);
        assert_eq!(
            pointer(&mut t, &press, 1300.0).unwrap().action,
            Some(Action::MaximiseRestore)
        );
    }

    #[test]
    fn a_press_a_drag_and_a_press_again_where_it_let_go_drags_again() {
        let mut t = native(1.25);
        let press = button(ElementState::Pressed, MouseButton::Left);
        let release = button(ElementState::Released, MouseButton::Left);
        let moved_to = |x: i32, y: i32| WindowEvent::Moved(PhysicalPosition::new(x, y));
        pointer(&mut t, &moved_to(140, 80), 0.0);
        pointer(&mut t, &moved(750.0, 12.0), 0.0);
        assert_eq!(
            pointer(&mut t, &press, 0.0).unwrap().action,
            Some(Action::Drag)
        );
        // the OS drags the window 200 px under the pointer: winit says where it went, and the
        // pointer stays where it was in the window
        for x in [190, 240, 340] {
            assert_eq!(
                pointer(&mut t, &moved_to(x, 80), 100.0),
                Some(Outcome::default())
            );
        }
        pointer(&mut t, &release, 250.0);
        // pressed again 150 ms later, the mouse not moved: another drag, as on Windows' own title
        // bar (its places on the screen are 200 px apart)
        assert_eq!(
            pointer(&mut t, &press, 400.0).unwrap().action,
            Some(Action::Drag)
        );
        // a double click with the window still is one
        pointer(&mut t, &release, 450.0);
        assert_eq!(
            pointer(&mut t, &press, 600.0).unwrap().action,
            Some(Action::MaximiseRestore)
        );
    }

    #[test]
    fn a_double_click_whose_first_press_moved_the_window_a_pixel_maximises() {
        for scale in [1.0, 1.25, 2.0] {
            let mut t = native(scale);
            let press = button(ElementState::Pressed, MouseButton::Left);
            let release = button(ElementState::Released, MouseButton::Left);
            let moved_to = |x: i32, y: i32| WindowEvent::Moved(PhysicalPosition::new(x, y));
            pointer(&mut t, &moved_to(-1500, 300), 0.0);
            pointer(&mut t, &moved(750.0 * scale, 12.0 * scale), 0.0);
            assert_eq!(
                pointer(&mut t, &press, 0.0).unwrap().action,
                Some(Action::Drag)
            );
            // the OS's move loop began at the press: the pointer wobbled a pixel, the window
            // followed it, and the pointer is where it was in the window
            pointer(&mut t, &moved_to(-1499, 300), 40.0);
            pointer(&mut t, &release, 80.0);
            assert_eq!(
                pointer(&mut t, &press, 250.0).unwrap().action,
                Some(Action::MaximiseRestore),
                "{scale}"
            );
        }
    }

    #[test]
    fn each_cursor_and_edge_is_winit_s_own() {
        assert_eq!(cursor_icon(Cursor::Default), CursorIcon::Default);
        assert_eq!(cursor_icon(Cursor::Hand), CursorIcon::Pointer);
        for (edge, icon, dir) in [
            (Edge::North, CursorIcon::NsResize, ResizeDirection::North),
            (Edge::South, CursorIcon::NsResize, ResizeDirection::South),
            (Edge::East, CursorIcon::EwResize, ResizeDirection::East),
            (Edge::West, CursorIcon::EwResize, ResizeDirection::West),
            (
                Edge::NorthWest,
                CursorIcon::NwseResize,
                ResizeDirection::NorthWest,
            ),
            (
                Edge::SouthEast,
                CursorIcon::NwseResize,
                ResizeDirection::SouthEast,
            ),
            (
                Edge::NorthEast,
                CursorIcon::NeswResize,
                ResizeDirection::NorthEast,
            ),
            (
                Edge::SouthWest,
                CursorIcon::NeswResize,
                ResizeDirection::SouthWest,
            ),
        ] {
            assert_eq!(cursor_icon(Cursor::Resize(edge)), icon, "{edge:?}");
            assert_eq!(direction(edge), dir, "{edge:?}");
        }
    }

    /// A shell with its text shown, as after a click on the circle (it starts hidden).
    fn shell() -> Shell {
        let mut s = Shell::new(ShellInfo {
            version: "0.22.0".into(),
            renderer: "Vulkan".into(),
            adapter: String::new(),
            account: "me".into(),
        });
        s.set_overlay(true);
        s
    }

    fn none() -> ModifiersState {
        ModifiersState::empty()
    }

    #[test]
    fn editing_keys_map_to_the_shell_s_keys() {
        let named = |k| shell_key(&WinitKey::Named(k), None, none());
        assert_eq!(named(NamedKey::Backspace), Some(Key::Backspace));
        assert_eq!(named(NamedKey::Delete), Some(Key::Delete));
        assert_eq!(named(NamedKey::ArrowLeft), Some(Key::Left));
        assert_eq!(named(NamedKey::ArrowRight), Some(Key::Right));
        assert_eq!(named(NamedKey::ArrowUp), Some(Key::Up));
        assert_eq!(named(NamedKey::ArrowDown), Some(Key::Down));
        assert_eq!(named(NamedKey::Home), Some(Key::Home));
        assert_eq!(named(NamedKey::End), Some(Key::End));
        assert_eq!(named(NamedKey::PageUp), Some(Key::PageUp));
        assert_eq!(named(NamedKey::PageDown), Some(Key::PageDown));
        assert_eq!(named(NamedKey::Enter), Some(Key::Enter));
        assert_eq!(named(NamedKey::Shift), None);
        assert_eq!(named(NamedKey::Tab), None);
    }

    #[test]
    fn a_character_types_its_text_cjk_included() {
        let c = WinitKey::Character("修".into());
        assert_eq!(
            shell_key(&c, Some("修"), none()),
            Some(Key::Text("修".into()))
        );
        // the text winit gives wins over the key's name (a dead key's result, a shifted one)
        let a = WinitKey::Character("a".into());
        assert_eq!(
            shell_key(&a, Some("A"), ModifiersState::SHIFT),
            Some(Key::Text("A".into()))
        );
        assert_eq!(
            shell_key(&WinitKey::Named(NamedKey::Space), None, none()),
            Some(Key::Text(" ".into()))
        );
    }

    #[test]
    fn ctrl_or_alt_with_a_letter_types_nothing_but_altgr_does() {
        let c = WinitKey::Character("c".into());
        assert_eq!(shell_key(&c, Some("\u{3}"), ModifiersState::CONTROL), None);
        assert_eq!(shell_key(&c, Some("c"), ModifiersState::ALT), None);
        let euro = WinitKey::Character("€".into());
        let altgr = ModifiersState::CONTROL | ModifiersState::ALT;
        assert_eq!(
            shell_key(&euro, Some("€"), altgr),
            Some(Key::Text("€".into()))
        );
        // a control character alone is never typed
        assert_eq!(
            shell_key(
                &WinitKey::Character("\u{1b}".into()),
                Some("\u{1b}"),
                none()
            ),
            None
        );
    }

    #[test]
    fn an_input_method_composes_then_types() {
        let mut s = shell();
        let pre = Ime::Preedit("xiu".into(), Some((3, 3)));
        assert_eq!(ime(&mut s, &pre), Effect::Redraw);
        assert_eq!(s.view().underlines.len(), 3);
        assert_eq!(ime(&mut s, &Ime::Commit("修".into())), Effect::Redraw);
        assert_eq!(s.input().0, "修");
        assert!(s.view().underlines.is_empty());
        // a composition given up leaves nothing typed
        ime(&mut s, &Ime::Preedit("x".into(), None));
        assert_eq!(ime(&mut s, &Ime::Disabled), Effect::Redraw);
        assert_eq!(s.input().0, "修");
    }

    #[test]
    fn the_wheel_scrolls_whole_rows_and_keeps_the_rest() {
        let mut w = Wheel::default();
        assert_eq!(w.rows(MouseScrollDelta::LineDelta(0.0, 1.0), 20), 3);
        assert_eq!(w.rows(MouseScrollDelta::LineDelta(0.0, -2.0), 20), -6);
        let px = |y| MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, y));
        assert_eq!(w.rows(px(15.0), 20), 0);
        assert_eq!(w.rows(px(15.0), 20), 1);
        assert_eq!(w.rows(px(10.0), 20), 1);
    }

    /// A touch the system cancels (a gesture, a palm) on the X, or on any symbol, does nothing, and
    /// a later lift of that finger does nothing either.
    #[test]
    fn a_cancelled_touch_on_a_symbol_does_nothing_and_its_later_lift_neither() {
        use xiu_core::controls::{Symbol, symbol};
        for scale in [1.0, 2.0] {
            for sym in Symbol::ALL {
                let mut t = native(scale);
                let c = symbol(sym, scale);
                pointer(&mut t, &touch(TouchPhase::Started, 5, c.x, c.y), 0.0);
                assert!(t.held(), "{scale} {sym:?}");
                let cancelled = pointer(&mut t, &touch(TouchPhase::Cancelled, 5, c.x, c.y), 50.0);
                assert_eq!(cancelled.unwrap().action, None, "{scale} {sym:?}");
                assert!(!t.held(), "{scale} {sym:?}");
                let lifted = pointer(&mut t, &touch(TouchPhase::Ended, 5, c.x, c.y), 80.0);
                assert_eq!(lifted.unwrap().action, None, "{scale} {sym:?}");
            }
        }
    }

    /// Through winit's own `Touch` events: a finger held on the triangle, the square or the X for
    /// 500 ms or longer (a long press, a right click) does nothing; at 499 ms it is a tap. The
    /// circle is not timed.
    #[test]
    fn through_winit_s_touch_events_a_long_press_on_a_window_control_does_nothing() {
        use xiu_core::controls::{Symbol, symbol};
        let tap = |sym: Symbol, held: f64| {
            let layout = Layout {
                size: (1280, 720),
                ..Layout::default()
            };
            let mut t = Pointer::new(layout, DoubleClick::default());
            let c = symbol(sym, 1.0);
            pointer(&mut t, &touch(TouchPhase::Started, 8, c.x, c.y), 1000.0);
            pointer(&mut t, &touch(TouchPhase::Moved, 8, c.x + 1.0, c.y), 1100.0);
            let up = touch(TouchPhase::Ended, 8, c.x + 1.0, c.y);
            pointer(&mut t, &up, 1000.0 + held).unwrap().action
        };
        let acts = |sym: Symbol| match sym {
            Symbol::Circle => Some(Action::ToggleOverlay),
            Symbol::Triangle => Some(Action::Minimise),
            Symbol::Square => Some(Action::MaximiseRestore),
            Symbol::Cross => Some(Action::Close),
            Symbol::Menu => None,
        };
        for sym in Symbol::ALL {
            assert_eq!(tap(sym, 499.0), acts(sym), "{sym:?}: 499 ms");
            let long = if sym == Symbol::Circle {
                acts(sym)
            } else {
                None
            };
            assert_eq!(tap(sym, 500.0), long, "{sym:?}: 500 ms");
            assert_eq!(tap(sym, 3000.0), long, "{sym:?}: 3 s");
        }
    }
}

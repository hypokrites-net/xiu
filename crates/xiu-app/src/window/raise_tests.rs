//! What stood open while another program had the focus, and the click that comes back to it.
use super::*;
use std::sync::mpsc::Receiver;
use winit::event::{Touch, TouchPhase};

/// All that can stand open over the text, by name.
const OPEN: [&str; 14] = [
    "menu",
    "submenu",
    "menu of the text",
    "settings",
    "typed line",
    "chart",
    "Menu page",
    "search",
    "address",
    "paste",
    "close tab",
    "close window",
    "local page",
    "permission",
];

/// The other end of the terminal, which goes on running.
struct Program {
    writes: Receiver<Vec<u8>>,
    _runs: Box<dyn std::any::Any>,
}

impl std::ops::Deref for Program {
    type Target = Receiver<Vec<u8>>;

    fn deref(&self) -> &Self::Target {
        &self.writes
    }
}

fn opened(what: &str) -> (Ui, Program) {
    let h = Harness::new(Kind::Linux);
    *h.running.lock().unwrap() = None;
    let mut x = ui(h.tab);
    x.pointer.set_size(VIEWPORT);
    match what {
        "menu" => x.open_menu(),
        "submenu" => {
            x.open_menu();
            menu::activate(x.surfaces.widget_mut().unwrap(), 1);
        }
        "menu of the text" => x.terminal_menu(0, (300., 200.), None),
        "settings" | "typed line" | "chart" => {
            x.open_menu();
            open_settings(&mut x);
            match what {
                "chart" => open_chart(&mut x),
                "settings" => (0..3).for_each(|_| key(&mut x, "ArrowDown")),
                _ => {
                    for _ in 0..30 {
                        let settings = float(&mut x).0;
                        if settings.items[settings.focus].id == "profile.program" {
                            break;
                        }
                        key(&mut x, "ArrowDown");
                    }
                    key(&mut x, "Enter");
                    assert!(x.keyboard.page.editing());
                    x.keyboard.page.insert(x.shell.as_ref().unwrap(), "zeta");
                }
            }
        }
        "Menu page" => {
            x.keyboard.menu();
            key(&mut x, "ArrowDown");
        }
        "search" => {
            x.open_find();
            x.ime_event(Ime::Commit("needle".into()));
        }
        "address" => {
            x.ask_address();
            x.address_ime(&Ime::Commit("shell://other".into()));
        }
        "paste" => x.paste_in_tab(0, "one\ntwo"),
        "local page" => x.ask_html("notes.html".into(), None),
        "close tab" | "close window" => {
            let target = if what == "close tab" {
                CloseTarget::Tab
            } else {
                CloseTarget::Window
            };
            x.surfaces.tabs.as_mut().unwrap().request_close(0, target);
        }
        _ => {
            let ask = b"\x1b]20463;xiu-keyboard;1;scan\x07".to_vec();
            h.output.send(ask).unwrap();
            crate::window::tests::recv(&h.wakes);
            x.tab_wake(1);
        }
    }
    x.sync_surfaces();
    frame(&mut x);
    let program = Program {
        writes: h.writes,
        _runs: Box::new((h.output, h.exit, h.wakes)),
    };
    (x, program)
}

/// A frame of the window, as far as the pointer needs it.
fn frame(x: &mut Ui) -> Option<Layout> {
    if x.surfaces.widget().is_some() {
        Some(present(x))
    } else if x.keyboard.page.floats() {
        Some(float(x).1)
    } else {
        None
    }
}

/// All that a pop-up shows and holds.
fn state(x: &mut Ui) -> String {
    let told = |menu: &Menu| {
        let all = std::iter::successors(Some(menu), |m| m.parent());
        all.map(|m| {
            let rows: Vec<_> = m.items.iter().map(|i| i.row_label()).collect();
            format!("{} {:?} {rows:?}", m.focus, m.title_lines)
        })
        .collect::<Vec<_>>()
    };
    let widget = x.surfaces.widget().map(told);
    let page = x.keyboard.page.active();
    let floating = x.keyboard.page.floats().then(|| float(x));
    // Its place counts as well.
    let floating = floating.map(|(menu, layout)| (told(&menu), layout.panel));
    let text = x.keyboard.page.covers().then(|| {
        let view = x.keyboard.view(x.shell.as_ref().unwrap(), 0);
        view.rows.into_iter().map(|r| r.text).collect::<Vec<_>>()
    });
    let address = x.surfaces.address.as_ref().map(|a| a.prompt(80));
    let find = x.surfaces.find.as_ref().map(|f| f.bar());
    format!("{page} {widget:?} {floating:?} {text:?} {address:?} {find:?}")
}

fn came(x: &mut Ui, now: f64) {
    x.focus_gained(now);
    x.sync_surfaces();
    frame(x);
}

fn went(x: &mut Ui) {
    x.focus_lost();
    x.sync_surfaces();
    frame(x);
}

/// An event at `now`, with what the window does on the answer of a menu. What a button of the window says.
fn event(x: &mut Ui, event: &WindowEvent, now: f64) -> Option<xiu_core::controls::Action> {
    let grid = Grid {
        margins: Margins::even(0),
        cell: cell(1.),
        rows: 26,
        cols: 80,
    };
    let shown = (Camera::new(VIEWPORT, Pose::FLAT).unwrap(), grid);
    let action = match x.pointer_event(event, now, Some(shown)) {
        Pointed::Widget(outcome) => {
            x.answer_widget(now as u64, outcome);
            None
        }
        Pointed::Window(outcome) => outcome.action,
        _ => None,
    };
    x.sync_surfaces();
    action
}

const PRESS: ElementState = ElementState::Pressed;
const RELEASE: ElementState = ElementState::Released;

fn finger(phase: TouchPhase, (x, y): (f64, f64)) -> WindowEvent {
    WindowEvent::Touch(Touch {
        device_id: DeviceId::dummy(),
        phase,
        location: PhysicalPosition::new(x, y),
        force: None,
        id: 4,
    })
}

/// Where the first click back may land: beside all pop-ups, on a row and on the cross.
fn places(x: &mut Ui) -> Vec<(f64, f64)> {
    let Some(layout) = frame(x) else {
        return vec![(300., 300.), (60., 60.)];
    };
    let mut places = vec![beside(x, &layout, VIEWPORT)];
    places.extend(layout.rows.iter().map(|r| at(*r)));
    places.extend(layout.close.map(at));
    places.extend(layout.parent.as_deref().map(|p| at(p.rows[0])));
    places
}

#[test]
fn every_pop_up_is_as_it_was_when_the_focus_comes_back() {
    for what in OPEN {
        let (mut x, writes) = opened(what);
        let before = state(&mut x);
        for _ in 0..2 {
            went(&mut x);
            assert_eq!(state(&mut x), before, "{what}, behind another program");
            came(&mut x, 10_000.);
            assert_eq!(state(&mut x), before, "{what}, back");
        }
        if what == "permission" {
            // The request behind the question waits as well, and its answer still counts.
            x.tab_wake(1);
            assert_eq!(state(&mut x), before);
            x.answer_widget(1, MenuOutcome::Activate(menu::Action::AllowKeyboard));
            assert!(x.surfaces.widget().is_none() && x.key_state(1).1);
            continue;
        }
        assert!(writes.try_recv().is_err(), "{what}");
        if x.keyboard.page.in_preferences() {
            // The way back is kept as well.
            key(&mut x, "Escape");
            if what == "typed line" {
                key(&mut x, "Escape");
            }
            assert!(back_on_the_menu(&x), "{what}");
        }
    }
}

#[test]
fn the_click_that_brings_the_window_back_changes_nothing_in_a_pop_up() {
    for what in OPEN.into_iter().filter(|w| *w != "search") {
        // The systems tell the focus before the press, after it, or after the whole click.
        for focus in 0..3 {
            let (mut x, writes) = opened(what);
            let before = state(&mut x);
            let mut now = 0.;
            for at in places(&mut x) {
                now += 10_000.;
                went(&mut x);
                event(&mut x, &moved(at), now);
                if focus == 0 {
                    came(&mut x, now);
                }
                event(&mut x, &button(PRESS), now + 20.);
                if focus == 1 {
                    came(&mut x, now + 25.);
                }
                // A hand does not hold still.
                event(&mut x, &moved((at.0 + 1., at.1)), now + 60.);
                event(&mut x, &button(RELEASE), now + 90.);
                if focus == 2 {
                    came(&mut x, now + 95.);
                }
                assert_eq!(state(&mut x), before, "{what} {focus} at {at:?}");
            }
            assert!(writes.try_recv().is_err(), "{what}");
            // The next click is an ordinary one, however soon it comes.
            if matches!(
                what,
                "menu" | "submenu" | "menu of the text" | "settings" | "chart" | "address"
            ) {
                let at = places(&mut x)[0];
                event(&mut x, &moved(at), now + 150.);
                event(&mut x, &button(PRESS), now + 160.);
                event(&mut x, &button(RELEASE), now + 170.);
                assert!(!x.popup_open(), "{what} {focus}: a click beside it");
            }
        }
    }
}

#[test]
fn a_finger_and_the_other_buttons_bring_the_window_back_as_the_left_one_does() {
    let (mut x, _writes) = opened("settings");
    let before = state(&mut x);
    let at = places(&mut x)[0];
    for button in [MouseButton::Right, MouseButton::Middle] {
        went(&mut x);
        event(&mut x, &moved(at), 1_000.);
        came(&mut x, 1_000.);
        for state in [PRESS, RELEASE] {
            let click = WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                state,
                button,
            };
            event(&mut x, &click, 1_010.);
        }
        assert_eq!(state(&mut x), before);
    }
    went(&mut x);
    came(&mut x, 5_000.);
    for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended] {
        event(&mut x, &finger(phase, at), 5_010.);
    }
    assert_eq!(state(&mut x), before);
    for phase in [TouchPhase::Started, TouchPhase::Ended] {
        event(&mut x, &finger(phase, at), 5_020.);
    }
    assert!(!x.popup_open());
}

#[test]
fn a_click_long_after_the_keys_brought_the_window_back_is_an_ordinary_one() {
    let (mut x, _writes) = opened("settings");
    let at = places(&mut x)[0];
    went(&mut x);
    came(&mut x, 1_000.);
    event(&mut x, &moved(at), 2_000.);
    event(&mut x, &button(PRESS), 2_000.);
    event(&mut x, &button(RELEASE), 2_010.);
    assert!(!x.popup_open());
}

#[test]
fn the_buttons_of_the_window_take_the_first_click_too() {
    use xiu_core::controls::{Action, Symbol};
    let (mut x, _writes) = opened("settings");
    let before = state(&mut x);
    went(&mut x);
    let square = x.pointer.layout().symbol(Symbol::Square);
    let on_it = (square.x, square.y);
    let click = |x: &mut Ui, ends: (f64, f64), now: f64| {
        event(x, &moved(on_it), now);
        event(x, &button(PRESS), now);
        event(x, &moved(ends), now);
        event(x, &button(RELEASE), now)
    };
    let far = (300., 300.);
    assert_eq!(click(&mut x, far, 1_000.), None, "let go beside it");
    assert_eq!(click(&mut x, on_it, 2_000.), Some(Action::MaximiseRestore));
    assert_eq!(state(&mut x), before);
}

#[test]
fn an_arrow_has_the_hand_also_when_the_mouse_comes_from_the_strip_or_the_border() {
    use winit::window::CursorIcon;
    let (mut x, _writes) = opened("settings");
    let layout = frame(&mut x).unwrap();
    let on = layout.arrows.iter().flatten().flatten().find(|a| a.on);
    let on = at(on.expect("an arrow that leads on").glyph);
    for from in [(400., 8.), (1., 200.)] {
        event(&mut x, &moved(from), 0.);
        assert_ne!(x.pointer_icon(None), CursorIcon::Pointer);
        event(&mut x, &moved(on), 10.);
        assert_eq!(x.pointer_icon(None), CursorIcon::Pointer, "from {from:?}");
    }
}

#[test]
fn a_file_dropped_on_what_was_left_open_says_what_to_do() {
    for what in ["menu", "settings", "address", "paste"] {
        let (mut x, writes) = opened(what);
        let before = state(&mut x);
        went(&mut x);
        assert!(x.file_event(&WindowEvent::DroppedFile("notes.txt".into())));
        assert!(!x.flush_file_drop(1));
        assert_eq!(state(&mut x), before, "{what}");
        let told = x.surfaces.message.as_deref().unwrap_or_default();
        assert!(told.contains("drop the file again"), "{what}: {told:?}");
        assert!(writes.try_recv().is_err(), "{what}");
    }
}

#[test]
fn a_release_that_never_came_leaves_the_pointer_and_the_next_click_as_ever() {
    let (mut x, _writes) = opened("menu");
    let rows = frame(&mut x).unwrap().rows;
    // The system moves the window itself after a press on the strip, and keeps the release.
    event(&mut x, &moved((400., 8.)), 1_000.);
    event(&mut x, &button(PRESS), 1_000.);
    went(&mut x);
    came(&mut x, 2_000.);
    event(&mut x, &moved(at(rows[2])), 3_000.);
    assert_eq!(x.surfaces.widget().unwrap().focus, 2);
    event(&mut x, &moved(at(rows[1])), 3_000.);
    event(&mut x, &button(PRESS), 3_000.);
    event(&mut x, &button(RELEASE), 3_010.);
    assert_eq!(depth(&x), Some(1));
}

#[test]
fn neither_the_wheel_nor_the_pointer_moves_a_pop_up_behind_another_program() {
    let wheel = WindowEvent::MouseWheel {
        device_id: DeviceId::dummy(),
        delta: winit::event::MouseScrollDelta::LineDelta(0., -1.),
        phase: TouchPhase::Moved,
    };
    let grid = Grid {
        margins: Margins::even(0),
        cell: cell(1.),
        rows: 26,
        cols: 80,
    };
    for what in ["menu", "settings"] {
        let (mut x, _writes) = opened(what);
        let before = state(&mut x);
        went(&mut x);
        let row = at(frame(&mut x).unwrap().rows[1]);
        event(&mut x, &moved(row), 500.);
        assert!(x.popup_wheel(&wheel, Some(grid)));
        assert_eq!(state(&mut x), before, "{what}");
        came(&mut x, 1_000.);
        event(&mut x, &moved(row), 1_010.);
        assert!(x.popup_wheel(&wheel, Some(grid)));
        assert_ne!(state(&mut x), before, "{what}");
    }
}

#[test]
fn a_press_half_done_ends_with_the_focus() {
    for what in ["menu", "settings", "paste"] {
        for back in [false, true] {
            let (mut x, writes) = opened(what);
            for (n, at) in places(&mut x).into_iter().enumerate() {
                let now = 10_000. * (n + 1) as f64;
                event(&mut x, &moved(at), now);
                event(&mut x, &button(PRESS), now);
                let before = state(&mut x);
                went(&mut x);
                if back {
                    came(&mut x, now + 500.);
                }
                event(&mut x, &button(RELEASE), now + 600.);
                if !back {
                    came(&mut x, now + 700.);
                }
                assert_eq!(state(&mut x), before, "{what} at {at:?}");
            }
            assert!(writes.try_recv().is_err(), "{what}");
        }
    }
}

#[test]
fn a_composition_and_held_keys_end_with_the_focus_and_the_typed_text_stays() {
    for what in ["typed line", "search", "address"] {
        let (mut x, writes) = opened(what);
        let before = state(&mut x);
        x.composing = false;
        x.ime_event(Ime::Preedit("\u{304b}".into(), Some((0, 3))));
        assert!(x.composing, "{what}");
        assert_ne!(state(&mut x), before, "{what}");
        x.modifiers = ModifiersState::SHIFT;
        x.chrome_keys.insert("KeyA".into(), RepeatIn::Never);
        went(&mut x);
        assert!(!x.composing && x.modifiers.is_empty() && x.chrome_keys.is_empty());
        came(&mut x, 1_000.);
        assert_eq!(state(&mut x), before, "{what}");
        x.ime_event(Ime::Commit("\u{304b}".into()));
        assert!(writes.try_recv().is_err(), "{what}");
    }
}

//! The window without the mouse. What can be clicked is what the tree of a frame offers, so that
//! something new without keys fails here. Each of its keys is pressed from the terminal on, and
//! leaves the same window as a click at the place where it is drawn.
use super::super::tree::Allows;
use super::*;
use crate::keyboard_page::Choice;
use crate::page::tests::{Folder, written};
use controls::Symbol;
use winit::event::{DeviceId, ElementState, MouseButton};

#[path = "row_tests.rs"]
mod row_tests;

/// The keys that do what a click on it does, as docs/GUIDE.md writes them. `…` is the key again
/// until the focus is there. A new kind of node does not compile without its line.
fn ways(key: Key, node: &Node) -> &'static [&'static str] {
    match key {
        Key::Control(Symbol::Circle) => &["F13", "Ctrl+Shift+`", "Ctrl+Shift+F6 Enter Esc"],
        Key::Control(Symbol::Triangle) => &["F14", "Ctrl+Shift+F6 Tab… Enter Esc"],
        Key::Control(Symbol::Square) => &["F15", "Ctrl+Shift+F6 Tab… Enter Esc"],
        Key::Control(Symbol::Cross) => &["F16", "Ctrl+Shift+F6 Tab… Enter Esc"],
        Key::Control(Symbol::Menu) => &["Ctrl+Shift+F6 End Enter", "Ctrl+Shift+F6 Tab… Space"],
        Key::Tab(CONSOLE) => &["Ctrl+Alt+Home", "Ctrl+Tab", "Ctrl+Shift+F6 Tab… Enter"],
        Key::Tab(1) => &["Ctrl+1", "Ctrl+Shift+Tab", "Ctrl+Shift+F6 Tab… Enter"],
        Key::Tab(_) => &["Ctrl+Shift+F6 Shift+Tab… Enter"],
        Key::CloseTab(1) => &["Ctrl+Shift+F6 Tab… Enter", "Ctrl+Shift+F6 Tab… Delete"],
        Key::CloseTab(_) => &["Ctrl+Shift+W", "Ctrl+Shift+F6 Tab… Delete"],
        Key::NewTab => &["Ctrl+Shift+T", "Ctrl+Shift+F6 Shift+Tab Enter"],
        // Would start a session: what a click on one opens has a test of its own.
        Key::Suggestion(_) => &["Down… Enter"],
        Key::Item(..) | Key::Row(..) => &["Down… Enter", "Up… Space"],
        Key::Arrow(_, _, false) => &["Down… Left"],
        Key::Arrow(_, _, true) => &["Down… Right", "Up… Right"],
        Key::Offer(Choice::Layout(_)) => &["Down…"],
        Key::Offer(Choice::Preferences) => &["Esc"],
        Key::Offer(_) => &["Down… Enter"],
        Key::Html(..) => match node.role {
            Role::Field => &["Tab…"],
            Role::Switch => &["Tab… Space"],
            // The tabs are one stop, on the one that is selected.
            Role::Tab if node.state.selected == Some(false) => &["Tab Right"],
            _ => &["Tab… Enter"],
        },
        // Nothing of these is pressed.
        Key::Window
        | Key::Find(_)
        | Key::Tabs
        | Key::Document(_)
        | Key::HtmlText(..)
        | Key::Input
        | Key::Address
        | Key::Suggestions
        | Key::Title
        | Key::Notice
        | Key::Panel(_)
        | Key::Words(_)
        | Key::Page
        | Key::Hint
        | Key::Editor(_) => &[],
    }
}

/// Presses `keys`, each after the frame that the one before it led to.
fn send(x: &mut Ui, keys: &str, to: Option<Key>) -> String {
    let mut did = String::new();
    for word in keys.split_whitespace() {
        let (chord, again) = match word.strip_suffix('…') {
            Some(chord) => (chord, true),
            None => (word, false),
        };
        let mut mods = NONE;
        let mut name = chord;
        while let Some((held, rest)) = name.split_once('+') {
            mods |= match held {
                "Ctrl" => CTRL,
                "Shift" => ModifiersState::SHIFT,
                "Alt" => ModifiersState::ALT,
                _ => panic!("{word}"),
            };
            name = rest;
        }
        let name = match name {
            "`" => xiu_core::overlay::SHORTCUT_CODE,
            "Esc" => "Escape",
            "Up" => "ArrowUp",
            "Down" => "ArrowDown",
            "Left" => "ArrowLeft",
            "Right" => "ArrowRight",
            other => other,
        };
        let there = |x: &Ui| {
            let t = tree(x);
            t.focus.and_then(|id| t.key(id)).map(|k| k.0) == to
        };
        for n in 0.. {
            if again && there(x) {
                break;
            }
            assert!(n < 40, "{keys}: never at {to:?} in\n{}", tree(x).as_text());
            did += press(x, name, mods);
            show(x);
            if !again {
                break;
            }
        }
    }
    did
}

/// The events of the window for a click, on the route that they take there.
fn click(x: &mut Ui, at: (f64, f64), button: MouseButton) -> String {
    let device_id = DeviceId::dummy();
    let mut did = String::new();
    let mouse = |state| WindowEvent::MouseInput {
        device_id,
        state,
        button,
    };
    for event in [
        WindowEvent::CursorMoved {
            device_id,
            position: at.into(),
        },
        mouse(ElementState::Pressed),
        mouse(ElementState::Released),
    ] {
        let presented = show_at(x, 1.);
        let step = match x.pointer_event(&event, 0., presented) {
            Pointed::Page | Pointed::Taken => Step::Done,
            Pointed::Widget(outcome) => Step::Widget(outcome),
            Pointed::Window(outcome) => outcome.action.map_or(Step::Done, Step::Control),
        };
        did += finish(x, step);
    }
    show(x);
    did
}

fn middle(((l, t), (r, b)): super::super::tree::Area) -> (f64, f64) {
    ((l + r) / 2., (t + b) / 2.)
}

/// A place in the window, the condition for it, and the keys that lead there from the terminal.
type Place = (&'static str, fn(&mut Ui, &Harness, &Folder), &'static str);

const LINK: &[u8] = b"\r\n\x1b]8;;https://example.test/\x07there\x1b]8;;\x07\r\n";
const PAGE: &str = "<body><p>See <a href='https://example.test/'>there</a></p>
<p><input name=who aria-label=Who><input type=checkbox name=yes aria-label=Yes></p>
<p><a href='https://example.test/two'>Two</a><button>Go</button></p></body>";
/// On a page with controls of the renderer's own, Tab passes the links of running text by.
const WIDGETS: &str = "<body><lm-tabs name=fruit><lm-tab value=a label=Apple>A</lm-tab><lm-tab value=b label=Berry>B</lm-tab></lm-tabs>
<lm-menu title=Tools><lm-item value=first>First</lm-item></lm-menu></body>";

const PLACES: &[Place] = &[
    ("the terminal", |_, _, _| {}, ""),
    ("hidden text", |_, _, _| {}, "Ctrl+Shift+`"),
    (
        "the menu of the window",
        |_, _, _| {},
        "Ctrl+Shift+F6 End Enter",
    ),
    ("its View", |_, _, _| {}, "Ctrl+Shift+F6 End Enter v Enter"),
    ("its Help", |_, _, _| {}, "Ctrl+Shift+F6 End Enter h Enter"),
    (
        "the settings",
        |_, _, _| {},
        "Ctrl+Shift+F6 End Enter s Enter",
    ),
    (
        "a setting",
        |_, _, _| {},
        "Ctrl+Shift+F6 End Enter s Enter Down Enter",
    ),
    (
        "the see-through window",
        |x, _, _| {
            let shell = x.shell.as_mut().unwrap();
            let opacity = xiu_command::Opacity {
                percent: 70,
                ..xiu_command::Opacity::SOLID
            };
            xiu_command::Context::set_opacity(shell, opacity);
        },
        "Ctrl+Shift+F6 End Enter s Enter Down Down Down Down Down Down Down Enter",
    ),
    (
        "the program of a profile",
        |x, _, _| {
            let offer = |label: &str, program: &str| xiu_core::profiles::Offer {
                label: label.into(),
                url: "shell://".into(),
                program: program.into(),
                args: Vec::new(),
            };
            let found = vec![offer("Standard", ""), offer("zeta", "zeta")];
            x.shell.as_mut().unwrap().set_offers(found);
        },
        "Ctrl+Shift+F6 End Enter s Enter Down Down Down Enter",
    ),
    (
        "a change of what a profile starts",
        |x, _, _| {
            x.focused = true;
            let set = xiu_command::ProfileRequest::Set("default", "program", "zeta");
            let shell = x.shell.as_mut().unwrap();
            xiu_command::Context::profile(shell, set).unwrap_err();
            x.sync_surfaces();
            assert!(x.asks_program());
        },
        "",
    ),
    (
        "the on-screen keyboard",
        |_, _, _| {},
        "Ctrl+Shift+F6 End Enter s Enter Up Up Up Up Enter",
    ),
    (
        "the menu of the terminal",
        |x, _, _| {
            let tab = x.surfaces.tabs.as_ref().unwrap();
            tab.state.with(|s| {
                let line = s.term.line_of(0, 0);
                let kind = xiu_term::select::SelKind::Words;
                s.term
                    .select_start(xiu_term::select::Point { line, col: 0 }, kind);
            });
        },
        "Shift+F10",
    ),
    (
        "the menu of a tab",
        |_, _, _| {},
        "Ctrl+Shift+F6 Shift+Tab Shift+Tab Shift+F10",
    ),
    (
        "the menu of λ",
        |_, _, _| {},
        "Ctrl+Shift+F6 End Tab Shift+F10",
    ),
    (
        "the menu of a link",
        |x, h, _| feed(h, x, LINK),
        "Ctrl+Shift+M Up ContextMenu",
    ),
    (
        "the question of a paste",
        |x, _, _| x.clipboard.writes = Some(vec!["a\nb".into()]),
        "Ctrl+Shift+V",
    ),
    (
        "the question of a close",
        |_, h, _| *h.running.lock().unwrap() = None,
        "Ctrl+Shift+W",
    ),
    (
        "a program that asks for the keyboard",
        |x, h, _| feed(h, x, b"\x1b]20463;xiu-keyboard;1;scan\x07"),
        "",
    ),
    ("a page", page, ""),
    (
        "a page with tabs and a menu",
        |x, _, t| load(x, t, WIDGETS),
        "",
    ),
    ("the menu over a page", page, "Ctrl+Shift+F6 End Enter"),
    ("a link of a page", page, "Tab Enter"),
];

fn page(x: &mut Ui, _: &Harness, tmp: &Folder) {
    load(x, tmp, PAGE);
}

fn load(x: &mut Ui, tmp: &Folder, html: &str) {
    x.html.source = Some(written(&tmp.page(html)));
    let source = x.html.source.as_ref().unwrap();
    source.lock().unwrap().layout([640., 271.], 1.).unwrap();
    x.shell.as_mut().unwrap().set_overlay(false);
    x.sync_surfaces();
}

fn at(place: &Place, tmp: &Folder) -> (Ui, Vec<Harness>) {
    let (mut x, h) = named();
    x.clipboard.writes = Some(vec!["pasted".into()]);
    place.1(&mut x, &h[1], tmp);
    show(&mut x);
    send(&mut x, place.2, None);
    (x, h)
}

/// What is left of a press: the window, what the program got, and what went out of it.
fn left(x: &mut Ui, h: &[Harness], did: String, writes: bool) -> String {
    show(x);
    let sent: Vec<_> = if writes {
        vec![recv(&h[1].writes)]
    } else {
        h.iter().flat_map(|h| h.writes.try_iter()).collect()
    };
    let out = (&x.viewer_actions, &x.clipboard.writes);
    // The keyboard's page shows the last keys, which a click does not press.
    let page = "Page \"Keyboard\"";
    // After a click the rows stay where they are, and the keys scroll to theirs.
    let cut = |line: &str| match line.split_once(page) {
        Some((depth, _)) => format!("{depth}{page}"),
        None => line.replace(" unseen", ""),
    };
    let window: Vec<_> = tree(x).as_text().lines().map(cut).collect();
    format!("{did} {sent:?} {out:?}\n{}", window.join("\n"))
}

#[test]
fn every_click_has_keys_that_do_the_same() {
    let guide = include_str!("../../../../../docs/GUIDE.md");
    let tmp = Folder::new();
    let terminal = {
        let (x, _h) = at(&PLACES[0], &tmp);
        let t = tree(&x);
        t.nodes
            .iter()
            .map(|n| t.key(n.id).unwrap().0)
            .collect::<Vec<_>>()
    };
    let mut wrong = Vec::new();
    for (i, place) in PLACES.iter().enumerate() {
        let (x, h) = at(place, &tmp);
        assert!(
            h.iter().all(|h| h.writes.try_recv().is_err()),
            "{}",
            place.0
        );
        let t = tree(&x);
        let mut pressed = 0;
        for node in &t.nodes {
            let key = t.key(node.id).unwrap().0;
            let offered = node.allows.has(Allows::PRESS) || node.allows.has(Allows::SELECT);
            // The controls and the tabs are the same everywhere.
            if !offered || i > 1 && terminal.contains(&key) {
                continue;
            }
            pressed += 1;
            let what = format!("{}: {:?} {:?}", place.0, node.role, node.name);
            // Such a press sends something to the program, which takes a moment. The program that
            // asked for the keyboard gets a no as well.
            let writes = ["Paste", "Allow", "Interrupt and close"].contains(&&*node.name)
                || place.0 == "a program that asks for the keyboard" && node.name == "Cancel";
            let (mut x, h) = at(place, &tmp);
            let button = match key {
                Key::CloseTab(_) => MouseButton::Middle,
                _ => MouseButton::Left,
            };
            // The arrows in a row change its value, and a click on its name only chooses it.
            // Behind the first one is a panel.
            let arrows =
                matches!(key, Key::Row(..)) && t.nodes.iter().any(|n| n.parent == Some(node.id));
            let chooses = arrows && !matches!(key, Key::Row(_, "profile.pick"));
            let did = match node.area {
                Some(((l, t), (_, b))) if arrows => click(&mut x, (l + 20., (t + b) / 2.), button),
                Some(area) => click(&mut x, middle(area), button),
                None if chooses => ask(&mut x, node.role, &node.name, Action::Focus).into(),
                // Out of sight, a reader's press is what a click after a scroll would be.
                None => ask(&mut x, node.role, &node.name, Action::Press).into(),
            };
            let clicked = left(&mut x, &h, did, writes);
            if node.state.selected != Some(true) && !(chooses && t.focus == Some(node.id)) {
                let (mut x, h) = at(place, &tmp);
                let before = left(&mut x, &h, String::new(), false);
                assert_ne!(before, clicked, "{what}: the click does nothing");
            }
            let ways = if chooses {
                &["Down…", "Up…"]
            } else {
                ways(key, node)
            };
            let row = match key {
                Key::Arrow(stage, id, _) => Key::Row(stage, id),
                key => key,
            };
            if ways.is_empty() {
                wrong.push(format!("{what} has no keys"));
            }
            for keys in ways {
                let (mut x, h) = at(place, &tmp);
                let did = send(&mut x, keys, Some(row));
                let typed = left(&mut x, &h, did, writes);
                if typed != clicked {
                    wrong.push(format!("{what} by {keys}\n{typed}\nclicked:\n{clicked}"));
                }
                for chord in keys.split_whitespace().chain(place.2.split_whitespace()) {
                    let chord = chord.trim_end_matches('…');
                    let chord = if chord == "ContextMenu" {
                        "menu key"
                    } else {
                        chord
                    };
                    let shortcut = chord.contains('+') || ["menu key", "Delete"].contains(&chord);
                    assert!(
                        !shortcut || guide.contains(chord),
                        "{chord} is not in the guide"
                    );
                    // The key of a symbol stands in the table of the symbols.
                    let own = SYMBOL_KEYS.iter().any(|(key, _)| *key == chord);
                    assert!(
                        !own || guide.contains(&format!("| `{chord}` |")),
                        "{chord} is not in the guide"
                    );
                }
            }
        }
        assert!(pressed > 0, "{}: nothing to press", place.0);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

const SYMBOL_KEYS: [(&str, Symbol); 4] = [
    ("F13", Symbol::Circle),
    ("F14", Symbol::Triangle),
    ("F15", Symbol::Square),
    ("F16", Symbol::Cross),
];

/// The middle of a symbol on the screen.
fn symbol_at(x: &Ui, symbol: Symbol) -> (f64, f64) {
    let t = tree(x);
    let is = |n: &&Node| t.key(n.id).unwrap().0 == Key::Control(symbol);
    middle(t.nodes.iter().find(is).unwrap().area.unwrap())
}

/// F13 to F16 leave the window that a click on their symbol leaves, wherever the other shortcuts
/// of the window work.
#[test]
fn f13_to_f16_do_what_a_click_on_the_four_symbols_does() {
    let tmp = Folder::new();
    let places: &[Place] = &[
        ("the terminal", |_, _, _| {}, ""),
        ("the console", |_, _, _| {}, "Ctrl+Tab"),
        ("Root", |_, _, _| {}, "Ctrl+Shift+x"),
        ("hidden text", |_, _, _| {}, "Ctrl+Shift+`"),
        ("a page", page, ""),
        (
            "a program that fills the screen",
            |x, h, _| feed(h, x, b"\x1b[?1049h"),
            "",
        ),
        (
            "a program that still runs",
            |_, h, _| *h.running.lock().unwrap() = None,
            "",
        ),
        ("a search", |_, _, _| {}, "Ctrl+Shift+F"),
        ("marked text", |_, _, _| {}, "Ctrl+Shift+M"),
        ("an address", |_, _, _| {}, "Ctrl+Shift+T"),
    ];
    for place in places {
        for (name, symbol) in SYMBOL_KEYS {
            let what = format!("{name} from {}", place.0);
            let (mut x, h) = at(place, &tmp);
            let before = left(&mut x, &h, String::new(), false);
            let middle = symbol_at(&x, symbol);
            let did = click(&mut x, middle, MouseButton::Left);
            let clicked = left(&mut x, &h, did, false);
            assert_ne!(before, clicked, "{what}: the click does nothing");
            let (mut x, h) = at(place, &tmp);
            let did = send(&mut x, name, None);
            let typed = left(&mut x, &h, did, false);
            assert_eq!(typed, clicked, "{what}");
        }
    }
    // With the marks of Ctrl+Shift+F6 too. A click takes them away, the key leaves them where
    // nothing else changes.
    let unmarked = |x: &mut Ui, h: &[Harness], did: String| left(x, h, did, false).replace('>', "");
    for start in [
        "Ctrl+Shift+F6",
        "Ctrl+Shift+F6 End",
        "Ctrl+Shift+F6 End Tab Tab",
    ] {
        for (name, symbol) in SYMBOL_KEYS {
            let what = format!("{name} after {start}");
            let (mut x, h) = named();
            let before = unmarked(&mut x, &h, String::new());
            send(&mut x, start, None);
            let marked = focus(&x);
            assert_ne!(marked, "two");
            let middle = symbol_at(&x, symbol);
            let did = click(&mut x, middle, MouseButton::Left);
            let clicked = unmarked(&mut x, &h, did);
            assert_ne!(before, clicked, "{what}: the click does nothing");
            let (mut x, h) = named();
            send(&mut x, start, None);
            let did = send(&mut x, name, None);
            assert_eq!(unmarked(&mut x, &h, did), clicked, "{what}");
            if matches!(symbol, Symbol::Triangle | Symbol::Square) {
                assert_eq!(focus(&x), marked, "{what}");
            }
        }
    }
}

/// Held with another key they are the keys that they were: nothing of the window's.
#[test]
fn f13_to_f16_with_another_key_held_press_no_symbol() {
    for (name, _) in SYMBOL_KEYS {
        for mods in [
            ModifiersState::SHIFT,
            CTRL,
            BOTH,
            ModifiersState::ALT,
            ModifiersState::SUPER,
        ] {
            let (mut x, h) = named();
            let before = left(&mut x, &h, String::new(), false);
            let did = press(&mut x, name, mods).to_owned();
            assert_eq!(left(&mut x, &h, did, false), before, "{name} {mods:?}");
        }
    }
}

/// A held key acts once: its repeats and its end do nothing, whatever the press opened.
#[test]
fn a_held_key_of_a_symbol_presses_it_once() {
    type Open = fn(&mut Ui, &Harness);
    let cases: [(&str, Open); 4] = [
        ("the terminal", |_, _| {}),
        ("a program that still runs", |_, h| {
            *h.running.lock().unwrap() = None
        }),
        ("an address", |x, _| x.ask_address()),
        ("the marks", |x, _| {
            send(x, "Ctrl+Shift+F6 End", None);
        }),
    ];
    for (what, open) in cases {
        for (name, symbol) in SYMBOL_KEYS {
            let what = format!("{name} in {what}");
            let (mut x, h) = named();
            open(&mut x, &h[1]);
            show(&mut x);
            let mut key = stroke(name, name);
            assert!(x.ring_key(&key).is_none(), "{what}");
            let route = x.route_stroke(&key, false, false);
            assert_eq!(route, TabKey::Control(symbol), "{what}");
            finish(&mut x, Step::Control(symbol.action()));
            let once = left(&mut x, &h, String::new(), false);
            key.repeat = true;
            for _ in 0..3 {
                assert!(x.ring_key(&key).is_none(), "{what}");
                let route = x.route_stroke(&key, false, false);
                assert_eq!(route, TabKey::Consumed, "{what} held");
            }
            (key.repeat, key.pressed) = (false, false);
            assert!(x.ring_key(&key).is_none(), "{what}");
            let route = x.route_stroke(&key, false, false);
            assert_eq!(route, TabKey::Consumed, "{what} let go");
            assert_eq!(left(&mut x, &h, String::new(), false), once, "{what}");
        }
    }
}

/// A menu, a question and the settings have the keys, and a program that was given the whole
/// keyboard has them too.
#[test]
fn f13_to_f16_stay_away_from_a_question_and_go_to_a_program_with_the_whole_keyboard() {
    let tmp = Folder::new();
    for name in [
        "the menu of the window",
        "its Help",
        "the settings",
        "the on-screen keyboard",
        "the menu of the terminal",
        "the question of a paste",
        "the question of a close",
        "a program that asks for the keyboard",
        "the menu over a page",
    ] {
        let place = PLACES.iter().find(|place| place.0 == name).unwrap();
        for (key, _) in SYMBOL_KEYS {
            let (mut x, h) = at(place, &tmp);
            let before = left(&mut x, &h, String::new(), false);
            let did = send(&mut x, key, None);
            assert_eq!(left(&mut x, &h, did, false), before, "{key} in {name}");
        }
    }
    let (mut x, h) = named();
    feed(&h[1], &mut x, b"\x1b]20463;xiu-keyboard;1;scan\x07");
    show(&mut x);
    send(&mut x, "Up Enter", None);
    assert!(recv(&h[1].writes).starts_with(b"#xiu-keyboard-v1 scan "));
    let before = left(&mut x, &h, String::new(), false);
    for (key, _) in SYMBOL_KEYS {
        let (_, exclusive, alternate) = x.key_state(0);
        assert!(exclusive);
        let route = x.route_stroke(&stroke(key, key), exclusive, alternate);
        assert_eq!(route, TabKey::Program, "{key}");
        let did = send(&mut x, key, None);
        // The scan tells its program each key in hexadecimal digits.
        let told = format!("press physical={key} ");
        let told: String = told.bytes().map(|b| format!("{b:02x}")).collect();
        let got = String::from_utf8(recv(&h[1].writes)).unwrap();
        assert!(got.contains(&told), "{key}: {got}");
        let _ = h[1].writes.try_iter().count();
        assert_eq!(left(&mut x, &h, did, false), before, "{key}");
    }
}

/// Whether the next letter gets through to the program of the tab in front.
fn types(x: &mut Ui, h: &Harness) {
    let _ = h.writes.try_iter().count();
    send(x, "a", None);
    let mut got = recv(&h.writes);
    // What an answer to the program's question sent comes before it.
    while got != b"a" {
        got = recv(&h.writes);
    }
}

#[test]
fn escape_leads_back_to_the_terminal_from_everywhere() {
    let tmp = Folder::new();
    for place in PLACES {
        let (mut x, h) = at(place, &tmp);
        if !place.2.is_empty() {
            send(&mut x, "z", None);
        }
        assert!(h[1].writes.try_recv().is_err(), "{}: z", place.0);
        for n in 0.. {
            assert!(n < 9, "{}: stuck in\n{}", place.0, tree(&x).as_text());
            let owned = x.surfaces.owner().is_some() || x.pointer.focus.current().is_some();
            if !owned && !x.shown() {
                send(&mut x, "Ctrl+Shift+`", None);
            } else if focus(&x) == "two" && x.surfaces.mark.is_none() {
                break;
            } else {
                send(&mut x, "Esc", None);
            }
        }
        types(&mut x, &h[1]);
    }
}

/// Whatever takes the window's own focus away gives the next key to the terminal.
#[test]
fn the_keys_are_never_left_on_a_control_or_a_tab() {
    type Event = fn(&mut Ui, &[Harness]);
    let events: &[(&str, Event)] = &[
        ("the window loses the focus and gets it back", |x, _| {
            x.focus_lost();
            // The bars are still on the screen, to be clicked.
            assert!(x.widget_pointer.bars.button(1).is_some());
            show(x);
            x.focused = true;
        }),
        ("a click into the terminal", |x, _| {
            let area = tree(x).document().unwrap().area.unwrap();
            click(x, middle(area), MouseButton::Left);
        }),
        ("a middle click there", |x, _| {
            let area = tree(x).document().unwrap().area.unwrap();
            click(x, middle(area), MouseButton::Middle);
        }),
        ("a click on the tab in front", |x, _| {
            let area = node(x, Role::Tab, "two").area.unwrap();
            click(x, middle(area), MouseButton::Left);
        }),
        ("a click beside a menu", |x, _| {
            x.open_menu();
            show(x);
            let area = tree(x).document().unwrap().area.unwrap();
            click(x, (area.1.0 - 9., area.1.1 - 9.), MouseButton::Left);
            assert!(x.surfaces.owner().is_none());
        }),
        ("a choice in the window's menu", |x, _| {
            x.open_menu();
            show(x);
            send(x, "v Enter Enter", None);
            assert!(!x.shown());
            send(x, "Ctrl+Shift+`", None);
        }),
        ("another command selects a tab", |x, _| {
            x.select_id(1);
            x.select_id(2);
        }),
        ("a reader goes to the document", |x, _| {
            ask(x, Role::Document, "two", Action::Focus);
        }),
    ];
    for start in [
        "Ctrl+Shift+F6",
        "Ctrl+Shift+F6 End",
        "Ctrl+Shift+F6 End Tab Tab",
        "Ctrl+Shift+F6 End Tab Tab Tab",
        "Ctrl+Shift+F6 Shift+Tab",
    ] {
        for (what, event) in events {
            let (mut x, h) = named();
            send(&mut x, start, None);
            assert_ne!(focus(&x), "two");
            event(&mut x, &h);
            show(&mut x);
            assert_eq!(focus(&x), "two", "{what} after {start}");
            types(&mut x, &h[1]);
        }
    }
    // The tab that they stand on ends, or the strip has no room for it any more.
    for cross in ["", " Tab"] {
        let (mut x, h) = named();
        send(&mut x, &format!("Ctrl+Shift+F6 End Tab Tab{cross}"), None);
        assert!(focus(&x).ends_with("one"));
        x.retire(1);
        show(&mut x);
        assert_eq!(focus(&x), "two");
        types(&mut x, &h[1]);

        let (mut x, h) = named();
        for _ in 0..12 {
            x.surfaces.tabs.push("shell://", "Shell");
        }
        x.select_id(2);
        show(&mut x);
        send(&mut x, &format!("Ctrl+Shift+F6 End Tab Tab{cross}"), None);
        assert!(focus(&x).ends_with("one"));
        let one = x.surfaces.tabs.order.remove(0);
        x.surfaces.tabs.order.push(one);
        show(&mut x);
        assert!(node(&x, Role::Tab, "one").area.is_none());
        // Already the key after the frame that has no room for it.
        types(&mut x, &h[1]);
        assert_eq!(focus(&x), "two");
    }
}

fn walk(x: &mut Ui, keys: &str) -> Vec<String> {
    let mut names = vec![focus(x)];
    loop {
        send(x, keys, None);
        let t = tree(x);
        let at = t.get(t.focus.unwrap()).unwrap();
        assert!(at.area.is_some() && !at.state.disabled, "{}", at.name);
        if at.name == names[0] {
            return names;
        }
        names.push(at.name.clone());
        assert!(names.len() < 32, "stuck in {names:?}");
    }
}

#[test]
fn tab_goes_over_what_is_seen_in_the_order_of_the_screen() {
    const CONTROLS: &str = "Show text, Minimise, Maximise, Close, Menu";
    const TABS: &str = "Console, one, Close one, two, Close two";
    type Open = fn(&mut Ui);
    let cases: [(&str, Open, String); 5] = [
        ("", |_| {}, format!("{CONTROLS}, {TABS}, New tab")),
        (
            "a search",
            |x| x.open_find(),
            format!("{CONTROLS}, Find, {TABS}, New tab"),
        ),
        (
            "an address",
            |x| x.ask_address(),
            // It covers the row.
            format!("{CONTROLS}, URL or profile"),
        ),
        (
            // The search has no keys then.
            "both",
            |x| {
                x.open_find();
                x.ask_address();
            },
            format!("{CONTROLS}, URL or profile"),
        ),
        (
            // The search in it is hidden too.
            "hidden text",
            |x| {
                x.open_find();
                x.shell.as_mut().unwrap().set_overlay(false);
                x.sync_surfaces();
            },
            // The row is the window's.
            format!("{CONTROLS}, {TABS}, New tab"),
        ),
    ];
    for (what, open, order) in cases {
        let (mut x, h) = named();
        open(&mut x);
        show(&mut x);
        send(&mut x, "Ctrl+Shift+F6", None);
        assert_eq!(walk(&mut x, "Tab").join(", "), order, "{what}");
        let mut back = walk(&mut x, "Shift+Tab");
        back[1..].reverse();
        assert_eq!(back.join(", "), order, "{what}, back");
        assert!(h[1].writes.try_recv().is_err());
    }
    // The text hidden with the keys on the circle: the search waits with it, and the title has its place again.
    let (mut x, _h) = named();
    x.open_find();
    show(&mut x);
    send(&mut x, "Ctrl+Shift+F6", None);
    let title = |x: &Ui| {
        tree(x)
            .nodes
            .iter()
            .find(|n| n.role == Role::Label && n.name == x.front_title())
            .unwrap()
            .area
    };
    assert_eq!(title(&x), None);
    x.shell.as_mut().unwrap().set_overlay(false);
    x.sync_surfaces();
    show(&mut x);
    assert!(x.surfaces.find.is_some() && title(&x).is_some());
    let order = format!("{CONTROLS}, {TABS}, New tab");
    assert_eq!(walk(&mut x, "Tab").join(", "), order);
    // Of many tabs only those that the strip shows, and the cross at the end of its tab.
    let (mut x, _h) = named();
    for _ in 0..20 {
        x.surfaces.tabs.push("shell://", "Shell");
    }
    x.select_id(2);
    show(&mut x);
    send(&mut x, "Ctrl+Shift+F6 End Tab", None);
    let mut seen = 0;
    while focus(&x) != "New tab" {
        let t = tree(&x);
        let id = t.focus.unwrap();
        let (area, tab) = match t.key(id).unwrap().0 {
            Key::CloseTab(tab) => {
                let ((l, _), (r, _)) = t.get(id).unwrap().area.unwrap();
                assert_eq!(r - l, 24.);
                (((r - 1., 0.), (r, 0.)), tab)
            }
            Key::Tab(tab) => (t.get(id).unwrap().area.unwrap(), tab),
            key => panic!("{key:?}"),
        };
        let button = x.widget_pointer.bars.button(tab).unwrap();
        assert!(area.0.0 >= f64::from(button.x) && area.1.0 <= f64::from(button.x + button.width));
        seen += 1;
        send(&mut x, "Tab", None);
    }
    assert!((7..25).contains(&seen), "{seen}");
}

#[test]
fn a_field_that_the_window_opens_has_the_keys_and_gives_only_tab_away() {
    let field = |x: &Ui| {
        let t = tree(x);
        let node = t.get(t.focus.unwrap()).unwrap();
        (node.name.clone(), node.value.clone().unwrap_or_default())
    };
    for (keys, name) in [
        ("Ctrl+Shift+F6 Shift+Tab Enter", "URL or profile"),
        ("Ctrl+Shift+F6 End Enter n Enter", "URL or profile"),
        ("Ctrl+Shift+T", "URL or profile"),
        ("Shift+F10 f Enter", "Find"),
        ("Ctrl+Shift+F", "Find"),
    ] {
        let (mut x, h) = named();
        send(&mut x, keys, None);
        send(&mut x, "a", None);
        assert_eq!(field(&x), (name.into(), "a".into()), "{keys}");
        // An input method writes there too, and Tab waits for it.
        x.ime_input(0, Ime::Preedit("か".into(), None));
        send(&mut x, "Tab", None);
        assert_eq!(focus(&x), name);
        x.ime_input(0, Ime::Commit("か".into()));
        show(&mut x);
        assert_eq!(field(&x).1, "aか");
        // Round the window and back, with the text as it was.
        let fields = |x: &Ui| x.surfaces.fields(60, x.pointer.focus);
        assert!(fields(&x).2.is_some());
        send(&mut x, "Tab", None);
        assert!(x.pointer.focus.current().is_some() && fields(&x).2.is_none());
        send(&mut x, "z Shift+Tab", None);
        assert_eq!(field(&x), (name.into(), "aか".into()), "{keys}");
        if name == "Find" {
            x.open_find();
        } else {
            let bar = tree(&x).get(tree(&x).focus.unwrap()).unwrap().area.unwrap();
            click(&mut x, middle(bar), MouseButton::Left);
            assert_eq!(field(&x).1, "aか", "a click there keeps it");
        }
        send(&mut x, "Esc", None);
        assert_eq!(focus(&x), "two", "{keys}");
        assert!(h[1].writes.try_recv().is_err());
        types(&mut x, &h[1]);
    }
    // One that opens while the keys stand on a control has them.
    let (mut x, _h) = named();
    send(&mut x, "Ctrl+Shift+F6", None);
    x.open_find();
    show(&mut x);
    assert_eq!(focus(&x), "Find");
}

#[test]
fn a_tab_gets_its_name_in_a_field_like_the_address() {
    const ONE: &str = "Ctrl+Shift+F6 End Tab Tab F2";
    let title = |x: &Ui, n: usize| x.surfaces.tabs.order[n].title().to_owned();
    let (mut x, h) = named();
    x.clipboard.writes = Some(vec!["修 x".into()]);
    send(&mut x, ONE, None);
    let line = "Field \"Name of the tab\" = \"one\" at 3 selected 0..3 +focus +set";
    assert!(tree(&x).as_text().contains(line), "{}", tree(&x).as_text());
    let drawn = |x: &Ui| x.surfaces.fields(60, x.pointer.focus);
    let (prompt, _, caret) = drawn(&x);
    let prompt = prompt.unwrap();
    assert!(
        prompt.starts_with("Name of the tab ⟦one⟧|   Enter keeps"),
        "{prompt}"
    );
    let Some(xiu_render::Caret::Address(at)) = caret else {
        panic!("{caret:?}");
    };
    assert_eq!(&prompt[at..=at], "|");
    // Typed, composed and pasted, and none of it for the program.
    send(&mut x, "d Up", None);
    x.ime_input(0, Ime::Preedit("か".into(), None));
    assert!(drawn(&x).0.unwrap().contains(" dか|"));
    x.ime_input(0, Ime::Commit("か".into()));
    send(&mut x, "Ctrl+Shift+V Enter", None);
    assert_eq!((title(&x, 0), focus(&x)), ("dか修 x".into(), "two".into()));
    assert!(h.iter().all(|h| h.writes.try_recv().is_err()));
    types(&mut x, &h[1]);

    // Nothing that is unfinished becomes a name.
    let other = |x: &mut Ui, name: &str| {
        let area = node(x, Role::Tab, name).area.unwrap();
        click(x, middle(area), MouseButton::Left);
        assert_eq!(focus(x), name);
    };
    type Leave<'a> = &'a dyn Fn(&mut Ui);
    let leave: [(&str, Leave); 4] = [
        ("Escape", &|x| {
            send(x, "Esc", None);
        }),
        ("a click into the text", &|x| {
            let area = tree(x).document().unwrap().area.unwrap();
            click(x, middle(area), MouseButton::Left);
            assert_eq!(focus(x), "two");
        }),
        ("a middle click there", &|x| {
            let area = tree(x).document().unwrap().area.unwrap();
            click(x, middle(area), MouseButton::Middle);
            assert_eq!(focus(x), "two");
        }),
        ("the next tab", &|x| {
            send(x, "Ctrl+Shift+Tab", None);
        }),
    ];
    for (what, leave) in leave {
        let (mut x, _h) = named();
        send(&mut x, ONE, None);
        send(&mut x, "z", None);
        leave(&mut x);
        assert!(x.surfaces.address.is_none(), "{what}");
        assert_eq!(title(&x, 0), "one", "{what}");
    }

    let (mut x, _h) = named();
    for (typed, message) in [("Delete Enter", "Invalid tab title"), ("Enter", "")] {
        send(&mut x, ONE, None);
        send(&mut x, typed.trim_end_matches("Enter"), None);
        assert!(!tree(&x).as_text().contains("Enter opens"));
        send(&mut x, "Enter", None);
        assert_eq!(x.surfaces.message.clone().unwrap_or_default(), message);
        assert_eq!(title(&x, 0), "one");
    }
    send(&mut x, ONE, None);
    x.ime_input(0, Ime::Commit("a\nb".into()));
    show(&mut x);
    assert!(tree(&x).as_text().contains("(Name refused."));
    assert!(drawn(&x).0.unwrap().starts_with("Name refused."));
    send(&mut x, "Enter", None);
    assert!(x.surfaces.address.is_some());
    // The tab ends meanwhile: its neighbour does not get the name.
    x.ask_name(1);
    x.retire(1);
    show(&mut x);
    send(&mut x, "z Enter", None);
    assert_eq!(x.surfaces.message.as_deref(), Some("Tab unknown"));
    assert_eq!(title(&x, 0), "two");
    // λ has no name to give and no cross.
    send(&mut x, "Ctrl+Shift+F6 End Tab F2 Delete", None);
    assert_eq!(
        (focus(&x), x.surfaces.address.is_none()),
        ("Console".into(), true)
    );
    // With other keys held these are other keys.
    send(&mut x, "Tab Shift+F2 Ctrl+Delete", None);
    assert_eq!(focus(&x), "two");
    assert!(x.surfaces.address.is_none() && x.pointer.focus.current().is_some());
    // Two quick clicks are two clicks.
    other(&mut x, "two");
    other(&mut x, "two");
    assert!(x.surfaces.address.is_none());
}

/// A right click in the terminal has its keys too, as long as the program does not want them.
#[test]
fn the_menu_keys_are_the_right_click_and_a_full_screen_program_keeps_them() {
    let link = |x: &Ui| {
        let t = tree(x).document().unwrap().text.clone().unwrap();
        let at = t.content.text.find("there").unwrap();
        let ((l, y), (_, b)) = t.rectangle(at).unwrap();
        (l + 4., (y + b) / 2.)
    };
    let rows = |x: &Ui| {
        let all = tree(x).as_text();
        all[all.find("Menu \"Terminal menu\"").expect("no menu")..].to_owned()
    };
    let (mut x, _h) = named();
    let area = tree(&x).document().unwrap().area.unwrap();
    click(&mut x, middle(area), MouseButton::Right);
    let clicked = rows(&x);
    for keys in ["Shift+F10", "ContextMenu"] {
        let (mut x, _h) = named();
        send(&mut x, keys, None);
        assert_eq!(rows(&x), clicked, "{keys}");
    }
    // The place grows with the screen, and the key's own end is not the program's.
    let (mut x, _h) = named();
    show_at(&mut x, 2.);
    let mut key = stroke("F10", "F10");
    key.mods = ModifiersState::SHIFT;
    assert_eq!(x.route_stroke(&key, false, false), TabKey::Menu);
    x.key_menu(0);
    assert_eq!(x.surfaces.menu.take().unwrap().at, Some((96, 144)));
    // Shift is often up first.
    (key.pressed, key.mods) = (false, NONE);
    assert_eq!(x.route_stroke(&key, false, false), TabKey::Consumed);
    // Ctrl+click on a link, and the mark on it.
    let follow = |go: &dyn Fn(&mut Ui)| {
        let (mut x, h) = named();
        feed(&h[1], &mut x, LINK);
        show(&mut x);
        go(&mut x);
        (
            x.viewer_actions.clone(),
            focus(&x),
            x.surfaces.mark.is_some(),
        )
    };
    let clicked = follow(&|x| {
        let at = link(x);
        x.set_modifiers(CTRL);
        click(x, at, MouseButton::Left);
    });
    assert_eq!(clicked.0.len(), 1);
    assert_eq!(
        follow(&|x| {
            send(x, "Ctrl+Shift+M Up Shift+F10 o Enter", None);
        }),
        clicked
    );
    for (name, mods, bytes) in [
        ("F10", ModifiersState::SHIFT, &b"\x1b[21;2~"[..]),
        ("ContextMenu", NONE, b""),
    ] {
        let (mut x, h) = named();
        feed(&h[1], &mut x, b"\x1b[?1049h");
        show(&mut x);
        press(&mut x, name, mods);
        assert!(x.surfaces.owner().is_none(), "{name}");
        if !bytes.is_empty() {
            assert_eq!(recv(&h[1].writes), bytes, "{name}");
        }
        // The mark has the keys, over a full screen too.
        send(&mut x, "Ctrl+Shift+M", None);
        press(&mut x, name, mods);
        assert_eq!(x.surfaces.owner(), Some(Owner::Menu), "{name}");
        // One that has the whole keyboard gets these and Ctrl+Shift+F6 too.
        let (mut x, h) = named();
        feed(&h[1], &mut x, b"\x1b]20463;xiu-keyboard;1;scan\x07");
        show(&mut x);
        send(&mut x, "Up Enter", None);
        assert!(recv(&h[1].writes).starts_with(b"#xiu-keyboard-v1 scan "));
        for (name, mods) in [(name, mods), ("F6", BOTH)] {
            press(&mut x, name, mods);
            show(&mut x);
            assert_eq!(focus(&x), "two", "{name}");
        }
    }
}

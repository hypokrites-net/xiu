//! Composition through the window, in the order winit 0.30.13 gives its events. Each order names
//! the code it was read from, below winit's `src/platform_impl`:
//!
//! - Windows, `windows/event_loop.rs`: WM_IME_STARTCOMPOSITION gives Enabled. WM_IME_COMPOSITION
//!   with a result gives an empty Preedit and the Commit, then the next Preedit when it has one
//!   too, and only an empty Preedit when it has nothing. WM_IME_ENDCOMPOSITION gives Disabled,
//!   after an empty Preedit and the Commit if the result was not told yet (Hangul).
//!   `windows/keyboard_layout.rs`: a key the input method took is pressed as `Process` and
//!   released under its own name.
//! - ibus and fcitx on X11, `linux/x11/event_processor.rs` and `linux/x11/ime/context.rs`: XIM's
//!   start and done callbacks each give an empty Preedit, a draw gives a Preedit with an empty
//!   caret range, and committed text gives an empty Preedit and the Commit. The input method
//!   filters presses; releases can still come.
//! - ibus and fcitx on Wayland, `linux/wayland/seat/text_input/mod.rs`: `done` gives an empty
//!   Preedit unless only a new one follows, then the Commit, then the new Preedit.
//!   `linux/wayland/window/mod.rs`: `set_ime_allowed` queues Enabled or Disabled at once.
//!
//! No input method runs here: which of these orders a real one uses is for a live window.
use super::scene_input::{PresentedTab, ime_area};
use super::tests::{recv, stroke, ui};
use super::*;
use crate::tab::tests::Harness;
use xiu_core::grid::{CellSize, Margins};
use xiu_core::scene::{Camera, Grid, Pose};
use xiu_pty::lifecycle::Kind;

#[derive(Clone, Copy, Debug)]
enum Step {
    Enabled,
    Disabled,
    /// Text and its caret or clause, in bytes.
    Pre(&'static str, usize, usize),
    /// The empty Preedit, without a caret.
    Clear,
    Commit(&'static str),
    /// A press the input method took, by physical code.
    Taken(&'static str),
    /// A press the window gets: code, name, text.
    Down(&'static str, &'static str, Option<&'static str>),
    Up(&'static str, &'static str),
}
use Step::*;

const FENCE: &str = "\u{1}";

fn press(x: &mut Xiu<()>, key: &Stroke) {
    match x.route_stroke(key, false, false) {
        TabKey::Program => assert!(!x.program_stroke(1, key)),
        TabKey::Find => x.find_key(key),
        TabKey::Address => x.address_key(key, &tabs::Launchers::native()),
        // The line shell gets its keys from winit's own event: see the test for them.
        TabKey::Root | TabKey::Consumed => {}
        other => panic!("{other:?}"),
    }
}

fn replay(x: &mut Xiu<()>, steps: &[Step]) {
    for step in steps {
        let ime = match *step {
            Enabled => Ime::Enabled,
            Disabled => Ime::Disabled,
            Pre(text, from, to) => Ime::Preedit(text.into(), Some((from, to))),
            Clear => Ime::Preedit(String::new(), None),
            Commit(text) => Ime::Commit(text.into()),
            Taken(code) => {
                press(x, &stroke(code, "Process"));
                continue;
            }
            Down(code, name, text) => {
                let mut key = stroke(code, name);
                key.text = text.map(str::to_owned);
                press(x, &key);
                continue;
            }
            Up(code, name) => {
                let mut key = stroke(code, name);
                key.pressed = false;
                press(x, &key);
                continue;
            }
        };
        x.ime_input(1, ime);
    }
}

/// All that tab `id` was sent since the last call, in order.
pub(super) fn sent(
    x: &mut Xiu<()>,
    id: u64,
    writes: &std::sync::mpsc::Receiver<Vec<u8>>,
) -> String {
    x.surfaces.get_mut(id).unwrap().ime_commit(FENCE);
    let mut all = Vec::new();
    while !all.ends_with(FENCE.as_bytes()) {
        all.extend(recv(writes));
    }
    all.truncate(all.len() - FENCE.len());
    String::from_utf8(all).unwrap()
}

/// Name, order, text committed, and the ordinary keys the program gets after it.
type Order = (&'static str, &'static [Step], &'static str, &'static [Step]);

const ORDERS: &[Order] = &[
    (
        "Windows: converted, chosen with Enter",
        &[
            Taken("KeyK"),
            Enabled,
            Pre("ｋ", 3, 3),
            Up("KeyK", "k"),
            Taken("KeyA"),
            Pre("か", 3, 3),
            Up("KeyA", "a"),
            Taken("Space"),
            Pre("蚊", 0, 3),
            Up("Space", "Space"),
            Taken("Enter"),
            Clear,
            Commit("蚊"),
            Disabled,
            Up("Enter", "Enter"),
        ],
        "蚊",
        &[],
    ),
    (
        "Windows: edited with Backspace and arrows, chosen on the keypad",
        &[
            Taken("KeyN"),
            Enabled,
            Pre("n", 1, 1),
            Up("KeyN", "n"),
            Taken("KeyU"),
            Pre("nu", 2, 2),
            Up("KeyU", "u"),
            Taken("Backspace"),
            Pre("n", 1, 1),
            Up("Backspace", "Backspace"),
            Taken("KeyI"),
            Pre("ni", 2, 2),
            Up("KeyI", "i"),
            Taken("ArrowLeft"),
            Pre("ni", 1, 1),
            Up("ArrowLeft", "ArrowLeft"),
            Taken("Numpad2"),
            Clear,
            Commit("你"),
            Disabled,
            Up("Numpad2", "2"),
        ],
        "你",
        &[],
    ),
    (
        "Windows: a result with the next composition in one message",
        &[
            Taken("KeyG"),
            Enabled,
            Pre("하", 0, 3),
            Taken("KeyS"),
            Clear,
            Commit("하"),
            Pre("나", 0, 3),
            Taken("KeyF"),
            Clear,
            Commit("나"),
            Disabled,
        ],
        "하나",
        &[],
    ),
    (
        "Windows: Hangul ends before its result, then Enter arrives itself",
        &[
            Taken("KeyG"),
            Enabled,
            Pre("한", 0, 3),
            Taken("Enter"),
            Clear,
            Commit("한"),
            Disabled,
        ],
        "한",
        &[Down("Enter", "Enter", Some("\r")), Up("Enter", "Enter")],
    ),
    (
        "Windows: cancelled with Escape",
        &[
            Taken("KeyK"),
            Enabled,
            Pre("か", 3, 3),
            Taken("Escape"),
            Clear,
            Disabled,
            Up("Escape", "Escape"),
        ],
        "",
        &[],
    ),
    (
        "X11: done after the commit",
        &[
            Clear,
            Pre("n", 1, 1),
            Up("KeyN", "n"),
            Pre("ni", 2, 2),
            Up("KeyI", "i"),
            Clear,
            Commit("你"),
            Clear,
            Up("Space", "Space"),
        ],
        "你",
        &[Down("KeyA", "a", Some("a")), Up("KeyA", "a")],
    ),
    (
        "X11: done before the commit",
        &[Clear, Pre("ni", 2, 2), Clear, Clear, Commit("你")],
        "你",
        &[],
    ),
    (
        "X11: a commit without a preedit, as for a dead key",
        &[Up("Quote", "'"), Clear, Commit("é"), Up("KeyE", "e")],
        "é",
        &[],
    ),
    (
        "Wayland: a commit of several characters",
        &[
            Enabled,
            Pre("nihao", 5, 5),
            Clear,
            Commit("你好 e\u{301} 👩\u{200d}💻"),
            Clear,
        ],
        "你好 e\u{301} 👩\u{200d}💻",
        &[],
    ),
    (
        "Wayland: a commit and the next preedit in one done",
        &[
            Enabled,
            Pre("한", 3, 3),
            Clear,
            Commit("한"),
            Pre("ㄱ", 3, 3),
            Clear,
            Commit("글"),
            Clear,
        ],
        "한글",
        &[],
    ),
    (
        "Wayland: a dead key shown and then composed",
        &[Enabled, Pre("´", 2, 2), Clear, Commit("é")],
        "é",
        &[],
    ),
    (
        "Wayland: the text field is left",
        &[Enabled, Pre("ni", 2, 2), Disabled],
        "",
        &[],
    ),
];

#[test]
fn every_order_commits_once_and_sends_no_key_twice() {
    for (kind, modes) in [
        (Kind::Linux, ""),
        (Kind::Linux, "\x1b[>3u"),
        (Kind::Linux, "\x1b[>31u"),
        (Kind::Conpty, "\x1b[?9001h"),
    ] {
        let h = Harness::new(kind);
        let mut x = ui(h.tab);
        let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
        state.with(|s| s.term.advance(modes.as_bytes()));
        for (name, order, text, keys) in ORDERS {
            replay(&mut x, keys);
            let after = sent(&mut x, 1, &h.writes);
            replay(&mut x, order);
            assert!(!x.composing, "{name}");
            assert!(x.surfaces.tabs.as_ref().unwrap().preedit.is_none());
            replay(&mut x, keys);
            let got = sent(&mut x, 1, &h.writes);
            assert_eq!(got, format!("{text}{after}"), "{name} {modes:?}");
        }
    }
}

#[test]
fn every_order_commits_once_in_the_search_field_the_address_and_the_line_shell() {
    for (name, order, text, _) in ORDERS {
        for owner in ["find", "address", "root"] {
            let h = Harness::new(Kind::Linux);
            let mut x = ui(h.tab);
            match owner {
                "find" => x.open_find(),
                "address" => x.ask_address(),
                _ => x.select_id(ROOT),
            }
            replay(&mut x, order);
            let got = match owner {
                "find" => x.surfaces.find.as_ref().unwrap().line().0,
                "address" => x.surfaces.address.as_ref().unwrap().line(80).0,
                _ => format!("{}|", x.shell.as_ref().unwrap().input().0),
            };
            let expected = match owner {
                "find" => format!("Find {text}|"),
                "address" => format!("URL or profile  {text}|"),
                _ => format!("{text}|"),
            };
            assert!(got.starts_with(&expected), "{name}, {owner}: {got}");
            assert_eq!(sent(&mut x, 1, &h.writes), "", "{name}, {owner}");
        }
    }
}

/// winit gives the line shell's keys as they are (`shell_key`).
#[test]
fn a_key_the_input_method_took_types_nothing_in_the_line_shell() {
    use winit::keyboard::{Key, NamedKey};
    let taken = Key::Named(NamedKey::Process);
    for mods in [ModifiersState::empty(), ModifiersState::SHIFT] {
        assert_eq!(shell_key(&taken, None, mods), None);
    }
}

/// No input method: Windows' WM_DEADCHAR and xkb's compose both give a dead key without text and
/// the composed text with the next key, or both characters when they do not combine
/// (`windows/keyboard.rs`; `linux/common/xkb/mod.rs`).
#[test]
fn dead_keys_of_the_system_layout_send_only_the_composed_text() {
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    for (second, text) in [("KeyE", "é"), ("KeyX", "´x"), ("Space", "´")] {
        replay(
            &mut x,
            &[
                Down("Quote", "dead ´", None),
                Up("Quote", "dead ´"),
                Down(second, text, Some(text)),
                Up(second, "e"),
            ],
        );
        assert_eq!(sent(&mut x, 1, &h.writes), text);
    }
}

pub(super) type Ports = (
    std::sync::mpsc::Receiver<Vec<u8>>,
    std::sync::mpsc::Sender<Vec<u8>>,
    std::sync::mpsc::Sender<xiu_pty::Ended>,
    std::sync::mpsc::Receiver<UserEvent>,
);

pub(super) fn two_tabs() -> (Xiu<()>, [Ports; 2]) {
    let first = Harness::new(Kind::Linux);
    let mut x = ui(first.tab);
    let second = Harness::numbered(x.surfaces.tabs.push("shell://", "Shell"), Kind::Linux);
    x.surfaces.attach(second.tab);
    x.select_id(1);
    let ports = [
        (first.writes, first.output, first.exit, first.wakes),
        (second.writes, second.output, second.exit, second.wakes),
    ];
    (x, ports)
}

/// What an input method may still say about a composition that Xiu ended: nothing; its text before
/// Disabled (Windows' WM_IME_ENDCOMPOSITION, an X11 key event already queued); or its text after
/// the Disabled and Enabled that Wayland's `set_ime_allowed` queues at once.
const LATE: &[&[Step]] = &[
    &[],
    &[Disabled, Enabled],
    &[Clear, Commit("古い"), Disabled],
    &[Clear, Commit("古い"), Disabled, Enabled],
    &[Disabled, Enabled, Clear, Commit("古い")],
    &[Disabled, Enabled, Clear, Clear, Commit("古い"), Clear],
];

#[test]
fn a_composition_ended_by_a_switch_or_lost_focus_leaves_nothing_anywhere() {
    for (n, late) in LATE.iter().enumerate() {
        for field in [false, true] {
            for how in ["tab", "root", "blur", "blur then late", "menu", "closed"] {
                let case = format!("{how} {n} field {field}");
                let (mut x, [one, two]) = two_tabs();
                if field {
                    x.open_find();
                }
                replay(&mut x, &[Enabled, Pre("古い", 6, 6)]);
                let mut here = 1;
                match how {
                    "tab" => {
                        x.select_id(2);
                        here = 2;
                    }
                    "root" => {
                        x.select_id(ROOT);
                        here = 0;
                    }
                    "menu" => {
                        x.open_menu();
                        x.answer_widget(1, MenuOutcome::Back);
                    }
                    "closed" => {
                        x.retire(1);
                        here = 2;
                    }
                    _ => x.focus_lost(),
                }
                if how == "blur then late" {
                    replay(&mut x, late);
                }
                x.focused = true;
                x.follow_overlay();
                if how != "blur then late" {
                    replay(&mut x, late);
                }
                assert!(!x.composing, "{case}");
                assert_eq!(x.shell.as_ref().unwrap().input().0, "", "{case}");
                for (id, port) in [(1, &one), (2, &two)] {
                    if let Some(tab) = x.surfaces.get_mut(id) {
                        assert!(tab.preedit.is_none(), "{case}");
                        assert_eq!(sent(&mut x, id, &port.0), "", "{case}");
                    }
                }
                if let Some(find) = &x.surfaces.find {
                    assert!(find.line().0.starts_with("Find |"), "{case}");
                    x.surfaces.find = None;
                }
                // The next composition, of the same text, goes to the front once.
                replay(
                    &mut x,
                    &[Enabled, Pre("古い", 6, 6), Clear, Commit("古い"), Clear],
                );
                for (id, port) in [(1, &one), (2, &two)] {
                    let expected = if id == here { "古い" } else { "" };
                    if x.surfaces.get_mut(id).is_some() {
                        assert_eq!(sent(&mut x, id, &port.0), expected, "{case}");
                    }
                }
                let root = if here == 0 { "古い" } else { "" };
                assert_eq!(x.shell.as_ref().unwrap().input().0, root, "{case}");
            }
        }
    }
}

#[test]
fn a_direct_commit_after_a_cancelled_composition_is_kept() {
    let (mut x, [_one, two]) = two_tabs();
    // Another text, and the same text once a key was pressed, are the user's new ones.
    for (press, text) in [(false, "新"), (true, "é")] {
        x.select_id(1);
        replay(&mut x, &[Enabled, Pre("é", 2, 2)]);
        x.select_id(2);
        replay(&mut x, &[Disabled, Enabled]);
        if press {
            replay(&mut x, &[Down("ShiftLeft", "Shift", None)]);
        }
        x.ime_input(1, Ime::Preedit(String::new(), None));
        x.ime_input(1, Ime::Commit(text.into()));
        assert_eq!(sent(&mut x, 2, &two.0), text);
    }
}

/// The frame the window draws, up to the cell it gives the input method.
fn area(x: &mut Xiu<()>, scale: f64) -> (f64, f64, f64, f64) {
    let size = (800, 600);
    let cell = CellSize {
        width: (10. * scale) as u32,
        height: (20. * scale) as u32,
    };
    let term = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let grid = Grid {
        margins: Margins::even((8. * scale) as u32),
        cell,
        rows: term.with(|s| s.term.rows()),
        cols: term.with(|s| s.term.cols()),
    };
    let cursor = x.surfaces.frame(
        true,
        true,
        0,
        &mut (),
        |_, term, look, extras| PresentedTab::new(look.identity, term, extras).cursor(term, extras),
        |_, cursor, _| cursor,
    );
    let FrameInput::Tab(Some(cursor)) = cursor else {
        panic!("no cursor")
    };
    let camera = Camera::new(size, Pose::FLAT).unwrap();
    let (at, size) = ime_area(None, Some((camera, grid)), Some(cursor)).unwrap();
    (at.x, at.y, size.width, size.height)
}

#[test]
fn candidates_open_at_the_caret_in_pixels_at_each_scale() {
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let cols = state.with(|s| s.term.cols());
    for scale in [1., 1.5, 2.] {
        // Column of the cursor, composed text, caret, the caret's cell.
        for (col, text, range, at, width) in [
            (4, "", None, 4, 1),
            (4, "ab", Some((0, 0)), 4, 1),
            (4, "ab", Some((2, 2)), 6, 1),
            (4, "かな", Some((3, 3)), 6, 2),
            (4, "かな", Some((6, 6)), 8, 1),
            (4, "a漢字b", Some((1, 7)), 5, 2),
            (4, "e\u{301}x", Some((3, 3)), 5, 1),
            (4, "かな", None, 8, 1),
            (cols - 1, "a", Some((0, 0)), cols - 1, 1),
            (cols - 1, "a", Some((1, 1)), cols - 1, 1),
            (cols - 2, "か", Some((3, 3)), cols - 1, 1),
            (cols - 3, "かな", Some((3, 3)), cols - 1, 1),
            (cols - 3, "かな漢字", Some((12, 12)), cols - 1, 1),
        ] {
            state.with(|s| {
                s.term
                    .advance(format!("\x1b[2J\x1b[3;{}H", col + 1).as_bytes())
            });
            x.ime_input(1, Ime::Preedit(text.into(), range));
            let px = |n: f64| n * scale;
            assert_eq!(
                area(&mut x, scale),
                (
                    px(8. + 10. * at as f64),
                    px(8. + 2. * 20.),
                    px(10. * width as f64),
                    px(20.)
                ),
                "{text:?} {range:?} from column {col} at {scale}"
            );
        }
    }
    // The cursor on either half of a wide character composes from its first half.
    state.with(|s| s.term.advance("\x1b[2J\x1b[3;5H漢\x1b[3;6H".as_bytes()));
    x.ime_input(1, Ime::Preedit(String::new(), None));
    assert_eq!(area(&mut x, 1.), (48., 48., 20., 20.));
    x.ime_input(1, Ime::Preedit("ab".into(), Some((1, 1))));
    assert_eq!(area(&mut x, 1.), (58., 48., 10., 20.));
}

#[test]
fn a_change_of_scale_and_a_resize_move_the_composition_and_keep_it_whole() {
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    state.with(|s| s.term.advance(b"\x1b[1;1H0123456789"));
    replay(&mut x, &[Enabled, Pre("かな", 3, 3)]);
    assert_eq!(area(&mut x, 1.), (8. + 120., 8., 20., 20.));
    // ScaleFactorChanged reflows the console, and Resized follows it.
    x.reflow(None);
    assert_eq!(area(&mut x, 1.5), (12. + 180., 12., 30., 30.));
    x.resize_tab(Some(Size::cells(8, 6).into()));
    let (left, top, width, height) = area(&mut x, 2.);
    assert_eq!((left, top, width, height), (16. + 80., 16. + 40., 40., 40.));
    assert!(x.composing);
    replay(&mut x, &[Pre("かな", 6, 6), Clear, Commit("仮名"), Clear]);
    assert_eq!(sent(&mut x, 1, &h.writes), "仮名");
}

#[test]
fn the_fields_give_the_caret_of_their_composition() {
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    let line = |x: &Xiu<()>, find: bool| match x.surfaces.fields(60, x.pointer.focus) {
        (None, Some(text), Some(xiu_render::Caret::Find(at))) if find => (text, at),
        (Some(text), None, Some(xiu_render::Caret::Address(at))) if !find => (text, at),
        other => panic!("{other:?}"),
    };
    for find in [true, false] {
        if find {
            x.open_find()
        } else {
            x.ask_address()
        }
        x.ime_input(1, Ime::Commit("ab".into()));
        press(&mut x, &stroke("ArrowLeft", "ArrowLeft"));
        for (range, shown) in [
            (Some((0, 0)), "a|かなb"),
            (Some((3, 3)), "aか|なb"),
            (Some((3, 6)), "aか|なb"),
            (Some((6, 6)), "aかな|b"),
            (None, "aかな|b"),
        ] {
            x.ime_input(1, Ime::Preedit("かな".into(), range));
            let (text, at) = line(&x, find);
            assert!(text.contains(shown), "{range:?}: {text}");
            assert_eq!(text[at..].chars().next(), Some('|'), "{range:?}: {text}");
        }
        replay(&mut x, &[Clear, Commit("仮名")]);
        let (text, at) = line(&x, find);
        assert!(text.contains("a仮名|b"), "{text}");
        assert!(text[at..].starts_with("|b"));
        x.surfaces.find = None;
        x.surfaces.address = None;
    }
    assert_eq!(sent(&mut x, 1, &h.writes), "");
}

/// Both fields open: the prompt has the keys. Its caret wins over the terminal's cursor.
#[test]
fn the_field_being_edited_places_the_candidates() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    assert_eq!(x.surfaces.fields(60, x.pointer.focus).2, None);
    x.open_find();
    x.ask_address();
    x.ime_input(1, Ime::Preedit("か".into(), Some((3, 3))));
    let (prompt, bar, caret) = x.surfaces.fields(60, x.pointer.focus);
    assert!(bar.unwrap().starts_with("Find |"));
    let at = prompt.unwrap().find('|').unwrap();
    assert_eq!(caret, Some(xiu_render::Caret::Address(at)));
    let field = xiu_core::menu::Rect {
        x: 90,
        y: 6,
        width: 15,
        height: 30,
    };
    let cursor = xiu_core::shell::Cursor {
        row: 2,
        col: 3,
        width: 1,
    };
    let grid = Grid {
        margins: Margins::even(8),
        cell: CellSize {
            width: 15,
            height: 30,
        },
        rows: 6,
        cols: 20,
    };
    let shown = Some((Camera::new((400, 300), Pose::FLAT).unwrap(), grid));
    let place = |field| {
        let (at, size) = ime_area(field, shown, Some(cursor)).unwrap();
        (at.x, at.y, size.width, size.height)
    };
    assert_eq!(place(Some(field)), (90., 6., 15., 30.));
    assert_eq!(place(None), (53., 68., 15., 30.));
}

#[test]
fn the_line_shells_cursor_follows_the_input_methods_caret() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.select_id(ROOT);
    let col = |x: &Xiu<()>| x.shell.as_ref().unwrap().view().cursor.unwrap().col;
    let start = col(&x);
    for (range, cells) in [
        (Some((0, 6)), 0),
        (Some((3, 3)), 2),
        (Some((6, 6)), 4),
        (None, 4),
    ] {
        x.ime_input(1, Ime::Preedit("かな".into(), range));
        assert_eq!(col(&x), start + cells, "{range:?}");
    }
}

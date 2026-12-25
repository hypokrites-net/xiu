//! The strings of `xterm-256color` that programs rely on, against the bytes Xiu sends and understands. Written by hand
//! from terminfo(5) and XTerm Control Sequences. No terminfo database is read here.

use xiu_term::cell::{Color, flags};
use xiu_term::input::Mods;
use xiu_term::key_event::RawKey;
use xiu_term::{Config, CursorShape, Event, TabKind, Term, ViewerAction};

const SMKX: &str = "\x1b[?1h\x1b=";
const RMKX: &str = "\x1b[?1l\x1b>";

/// Name, key, bytes under normal and under application cursor keys. The entry holds the last ones, because programs
/// send `smkx` first.
const KEYS: &[(&str, &str, &str, &str)] = &[
    ("kcuu1", "ArrowUp", "\x1b[A", "\x1bOA"),
    ("kcud1", "ArrowDown", "\x1b[B", "\x1bOB"),
    ("kcuf1", "ArrowRight", "\x1b[C", "\x1bOC"),
    ("kcub1", "ArrowLeft", "\x1b[D", "\x1bOD"),
    ("khome", "Home", "\x1b[H", "\x1bOH"),
    ("kend", "End", "\x1b[F", "\x1bOF"),
    ("kich1", "Insert", "\x1b[2~", "\x1b[2~"),
    ("kdch1", "Delete", "\x1b[3~", "\x1b[3~"),
    ("kpp", "PageUp", "\x1b[5~", "\x1b[5~"),
    ("knp", "PageDown", "\x1b[6~", "\x1b[6~"),
    ("kbs", "Backspace", "\x7f", "\x7f"),
    ("kf1", "F1", "\x1bOP", "\x1bOP"),
    ("kf2", "F2", "\x1bOQ", "\x1bOQ"),
    ("kf3", "F3", "\x1bOR", "\x1bOR"),
    ("kf4", "F4", "\x1bOS", "\x1bOS"),
    ("kf5", "F5", "\x1b[15~", "\x1b[15~"),
    ("kf6", "F6", "\x1b[17~", "\x1b[17~"),
    ("kf7", "F7", "\x1b[18~", "\x1b[18~"),
    ("kf8", "F8", "\x1b[19~", "\x1b[19~"),
    ("kf9", "F9", "\x1b[20~", "\x1b[20~"),
    ("kf10", "F10", "\x1b[21~", "\x1b[21~"),
    ("kf11", "F11", "\x1b[23~", "\x1b[23~"),
    ("kf12", "F12", "\x1b[24~", "\x1b[24~"),
];

/// The names of the keys with Shift. Other modifiers change the 2 only: kUP3 is Alt, kUP5 Ctrl, and kf25, kf37, kf49
/// and kf61 begin the function keys with Ctrl, Ctrl+Shift, Alt and Alt+Shift.
const SHIFTED: &[(&str, &str, &str)] = &[
    ("kUP", "ArrowUp", "\x1b[1;2A"),
    ("kDN", "ArrowDown", "\x1b[1;2B"),
    ("kRIT", "ArrowRight", "\x1b[1;2C"),
    ("kLFT", "ArrowLeft", "\x1b[1;2D"),
    ("kHOM", "Home", "\x1b[1;2H"),
    ("kEND", "End", "\x1b[1;2F"),
    ("kIC", "Insert", "\x1b[2;2~"),
    ("kDC", "Delete", "\x1b[3;2~"),
    ("kPRV", "PageUp", "\x1b[5;2~"),
    ("kNXT", "PageDown", "\x1b[6;2~"),
    ("kf13", "F1", "\x1b[1;2P"),
    ("kf14", "F2", "\x1b[1;2Q"),
    ("kf15", "F3", "\x1b[1;2R"),
    ("kf16", "F4", "\x1b[1;2S"),
    ("kf17", "F5", "\x1b[15;2~"),
    ("kf18", "F6", "\x1b[17;2~"),
    ("kf19", "F7", "\x1b[18;2~"),
    ("kf20", "F8", "\x1b[19;2~"),
    ("kf21", "F9", "\x1b[20;2~"),
    ("kf22", "F10", "\x1b[21;2~"),
    ("kf23", "F11", "\x1b[23;2~"),
    ("kf24", "F12", "\x1b[24;2~"),
];

/// Name, key, the text on the key, bytes under the application keypad with NumLock off.
const KEYPAD: &[(&str, &str, &str, &str)] = &[
    ("kent", "NumpadEnter", "\r", "\x1bOM"),
    ("kpADD", "NumpadAdd", "+", "\x1bOk"),
    ("kpSUB", "NumpadSubtract", "-", "\x1bOm"),
    ("kpMUL", "NumpadMultiply", "*", "\x1bOj"),
    ("kpDIV", "NumpadDivide", "/", "\x1bOo"),
];

/// The keypad's other keys: the text with NumLock, and the key of [`KEYS`] whose bytes they send without it. The
/// entry has SS3 strings here (ka1 is `SS3 w`), which Xiu leaves out on purpose.
const KEYPAD_MOVES: &[(&str, &str, &str, &str)] = &[
    ("ka1", "Numpad7", "7", "khome"),
    ("ka2", "Numpad8", "8", "kcuu1"),
    ("ka3", "Numpad9", "9", "kpp"),
    ("kb1", "Numpad4", "4", "kcub1"),
    ("kb3", "Numpad6", "6", "kcuf1"),
    ("kc1", "Numpad1", "1", "kend"),
    ("kc2", "Numpad2", "2", "kcud1"),
    ("kc3", "Numpad3", "3", "knp"),
    ("kpZRO", "Numpad0", "0", "kich1"),
    ("kpDOT", "NumpadDecimal", ".", "kdch1"),
];

fn term(cols: usize, rows: usize) -> Term {
    let mut t = Term::new(Config {
        cols,
        rows,
        programs_may_blink: true,
        ..Config::default()
    });
    t.keyboard_owner(true);
    t
}

fn press(t: &mut Term, key: RawKey<'_>) -> String {
    let press = RawKey {
        pressed: true,
        ..key
    };
    let bytes = t.pty_key(0, &press);
    let release = RawKey {
        pressed: false,
        ..key
    };
    assert_eq!(t.pty_key(0, &release), b"", "the release of {}", key.code);
    String::from_utf8(bytes).unwrap()
}

fn named(key: &str) -> RawKey<'_> {
    RawKey {
        code: key,
        logical: key,
        ..RawKey::default()
    }
}

/// The four settings of cursor keys and keypad: the bytes, and which of the two is in application mode.
const KEY_MODES: [(&str, bool, bool); 4] = [
    (RMKX, false, false),
    (SMKX, true, true),
    ("\x1b[?1h\x1b>", true, false),
    ("\x1b[?1l\x1b=", false, true),
];

#[test]
fn keys_send_the_strings_of_the_entry() {
    let mut t = term(80, 24);
    for (modes, app_cursor, _) in KEY_MODES {
        t.advance(modes.as_bytes());
        for &(name, key, normal, application) in KEYS {
            let want = if app_cursor { application } else { normal };
            assert_eq!(press(&mut t, named(key)), want, "{name} after {modes:?}");
        }
        for &(name, key, shifted) in SHIFTED {
            for m in 1..8u8 {
                let mods = Mods {
                    shift: m & 1 != 0,
                    alt: m & 2 != 0,
                    ctrl: m & 4 != 0,
                };
                let want = shifted.replace(";2", &format!(";{}", m + 1));
                let sent = press(&mut t, RawKey { mods, ..named(key) });
                assert_eq!(sent, want, "{name} with {mods:?} after {modes:?}");
            }
        }
        let mods = Mods {
            shift: true,
            ..Mods::NONE
        };
        let back = RawKey {
            mods,
            ..named("Tab")
        };
        assert_eq!(press(&mut t, back), "\x1b[Z", "kcbt after {modes:?}");
    }
}

#[test]
fn keypad_sends_the_strings_of_the_entry_without_numlock() {
    let mut t = term(80, 24);
    for (modes, app_cursor, app_keypad) in KEY_MODES {
        t.advance(modes.as_bytes());
        let mut send = |code, logical, numlock| {
            let key = RawKey {
                code,
                logical,
                numlock,
                ..RawKey::default()
            };
            press(&mut t, key)
        };
        for &(name, code, text, application) in KEYPAD {
            let logical = if text == "\r" { "Enter" } else { text };
            let want = if app_keypad { application } else { text };
            let off = Some(false);
            assert_eq!(send(code, logical, off), want, "{name} after {modes:?}");
            // None: the window of a Linux desktop does not know
            for numlock in [Some(true), None] {
                assert_eq!(send(code, logical, numlock), text, "{name}, {numlock:?}");
            }
        }
        for &(name, code, text, same) in KEYPAD_MOVES {
            let &(_, logical, normal, application) = KEYS.iter().find(|k| k.0 == same).unwrap();
            let want = if app_cursor { application } else { normal };
            for off in [Some(false), None] {
                assert_eq!(send(code, logical, off), want, "{name} after {modes:?}");
            }
            for on in [Some(true), None] {
                assert_eq!(send(code, text, on), text, "{name} with NumLock");
            }
        }
        let begin = if app_cursor { "\x1bOE" } else { "\x1b[E" };
        assert_eq!(send("Numpad5", "Clear", None), begin, "after {modes:?}");
    }
}

/// The screen as text. `.` is a cell that was erased in the pen's background, which the entry promises (`bce`).
fn picture(t: &Term) -> Vec<String> {
    let cell = |c: &xiu_term::cell::Cell| match c.char().unwrap() {
        ' ' if c.is_erased_blank() && c.bg == Color::indexed(1) => '.',
        ' ' => '?',
        ch => ch,
    };
    (0..t.rows())
        .map(|r| t.row_cells(r).iter().map(cell).collect())
        .collect()
}

/// Five full rows of six letters, the cursor on row 3 and column 3 (`o`), and a red background from there on.
fn letters() -> Term {
    let mut t = term(6, 5);
    t.advance(b"abcdefghijklmnopqrstuvwxyzABCD\x1b[3;3H\x1b[41m");
    t
}

/// Name and values, bytes, the rows after them, the cursor's row and column from 0. terminfo leaves the column after
/// `il` and `dl` open: Xiu goes to the first, as a VT220. `ind` and `ri` scroll at the margins only.
const SCREEN: &str = r"
cup 4 1        | \E[5;2H                     | abcdef ghijkl mnopqr stuvwx yzABCD | 4 1
home           | \E[H                        | abcdef ghijkl mnopqr stuvwx yzABCD | 0 0
cr             | \r                          | abcdef ghijkl mnopqr stuvwx yzABCD | 2 0
cub1           | \b                          | abcdef ghijkl mnopqr stuvwx yzABCD | 2 1
cud1, ind      | \n                          | abcdef ghijkl mnopqr stuvwx yzABCD | 3 2
cuf1           | \E[C                        | abcdef ghijkl mnopqr stuvwx yzABCD | 2 3
cuu1           | \E[A                        | abcdef ghijkl mnopqr stuvwx yzABCD | 1 2
ri             | \EM                         | abcdef ghijkl mnopqr stuvwx yzABCD | 1 2
sc, home, rc   | \E7\E[H\E8                  | abcdef ghijkl mnopqr stuvwx yzABCD | 2 2
csr 1 3        | \E[2;4r                     | abcdef ghijkl mnopqr stuvwx yzABCD | 0 0
el             | \E[K                        | abcdef ghijkl mn.... stuvwx yzABCD | 2 2
el1            | \E[1K                       | abcdef ghijkl ...pqr stuvwx yzABCD | 2 2
ed             | \E[J                        | abcdef ghijkl mn.... ...... ...... | 2 2
clear          | \E[H\E[2J                   | ...... ...... ...... ...... ...... | 0 0
ech 3          | \E[3X                       | abcdef ghijkl mn...r stuvwx yzABCD | 2 2
ich 2          | \E[2@                       | abcdef ghijkl mn..op stuvwx yzABCD | 2 2
dch 2          | \E[2P                       | abcdef ghijkl mnqr.. stuvwx yzABCD | 2 2
dch1           | \E[P                        | abcdef ghijkl mnpqr. stuvwx yzABCD | 2 2
il 2           | \E[2L                       | abcdef ghijkl ...... ...... mnopqr | 2 0
il1            | \E[L                        | abcdef ghijkl ...... mnopqr stuvwx | 2 0
dl 2           | \E[2M                       | abcdef ghijkl yzABCD ...... ...... | 2 0
dl1            | \E[M                        | abcdef ghijkl stuvwx yzABCD ...... | 2 0
indn 2         | \E[2S                       | mnopqr stuvwx yzABCD ...... ...... | 2 2
rin 2          | \E[2T                       | ...... ...... abcdef ghijkl mnopqr | 2 2
cup 4 0, ind   | \E[5;1H\n                   | ghijkl mnopqr stuvwx yzABCD ...... | 4 0
home, ri       | \E[H\EM                     | ...... abcdef ghijkl mnopqr stuvwx | 0 0
csr, cup, ind  | \E[2;4r\E[4;1H\n            | abcdef mnopqr stuvwx ...... yzABCD | 3 0
csr, cup, ri   | \E[2;4r\E[2;1H\EM           | abcdef ...... ghijkl mnopqr yzABCD | 1 0
csr, cup, il1  | \E[2;4r\E[3;1H\E[L          | abcdef ghijkl ...... mnopqr yzABCD | 2 0
csr, cup, dl1  | \E[2;4r\E[3;1H\E[M          | abcdef ghijkl stuvwx ...... yzABCD | 2 0
rep - 3        | -\E[2b                      | abcdef ghijkl mn---r stuvwx yzABCD | 2 5
smcup          | \E[?1049h\E[22;0;0t         | ...... ...... ...... ...... ...... | 2 2
smcup, rmcup   | \E[?1049h\E[22;0;0t\E[Hxyz\E[?1049l\E[23;0;0t | abcdef ghijkl mnopqr stuvwx yzABCD | 2 2
";

#[test]
fn output_strings_change_the_screen_as_the_entry_says() {
    for line in SCREEN.trim().lines() {
        let row: Vec<&str> = line.split('|').map(str::trim).collect();
        let [name, bytes, rows, cursor] = row[..] else {
            panic!("{line}")
        };
        let bytes = bytes
            .replace(r"\E", "\x1b")
            .replace(r"\b", "\x08")
            .replace(r"\r", "\r")
            .replace(r"\n", "\n");
        let mut t = letters();
        t.advance(bytes.as_bytes());
        assert_eq!(picture(&t).join(" "), rows, "{name}");
        let (row, col) = (t.cursor().row, t.cursor().col);
        assert_eq!(format!("{row} {col}"), cursor, "{name}");
        assert_eq!(t.unsupported().count(), 0, "{name}");
    }
}

/// `rep` has a budget. A wide row takes more than its own bytes pay for: the rest comes from what was saved up.
#[test]
fn rep_fills_the_rows_of_a_wide_screen_again_and_again() {
    let mut t = term(240, 50);
    for fill in "-=".repeat(5).chars() {
        for row in 1..=50 {
            t.advance(format!("\x1b[{row};1H{fill}\x1b[239b").as_bytes());
        }
        let full = fill.to_string().repeat(240);
        assert!(t.screen_lines().iter().all(|l| *l == full));
    }
}

#[test]
fn rendition_strings_change_the_next_characters() {
    let one_line = 1 << flags::UL_SHIFT;
    let (default, colour) = (Color::DEFAULT, Color::indexed);
    // name and value, SGR and the one that ends it (0 for none), the next character's style and colours
    for (name, on, off, style, fg, bg) in [
        ("bold", "1", 0, flags::BOLD, default, default),
        ("dim", "2", 0, flags::FAINT, default, default),
        ("sitm", "3", 23, flags::ITALIC, default, default),
        ("smul", "4", 24, one_line, default, default),
        ("blink", "5", 0, flags::BLINK, default, default),
        ("rev", "7", 0, flags::INVERSE, default, default),
        ("smso", "7", 27, flags::INVERSE, default, default),
        ("invis", "8", 0, flags::INVISIBLE, default, default),
        ("smxx", "9", 29, flags::STRIKE, default, default),
        ("setaf 1", "31", 0, 0, colour(1), default),
        ("setaf 9", "91", 0, 0, colour(9), default),
        ("setaf 123", "38;5;123", 0, 0, colour(123), default),
        ("setab 2", "42", 0, 0, default, colour(2)),
        ("setab 10", "102", 0, 0, default, colour(10)),
        ("setab 200", "48;5;200", 0, 0, default, colour(200)),
    ] {
        let mut t = term(8, 1);
        // op ends the colours, sgr0 everything
        let end = match off {
            0 => String::new(),
            n => format!("\x1b[{n}m"),
        };
        t.advance(format!("\x1b[{on}ma{end}\x1b[39;49mb\x1b(B\x1b[mc").as_bytes());
        let cells = t.row_cells(0);
        let seen = |i: usize| (cells[i].flags & flags::STYLE, cells[i].fg, cells[i].bg);
        assert_eq!(seen(0), (style, fg, bg), "{name}");
        let left = if off == 0 { style } else { 0 };
        assert_eq!(seen(1), (left, default, default), "{name}, then its end");
        assert_eq!(seen(2), (0, default, default), "{name}, then sgr0");
    }
}

#[test]
fn cursor_bell_and_title_strings() {
    let mut t = term(8, 2);
    let seen = |t: &Term| (t.modes().cursor_visible, t.modes().blink);
    t.advance(b"\x1b[?25l");
    assert!(!seen(&t).0, "civis");
    t.advance(b"\x1b[?12;25h");
    assert_eq!(seen(&t), (true, true), "cvvis");
    t.advance(b"\x1b[?25l\x1b[?12l\x1b[?25h");
    assert_eq!(seen(&t), (true, false), "cnorm");
    t.take_events();
    t.advance(b"\x07");
    assert_eq!(t.take_events(), [Event::Bell], "bel");
    // tsr and fsl, of the entries with a status line, put it in the title
    t.advance(b"\x1b]0;status\x07");
    assert_eq!(t.title(), "status");
    assert_eq!(t.take_events(), [Event::Title("status".into())]);
    assert_eq!(t.screen_lines(), ["", ""]);
}

/// What XTGETTCAP answers for one name: None is its "no".
fn capability(t: &mut Term, name: &str) -> Option<String> {
    let hex = |s: &str| s.bytes().map(|b| format!("{b:02X}")).collect::<String>();
    t.advance(format!("\x1bP+q{}\x1b\\", hex(name)).as_bytes());
    let reply = String::from_utf8(t.take_replies()).unwrap();
    if reply == "\x1bP0+r\x1b\\" {
        return None;
    }
    let value = reply
        .strip_prefix(&format!("\x1bP1+r{}=", hex(name)))
        .and_then(|s| s.strip_suffix("\x1b\\"))
        .unwrap_or_else(|| panic!("{name}: {reply:?}"));
    let bytes = (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
        .collect();
    Some(String::from_utf8(bytes).unwrap())
}

#[test]
fn xtgettcap_answers_with_the_strings_of_the_entry() {
    let mut t = term(8, 2);
    assert_eq!(
        capability(&mut t, "Ms"),
        None,
        "the user has not allowed it"
    );
    t.allow_clipboard(true);
    for (name, value) in [
        ("TN", "xterm-256color"),
        ("name", "xterm-256color"),
        ("Co", "256"),
        ("colors", "256"),
        ("RGB", "8"),
        ("Ms", "\x1b]52;%p1%s;%p2%s\x07"),
        ("Ss", "\x1b[%p1%d q"),
        ("Se", "\x1b[2 q"),
    ] {
        assert_eq!(capability(&mut t, name).as_deref(), Some(value), "{name}");
    }
    // the keys have their strings, but a program that asks for them keeps its own entry's
    let keys = KEYS.iter().map(|k| k.0).chain(SHIFTED.iter().map(|k| k.0));
    for name in keys.chain(["cup", "setaf", "smkx", "tsr", "ms", "SS", "Cs", "Smulx", ""]) {
        assert_eq!(capability(&mut t, name), None, "{name}");
    }
    // the next program in the tab asks the user again
    t.restart_session(TabKind::Program);
    assert_eq!(capability(&mut t, "Ms"), None);
}

/// A program that sends back what it was told gets what it was promised.
#[test]
fn the_strings_xtgettcap_gives_are_understood() {
    let mut t = term(8, 2);
    t.allow_clipboard(true);
    let shape = capability(&mut t, "Ss").unwrap();
    for (n, want) in [
        (1, (CursorShape::Block, true)),
        (4, (CursorShape::Underline, false)),
        (5, (CursorShape::Bar, true)),
    ] {
        t.advance(shape.replace("%p1%d", &n.to_string()).as_bytes());
        assert_eq!(t.cursor_style(), want, "Ss {n}");
    }
    let end = capability(&mut t, "Se").unwrap();
    t.advance(end.as_bytes());
    assert_eq!(t.cursor_style(), (CursorShape::Block, false), "Se");
    let copy = capability(&mut t, "Ms").unwrap();
    t.take_events();
    t.advance(
        copy.replace("%p1%s", "c")
            .replace("%p2%s", "eA==")
            .as_bytes(),
    );
    let copied = Event::Viewer(ViewerAction::Clipboard("x".into()));
    assert_eq!(t.take_events(), [copied], "Ms");
}

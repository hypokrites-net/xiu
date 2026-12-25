//! Execute the wire examples in the inventory without invoking a terminfo tool.
use std::collections::BTreeSet;
use xiu_term::cell::{Color, flags};
use xiu_term::{Charset, Config, CursorShape, Event, MouseMode, Term, ViewerAction};

fn decode(s: &str) -> String {
    s.replace("\\E", "\x1b")
        .replace("\\a", "\x07")
        .replace("\\005", "\x05")
        .replace("\\b", "\x08")
        .replace("\\t", "\t")
        .replace("\\r", "\r")
        .replace("\\n", "\n")
}

// Keep an independent name set so deleting or duplicating a row fails the test.
fn probes(section: &str, names: &str) -> Vec<(&'static str, String, &'static str)> {
    let mut missing: BTreeSet<_> = names.split_whitespace().collect();
    let rows = include_str!("../../../docs/CAPABILITIES.md")
        .split_once(section)
        .unwrap()
        .1
        .lines()
        .skip_while(|l| !l.starts_with("| Name | Bytes |"))
        .skip(2)
        .take_while(|l| l.starts_with("| "))
        .map(|l| {
            let mut fields = l.split('|').skip(1).map(str::trim);
            let name = fields.next().unwrap();
            assert!(missing.remove(name), "unexpected probe {name}");
            (name, decode(fields.next().unwrap()), fields.next().unwrap())
        })
        .collect();
    assert!(missing.is_empty(), "missing {missing:?}");
    rows
}

fn screen() -> Term {
    let mut t = Term::new(Config {
        cols: 16,
        rows: 5,
        version: "1.2".into(),
        programs_may_blink: true,
        ..Config::default()
    });
    t.advance(b"A\r\nB\r\nabcdef\r\nD\r\nE\x1b[3;3H");
    t
}

#[test]
fn output_effects() {
    let names =
        "bel cr cub1 cud1 ind nel ri ht cbt hts tbc home cup hpa vpa cub cuf cuf1 cuu cuu1 cud
        sc rc csr indn rin clear ed el el1 E3 ech ich dch dch1 il il1 dl dl1 rep smacs rmacs
        bold dim sitm ritm smul rmul blink rev smso rmso invis smxx rmxx sgr sgr0 setaf setab
        op initc oc Cs Cr Ms civis cnorm cvvis Ss Se flash smam rmam smir rmir smkx rmkx
        smcup rmcup is2 rs2 rs1 BE BD fe fd XM u7 u9 RV XR XTGETTCAP mgc smglp smgrp smglr";
    for (name, bytes, _) in probes("## Output probes", names) {
        let mut t = screen();
        let palette = t.palette(2);
        let cursor_color = t.default_colors().2;
        let setup = match name {
            "rc" => "\x1b[H\x1b7\x1b[3;3H",
            "ri" => "\x1b[H",
            "E3" => "\x1b[S",
            "rmacs" => "\x1b(0",
            "ritm" => "\x1b[3m",
            "rmul" => "\x1b[4m",
            "rmso" => "\x1b[7m",
            "rmxx" => "\x1b[9m",
            "sgr0" => "\x1b(0\x1b[1m",
            "op" => "\x1b[31;42m",
            "oc" => "\x1b]4;2;#123456\x07",
            "Cr" => "\x1b]12;#123456\x07",
            "cnorm" => "\x1b[?12h\x1b[?25l",
            "cvvis" => "\x1b[?12;25l",
            "Se" => "\x1b[5 q",
            "smam" => "\x1b[?7l",
            "rmir" => "\x1b[4h",
            "rmkx" => "\x1b[?1h\x1b=",
            "mgc" => "\x1b[?69h\x1b[2;6s\x1b[3;3H",
            "rmcup" => "\x1b]2;old\x07\x1b[?1049h\x1b[22;0;0t\x1b]2;new\x07\x1b[H",
            "smcup" => "\x1b]2;old\x07",
            "is2" | "rs2" => "\x1b[1m\x1b[4h\x1b=",
            "BD" => "\x1b[?2004h",
            "fd" => "\x1b[?1004h",
            _ => "",
        };
        t.advance(setup.as_bytes());
        if name == "E3" {
            assert_eq!(t.scrollback().len(), 1);
        }
        if name == "flash" {
            let (on, off) = bytes.split_at(5);
            t.advance(on.as_bytes());
            assert!(t.modes().reverse);
            t.advance(off.as_bytes());
        } else {
            t.advance(bytes.as_bytes());
        }
        let c = *t.cursor();
        let m = *t.modes();
        let pos = (c.row, c.col);
        let lines = t.screen_lines();
        let f = c.pen.flags;
        let ul = 1 << flags::UL_SHIFT;
        let reply = t.take_replies();
        let ok = match name {
            "bel" => t.take_events() == [Event::Bell],
            "cr" | "cbt" | "cub" => pos == (2, 0),
            "cub1" => pos == (2, 1),
            "cud1" | "ind" => pos == (3, 2),
            "nel" => pos == (3, 0),
            "ri" => lines[..2] == ["", "A"],
            "ht" => pos == (2, 8),
            "hts" | "tbc" => {
                t.advance(b"\r\t");
                t.cursor().col == if name == "hts" { 2 } else { 15 }
            }
            "home" | "rc" => pos == (0, 0),
            "cup" => pos == (3, 5),
            "hpa" => pos == (2, 5),
            "vpa" => pos == (3, 2),
            "cuf" => pos == (2, 4),
            "cuf1" => pos == (2, 3),
            "cuu" => pos == (0, 2),
            "cuu1" => pos == (1, 2),
            "cud" => pos == (4, 2),
            "sc" => {
                t.advance(b"\x1b[H\x1b8");
                *t.cursor() == c && pos == (2, 2)
            }
            "csr" => {
                t.advance(b"\x1bP$qr\x1b\\");
                pos == (0, 0) && t.take_replies() == b"\x1bP1$r2;4r\x1b\\"
            }
            "indn" => lines == ["abcdef", "D", "E", "", ""],
            "rin" => lines == ["", "", "A", "B", "abcdef"],
            "clear" => {
                pos == (0, 0) && lines.iter().all(String::is_empty) && t.scrollback().len() == 5
            }
            "ed" => lines == ["A", "B", "ab", "", ""],
            "el" => lines == ["A", "B", "ab", "D", "E"],
            "el1" => lines[2] == "   def",
            "E3" => t.scrollback().is_empty() && lines[0] == "B",
            "ech" => lines[2] == "ab  ef",
            "ich" => lines[2] == "ab  cdef",
            "dch" => lines[2] == "abef",
            "dch1" => lines[2] == "abdef",
            "il" => lines[2..] == ["", "", "abcdef"],
            "il1" => lines[2..] == ["", "abcdef", "D"],
            "dl" => lines[2..] == ["E", "", ""],
            "dl1" => lines[2..] == ["D", "E", ""],
            "rep" => lines[2] == "abxxxf",
            "smacs" => {
                t.advance(b"q");
                c.g[0] == Charset::Graphics && t.screen_lines()[2] == "ab─def"
            }
            "rmacs" => c.g[0] == Charset::Ascii,
            "bold" => f == flags::BOLD,
            "dim" => f == flags::FAINT,
            "sitm" => f == flags::ITALIC,
            "smul" => f == ul,
            "blink" => f == flags::BLINK,
            "rev" | "smso" => f == flags::INVERSE,
            "invis" => f == flags::INVISIBLE,
            "smxx" => f == flags::STRIKE,
            "ritm" | "rmul" | "rmso" | "rmxx" => f == 0,
            "sgr" => {
                c.g[0] == Charset::Graphics
                    && f == flags::BOLD
                        | flags::FAINT
                        | ul
                        | flags::INVERSE
                        | flags::BLINK
                        | flags::INVISIBLE
            }
            "sgr0" => c.g[0] == Charset::Ascii && f == 0,
            "setaf" => c.pen.fg == Color::indexed(123),
            "setab" => c.pen.bg == Color::indexed(123),
            "op" => c.pen.fg == Color::DEFAULT && c.pen.bg == Color::DEFAULT,
            "initc" => t.palette(2) == [255, 0, 127],
            "oc" => t.palette(2) == palette,
            "Cs" => t.default_colors().2 == [18, 52, 86],
            "Cr" => t.default_colors().2 == cursor_color,
            "Ms" => t.take_events() == [Event::Viewer(ViewerAction::Clipboard("x".into()))],
            "civis" => !m.cursor_visible,
            "cnorm" => m.cursor_visible && !m.blink,
            "cvvis" => m.cursor_visible && m.blink,
            "Ss" => t.cursor_style() == (CursorShape::Bar, true),
            "Se" => t.cursor_style() == (CursorShape::Block, false),
            "flash" => !m.reverse,
            "smam" => m.autowrap,
            "rmam" => !m.autowrap,
            "smir" => m.insert,
            "rmir" => !m.insert,
            "smkx" => m.app_cursor && m.app_keypad,
            "rmkx" => !m.app_cursor && !m.app_keypad,
            "smcup" => {
                t.advance(b"\x1b]2;new\x07\x1b[23;0;0t");
                t.alt_screen() && lines.iter().all(String::is_empty) && t.title() == "old"
            }
            "rmcup" => {
                !t.alt_screen() && pos == (2, 2) && t.title() == "old" && lines[2] == "abcdef"
            }
            "is2" | "rs2" => !m.insert && !m.app_keypad && f == 0 && lines[2] == "abcdef",
            "rs1" => {
                pos == (0, 0) && lines.iter().all(String::is_empty) && t.scrollback().is_empty()
            }
            "BE" => m.bracketed_paste,
            "BD" => !m.bracketed_paste,
            "fe" => m.focus,
            "fd" => !m.focus,
            "XM" => {
                t.advance(b"\x1b[?1006;1000l");
                m.sgr_mouse
                    && m.mouse_mode == MouseMode::Press
                    && !t.modes().sgr_mouse
                    && t.modes().mouse_mode == MouseMode::Off
            }
            "u7" => reply == b"\x1b[3;3R",
            "u9" => reply == b"\x1b[?62;22c",
            "RV" => reply == b"\x1b[>1;277;0c",
            "mgc" | "smglp" | "smgrp" | "smglr" => {
                t.advance(b"\x1bP$qs\x1b\\\x1b[?69$p");
                let (margins, home) = match name {
                    "mgc" => ("1;16", false),
                    "smglp" => ("2;16", true),
                    "smgrp" => ("1;6", true),
                    _ => ("2;6", true),
                };
                let mode = if name == "mgc" { 2 } else { 1 };
                let want = format!("\x1bP1$r{margins}s\x1b\\\x1b[?69;{mode}$y");
                (pos == (0, 0)) == home && t.take_replies() == want.as_bytes()
            }
            "XR" => reply == b"\x1bP>|liminal-xiu(1.2)\x1b\\",
            "XTGETTCAP" => {
                reply
                    == concat!(
                        "\x1bP1+r544E=787465726D2D323536636F6C6F72\x1b\\",
                        "\x1bP1+r436F=323536\x1b\\",
                        "\x1bP1+r636F6C6F7273=323536\x1b\\",
                        "\x1bP1+r524742=38\x1b\\"
                    )
                    .as_bytes()
            }
            _ => panic!("unverified {name}"),
        };
        assert!(ok, "{name}: {lines:?} {c:?} {reply:?}");
        assert_eq!(t.unsupported().count(), 0, "{name}");
    }
}

#[test]
fn fixed_modes_report_the_same_status_after_set_and_reset() {
    let mut t = screen();
    for (modes, status) in [
        (&[3, 4, 1005, 1015, 1034, 9001][..], 4),
        (&[8, 1036, 1039][..], 3),
        (&[9999][..], 0),
    ] {
        for mode in modes {
            for action in ['h', 'l'] {
                t.advance(format!("\x1b[?{mode}{action}\x1b[?{mode}$p").as_bytes());
                assert_eq!(
                    t.take_replies(),
                    format!("\x1b[?{mode};{status}$y").as_bytes()
                );
            }
        }
    }
}

#[test]
fn ignored_sequences_preserve_screen_and_resume_printing() {
    let names = "mc0 mc4 mc5 meml memu smm rmm fixed-reset fixed-set
        unknown-ANSI unknown-DEC modifyOtherKeys
        ENQ checksum encoding move resize icon-report title-report icon notification notify iTerm2
        objects clipboard sixel APC unknown-SGR unknown-cap malformed-cap
        unknown-status";
    for (name, bytes, result) in probes("## Unsupported probes", names) {
        let mut t = screen();
        let mut control = screen();
        for term in [&mut t, &mut control] {
            term.advance(b"\x1b[31;1m");
        }
        t.advance(bytes.as_bytes());
        let reply = match result {
            "Count" | "Silent" | "Read" => String::new(),
            s if s.starts_with("\\EP") => decode(s),
            _ => panic!("unexpected result {result}"),
        };
        assert_eq!(t.take_replies(), reply.as_bytes(), "{name}");
        assert_eq!(
            t.unsupported().map(|(_, n)| *n).sum::<u64>(),
            u64::from(result == "Count"),
            "{name}"
        );
        assert_eq!(
            t.counts().clipboard_reads_refused,
            u64::from(result == "Read"),
            "{name}"
        );
        assert!(t.take_events().is_empty(), "{name}");
        for suffix in ["", "界!\x1b[c"] {
            t.advance(suffix.as_bytes());
            control.advance(suffix.as_bytes());
            assert_eq!(t.modes(), control.modes(), "{name}");
            assert_eq!(t.cursor(), control.cursor(), "{name}");
            assert_eq!(t.dump(), control.dump(), "{name}");
            for row in 0..control.rows() {
                assert_eq!(t.row_cells(row), control.row_cells(row), "{name}");
            }
            assert_eq!(t.take_replies(), control.take_replies(), "{name}");
        }
    }
}

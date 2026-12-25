use super::*;
use crate::Config;

fn replay(setup: &[u8], mut check: impl FnMut(&mut Term)) {
    for chunk in [setup.len().max(1), 1] {
        let mut term = Term::new(Config::default());
        term.keyboard_owner(true);
        for bytes in setup.chunks(chunk) {
            term.advance(bytes);
        }
        check(&mut term);
    }
}

// In xterm parameter order, from no modifiers through Shift+Alt+Ctrl.
fn raw<'a>(code: &'a str, logical: &'a str, param: u8) -> RawKey<'a> {
    RawKey {
        code,
        logical,
        pressed: true,
        mods: Mods {
            shift: (param - 1) & 1 != 0,
            alt: (param - 1) & 2 != 0,
            ctrl: (param - 1) & 4 != 0,
        },
        ..Default::default()
    }
}

#[test]
fn modify_other_keys_levels_and_formats() {
    // Decimal entries are the key codes to report. Other entries are literal bytes.
    let cases = [
        (
            "KeyA",
            "a",
            "A",
            ["a", "A", "97", "65", "\x01", "\x01", "97", "65"],
            ["a", "65", "97", "65", "97", "65", "97", "65"],
        ),
        (
            "Space",
            "Space",
            "Space",
            [" ", " ", "32", "32", "\0", "\0", "32", "32"],
            [" ", "32", "32", "32", "32", "32", "32", "32"],
        ),
        (
            "Slash",
            "/",
            "?",
            ["/", "?", "47", "63", "\x1f", "63", "47", "63"],
            ["/", "?", "47", "63", "47", "63", "47", "63"],
        ),
        (
            "Tab",
            "Tab",
            "Tab",
            ["\t", "\x1b[Z", "9", "9", "9", "9", "9", "9"],
            ["\t", "9", "9", "9", "9", "9", "9", "9"],
        ),
        (
            "Enter",
            "Enter",
            "Enter",
            ["\r", "13", "13", "13", "13", "13", "13", "13"],
            ["\r", "13", "13", "13", "13", "13", "13", "13"],
        ),
        (
            "Backspace",
            "Backspace",
            "Backspace",
            [
                "\x7f", "\x7f", "\x1b\x7f", "\x1b\x7f", "\x08", "\x08", "\x1b\x08", "\x1b\x08",
            ],
            ["\x7f", "8", "8", "8", "\x08", "8", "8", "8"],
        ),
        (
            "Escape",
            "Escape",
            "Escape",
            ["\x1b", "\x1b", "27", "27", "\x1b", "\x1b", "27", "27"],
            ["\x1b", "27", "27", "27", "27", "27", "27", "27"],
        ),
    ];
    replay(b"\x1b[?1h", |term| {
        for (code, plain, shifted, user, program) in cases {
            for (level, outputs) in [(1, user), (2, program)] {
                for csi_u in [false, true] {
                    term.set_modify_other_keys(level, csi_u);
                    for (index, output) in outputs.iter().enumerate() {
                        let param = index as u8 + 1;
                        let key = raw(code, if index % 2 == 0 { plain } else { shifted }, param);
                        let expected = match output.parse::<u32>() {
                            Ok(n) if csi_u => format!("\x1b[{n};{param}u"),
                            Ok(n) => format!("\x1b[27;{param};{n}~"),
                            Err(_) => output.to_string(),
                        };
                        assert_eq!(
                            term.pty_key(0, &key),
                            expected.as_bytes(),
                            "{code} level={level} param={param} csi_u={csi_u}"
                        );
                    }
                }
            }
        }
    });
}

#[test]
fn ordinary_keys_use_layout_text_and_preserve_control_aliases() {
    replay(b"\x1b[?1h", |term| {
        for (level, key, expected) in [
            (1, raw("Digit1", "1", 5), "\x1b[27;5;49~"),
            (1, raw("Digit2", "2", 5), "\0"),
            (1, raw("Digit3", "3", 5), "\x1b"),
            (1, raw("Digit3", "#", 6), "\x1b[27;6;35~"),
            (1, raw("Minus", "_", 6), "\x1b[27;6;95~"),
            (1, raw("Digit6", "^", 6), "\x1e"),
            (1, raw("BracketLeft", "[", 5), "\x1b"),
            (1, raw("BracketLeft", "{", 6), "\x1b"),
            (1, raw("Backquote", "\u{60}", 5), "\0"),
            (2, raw("Digit3", "3", 5), "\x1b[27;5;51~"),
            (2, raw("Digit2", "@", 2), "@"),
            (2, raw("Digit6", "^", 2), "^"),
            (2, raw("Minus", "_", 2), "_"),
            (2, raw("Digit2", "@", 4), "\x1b[27;4;64~"),
            (2, raw("KeyA", "ф", 5), "\x1b[27;5;1092~"),
            (
                2,
                RawKey {
                    altgr: true,
                    text: Some("€"),
                    ..raw("KeyE", "e", 7)
                },
                "€",
            ),
            (
                2,
                RawKey {
                    text: Some("\x03"),
                    ..raw("KeyC", "c", 5)
                },
                "\x1b[27;5;99~",
            ),
            (0, raw("KeyC", "c", 5), "\x03"),
        ] {
            term.set_modify_other_keys(level, false);
            let (bytes, interrupt) = term.pty_key_with_interrupt(0, &key);
            assert_eq!(bytes, expected.as_bytes(), "{key:?}");
            assert_eq!(interrupt, key.code == "KeyC");
        }
    });
}

#[test]
fn shift_uses_the_selected_layout_to_identify_the_key() {
    replay(b"\x1b[?1h", |term| {
        term.set_modify_other_keys(2, false);
        let key = RawKey {
            unshifted: Some("2"),
            ..raw("KeyQ", "@", 2)
        };
        assert_eq!(term.pty_key(0, &key), b"@");
        term.keyboard_restore(Layout::Us);
        assert_eq!(term.pty_key(0, &key), b"\x1b[27;2;81~");
    });
}

#[test]
fn dedicated_sequences_are_independent_of_modify_other_keys() {
    replay(b"\x1b[?1h\x1b=", |term| {
        for param in 1..=8 {
            for (code, logical) in [
                ("ArrowUp", "ArrowUp"),
                ("Home", "Home"),
                ("End", "End"),
                ("Insert", "Insert"),
                ("Delete", "Delete"),
                ("PageUp", "PageUp"),
                ("PageDown", "PageDown"),
                ("F1", "F1"),
                ("F12", "F12"),
                ("Numpad1", "1"),
                ("NumpadEnter", "Enter"),
                ("Numpad8", "ArrowUp"),
            ] {
                let key = raw(code, logical, param);
                term.set_modify_other_keys(0, false);
                let legacy = term.pty_key(0, &key);
                for level in [1, 2] {
                    for csi_u in [false, true] {
                        term.set_modify_other_keys(level, csi_u);
                        assert_eq!(term.pty_key(0, &key), legacy, "{key:?}");
                    }
                }
            }
        }
    });
}

#[test]
fn kitty_wins_until_popped_and_only_kitty_reports_releases() {
    for (setup, press, repeat, release) in [
        ("\x1b[>3u", "\x1b[97;6u", "\x1b[97;6:2u", "\x1b[97;6:3u"),
        ("\x1b[>8u", "\x1b[97;6u", "\x1b[97;6u", ""),
        ("\x1b[>3u\x1b[<u", "\x1b[27;6;65~", "\x1b[27;6;65~", ""),
        ("\x1b[?2l", "\x01", "\x01", ""),
    ] {
        replay(setup.as_bytes(), |term| {
            term.set_modify_other_keys(2, false);
            let key = raw("KeyA", "A", 6);
            assert_eq!(term.pty_key(0, &key), press.as_bytes());
            assert_eq!(
                term.pty_key(
                    0,
                    &RawKey {
                        repeat: true,
                        ..key
                    }
                ),
                repeat.as_bytes()
            );
            assert_eq!(
                term.pty_key(
                    0,
                    &RawKey {
                        pressed: false,
                        ..key
                    }
                ),
                release.as_bytes()
            );
        });
    }
}

#[test]
fn a_program_sets_queries_and_resets_modify_other_keys() {
    for (setup, bytes, answer) in [
        ("", "\x01", "\x1b[>4;0m"),
        ("\x1b[>4;2m", "\x1b[27;5;97~", "\x1b[>4;2m"),
        ("\x1b[>4;1m", "\x01", "\x1b[>4;1m"),
        ("\x1b[>4;2m\x1b[>4;3m", "\x1b[27;5;97~", "\x1b[>4;2m"),
        ("\x1b[>4;2m\x1b[>1;0m", "\x1b[27;5;97~", "\x1b[>4;2m"),
        ("\x1b[>4;2m\x1b[>4m", "\x01", "\x1b[>4;0m"),
        ("\x1b[>4;2m\x1b[>4n", "\x01", "\x1b[>4;0m"),
        ("\x1b[>4;2m\x1bc", "\x01", "\x1b[>4;0m"),
    ] {
        replay(format!("{setup}\x1b[?4m").as_bytes(), |term| {
            assert_eq!(term.take_replies(), answer.as_bytes(), "{setup:?}");
            assert_eq!(
                term.pty_key(0, &raw("KeyA", "a", 5)),
                bytes.as_bytes(),
                "{setup:?}"
            );
        });
    }
}

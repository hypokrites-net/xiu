//! Keys that PSReadLine tells apart and the limits of win32-input-mode, with no live PTY.

use xiu_term::{
    Config, TabKind, Term,
    input::Mods,
    key_event::{RawKey, Win32State},
    keyboard::Activity,
    layout::Layout,
};

fn terminal(kind: TabKind) -> Term {
    let mut term = Term::new(Config {
        kind,
        ..Default::default()
    });
    term.keyboard_owner(true);
    term
}

fn conpty() -> Term {
    let mut term = terminal(TabKind::ConptyInbox);
    term.advance(b"\x1b[?9001h");
    term
}

fn down<'a>(code: &'a str, logical: &'a str, scan: u32) -> RawKey<'a> {
    RawKey {
        code,
        logical,
        scan: Some(scan),
        pressed: true,
        ..Default::default()
    }
}

fn up(key: RawKey<'_>) -> RawKey<'_> {
    RawKey {
        pressed: false,
        text: None,
        ..key
    }
}

const CTRL: Mods = Mods {
    ctrl: true,
    ..Mods::NONE
};
const SHIFT: Mods = Mods {
    shift: true,
    ..Mods::NONE
};

#[test]
fn private_mode_is_negotiated_per_transport_and_ris_requires_a_fresh_set() {
    let mut con = terminal(TabKind::ConptyInbox);
    let mut unix = terminal(TabKind::Program);
    let enter = down("Enter", "Enter", 28);
    let report = |t: &mut Term| {
        t.advance(b"\x1b[?9001$p");
        t.take_replies()
    };
    assert_eq!(report(&mut con), b"\x1b[?9001;2$y");
    assert_eq!(con.pty_key(0, &enter), b"\r");
    for t in [&mut con, &mut unix] {
        t.advance(b"\x1b[9001h\x1b[?900");
        assert!(!t.modes().win32_input);
        t.advance(b"1;1004h");
        assert!(t.modes().focus);
    }
    assert_eq!(report(&mut unix), b"\x1b[?9001;4$y");
    assert_eq!(unix.pty_key(0, &enter), b"\r");
    assert_eq!(report(&mut con), b"\x1b[?9001;1$y");
    assert!(con.pty_key(1, &up(enter)).is_empty());
    assert_eq!(con.pty_key(1, &enter), b"\x1b[13;28;13;1;0;1_");
    con.advance(b"\x1b[?9001l");
    assert_eq!(report(&mut con), b"\x1b[?9001;2$y");
    assert!(con.pty_key(1, &up(enter)).is_empty());
    assert_eq!(con.pty_key(1, &enter), b"\r");
    con.advance(b"\x1b[?9001h\x1bc");
    assert_eq!(report(&mut con), b"\x1b[?9001;2$y");
    con.advance(b"\x1b[?9001h");
    assert_eq!(report(&mut con), b"\x1b[?9001;1$y");
}

#[test]
fn psreadline_records_match_both_edges_and_each_repeat() {
    let mut t = conpty();
    for (key, record) in [
        (
            RawKey {
                mods: SHIFT,
                ..down("Enter", "Enter", 28)
            },
            "13;28;13;1;16;1",
        ),
        (
            RawKey {
                mods: CTRL,
                ..down("Enter", "Enter", 28)
            },
            "13;28;10;1;8;1",
        ),
        (
            RawKey {
                mods: CTRL,
                ..down("Backspace", "Backspace", 14)
            },
            "8;14;127;1;8;1",
        ),
        (
            RawKey {
                mods: CTRL,
                text: Some("\0"),
                ..down("Space", "Space", 57)
            },
            "32;57;32;1;8;1",
        ),
    ] {
        for repeat in [false, true] {
            assert_eq!(
                t.pty_key(0, &RawKey { repeat, ..key }),
                format!("\x1b[{record}_").as_bytes()
            );
        }
        let release = record.replace(";1;", ";0;");
        assert_eq!(
            t.pty_key(0, &up(key)),
            format!("\x1b[{release}_").as_bytes()
        );
        assert!(t.pty_key(0, &up(key)).is_empty());
    }
}

#[test]
fn records_keep_enhanced_scans_modifier_sides_locks_and_utf16() {
    let mut t = conpty();
    let right = RawKey {
        win32: Some(Win32State {
            right_ctrl: true,
            scroll_lock: true,
            ..Default::default()
        }),
        mods: Mods {
            ctrl: true,
            alt: true,
            shift: true,
        },
        caps: true,
        numlock: Some(true),
        ..down("ArrowRight", "ArrowRight", 0xe04d)
    };
    assert_eq!(t.pty_key(0, &right), b"\x1b[39;77;0;1;502;1_");
    let left_alt = RawKey {
        win32: Some(Win32State {
            virtual_key: 81,
            left_alt: true,
            left_ctrl: true,
            ..Default::default()
        }),
        altgr: true,
        ..down("KeyQ", "@", 16)
    };
    assert_eq!(t.pty_key(0, &left_alt), b"\x1b[81;16;64;1;10;1_");
    let key = RawKey {
        text: Some("😃"),
        win32: Some(Win32State {
            virtual_key: 186,
            ..Default::default()
        }),
        ..down("Semicolon", "😃", 39)
    };
    assert_eq!(
        t.pty_key(0, &key),
        b"\x1b[186;39;55357;1;0;1_\x1b[186;39;56835;1;0;1_"
    );
    let pad = down("Numpad4", "4", 75);
    assert_eq!(t.pty_key(0, &pad), b"\x1b[100;75;52;1;0;1_");
    assert_eq!(
        t.pty_key(
            0,
            &RawKey {
                logical: "ArrowLeft",
                ..pad
            }
        ),
        b"\x1b[37;75;0;1;0;1_"
    );
    let shift = RawKey {
        mods: SHIFT,
        ..down("ShiftRight", "Shift", 54)
    };
    assert_eq!(t.pty_key(0, &shift), b"\x1b[16;54;0;1;16;1_");
    assert_eq!(
        t.pty_key(
            0,
            &RawKey {
                mods: Mods::NONE,
                ..up(shift)
            }
        ),
        b"\x1b[16;54;0;0;0;1_"
    );
}

#[test]
fn mapped_letters_dead_composition_and_owner_loss_resolve_once() {
    let mut t = conpty();
    t.keyboard_restore(Layout::German);
    let y = RawKey {
        mods: CTRL,
        ..down("KeyY", "y", 21)
    };
    assert_eq!(t.pty_key(0, &y), b"\x1b[90;21;26;1;8;1_");
    assert_eq!(
        t.pty_key(
            0,
            &RawKey {
                mods: Mods::NONE,
                ..up(y)
            }
        ),
        b"\x1b[90;21;26;0;0;1_"
    );
    let q = RawKey {
        altgr: true,
        win32: Some(Win32State {
            virtual_key: 81,
            ..Default::default()
        }),
        ..down("KeyQ", "q", 16)
    };
    assert_eq!(t.pty_key(0, &q), b"\x1b[81;16;64;1;9;1_");
    t.keyboard_restore(Layout::UsInternational);
    let quote = down("Quote", "'", 40);
    let e = RawKey {
        win32: Some(Win32State {
            virtual_key: 69,
            ..Default::default()
        }),
        ..down("KeyE", "e", 18)
    };
    assert!(t.pty_key(0, &quote).is_empty());
    assert!(t.pty_key(0, &up(quote)).is_empty());
    assert_eq!(t.pty_key(0, &e), b"\x1b[69;18;233;1;0;1_");
    assert!(t.pty_key(0, &quote).is_empty());
    t.keyboard_owner(false);
    assert!(t.pty_key(0, &e).is_empty());
    t.keyboard_owner(true);
    assert!(t.pty_key(0, &up(e)).is_empty());
    assert_eq!(t.pty_key(0, &e), b"\x1b[69;18;101;1;0;1_");
}

#[test]
fn scanner_shows_the_negotiated_bytes_but_still_honors_qq_and_ctrl_c() {
    let mut t = conpty();
    let q = down("KeyQ", "q", 16);
    let ctrl_c = RawKey {
        mods: CTRL,
        ..down("KeyC", "c", 46)
    };
    let wire = t.pty_key(0, &q);
    let hex: String = wire.iter().map(|byte| format!("{byte:02x}")).collect();
    t.keyboard_command(0, "keyscan");
    assert!(t.pty_key(0, &q).is_empty());
    let reply = String::from_utf8(t.take_replies()).unwrap();
    assert!(reply.starts_with(&format!("#xiu-keyboard-v1 event {hex} ")));
    assert!(t.pty_key(0, &up(q)).is_empty());
    assert_eq!(t.keyboard_activity(0), Activity::Scan);
    assert!(t.pty_key(0, &q).is_empty());
    assert_eq!(t.keyboard_activity(0), Activity::Idle);
    t.keyboard_command(1, "keyscan");
    assert_eq!(t.pty_key_with_interrupt(1, &ctrl_c), (Vec::new(), false));
    assert_eq!(t.keyboard_activity(1), Activity::Idle);
    assert_eq!(
        t.pty_key_with_interrupt(2, &ctrl_c),
        (b"\x1b[67;46;3;1;8;1_".to_vec(), true)
    );
}

#[test]
fn a_replacement_transport_cannot_inherit_consent_parser_bytes_or_mode() {
    let mut t = conpty();
    t.keyboard_restore(Layout::German);
    let y = down("KeyY", "y", 21);
    assert_eq!(t.pty_key(0, &y), b"\x1b[90;21;122;1;0;1_");
    t.restart_session(TabKind::ConptyInbox);
    assert!(!t.modes().win32_input);
    assert!(t.pty_key(0, &up(y)).is_empty());
    t.advance(b"\x1b[?9001h");
    assert!(t.pty_key(0, &up(y)).is_empty());
    t.advance(b"\x1b]20463;xiu-keyboard;1;scan\x07\x1b[5n\x1b]52;c;YQ==\x07\x1b]0;discard");
    let old = t.keyboard_pending(0).unwrap();
    t.restart_session(TabKind::Program);
    assert_eq!(t.keyboard_saved_layout(), Layout::German);
    assert!(t.keyboard_pending(0).is_none());
    assert!(t.take_events().is_empty() && t.take_replies().is_empty());
    t.advance(b"\x1b[?9001h");
    assert!(!t.modes().win32_input);
    t.restart_session(TabKind::ConptyInbox);
    assert!(!t.modes().win32_input);
    t.advance(b"\x1b[?9001h\x1b]20463;xiu-keyboard;1;scan\x07");
    assert!(t.modes().win32_input);
    assert_ne!(t.keyboard_pending(0).unwrap(), old);
    t.keyboard_answer(0, old, true);
    assert_eq!(t.keyboard_activity(0), Activity::Idle);
}

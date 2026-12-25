//! Exercise the trusted editor and the untrusted OSC reader, without a window or PTY.

use std::num::NonZeroU16;
use xiu_term::key_event::RawKey;
use xiu_term::{
    Config, TabKind, Term, input,
    keyboard::{APPROVAL_MS, Activity, Request, SCAN_MS, ScanEvent, TEST_MS},
    layout::Layout,
};

#[test]
fn the_pty_and_scanner_use_identical_layout_and_terminal_mode_bytes() {
    fn raw<'a>(code: &'a str, logical: &'a str) -> RawKey<'a> {
        RawKey {
            code,
            logical,
            pressed: true,
            ..Default::default()
        }
    }
    let mut t = owner();
    let up = raw("ArrowUp", "ArrowUp");
    let key_y = raw("KeyY", "y");
    let ctrl_y = RawKey {
        mods: input::Mods {
            ctrl: true,
            ..Default::default()
        },
        ..key_y
    };
    let altgr_q = RawKey {
        mods: input::Mods {
            ctrl: true,
            alt: true,
            ..Default::default()
        },
        altgr: true,
        ..raw("KeyQ", "q")
    };
    let space = raw("Space", "Space");
    let cyrillic = RawKey {
        mods: input::Mods {
            ctrl: true,
            ..Default::default()
        },
        ..raw("KeyA", "ф")
    };
    for (layout, modes, key, expected) in [
        ("system", b"".as_slice(), up, b"\x1b[A".as_slice()),
        ("system", b"\x1b[?1h", up, b"\x1bOA"),
        ("system", b"", cyrillic, b"\x01"),
        ("system", b"", space, b" "),
        (
            "system",
            b"",
            RawKey {
                mods: input::Mods {
                    ctrl: true,
                    ..Default::default()
                },
                text: Some("\0"),
                ..space
            },
            b"\0",
        ),
        ("system", b"\x1b[?1l", raw("Numpad5", "Clear"), b"\x1b[E"),
        (
            "system",
            b"",
            RawKey {
                text: Some("日本"),
                ..raw("Unidentified", "")
            },
            "日本".as_bytes(),
        ),
        (
            "system",
            b"\x1b=",
            RawKey {
                numlock: Some(false),
                ..raw("NumpadAdd", "+")
            },
            b"\x1bOk",
        ),
        ("german", b"", key_y, b"z"),
        ("german", b"", ctrl_y, b"\x1a"),
        ("german", b"", altgr_q, b"@"),
    ] {
        t.keyboard_command(0, &format!("keymap set {layout}"));
        t.advance(modes);
        let ordinary = t.pty_key(1, &key);
        assert_eq!(ordinary, expected, "{layout} {key:?}");
        t.keyboard_command(2, "keyscan");
        assert!(t.pty_key(3, &key).is_empty());
        let reply = String::from_utf8(t.take_replies()).unwrap();
        let hex: String = ordinary.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(reply.split_whitespace().nth(2), Some(hex.as_str()));
        assert!(
            t.pty_key(
                4,
                &RawKey {
                    pressed: false,
                    ..key
                }
            )
            .is_empty()
        );
        assert!(t.take_replies().starts_with(b"#xiu-keyboard-v1 event - "));
        t.keyboard_release();
    }
    t.keyboard_owner(false);
    assert!(t.pty_key(5, &up).is_empty());
}

/// kitty flag 2 carries the window's repeat and release edges to the program; without it, nothing on release.
#[test]
fn kitty_event_types_follow_the_raw_key_edges() {
    let mut t = owner();
    let a = RawKey {
        code: "KeyA",
        logical: "a",
        text: Some("a"),
        pressed: true,
        ..Default::default()
    };
    let held = RawKey { repeat: true, ..a };
    let up = RawKey {
        pressed: false,
        text: None,
        ..a
    };
    let enter_up = RawKey {
        code: "Enter",
        logical: "Enter",
        pressed: false,
        ..Default::default()
    };
    t.advance(b"\x1b[>1u");
    assert_eq!(t.pty_key(1, &a), b"a");
    assert_eq!(t.pty_key(2, &held), b"a");
    assert!(t.pty_key(3, &up).is_empty());
    t.advance(b"\x1b[>3u");
    t.advance(b"\x1b[?u");
    assert_eq!(t.take_replies(), b"\x1b[?3u");
    assert_eq!(t.pty_key(4, &a), b"a");
    assert_eq!(t.pty_key(5, &held), b"\x1b[97;1:2u");
    assert_eq!(t.pty_key(6, &up), b"\x1b[97;1:3u");
    assert!(t.pty_key(7, &enter_up).is_empty());
}

#[test]
fn a_pending_dead_key_does_not_cross_a_layout_or_input_owner_change() {
    let mut t = owner();
    t.keyboard_command(0, "keymap set us-international");
    let accent = RawKey {
        code: "Quote",
        logical: "'",
        pressed: true,
        ..Default::default()
    };
    let e = RawKey {
        code: "KeyE",
        logical: "e",
        pressed: true,
        ..Default::default()
    };
    assert!(t.pty_key(1, &accent).is_empty());
    let release = t.resolve_key(
        2,
        &RawKey {
            pressed: false,
            ..accent
        },
    );
    assert!(release.scan.result.starts_with("dead "));
    assert_eq!(t.pty_key(3, &e), "é".as_bytes());
    t.pty_key(4, &accent);
    let back = RawKey {
        code: "Backspace",
        logical: "Backspace",
        pressed: true,
        ..Default::default()
    };
    assert!(t.pty_key(5, &back).is_empty()); // cancel accent without deleting text
    assert_eq!(t.pty_key(6, &e), b"e");
    t.pty_key(7, &accent);
    t.keyboard_owner(false);
    t.keyboard_owner(true);
    assert_eq!(t.pty_key(8, &e), b"e");
    t.pty_key(9, &accent);
    t.keyboard_command(10, "keymap set us");
    assert_eq!(t.pty_key(11, &e), b"e");
}

#[test]
fn restoring_a_saved_preference_during_a_trial_or_scan_keeps_the_lease() {
    let mut t = owner();
    t.keyboard_command(0, "keymap test german");
    t.keyboard_restore(Layout::Colemak);
    assert_eq!(t.keyboard_layout(1), Layout::German);
    assert_eq!(t.keyboard_activity(1), Activity::Test);
    let y = RawKey {
        code: "KeyY",
        logical: "y",
        pressed: true,
        ..Default::default()
    };
    assert!(t.pty_key(2, &y).is_empty());
    assert!(t.take_replies().starts_with(b"#xiu-keyboard-v1 done 7a "));
    assert_eq!(t.keyboard_layout(3), Layout::Colemak);
    t.keyboard_command(4, "keyscan");
    t.keyboard_restore(Layout::Dvorak);
    assert_eq!(t.keyboard_activity(5), Activity::Scan);
    assert_eq!(t.keyboard_layout(5), Layout::Dvorak);
}

fn owner() -> Term {
    let mut t = Term::new(Config::default());
    t.keyboard_owner(true);
    t
}

fn key(code: &str, text: &str, bytes: &[u8]) -> ScanEvent {
    ScanEvent {
        physical: code.into(),
        scancode: Some(30),
        pressed: true,
        result: text.into(),
        bytes: bytes.into(),
        ..Default::default()
    }
}

#[test]
fn keymap_commands_leave_other_replies_in_order() {
    let mut t = owner();
    t.advance(b"\x1b[5n");
    assert_eq!(t.keyboard_command(0, "keymap").as_deref(), Some("system"));
    let list = t.keyboard_command(0, "keymap list").unwrap();
    for layout in Layout::ALL {
        assert!(list.split_whitespace().any(|name| name == layout.name()));
        let command = format!("keymap set {}", layout.name());
        assert_eq!(
            t.keyboard_command(0, &command).as_deref(),
            Some(layout.name())
        );
        assert_eq!(t.keyboard_saved_layout(), layout);
    }
    assert_eq!(t.take_replies(), b"\x1b[0n");
    let saved = t.keyboard_saved_layout();
    t.keyboard_command(0, "keymap set bogus\x07");
    assert_eq!(t.keyboard_saved_layout(), saved);
    assert_eq!(t.keyboard_command(0, "keymaps"), None);
}

#[test]
fn preview_can_confirm_revert_expire_or_lose_the_owner() {
    let mut t = owner();
    let german = Layout::parse("german").unwrap();
    let enter = key("Enter", "", b"\r");
    t.keyboard_command(0, "keymap test german");
    assert_eq!(t.keyboard_activity(1), Activity::Test);
    assert_eq!(t.keyboard_layout(1), german);
    assert_eq!(t.keyboard_saved_layout(), Layout::System);
    t.keyboard_event(2, &key("KeyY", "z", b"z"));
    assert_eq!(t.keyboard_layout(3), Layout::System);
    t.keyboard_command(4, "keymap test german");
    assert!(t.keyboard_tick(4 + TEST_MS).is_some());
    assert_eq!(t.keyboard_layout(4 + TEST_MS), Layout::System);
    t.keyboard_command(20_000, "keymap test german");
    t.keyboard_event(20_001, &enter);
    assert_eq!(t.keyboard_saved_layout(), german);
    t.keyboard_command(20_002, "keymap test us");
    t.keyboard_owner(false);
    assert_eq!(t.keyboard_activity(20_003), Activity::Idle);
    assert_eq!(t.keyboard_layout(20_003), german);
}

#[test]
fn keyscan_formats_the_encoded_press_and_empty_release_and_restores_input() {
    let mut t = owner();
    t.advance(b"\x1b[?1h");
    let up = input::KeyInput::plain(input::Key::Named(input::Named::Up));
    let bytes = input::encode_key(&up, &t.input_modes()).unwrap();
    let mut event = key("ArrowUp", "", &bytes);
    event.binding = Some("viins: up-line-or-history".into());
    assert!(
        t.keyboard_command(5, "keyscan")
            .unwrap()
            .contains("Scanning")
    );
    let press = t.keyboard_event(6, &event).unwrap();
    for detail in [
        "press",
        "ArrowUp",
        "0x1e",
        "mods=none",
        "bytes=\"^[OA\"",
        "hex=1b4f41",
        "viins: up-line-or-history",
    ] {
        assert!(press.contains(detail), "{detail}: {press}");
    }
    event.pressed = false;
    event.scancode = None;
    event.bytes.clear();
    let release = t.keyboard_event(7, &event).unwrap();
    assert!(release.contains("release physical=ArrowUp scancode=unavailable"));
    assert!(release.contains("bytes=\"\""));
    let mut q = key("KeyQ", "q", b"q");
    t.keyboard_event(8, &q);
    q.repeat = true;
    t.keyboard_event(9, &q);
    assert_eq!(t.keyboard_activity(9), Activity::Scan);
    q.repeat = false;
    t.keyboard_event(10, &q);
    assert_eq!(t.keyboard_event(11, &q), None);
    t.keyboard_command(12, "keyscan");
    t.keyboard_event(13, &key("KeyC", "c", &[3]));
    assert_eq!(t.keyboard_activity(14), Activity::Idle);
}

#[test]
fn shell_protocol_accepts_only_complete_versioned_requests_for_an_owner() {
    let mut t = Term::new(Config::default());
    let on = b"\x1b]20463;xiu-keyboard;1;scan\x1b\\";
    t.advance(on);
    assert!(t.take_replies().is_empty());
    t.keyboard_owner(true);
    for byte in &on[..on.len() - 2] {
        t.advance_at(20, &[*byte]);
    }
    assert!(t.take_replies().is_empty());
    t.advance_at(20, b"\x1b\\");
    assert!(t.take_replies().is_empty());
    let question = t.keyboard_pending(20).unwrap();
    t.keyboard_answer(21, question, true);
    assert!(t.take_replies().starts_with(b"#xiu-keyboard-v1 scan - "));
    let event = key("KeyA", "a", b"a");
    assert!(t.keyboard_input(22, &event));
    let reply = t.take_replies();
    assert!(reply.starts_with(b"#xiu-keyboard-v1 event 61 "));
    assert!(reply.ends_with(b"\r"));
    t.advance_at(23, b"\x1b]20463;xiu-keyboard;1;off\x07");
    assert!(!t.keyboard_input(24, &event));
    assert!(t.take_replies().is_empty()); // off cannot enter the next prompt
    t.advance(b"\x1b]20463;xiu-keyboard;9;scan\x07\x1b]20463;other;1;scan\x07");
    assert_eq!(t.keyboard_activity(25), Activity::Idle);
}

#[test]
fn keyboard_boundary_rejects_split_requests_and_accepts_fresh_ones() {
    let scan = b"\x1b]20463;xiu-keyboard;1;scan\x07";
    for job in [false, true] {
        for split in 1..scan.len() {
            let mut t = owner();
            t.keyboard_foreground(1);
            t.advance(&scan[..split]);
            if job {
                t.keyboard_foreground(2);
            } else {
                t.keyboard_owner(false);
                t.keyboard_owner(true);
            }
            t.advance(&scan[split..]);
            assert_eq!(t.keyboard_pending(0), None, "job={job} split={split}");
            assert!(t.take_replies().is_empty());
            t.advance(scan);
            let fresh = t.keyboard_pending(1).unwrap();
            t.keyboard_answer(2, fresh, true);
            assert_eq!(t.keyboard_activity(2), Activity::Scan);
        }
    }
}

#[test]
fn keyboard_boundary_tracks_the_escape_that_interrupts_an_osc() {
    let scan = b"\x1b]20463;xiu-keyboard;1;scan\x07";
    for job in [false, true] {
        for split in [1, 0] {
            let mut t = owner();
            t.keyboard_foreground(1);
            t.advance(b"\x1b]2;unfinished");
            t.advance(&scan[..split]);
            if job {
                t.keyboard_foreground(2);
            } else {
                t.keyboard_owner(false);
                t.keyboard_owner(true);
            }
            t.advance(&scan[split..]);
            assert_eq!(t.keyboard_activity(0), Activity::Idle);
            assert!(t.take_replies().is_empty());
            // Only an ESC received after the change can start a new request.
            if split == 1 {
                assert_eq!(t.keyboard_pending(0), None, "job={job}");
                t.advance(scan);
            }
            let ticket = t.keyboard_pending(1).unwrap();
            assert_eq!(ticket.request, Request::Scan);
            t.keyboard_answer(2, ticket, true);
            assert_eq!(t.keyboard_activity(2), Activity::Scan);
        }
    }
}

#[test]
fn keyboard_boundary_revokes_capture_and_only_private_replies() {
    for job in [false, true] {
        let mut t = owner();
        t.keyboard_foreground(1);
        t.advance(b"\x1b[5n\x1b]20463;xiu-keyboard;1;scan\x07");
        let scan = t.keyboard_pending(0).unwrap();
        t.keyboard_answer(1, scan, true);
        t.advance(b"\x1b[5n");
        let a = key("KeyA", "a", b"a");
        assert!(t.keyboard_input(2, &a));
        t.advance(b"\x1b[5n");
        if job {
            t.keyboard_foreground(2);
        } else {
            t.keyboard_owner(false);
            t.keyboard_owner(true);
        }
        assert_eq!(t.take_replies(), b"\x1b[0n\x1b[0n\x1b[0n");
        assert!(!t.keyboard_input(3, &a));
    }
}

#[test]
fn osc_never_captures_or_saves_a_layout_without_host_approval() {
    for (wire, request) in [
        ("scan", Request::Scan),
        ("test;german", Request::Test(Layout::German)),
        ("set;german", Request::Set(Layout::German)),
    ] {
        let mut t = owner();
        t.keyboard_foreground(1);
        t.advance_at(
            1,
            format!("\x1b]20463;xiu-keyboard;1;{wire}\x07").as_bytes(),
        );
        let question = t.keyboard_pending(2).unwrap();
        assert_eq!(question.request, request);
        assert!(t.take_replies().is_empty());
        t.advance_at(3, b"\x1b]20463;xiu-keyboard;1;confirm\x07\x1b]20463;xiu-keyboard;1;keep\x07\x1b]20463;xiu-keyboard;1;renew\x07");
        assert_eq!(t.keyboard_activity(3), Activity::Idle);
        assert_eq!(t.keyboard_layout(3), Layout::System);
        assert_eq!(t.keyboard_saved_layout(), Layout::System);
        assert!(!t.keyboard_input(4, &key("KeyA", "a", b"a")));
        assert_eq!(t.keyboard_pending(4), Some(question));
        t.keyboard_answer(5, question, false);
        t.keyboard_answer(6, question, true);
        assert_eq!(t.keyboard_activity(6), Activity::Idle);
        assert_eq!(t.keyboard_layout(6), Layout::System);
        assert_eq!(t.keyboard_pending(6), None);
    }
}

#[test]
fn output_cannot_confirm_even_an_approved_layout_test() {
    let mut t = owner();
    t.advance_at(1, b"\x1b]20463;xiu-keyboard;1;test;german\x07");
    let test = t.keyboard_pending(2).unwrap();
    t.keyboard_answer(3, test, true);
    assert_eq!(t.keyboard_layout(4), Layout::German);
    t.advance_at(5, b"\x1b]20463;xiu-keyboard;1;confirm\x07");
    assert_eq!(t.keyboard_saved_layout(), Layout::System);
    assert_eq!(t.keyboard_activity(6), Activity::Idle);
    let confirm = t.keyboard_pending(6).unwrap();
    assert_eq!(confirm.request, Request::Confirm(Layout::German));
    t.keyboard_answer(7, confirm, true);
    assert_eq!(t.keyboard_saved_layout(), Layout::German);
}

#[test]
fn approval_is_single_use_and_bound_to_the_live_request() {
    let mut t = owner();
    let scan = b"\x1b]20463;xiu-keyboard;1;scan\x07";
    t.advance_at(1, scan);
    let stale = t.keyboard_pending(1).unwrap();
    let mut other = owner();
    other.advance_at(1, scan);
    other.keyboard_answer(2, stale, true);
    assert_eq!(other.keyboard_activity(2), Activity::Idle);
    t.advance_at(2, scan);
    t.keyboard_answer(3, stale, true);
    assert_eq!(t.keyboard_activity(3), Activity::Idle);
    let current = t.keyboard_pending(3).unwrap();
    t.keyboard_answer(4, current, true);
    assert_eq!(t.keyboard_deadline(), Some(4 + SCAN_MS));
    t.keyboard_answer(5, current, true);
    assert_eq!(t.keyboard_deadline(), Some(4 + SCAN_MS));
    for cancel in ["owner", "job", "off", "reset", "focus", "timeout"] {
        t.advance_at(6, scan);
        let ticket = t.keyboard_pending(7).unwrap();
        match cancel {
            "owner" => {
                t.keyboard_owner(false);
                t.keyboard_owner(true);
            }
            "job" => t.keyboard_foreground(2),
            "off" => t.advance_at(8, b"\x1b]20463;xiu-keyboard;1;off\x07"),
            "reset" => t.advance_at(8, b"\x1bc"),
            "focus" => t.keyboard_release(),
            _ => {}
        }
        let now = if cancel == "timeout" {
            6 + APPROVAL_MS
        } else {
            9
        };
        t.keyboard_answer(now, ticket, true);
        assert_eq!(t.keyboard_activity(now), Activity::Idle, "{cancel}");
        assert_eq!(t.keyboard_pending(now), None);
    }
}

#[test]
fn missing_cleanup_after_a_crash_expires_before_the_next_key() {
    let mut t = owner();
    t.keyboard_command(10, "keyscan");
    let a = key("KeyA", "a", b"a");
    // Raw events cannot themselves renew the dead client's lease.
    assert!(t.keyboard_input(9 + SCAN_MS, &a));
    assert!(!t.keyboard_input(10 + SCAN_MS, &a));
    // A keep with no marked foreground generation does not extend the lease.
    t.keyboard_command(40_000, "keyscan");
    t.advance_at(45_000, b"\x1b]20463;xiu-keyboard;1;keep\x07");
    assert_eq!(t.keyboard_activity(69_999), Activity::Scan);
    assert_eq!(t.keyboard_activity(70_000), Activity::Idle);
    t.keyboard_foreground(4);
    t.keyboard_command(75_001, "keyscan");
    t.keyboard_event(76_000, &a);
    assert_eq!(t.keyboard_deadline(), Some(76_000 + SCAN_MS));
    // The host entry for PTY hangup or a foreground change. Dropping the term
    // and checking a new one does not lock this: the new term was never scanning.
    t.keyboard_command(80_000, "keyscan");
    assert_eq!(t.keyboard_activity(80_000), Activity::Scan);
    t.keyboard_release();
    assert_eq!(t.keyboard_activity(80_001), Activity::Idle);
    t.keyboard_command(80_002, "keyscan");
    t.advance(b"\x1bc");
    assert_eq!(t.keyboard_activity(80_003), Activity::Idle);
}

#[test]
fn keep_and_renew_require_the_foreground_generation_that_started_the_scan() {
    let keep = b"\x1b]20463;xiu-keyboard;1;keep\x07";
    let renew = b"\x1b]20463;xiu-keyboard;1;renew\x07";
    let mut t = owner();
    // Marking the generation after the scan started does not adopt that scan.
    t.keyboard_command(40_000, "keyscan");
    t.keyboard_foreground(1);
    t.advance_at(45_000, keep);
    assert_eq!(t.keyboard_activity(69_999), Activity::Scan);
    assert_eq!(t.keyboard_activity(70_000), Activity::Idle);
    t.keyboard_foreground(1);
    t.keyboard_command(80_000, "keyscan");
    t.advance_at(90_000, keep);
    assert_eq!(t.keyboard_deadline(), Some(120_000));
    assert_eq!(t.keyboard_activity(119_999), Activity::Scan);
    assert_eq!(t.keyboard_activity(120_000), Activity::Idle);
    t.keyboard_foreground(2);
    t.keyboard_command(130_000, "keyscan");
    t.advance_at(135_000, renew);
    assert!(t.take_replies().starts_with(b"#xiu-keyboard-v1 alive "));
    assert_eq!(t.keyboard_deadline(), Some(165_000));
    t.keyboard_foreground(3);
    t.advance_at(140_000, keep);
    t.advance_at(141_000, renew);
    assert!(t.take_replies().starts_with(b"#xiu-keyboard-v1 done "));
    assert_eq!(t.keyboard_deadline(), Some(165_000));
    assert_eq!(t.keyboard_activity(164_999), Activity::Scan);
    assert_eq!(t.keyboard_activity(165_000), Activity::Idle);
}

#[test]
fn soft_reset_releases_the_keyboard_session() {
    let mut t = owner();
    t.keyboard_command(0, "keymap set german");
    t.keyboard_command(1, "keyscan");
    assert_eq!(t.keyboard_activity(2), Activity::Scan);
    t.advance(b"\x1b[!p");
    assert_eq!(t.keyboard_activity(3), Activity::Idle);
    assert_eq!(t.keyboard_saved_layout(), Layout::German);
    assert_eq!(t.keyboard_deadline(), None);
    let y = RawKey {
        code: "KeyY",
        logical: "y",
        pressed: true,
        ..Default::default()
    };
    assert_eq!(t.pty_key(4, &y), b"z");
    assert!(t.take_replies().is_empty());
    t.keyboard_command(5, "keymap test us");
    assert_eq!(t.keyboard_activity(6), Activity::Test);
    t.advance(b"\x1b[!p");
    assert_eq!(t.keyboard_activity(7), Activity::Idle);
    assert_eq!(t.keyboard_layout(7), Layout::German);
}

#[test]
fn an_unaware_vt_consumes_the_osc_without_printing_it() {
    let mut other =
        vt100::Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(20).unwrap(), 0);
    other.process(b"a\x1b]20463;xiu-keyboard;1;scan\x1b\\b");
    assert_eq!(other.screen().contents(), "ab");
}

/// kitty flag 4 takes the unshifted key from the host and the base-layout key from the physical code.
#[test]
fn kitty_alternate_keys_from_the_raw_key() {
    let mut t = owner();
    t.advance(b"\x1b[>12u");
    let shift_a = RawKey {
        code: "KeyA",
        logical: "A",
        text: Some("A"),
        unshifted: Some("a"),
        pressed: true,
        mods: input::Mods {
            shift: true,
            ..input::Mods::NONE
        },
        ..Default::default()
    };
    assert_eq!(t.pty_key(1, &shift_a), b"\x1b[97:65;2u");
    // AZERTY: the 'a' key is where Q is on a US keyboard
    let azerty_a = RawKey {
        code: "KeyQ",
        logical: "a",
        text: Some("a"),
        unshifted: Some("a"),
        pressed: true,
        ..Default::default()
    };
    assert_eq!(t.pty_key(2, &azerty_a), b"\x1b[97::113u");
    // German Shift+7 is '/': unshifted '7', on the US 7 key
    let de = RawKey {
        code: "Digit7",
        logical: "/",
        text: Some("/"),
        unshifted: Some("7"),
        ..shift_a
    };
    assert_eq!(t.pty_key(3, &de), b"\x1b[55:47;2u");
}

/// Windows names a key that its input method has taken VK_PROCESSKEY, which winit reports as a press of
/// `Process` with the key's own code (winit 0.30.13, windows/keyboard_layout.rs). The release has the
/// real name again. An X11 input method takes the press whole and leaves only the release
/// (linux/x11/event_processor.rs, `filter_event`).
#[test]
fn a_key_the_input_method_took_never_reaches_the_program_by_either_edge() {
    let modes: [(&[u8], TabKind); 4] = [
        (b"", TabKind::Program),
        (b"\x1b[>3u", TabKind::Program),
        (b"\x1b[>31u", TabKind::Program),
        (b"\x1b[?9001h", TabKind::ConptyInbox),
    ];
    for (setup, kind) in modes {
        for (code, name) in [
            ("KeyN", "n"),
            ("Numpad2", "2"),
            ("NumpadEnter", "Enter"),
            ("Enter", "Enter"),
            ("Backspace", "Backspace"),
            ("ArrowDown", "ArrowDown"),
            ("Escape", "Escape"),
            ("Space", "Space"),
        ] {
            let mut t = Term::new(Config {
                kind,
                ..Config::default()
            });
            t.keyboard_owner(true);
            t.advance(setup);
            let real = RawKey {
                code,
                scan: Some(0x31),
                logical: name,
                pressed: true,
                win32: Some(xiu_term::key_event::Win32State {
                    virtual_key: 0x4e,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let taken = RawKey {
                logical: "Process",
                ..real
            };
            let up = RawKey {
                pressed: false,
                ..real
            };
            let case = format!("{code} {:?}", String::from_utf8_lossy(setup));
            for edge in [
                taken,
                RawKey {
                    repeat: true,
                    ..taken
                },
                up,
                up,
            ] {
                assert_eq!(t.pty_key(1, &edge), b"", "{case}");
            }
            // The same key typed after the composition is the program's again.
            assert!(!t.pty_key(2, &real).is_empty(), "{case}");
        }
    }
}

/// The shell's side outlasts the question and the layout test, so that a reply cannot arrive once
/// its editor reads the line again, and renews a scan well inside its lease.
#[test]
fn the_shipped_client_waits_longer_than_each_answer_can_take() {
    let client = include_str!("../../../shell/xiu-keyboard.zeta");
    let seconds = |after: &str| -> u64 {
        let rest = client.split_once(after).expect(after).1;
        let rest = rest.split_once("timeout=").unwrap().1;
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap();
        rest[..digits].parse().unwrap()
    };
    assert!(seconds("== liminal-xiu ]]") * 1000 > APPROVAL_MS);
    assert!(seconds("test) active=1") * 1000 > TEST_MS);
    assert!(seconds("scan|alive)") * 2000 < SCAN_MS);
}

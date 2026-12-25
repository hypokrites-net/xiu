//! Golden byte streams (every byte the host is sent is pinned), the downgrade, a resize, the restore on drop
//! and the input translation.

use crate::caps::{Depth, nearest_16, push_sgr, rgb_to_256};
use crate::frame::{Cell, Frame};
use crate::input::{HostInput, mode_sync};
use crate::render::{ENTER, LEAVE, Renderer};
use crate::session::Session;
use std::cell::RefCell;
use std::rc::Rc;
use xiu_term::cell::{Color, flags};
use xiu_term::input::InputModes;
use xiu_term::{Config, CursorShape, MouseMode, Term};

fn s(b: Vec<u8>) -> String {
    String::from_utf8(b).unwrap()
}

/// 4 × 2: "hi", a bold red R, a wide 修 at the row's end, the cursor at row 2 column 2.
fn sample() -> Frame {
    let mut f = Frame::new(4, 2);
    f.put_str(0, 0, "hi");
    f.set(
        1,
        0,
        Cell::styled("R", Color::indexed(1), Color::DEFAULT, flags::BOLD),
    );
    f.set(1, 2, Cell::wide("修", Color::DEFAULT, Color::DEFAULT, 0));
    f.set(1, 3, Cell::spacer(Color::DEFAULT, Color::DEFAULT));
    f.cursor.row = 1;
    f.cursor.col = 1;
    f
}

const REPAINT: &str = "\x1b[?2026h\x1b[?25l\x1b[0m\x1b[H\x1b[2J\
hi\
\x1b[2;1H\x1b[0;1;31mR\
\x1b[2;3H\x1b[0m修\
\x1b[2;2H\x1b[1 q\x1b[?25h\x1b[?2026l";

#[test]
fn repaint_golden() {
    let mut r = Renderer::new(Depth::Truecolor);
    assert_eq!(s(r.draw(&sample())), REPAINT);
}

#[test]
fn diff_golden_colours_and_a_wide_character_replaced() {
    let mut r = Renderer::new(Depth::Truecolor);
    let first = sample();
    r.draw(&first);
    let mut next = first.clone();
    next.set(
        0,
        1,
        Cell::styled("o", Color::rgb(1, 2, 3), Color::DEFAULT, 0),
    );
    next.set(1, 2, Cell::styled("x", Color::DEFAULT, Color::DEFAULT, 0));
    next.set(1, 3, Cell::blank());
    assert_eq!(
        s(r.draw(&next)),
        "\x1b[?2026h\x1b[?25l\
\x1b[1;2H\x1b[0;38;2;1;2;3mo\
\x1b[2;3H\x1b[0mx \
\x1b[2;2H\x1b[?25h\x1b[?2026l"
    );
}

#[test]
fn diff_draws_a_new_wide_character_once_with_its_spacer() {
    let mut r = Renderer::new(Depth::Truecolor);
    let mut first = Frame::new(4, 1);
    first.put_str(0, 0, "abcd");
    r.draw(&first);
    let mut next = first.clone();
    next.set(
        0,
        1,
        Cell::wide("日", Color::DEFAULT, Color::DEFAULT, flags::INVERSE),
    );
    next.set(0, 2, Cell::spacer(Color::DEFAULT, Color::DEFAULT));
    // the cursor was left at 1;1; the wide cell drawn once, the spacer not drawn
    assert_eq!(
        s(r.draw(&next)),
        "\x1b[?2026h\x1b[?25l\x1b[1;2H\x1b[0;7m日\x1b[1;1H\x1b[?25h\x1b[?2026l"
    );
}

#[test]
fn an_unchanged_frame_sends_nothing_and_a_cursor_move_only_the_move() {
    let mut r = Renderer::new(Depth::Truecolor);
    let f = sample();
    r.draw(&f);
    assert!(r.draw(&f).is_empty());
    let mut moved = f.clone();
    moved.cursor.row = 0;
    moved.cursor.col = 0;
    assert_eq!(s(r.draw(&moved)), "\x1b[1;1H");
    moved.cursor.visible = false;
    moved.cursor.shape = CursorShape::Bar;
    moved.cursor.blink = false;
    assert_eq!(s(r.draw(&moved)), "\x1b[6 q\x1b[?25l");
}

#[test]
fn each_diff_is_against_the_frame_drawn_just_before() {
    // the renderer copies each frame into the last one's buffers: a stale copy would redraw or miss cells
    let mut r = Renderer::new(Depth::Truecolor);
    let a = sample();
    let mut b = a.clone();
    b.put_str(0, 0, "yo");
    r.draw(&a);
    let a_to_b = "\x1b[?2026h\x1b[?25l\x1b[1;1Hyo\x1b[2;2H\x1b[?25h\x1b[?2026l";
    assert_eq!(s(r.draw(&b)), a_to_b);
    assert!(r.draw(&b).is_empty());
    assert_eq!(s(r.draw(&a)), a_to_b.replace("yo", "hi"));
    assert!(r.draw(&a).is_empty());
}

#[test]
fn stored_frame_tracks_each_single_cell_change() {
    let mut r = Renderer::new(Depth::Truecolor);
    let mut a = Frame::new(4, 2);
    a.put_str(0, 0, "abcd");
    a.put_str(1, 0, "efgh");
    let mut b = a.clone();
    b.set(0, 1, Cell::styled("B", Color::DEFAULT, Color::DEFAULT, 0));
    let mut c = b.clone();
    c.set(1, 2, Cell::styled("G", Color::DEFAULT, Color::DEFAULT, 0));

    r.draw(&a);
    assert_eq!(
        s(r.draw(&b)),
        "\x1b[?2026h\x1b[?25l\x1b[1;2HB\x1b[1;1H\x1b[?25h\x1b[?2026l"
    );
    assert_eq!(
        s(r.draw(&c)),
        "\x1b[?2026h\x1b[?25l\x1b[2;3HG\x1b[1;1H\x1b[?25h\x1b[?2026l"
    );
    assert_eq!(
        s(r.draw(&a)),
        "\x1b[?2026h\x1b[?25l\x1b[1;2Hb\x1b[2;3Hg\x1b[1;1H\x1b[?25h\x1b[?2026l"
    );
    assert!(r.draw(&a).is_empty());
}

#[test]
fn a_frame_copied_over_another_equals_its_source() {
    let src = sample();
    // larger, other text, colours, style, cursor and palette: every field must be overwritten
    let mut old = Frame::new(6, 3);
    old.put_str(0, 0, "longer");
    old.set(
        1,
        0,
        Cell::styled(
            "e\u{301}",
            Color::rgb(1, 2, 3),
            Color::indexed(4),
            flags::BOLD,
        ),
    );
    old.cursor.visible = false;
    old.cursor.shape = CursorShape::Bar;
    old.palette[1] = [1, 2, 3];
    old.clone_from(&src);
    assert_eq!(old, src);
    // and smaller: the cells grow
    let mut small = Frame::new(1, 1);
    small.clone_from(&src);
    assert_eq!(small, src);
}

#[test]
fn a_size_change_repaints_from_a_cleared_screen() {
    let mut r = Renderer::new(Depth::Truecolor);
    r.draw(&sample());
    let mut small = Frame::new(3, 2);
    small.put_str(0, 0, "ab");
    assert_eq!(
        s(r.draw(&small)),
        "\x1b[?2026h\x1b[?25l\x1b[0m\x1b[H\x1b[2Jab\x1b[1;1H\x1b[?25h\x1b[?2026l"
    );
}

#[test]
fn a_term_resized_is_repainted_at_its_new_size() {
    let mut term = Term::new(Config {
        cols: 10,
        rows: 3,
        ..Default::default()
    });
    term.advance(b"abc");
    let mut r = Renderer::new(Depth::Ansi16);
    let first = s(r.draw(&Frame::from_term(&term)));
    assert!(first.contains("\x1b[2Jabc\x1b[1 q"), "{first:?}");
    term.resize(5, 2);
    let f = Frame::from_term(&term);
    assert_eq!((f.cols(), f.rows()), (5, 2));
    let second = s(r.draw(&f));
    assert!(
        second.starts_with("\x1b[?2026h\x1b[?25l\x1b[0m\x1b[H\x1b[2J"),
        "{second:?}"
    );
    assert!(second.contains("abc"));
}

#[test]
fn a_term_frame_keeps_style_wide_cells_and_combining_marks() {
    let mut term = Term::new(Config {
        cols: 6,
        rows: 1,
        ..Default::default()
    });
    term.advance("\x1b[1;4;31mA\x1b[0m修e\u{301}".as_bytes());
    let f = Frame::from_term(&term);
    assert_eq!(f.cell(0, 0).style, flags::BOLD | (1 << flags::UL_SHIFT));
    assert!(f.cell(0, 1).wide && f.cell(0, 2).spacer);
    assert_eq!(f.cell(0, 3).text, "e\u{301}");
    let mut r = Renderer::new(Depth::Ansi256);
    // after the wide character and after the cluster the next cell is placed by CUP, never by the host's widths
    assert_eq!(
        s(r.draw(&f)),
        "\x1b[?2026h\x1b[?25l\x1b[0m\x1b[H\x1b[2J\
\x1b[0;1;4;31mA\x1b[0m修\x1b[1;4He\u{301}\x1b[1;5H\x1b[1 q\x1b[?25h\x1b[?2026l"
    );
}

#[test]
fn colours_downgrade_by_depth() {
    let mut pal = [[0u8; 3]; 256];
    pal[1] = [200, 0, 0];
    pal[9] = [255, 0, 0];
    pal[196] = [255, 0, 0];
    let sgr = |c, fg, d| {
        let mut out = String::new();
        push_sgr(&mut out, c, fg, d, &pal);
        out
    };
    let red = Color::rgb(255, 0, 0);
    assert_eq!(sgr(red, true, Depth::Truecolor), ";38;2;255;0;0");
    assert_eq!(sgr(red, false, Depth::Ansi256), ";48;5;196");
    assert_eq!(sgr(red, true, Depth::Ansi16), ";91");
    assert_eq!(sgr(red, true, Depth::Mono), "");
    assert_eq!(
        sgr(Color::indexed(196), true, Depth::Truecolor),
        ";38;5;196"
    );
    assert_eq!(sgr(Color::indexed(196), false, Depth::Ansi16), ";101");
    assert_eq!(sgr(Color::indexed(1), false, Depth::Ansi16), ";41");
    assert_eq!(sgr(Color::indexed(12), true, Depth::Ansi256), ";94");
    assert_eq!(sgr(Color::DEFAULT, true, Depth::Truecolor), "");
    assert_eq!(rgb_to_256([128, 128, 128]), 244);
    assert_eq!(rgb_to_256([24, 24, 24]), 234);
    assert_eq!(rgb_to_256([23, 23, 23]), 233);
    assert_eq!(rgb_to_256([0, 0, 0]), 16);
    assert_eq!(rgb_to_256([95, 135, 175]), 16 + 36 + 2 * 6 + 3);
    assert_eq!(nearest_16([190, 10, 10], &pal), 1);
}

#[test]
fn live_osc_colours_and_resets_repaint_existing_cells_at_host_depth() {
    for (depth, changed, reset) in [
        (
            Depth::Ansi256,
            "\x1b[0;38;5;46;48;5;21mA\x1b[0;38;5;234;48;5;21mB",
            "\x1b[0;31mA\x1b[0;38;5;200mB",
        ),
        (
            Depth::Ansi16,
            "\x1b[0;32;44mA\x1b[0;30;44mB",
            "\x1b[0;31mA\x1b[0;35mB",
        ),
    ] {
        let mut term = Term::new(Config {
            cols: 2,
            rows: 1,
            ..Default::default()
        });
        term.advance(b"\x1b[31mA\x1b[38;5;200mB");
        let mut renderer = Renderer::new(depth);
        renderer.draw(&Frame::from_term(&term));
        term.advance(b"\x1b]4;1;#00ff00;200;#181818\x07\x1b]11;#0000ff\x07");
        let bytes = s(renderer.draw(&Frame::from_term(&term)));
        assert!(bytes.contains(changed), "{depth:?}: {bytes:?}");
        term.advance(b"\x1b]104\x07\x1b]111\x07");
        let bytes = s(renderer.draw(&Frame::from_term(&term)));
        assert!(bytes.contains(reset), "{depth:?}: {bytes:?}");
        assert!(renderer.draw(&Frame::from_term(&term)).is_empty());
    }
}

#[test]
fn a_mono_host_keeps_the_style_and_drops_the_colours() {
    let mut f = Frame::new(2, 1);
    f.set(
        0,
        0,
        Cell::styled("a", Color::rgb(9, 9, 9), Color::indexed(4), flags::ITALIC),
    );
    let mut r = Renderer::new(Depth::Mono);
    assert_eq!(
        s(r.draw(&f)),
        "\x1b[?2026h\x1b[?25l\x1b[0m\x1b[H\x1b[2J\x1b[0;3ma\x1b[1;1H\x1b[1 q\x1b[?25h\x1b[?2026l"
    );
}

#[test]
fn the_depth_is_read_from_the_environment() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    };
    let d = |p, w| Depth::detect_with(env(p), w);
    assert_eq!(
        d(&[("COLORTERM", "truecolor"), ("TERM", "xterm")], false),
        Depth::Truecolor
    );
    assert_eq!(d(&[("COLORTERM", "24bit")], false), Depth::Truecolor);
    assert_eq!(d(&[("TERM", "xterm-256color")], false), Depth::Ansi256);
    assert_eq!(d(&[("TERM", "linux")], false), Depth::Ansi16);
    assert_eq!(d(&[("TERM", "vt100")], false), Depth::Mono);
    assert_eq!(
        d(&[("TERM", "dumb"), ("COLORTERM", "truecolor")], false),
        Depth::Mono
    );
    assert_eq!(
        d(&[("NO_COLOR", "1"), ("TERM", "xterm-256color")], false),
        Depth::Mono
    );
    assert_eq!(d(&[("WT_SESSION", "x")], true), Depth::Truecolor);
    assert_eq!(d(&[], true), Depth::Ansi256);
    assert_eq!(d(&[], false), Depth::Ansi16);
    assert_eq!(d(&[("TERM", "xterm-direct")], false), Depth::Truecolor);
}

/// A writer the test can still read after the session that owned it is gone.
#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Vec<u8>>>);

impl std::io::Write for Shared {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_session_enters_the_alternate_screen_and_restores_the_host_on_drop() {
    let out = Shared::default();
    {
        let mut session = Session::new(out.clone(), Depth::Ansi16).unwrap();
        assert_eq!(*out.0.borrow(), ENTER);
        let modes = InputModes {
            app_cursor: true,
            mouse: MouseMode::Button,
            sgr_mouse: true,
            ..Default::default()
        };
        session.draw(&Frame::new(2, 1), &modes).unwrap();
        assert!(s(out.0.borrow().clone()).contains("\x1b[?1h\x1b[?1002h\x1b[?1006h"));
    }
    let all = out.0.borrow().clone();
    assert!(all.ends_with(LEAVE), "{:?}", s(all.clone()));
    // the restore turns off every mode the session may have set and leaves the alternate screen last
    let leave = s(LEAVE.to_vec());
    for seq in [
        "\x1b[?1l",
        "\x1b[?1002l",
        "\x1b[?1006l",
        "\x1b[?2004l",
        "\x1b[?1004l",
        "\x1b[0m",
        "\x1b[?25h",
    ] {
        assert!(leave.contains(seq), "{seq:?}");
    }
    assert!(leave.ends_with("\x1b[?1049l"));
}

#[test]
fn leaving_classic_restores_the_hosts_pen_and_palette_at_each_depth() {
    let config = Config {
        cols: 6,
        rows: 1,
        ..Default::default()
    };
    let mut program = Term::new(config.clone());
    program.advance(b"\x1b]4;2;#ff0000\x07\x1b]10;#abcdef\x07\x1b]11;#181818\x07\x1b]12;#112233\x07\x1b[1;32;48:2::95:135:175mX");
    let frame = Frame::from_term(&program);
    for (depth, sgr) in [
        (Depth::Ansi256, "\x1b[0;1;38;5;196;48;5;67mX"),
        (Depth::Ansi16, "\x1b[0;1;31;44mX"),
        (Depth::Mono, "\x1b[0;1mX"),
    ] {
        let out = Shared::default();
        {
            let mut session = Session::new(out.clone(), depth).unwrap();
            session.draw(&frame, &InputModes::default()).unwrap();
        }
        let bytes = out.0.borrow();
        assert!(
            String::from_utf8_lossy(&bytes).contains(sgr),
            "{depth:?}: {bytes:?}"
        );
        assert!(!bytes.windows(2).any(|w| w == b"\x1b]"));
        let mut host = Term::new(config.clone());
        host.advance(b"\x1b[35mA");
        host.advance(&bytes);
        assert!(!host.alt_screen());
        host.advance(b"B");
        assert_eq!(host.row_cells(0)[1].fg, Color::indexed(5));
        assert_eq!(
            host.default_colors(),
            Term::new(config.clone()).default_colors()
        );
        assert_eq!(host.palette(2), [13, 188, 121]);
    }
}

#[test]
fn leave_resets_extended_modes() {
    let leave = s(LEAVE.to_vec());
    for reset in ["\x1b[?1005l", "\x1b[?1015l", "\x1b[?2027l", "\x1b[<u"] {
        assert!(leave.contains(reset), "missing {reset:?}");
    }
}

#[test]
fn leave_undoes_every_synced_mode() {
    let leave = s(LEAVE.to_vec());
    for mouse in [
        MouseMode::X10,
        MouseMode::Press,
        MouseMode::Button,
        MouseMode::Any,
    ] {
        // Spell out all fields so new input modes require a coverage decision.
        let modes = InputModes {
            app_cursor: true,
            app_keypad: true,
            backspace_bs: true,
            newline: true,
            bracketed_paste: true,
            mouse,
            sgr_mouse: true,
            pixel_mouse: true,
            focus: true,
            alt_scroll: true,
            alt_screen: true,
            // VT52 changes only the cursor keys, nothing synced
            vt52: false,
            // kitty keyboard flags are per screen in the terminal, not synced by mode_sync
            kitty: 0,
        };
        let on = s(mode_sync(None, &modes));
        let off = s(mode_sync(Some(&modes), &InputModes::default()));
        for seq in on.split('\x1b').skip(1) {
            let reset = match seq {
                "=" => "\x1b>".to_owned(),
                _ => format!("\x1b{}l", seq.strip_suffix('h').expect("unpaired mode")),
            };
            assert!(off.contains(&reset), "mode_sync did not undo {seq:?}");
            assert!(leave.contains(&reset), "LEAVE lacks {reset:?}");
        }
    }
}

#[test]
fn host_modes_follow_the_inner_program() {
    let off = InputModes::default();
    let on = InputModes {
        app_cursor: true,
        app_keypad: true,
        mouse: MouseMode::Any,
        ..Default::default()
    };
    assert_eq!(s(mode_sync(None, &off)), "");
    assert_eq!(s(mode_sync(None, &on)), "\x1b[?1h\x1b=\x1b[?1003h");
    assert_eq!(s(mode_sync(Some(&on), &off)), "\x1b[?1l\x1b>\x1b[?1003l");
    let press = InputModes {
        mouse: MouseMode::Press,
        ..on
    };
    assert_eq!(s(mode_sync(Some(&on), &press)), "\x1b[?1003l\x1b[?1000h");
}

#[test]
fn keys_pass_through_and_paste_is_encoded_for_the_inner_program() {
    let plain = InputModes::default();
    let bracketed = InputModes {
        bracketed_paste: true,
        ..Default::default()
    };
    let mut i = HostInput::new();
    assert_eq!(i.feed(b"ls\r\x1b[A", &plain), b"ls\r\x1b[A");
    // a paste split over three reads, its end marker cut in two: held until it ends
    assert_eq!(i.feed(b"a\x1b[2", &plain), b"a");
    assert_eq!(i.feed(b"00~one\ntw", &plain), b"");
    assert_eq!(i.feed(b"o\x1b[20", &plain), b"");
    assert_eq!(i.feed(b"1~z", &plain), b"one\rtwoz");
    // the inner program's own brackets, and a control inside the paste cleaned away
    assert_eq!(
        i.feed(b"\x1b[200~x\x03y\x1b[201~", &bracketed),
        b"\x1b[200~xy\x1b[201~"
    );
}

#[test]
fn focus_reports_reach_only_a_program_that_asked() {
    let mut i = HostInput::new();
    let asked = InputModes {
        focus: true,
        ..Default::default()
    };
    assert_eq!(i.feed(b"\x1b[I\x1b[O", &InputModes::default()), b"");
    assert_eq!(i.feed(b"\x1b[O", &asked), b"\x1b[O");
}

#[test]
fn a_lone_escape_waits_for_a_flush() {
    let m = InputModes::default();
    let mut i = HostInput::new();
    assert_eq!(i.feed(b"\x1b", &m), b"");
    assert!(i.holding());
    assert_eq!(i.flush(&m), b"\x1b");
    assert_eq!(i.feed(b"\x1bx", &m), b"\x1bx");
    assert!(!i.holding());
}

#[test]
fn a_control_in_a_cell_is_replaced() {
    for raw in ["\u{9b}31m", "a\x1b[2Jb", "e\u{301}\u{85}", "\x07"] {
        let mut t = raw.to_string();
        crate::frame::host_text(&mut t);
        assert!(!t.chars().any(char::is_control), "{t:?}");
        assert!(t.contains('\u{FFFD}'), "{t:?}");
    }
    let mut t = "e\u{301}".to_string();
    crate::frame::host_text(&mut t);
    assert_eq!(t, "e\u{301}");
}

#[test]
fn controls_in_cell_text_never_reach_the_host() {
    let mut term = Term::new(Config {
        cols: 8,
        rows: 2,
        ..Default::default()
    });
    term.advance("a\u{9b}31mb\u{85}c".as_bytes());
    let frame = Frame::from_term(&term);
    for r in 0..frame.rows() {
        for c in 0..frame.cols() {
            let t = &frame.cell(r, c).text;
            assert!(!t.chars().any(char::is_control), "{t:?} at {r},{c}");
        }
    }
    let bytes = Renderer::new(Depth::Ansi16).draw(&frame);
    let text = s(bytes);
    assert!(
        !text.contains('\u{9b}') && !text.contains('\u{85}'),
        "{text:?}"
    );
    // every ESC is the renderer's own: each one opens a CSI it wrote
    for (i, _) in text.match_indices('\x1b') {
        assert_eq!(&text[i + 1..i + 2], "[", "{text:?}");
    }
}

#[test]
fn a_sixteen_colour_tie_goes_to_the_lowest_index() {
    let mut pal = [[255u8; 3]; 256];
    pal[2] = [40, 50, 50];
    pal[6] = [60, 50, 50];
    pal[12] = [50, 50, 40];
    // [50,50,50] is 100 from 2, 6 and 12 alike
    assert_eq!(nearest_16([50, 50, 50], &pal), 2);
    pal[2] = [255; 3];
    assert_eq!(nearest_16([50, 50, 50], &pal), 6);
    // the 256 entries above 15 never win, however near
    pal[100] = [50, 50, 50];
    assert_eq!(nearest_16([50, 50, 50], &pal), 6);
    let mut out = String::new();
    push_sgr(&mut out, Color::indexed(100), false, Depth::Ansi16, &pal);
    assert_eq!(out, ";46");
}

const DEPTHS: [Depth; 4] = [Depth::Truecolor, Depth::Ansi256, Depth::Ansi16, Depth::Mono];

/// What a program sends before an `M`, each from the state before, and the pen the host is given for it at each
/// depth: true colour, 256, 16, none.
const PENS: [(&str, [&str; 4]); 41] = [
    (
        "\x1b[38;2;10;200;30m",
        ["0;38;2;10;200;30", "0;38;5;40", "0;32", "0"],
    ),
    (
        "\x1b[39;48:2::40:50:160m",
        ["0;48;2;40;50;160", "0;48;5;25", "0;44", "0"],
    ),
    (
        "\x1b[38:2:250:240:230;49m",
        ["0;38;2;250;240;230", "0;38;5;255", "0;37", "0"],
    ),
    ("\x1b[30m", ["0;30", "0;30", "0;30", "0"]),
    ("\x1b[31m", ["0;31", "0;31", "0;31", "0"]),
    ("\x1b[38;5;2m", ["0;32", "0;32", "0;32", "0"]),
    ("\x1b[38:5:3m", ["0;33", "0;33", "0;33", "0"]),
    ("\x1b[34m", ["0;34", "0;34", "0;34", "0"]),
    ("\x1b[35m", ["0;35", "0;35", "0;35", "0"]),
    ("\x1b[36m", ["0;36", "0;36", "0;36", "0"]),
    ("\x1b[37m", ["0;37", "0;37", "0;37", "0"]),
    ("\x1b[90m", ["0;90", "0;90", "0;90", "0"]),
    ("\x1b[38;5;9m", ["0;91", "0;91", "0;91", "0"]),
    ("\x1b[92m", ["0;92", "0;92", "0;92", "0"]),
    ("\x1b[93m", ["0;93", "0;93", "0;93", "0"]),
    ("\x1b[94m", ["0;94", "0;94", "0;94", "0"]),
    ("\x1b[95m", ["0;95", "0;95", "0;95", "0"]),
    ("\x1b[96m", ["0;96", "0;96", "0;96", "0"]),
    ("\x1b[97m", ["0;97", "0;97", "0;97", "0"]),
    ("\x1b[39;41m", ["0;41", "0;41", "0;41", "0"]),
    ("\x1b[48;5;12m", ["0;104", "0;104", "0;104", "0"]),
    ("\x1b[107m", ["0;107", "0;107", "0;107", "0"]),
    // the cube and the greys
    ("\x1b[0;38;5;16m", ["0;38;5;16", "0;38;5;16", "0;30", "0"]),
    (
        "\x1b[38;5;110;48;5;67m",
        ["0;38;5;110;48;5;67", "0;38;5;110;48;5;67", "0;94;44", "0"],
    ),
    (
        "\x1b[38;5;231;48;5;196m",
        ["0;38;5;231;48;5;196", "0;38;5;231;48;5;196", "0;97;41", "0"],
    ),
    (
        "\x1b[38;5;232;48;5;255m",
        ["0;38;5;232;48;5;255", "0;38;5;232;48;5;255", "0;30;47", "0"],
    ),
    (
        "\x1b[0;38;5;244m",
        ["0;38;5;244", "0;38;5;244", "0;90", "0"],
    ),
    // bold with and without bright, faint, inverse, concealed
    ("\x1b[0;1;31m", ["0;1;31", "0;1;31", "0;1;31", "0;1"]),
    ("\x1b[91m", ["0;1;91", "0;1;91", "0;1;91", "0;1"]),
    ("\x1b[22;2m", ["0;2;91", "0;2;91", "0;2;91", "0;2"]),
    (
        "\x1b[0;7;38;2;70;80;90m",
        ["0;7;38;2;70;80;90", "0;7;38;5;239", "0;7;90", "0;7"],
    ),
    ("\x1b[39m", ["0;7"; 4]),
    ("\x1b[27;8;44m", ["0;8;44", "0;8;44", "0;8;44", "0;8"]),
    ("\x1b[0m", ["0"; 4]),
    (
        "\x1b[1;2;3;4;5;7;8;9;38;2;1;2;3;48;5;200m",
        [
            "0;1;2;3;5;7;8;9;4;38;2;1;2;3;48;5;200",
            "0;1;2;3;5;7;8;9;4;38;5;16;48;5;200",
            "0;1;2;3;5;7;8;9;4;30;45",
            "0;1;2;3;5;7;8;9;4",
        ],
    ),
    ("\x1b[m", ["0"; 4]),
    // the program's own defaults and palette, as near as the host has them
    (
        "\x1b]10;#112233\x07\x1b]11;#e6dcd2\x07",
        [
            "0;38;2;17;34;51;48;2;230;220;210",
            "0;38;5;235;48;5;253",
            "0;30;47",
            "0",
        ],
    ),
    (
        "\x1b[7m",
        [
            "0;7;38;2;17;34;51;48;2;230;220;210",
            "0;7;38;5;235;48;5;253",
            "0;7;30;47",
            "0;7",
        ],
    ),
    (
        "\x1b]110\x07\x1b]111\x07\x1b]4;1;#465a5a;200;#465a5a\x07\x1b[0;31;48;5;200m",
        [
            "0;38;2;70;90;90;48;2;70;90;90",
            "0;38;5;240;48;5;240",
            "0;90;100",
            "0",
        ],
    ),
    (
        "\x1b]104\x07",
        ["0;31;48;5;200", "0;31;48;5;200", "0;31;45", "0"],
    ),
    ("\x1b[0m", ["0"; 4]),
];

#[test]
fn known_colours_go_out_at_each_depth_and_a_reset_ends_them() {
    for (i, depth) in DEPTHS.into_iter().enumerate() {
        let config = Config {
            cols: 2,
            rows: 1,
            ..Default::default()
        };
        let mut program = Term::new(config.clone());
        let mut host = Term::new(config);
        let mut out = Renderer::new(depth);
        host.advance(&out.draw(&Frame::from_term(&program)));
        for (sent, pens) in PENS {
            program.advance(format!("\x1b[H{sent}M").as_bytes());
            let bytes = s(out.draw(&Frame::from_term(&program)));
            let pen = bytes
                .split_once('M')
                .unwrap()
                .0
                .rsplit_once("\x1b[")
                .unwrap()
                .1;
            assert_eq!(
                pen.strip_suffix('m'),
                Some(pens[i]),
                "{depth:?} {sent:?}: {bytes:?}"
            );
            host.advance(bytes.as_bytes());
            let cell = host.row_cells(0)[0];
            assert_eq!(cell.char(), Some('M'));
            if pens[i] == "0" {
                assert_eq!(
                    (cell.fg, cell.bg, cell.flags),
                    Default::default(),
                    "{sent:?}"
                );
            }
        }
    }
}

#[test]
fn no_colour_of_a_depth_is_nearer_than_the_one_chosen() {
    let palette = xiu_term::palette(&xiu_term::Theme::default());
    let far = |a: [u8; 3], i: usize| -> i32 {
        a.iter()
            .zip(palette[i])
            .map(|(&a, b)| (i32::from(a) - i32::from(b)).pow(2))
            .sum()
    };
    // every corner of the space, and all between in steps of 15
    let levels = || (0..=255u8).step_by(15);
    for r in levels() {
        for g in levels() {
            for b in levels() {
                let rgb = [r, g, b];
                let near = |all: std::ops::Range<usize>| all.min_by_key(|&i| far(rgb, i)).unwrap();
                let (of_256, of_16) = (rgb_to_256(rgb), nearest_16(rgb, &palette));
                assert_eq!(usize::from(of_16), near(0..16), "{rgb:?}");
                assert_eq!(far(rgb, of_256.into()), far(rgb, near(16..256)), "{rgb:?}");
            }
        }
    }
}

#[test]
fn a_reversed_screen_has_one_ground_on_any_host() {
    // the last cell has both colours of its own: nothing of it is reversed
    let sent = "\x1b[?5hM\x1b[31mM\x1b[39;44mM\x1b[7mM\x1b[0;7mM\x1b[0;31;44mM";
    let config = Config {
        cols: 6,
        rows: 1,
        ..Default::default()
    };
    let mut program = Term::new(config.clone());
    program.advance(sent.as_bytes());
    // a light host, nothing like the colours Xiu starts with
    let theme = xiu_term::Theme {
        fg: [40, 30, 20],
        bg: [250, 240, 230],
        ..Default::default()
    };
    let (ink, ground) = (theme.bg, theme.fg);
    for depth in DEPTHS {
        let mut host = Term::new(Config {
            theme: theme.clone(),
            ..config.clone()
        });
        host.advance(&Renderer::new(depth).draw(&Frame::from_term(&program)));
        let shown: Vec<_> = host.row_cells(0)[..5]
            .iter()
            .map(|c| {
                let pair = (host.color_of(c.fg, true), host.color_of(c.bg, false));
                if c.flags & flags::INVERSE != 0 {
                    (pair.1, pair.0)
                } else {
                    pair
                }
            })
            .collect();
        let (red, blue) = if depth == Depth::Mono {
            (ink, ground)
        } else {
            ([205, 49, 49], [36, 114, 200])
        };
        let last = if depth == Depth::Mono { ground } else { blue };
        assert_eq!(
            shown,
            [
                (ink, ground),
                (red, ground),
                (ink, blue),
                (last, ink),
                (ground, ink)
            ],
            "{depth:?}"
        );
        let own = host.row_cells(0)[5];
        assert_eq!(own.flags, 0, "{depth:?}");
    }
    // a host may make the first of the two colours faint, here the ground
    program.advance(b"\x1b[H\x1b[0;2mM\x1b[31mM\x1b[7mM");
    let frame = Frame::from_term(&program);
    let styles = [0, 1, 2].map(|col| frame.cell(0, col).style);
    assert_eq!(styles, [flags::INVERSE, flags::INVERSE, flags::FAINT]);
}

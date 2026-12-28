use std::cell::Cell;
use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use super::*;
use crate::tab::tests::Harness;
use xiu_core::menu::{Action, MenuKey, MenuOutcome, key as menu_key};
use xiu_core::wake::UserEvent;
use xiu_pty::Proc;
use xiu_pty::lifecycle::Phase;
use xiu_pty::rules::{PASTE_END, PASTE_START, WRITE_CHUNK};
use xiu_term::input::Mods;

fn recv<T>(receiver: &Receiver<T>) -> T {
    receiver
        .recv_timeout(Duration::from_secs(4))
        .expect("stand-in event")
}

fn feed(h: &mut Harness, bytes: &[u8]) {
    h.output.send(bytes.to_vec()).unwrap();
    assert!(matches!(recv(&h.wakes), UserEvent::PtyOutput { tab: 1 }));
    h.tab.take_wake(0);
}

fn key<'a>(code: &'a str, logical: &'a str) -> RawKey<'a> {
    RawKey {
        code,
        logical,
        pressed: true,
        ..Default::default()
    }
}

fn ctrl<'a>(code: &'a str, logical: &'a str) -> RawKey<'a> {
    RawKey {
        mods: Mods {
            ctrl: true,
            ..Default::default()
        },
        ..key(code, logical)
    }
}

fn owner(h: &mut Harness) {
    h.tab.state.with(|s| s.term.keyboard_owner(true));
}

fn approve_keyboard(h: &mut Harness) {
    assert!(h.tab.poll_io(0, true));
    assert!(h.tab.asking_keyboard());
    assert!(h.writes.try_recv().is_err());
    h.tab.answer_widget(0, Action::AllowKeyboard);
}

/// Log the first write before blocking it. The test can then fill the queue,
/// interrupt, and release that exact write without sleeps or scheduling guesses.
struct GatedWriter {
    writes: Sender<Vec<u8>>,
    first: Option<Receiver<()>>,
}

impl Write for GatedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writes
            .send(buf.to_vec())
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        if let Some(first) = self.first.take() {
            first.recv().map_err(|_| io::ErrorKind::BrokenPipe)?;
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn gated() -> (Harness, Receiver<Vec<u8>>, Sender<()>) {
    gated_for(Kind::Linux)
}

fn gated_for(kind: Kind) -> (Harness, Receiver<Vec<u8>>, Sender<()>) {
    let (tx, writes) = mpsc::channel();
    let (release, rx) = mpsc::channel();
    let writer = GatedWriter {
        writes: tx,
        first: Some(rx),
    };
    (Harness::with_writer(kind, writer), writes, release)
}

#[test]
fn queued_keyboard_records_do_not_reach_the_next_job() {
    let (mut h, writes, release) = gated();
    h.tab.program_key(0, &key("KeyA", "a"));
    assert_eq!(recv(&writes), b"a");
    feed(&mut h, b"\x1b]20463;xiu-keyboard;1;scan\x07");
    approve_keyboard(&mut h);
    h.tab.program_key(1, &key("KeyB", "b"));
    feed(&mut h, b"\x1b]20463;xiu-keyboard;1;renew\x07\x1b[5n");
    h.tab.state.with(|s| s.term.keyboard_foreground(2));
    h.tab.program_key(2, &key("KeyC", "c"));
    release.send(()).unwrap();
    assert_eq!(recv(&writes), b"\x1b[0n");
    assert_eq!(recv(&writes), b"c");
}

#[test]
fn win32_records_follow_only_the_negotiating_transport_and_leave_text_alone() {
    let press = RawKey {
        scan: Some(57),
        win32: Some(Default::default()),
        ..ctrl("Space", "Space")
    };
    for kind in [Kind::Linux, Kind::Conpty] {
        let mut h = Harness::new(kind);
        h.tab.program_key(0, &press);
        assert_eq!(recv(&h.writes), b"\0");
        feed(&mut h, b"\x1b]0;Windows PowerShell\x07\x1b[?9001h");
        assert_eq!(h.tab.title, "Windows PowerShell");
        h.tab.program_key(1, &press);
        feed(&mut h, b"\x1b]0;Other\x07");
        h.tab.program_key(
            2,
            &RawKey {
                pressed: false,
                ..press
            },
        );
        if kind == Kind::Conpty {
            assert_eq!(recv(&h.writes), b"\x1b[32;57;32;1;8;1_");
            assert_eq!(recv(&h.writes), b"\x1b[32;57;32;0;8;1_");
        } else {
            assert_eq!(recv(&h.writes), b"\0");
        }
        h.tab.ime_commit("漢");
        h.tab.paste(3, "paste");
        assert_eq!(recv(&h.writes), "漢".as_bytes());
        assert_eq!(recv(&h.writes), b"paste");
    }
}

#[test]
fn win32_blur_revokes_a_trial_scan_and_consent_without_losing_negotiation() {
    use xiu_term::keyboard::Activity;
    for request in ["scan", "test;german"] {
        let mut h = Harness::new(Kind::Conpty);
        let prompt = format!("\x1b[?9001h\x1b]20463;xiu-keyboard;1;{request}\x07");
        feed(&mut h, prompt.as_bytes());
        assert!(h.tab.poll_io(0, true));
        let ticket = h.tab.io.keyboard_question.unwrap();
        h.tab.focus(false);
        assert!(h.tab.widget.is_none());
        assert!(h.tab.state.with(|s| s.term.keyboard_pending(0)).is_none());
        h.tab.focus(true);
        feed(&mut h, prompt.as_bytes());
        h.tab.state.with(|s| {
            s.term.keyboard_answer(0, ticket, true);
            assert_eq!(s.term.keyboard_activity(0), Activity::Idle);
        });
        approve_keyboard(&mut h);
        let _opened = recv(&h.writes);
        assert_ne!(
            h.tab.state.with(|s| s.term.keyboard_activity(0)),
            Activity::Idle
        );
        h.tab.focus(false);
        assert_eq!(
            h.tab.state.with(|s| s.term.keyboard_activity(1)),
            Activity::Idle
        );
        h.tab.focus(true);
        let y = key("KeyY", "y");
        h.tab.program_key(1, &y);
        assert_eq!(recv(&h.writes), b"\x1b[89;0;121;1;0;1_");
        h.tab.focus(false);
        h.tab.focus(true);
        h.tab.program_key(
            2,
            &RawKey {
                pressed: false,
                ..y
            },
        );
        h.tab.ime_commit("after blur");
        assert_eq!(recv(&h.writes), b"after blur");
    }
}

#[test]
fn win32_ctrl_c_closes_the_bracket_before_writing_its_record() {
    let (mut h, writes, release) = gated_for(Kind::Conpty);
    feed(&mut h, b"\x1b[?9001;2004h");
    h.tab.paste(0, &"x".repeat(2 * WRITE_CHUNK));
    assert!(recv(&writes).starts_with(PASTE_START));
    h.tab.program_key(1, &ctrl("KeyC", "c"));
    release.send(()).unwrap();
    assert_eq!(recv(&writes), PASTE_END);
    assert_eq!(recv(&writes), b"\x1b[67;0;3;1;8;1_");
}

#[test]
fn the_grid_clamps_cells_and_passes_the_text_areas_pixels() {
    let cell = CellSize {
        width: 8,
        height: 16,
    };
    let margins = Margins {
        left: 2,
        top: 20,
        right: 8,
        bottom: 3,
    };
    assert_eq!(
        grid_size((811, 347), cell, margins),
        Size {
            cols: 100,
            rows: 20,
            px_width: 801,
            px_height: 324
        }
    );
    assert_eq!(grid_size((1, 1), cell, margins), Size::cells(2, 1));
    assert_eq!(
        grid_size((u32::MAX, u32::MAX), cell, margins),
        Size {
            cols: 1000,
            rows: 500,
            px_width: u16::MAX,
            px_height: u16::MAX
        }
    );
}

#[test]
fn scene_line_height_reflows_before_the_pty_resize_and_pose_never_resizes_it() {
    use xiu_core::scene::{Camera, Chord, Input, Scene};

    // Match the scene-line-height readback. The text area stays 160 × 84 px.
    let surface = (172, 125);
    let layout = |height| {
        grid_size(
            surface,
            CellSize { width: 10, height },
            xiu_core::grid::margins(1.),
        )
    };
    let mut h = Harness::new(Kind::Linux);
    h.tab.resize(0, layout(14));
    h.tab.poll_io(50, false);
    assert_eq!(
        recv(&h.sizes),
        Size {
            cols: 16,
            rows: 6,
            px_width: 160,
            px_height: 84
        }
    );
    feed(&mut h, b"a\r\nb\r\nc\r\nd\r\ne\r\nf");
    h.tab.resize(60, layout(21));
    let generation = h.tab.state.with(|s| {
        assert_eq!((s.term.cols(), s.term.rows()), (16, 4));
        assert_eq!(s.term.scrollback().len(), 2);
        assert_eq!(s.term.row_cells(0)[0].char(), Some('c'));
        assert_eq!(s.term.row_cells(3)[0].char(), Some('f'));
        s.term.generation()
    });
    h.tab.poll_io(109, false);
    assert!(h.sizes.try_recv().is_err());
    h.tab.poll_io(110, false);
    assert_eq!(
        recv(&h.sizes),
        Size {
            cols: 16,
            rows: 4,
            px_width: 160,
            px_height: 84
        }
    );

    let mut scene = Scene::default();
    assert!(scene.input(Input::Wheel(2.), Chord::Ctrl, false));
    let camera = Camera::new(surface, scene.pose()).unwrap();
    assert_ne!(xiu_render::scene::raster_size(&camera, 2048), Some(surface));
    // Even a layout check after a larger raster still uses the original surface.
    h.tab.resize(120, layout(21));
    assert_eq!(h.tab.io_deadline(), None);
    h.tab.poll_io(170, false);
    assert!(h.sizes.try_recv().is_err());
    assert_eq!(h.tab.state.with(|s| s.term.generation()), generation);
}

#[test]
fn resize_reflows_now_and_only_the_latest_size_reaches_the_writer_after_50_ms() {
    let mut h = Harness::new(Kind::Linux);
    for (now, cols) in [(0, 30), (20, 42), (40, 61)] {
        h.tab.resize(now, Size::cells(cols, 9));
        assert_eq!(
            h.tab.state.with(|s| (s.term.cols(), s.term.rows())),
            (cols as usize, 9)
        );
        assert_eq!(h.tab.io_deadline(), Some(now + 50));
        h.tab.poll_io(now + 19, false);
        assert!(h.sizes.try_recv().is_err());
    }
    h.tab.poll_io(89, false);
    assert!(h.sizes.try_recv().is_err());
    h.tab.poll_io(90, false);
    assert_eq!(recv(&h.sizes), Size::cells(61, 9));
    assert_eq!(h.tab.io_deadline(), None);
}

#[test]
fn resize_bursts_across_1049_keep_both_cursors_and_deliver_only_the_last_child_size() {
    fn screen(h: &Harness, alt: bool, size: Size, row: usize, col: usize) {
        h.tab.state.with(|s| {
            assert_eq!(s.term.alt_screen(), alt);
            assert_eq!(
                (s.term.cols(), s.term.rows()),
                (usize::from(size.cols), usize::from(size.rows))
            );
            let cursor = s.term.cursor();
            assert_eq!((cursor.row, cursor.col, cursor.pending), (row, col, false));
        });
    }

    fn settle(h: &mut Harness, last: u64, expected: Size) {
        h.tab.poll_io(last + 49, false);
        assert_eq!(h.tab.io_deadline(), Some(last + 50));
        assert!(h.sizes.try_recv().is_err());
        h.tab.poll_io(last + 50, false);
        assert_eq!(recv(&h.sizes), expected);
        assert_eq!(h.tab.io_deadline(), None);
    }

    for kind in [Kind::Linux, Kind::Conpty] {
        for (len, narrow, alt, primary) in [
            (
                37,
                Size::cells(12, 6),
                Size::cells(21, 10),
                Size::cells(16, 8),
            ),
            (
                53,
                Size::cells(15, 8),
                Size::cells(23, 12),
                Size::cells(19, 9),
            ),
        ] {
            let mut h = Harness::new(kind);
            feed(&mut h, &vec![b'x'; len]);
            h.tab.resize(0, Size::cells(28, 14));
            feed(&mut h, b"\x1b[?1049h\x1b[13;27H");
            h.tab.resize(15, narrow);
            h.tab.resize(32, alt);
            // The alternate cursor stays clipped to the smallest intervening grid.
            settle(&mut h, 32, alt);
            screen(
                &h,
                true,
                alt,
                usize::from(narrow.rows - 1),
                usize::from(narrow.cols - 1),
            );

            // Leave while the second burst is still pending. The saved primary
            // cursor follows the logical line even while that screen is hidden.
            let hidden = Size::cells(25, 11);
            h.tab.resize(100, hidden);
            feed(&mut h, b"\x1b[?1049l");
            screen(&h, false, hidden, len / 25, len % 25);
            feed(&mut h, b"YZ");
            h.tab.resize(112, Size::cells(31, 13));
            h.tab.resize(141, primary);
            settle(&mut h, 141, primary);
            let width = usize::from(primary.cols);
            screen(&h, false, primary, (len + 2) / width, (len + 2) % width);
        }
    }
}

#[test]
fn a_key_flushes_a_pending_resize_before_the_first_write() {
    let (sizes_tx, sizes_rx) = mpsc::channel::<Receiver<Size>>();
    let (order_tx, order_rx) = mpsc::channel();
    struct CheckOrder(Receiver<Receiver<Size>>, Sender<(Size, Vec<u8>)>);
    impl Write for CheckOrder {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let sizes = recv(&self.0);
            let size = sizes.try_recv().expect("resize before writer was called");
            self.1.send((size, bytes.to_vec())).unwrap();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut h = Harness::with_writer(Kind::Linux, CheckOrder(sizes_rx, order_tx));
    owner(&mut h);
    sizes_tx
        .send(std::mem::replace(&mut h.sizes, mpsc::channel().1))
        .unwrap();
    let size = Size {
        cols: 20,
        rows: 9,
        px_width: 199,
        px_height: 130,
    };
    h.tab.resize(10, size);
    h.tab.program_key(11, &key("KeyA", "a"));
    assert_eq!(recv(&order_rx), (size, b"a".to_vec()));
}

#[test]
fn a_pixel_resize_ends_the_hold_and_updates_only_unix_pty_pixels_without_reflow() {
    for kind in [Kind::Linux, Kind::Conpty] {
        let mut h = Harness::new(kind);
        feed(&mut h, b"\x1b[?2026h");
        let damage = h.tab.state.with(|s| s.term.generation());
        let original = h.tab.io.resize.size;
        assert!(h.tab.held(0));
        h.tab.resize(1, original);
        assert!(h.tab.held(1), "an unchanged window size keeps the hold");
        let pixels = Size {
            px_width: 641,
            px_height: 481,
            ..original
        };
        h.tab.resize(2, pixels);
        assert!(!h.tab.held(2), "an actual resize ends the hold");
        assert_eq!(
            damage,
            h.tab.state.with(|s| s.term.generation()),
            "pixel-only changes preserve the cell grid"
        );
        if kind == Kind::Conpty {
            assert_eq!(h.tab.io_deadline(), None, "ConPTY takes cells alone");
        } else {
            assert_eq!(h.tab.io_deadline(), Some(52));
            h.tab.poll_io(52, false);
            assert_eq!(recv(&h.sizes), pixels);
        }
    }
}

#[test]
fn focus_requires_mode_1004_and_passes_queued_keys_through_the_reply_lane() {
    let (mut h, writes, release) = gated();
    h.tab.focus(true);
    h.tab.ime_commit("中");
    assert_eq!(recv(&writes), "中".as_bytes());
    feed(&mut h, b"\x1b[?1004h");
    h.tab.ime_commit("a");
    let size = Size::cells(51, 25);
    h.tab.resize(0, size);
    h.tab.focus(false);
    assert_eq!(h.tab.io.resize.due, None);
    release.send(()).unwrap();
    assert_eq!(recv(&h.sizes), size);
    assert_eq!(recv(&writes), b"\x1b[O");
    assert_eq!(recv(&writes), b"a");
    h.tab.focus(true);
    assert_eq!(recv(&writes), b"\x1b[I");
}

#[test]
fn the_bell_shares_its_rate_limit_between_focused_flash_and_attention() {
    let mut h = Harness::new(Kind::Linux);
    assert!(!h.tab.ring_bell(0, true));
    assert!(h.tab.flashing(0));
    assert_eq!(h.tab.io_deadline(), Some(100));
    assert!(!h.tab.poll_io(99, false));
    assert!(h.tab.poll_io(100, false), "redraw at the end of the flash");
    assert!(!h.tab.poll_io(150, false));
    assert!(!h.tab.flashing(150));
    assert!(!h.tab.ring_bell(150, true));
    assert!(!h.tab.flashing(150));
    assert!(!h.tab.ring_bell(200, true));
    assert!(h.tab.flashing(200));
    assert!(!h.tab.ring_bell(201, false));
    assert!(h.tab.ring_bell(400, false));
    assert!(!h.tab.flashing(400));
    assert!(!h.tab.ring_bell(599, false));
    assert!(h.tab.ring_bell(600, false));
}

#[test]
fn synchronized_output_parses_while_held_and_releases_on_reset_resize_or_timeout() {
    let mut h = Harness::new(Kind::Linux);
    feed(&mut h, b"\x1b[?2026h");
    assert!(h.tab.held(5));
    feed(&mut h, b"parsed");
    assert_eq!(h.tab.state.with(|s| s.term.cursor().col), 6);
    assert!(h.tab.held(154));
    assert_eq!(h.tab.io_deadline(), Some(155));
    assert!(h.tab.poll_io(155, false));
    assert!(!h.tab.held(156));
    assert!(!h.tab.poll_io(157, false), "one expiry redraw");
    feed(&mut h, b"\x1b[?2026l");
    assert!(!h.tab.held(200));
    feed(&mut h, b"\x1b[?2026h");
    assert!(h.tab.held(201));
    feed(&mut h, b"\x1b[?2026l");
    assert!(h.tab.poll_io(202, false));
    feed(&mut h, b"\x1b[?2026h");
    assert!(h.tab.held(203));
    h.tab.resize(204, Size::cells(100, 10));
    assert!(!h.tab.held(204));
}

#[test]
fn a_coalesced_reset_and_set_starts_a_fresh_synchronized_frame() {
    for first_expired in [false, true] {
        let mut h = Harness::new(Kind::Linux);
        feed(&mut h, b"\x1b[?2026hpart");
        assert!(h.tab.held(0));
        let start = if first_expired {
            assert!(h.tab.poll_io(150, false));
            160
        } else {
            140
        };
        // The UI never observes the intervening reset as a separate wake.
        feed(&mut h, b"ial\x1b[?2026l\x1b[?2026h\r\nnext");
        assert!(h.tab.held(start));
        assert_eq!(h.tab.io_deadline(), Some(start + 150));
        // Repeating DECSET during that frame must not extend the deadline.
        feed(&mut h, b"\x1b[?2026h frame");
        assert!(h.tab.held(start + 149));
        assert!(h.tab.poll_io(start + 150, false));
        assert!(!h.tab.held(start + 151));
    }
}

// A made-up session of zeta with a full-screen monitor. PTY read boundaries are varied
// independently of the frame, key and resize boundaries in this transcript.
#[test]
fn full_screen_monitor_session_from_zeta() {
    use crate::window::tests::{replay_frame, replay_surfaces};
    use xiu_term::cell::{Cell, Color, flags};

    const START: &str = "\x1b[?2026h\x1b[?1049h\x1b[22;0;0t\x1b]2;Pond monitor\x07\
        \x1b[?25l\x1b[?1;1002;1006;1016;1004;2004h\x1b=\x1b[>3u\
        \x1b[H\x1b[38;2;32;200;160;48;2;8;24;40m┌──────┐";
    const BODY: &str = "\x1b[2;1H│池 01 │\x1b[3;1H└──────┘\x1b[?2026l";
    const STOP: &str = "\x1b[?1;1002;1006;1016;1004l\x1b>\x1b[?25h\x1b[?1049l\x1b[23;0;0t";
    // The recovery hook explicitly resets the modes DECSTR leaves alone.
    // The shell then enables bracketed paste for its editor and marks the prompt.
    const RECOVER: &str = "\x1b[?2026;1002;1006;1016;1004l\x1b[?1049l\x1b[23;0;0t";
    const PROMPT: &str = "\x1b[?2004h\x1b]133;A\x1b\\\r\nzeta> \x1b]133;B\x1b\\";
    // Reflow compacts plain spaces. Compare what the grid can display.
    let visible = |c: &Cell| {
        (
            c.ch,
            c.fg,
            c.bg,
            c.flags & (flags::STYLE | flags::WIDE | flags::SPACER),
        )
    };

    for (bytewise, busy, crash) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, false),
        (false, false, true),
        (true, false, true),
        (false, true, true),
        (true, true, true),
    ] {
        let others = if busy {
            vec![
                Harness::numbered(1, Kind::Linux),
                Harness::numbered(2, Kind::Linux),
            ]
        } else {
            Vec::new()
        };
        let id = others.len() as u64 + 1;
        let Harness {
            tab,
            output,
            wakes,
            writes,
            sizes,
            exit: _exit,
            ..
        } = Harness::numbered(id, Kind::Linux);
        let (tabs, noise): (Vec<_>, Vec<_>) = others
            .into_iter()
            .map(|h| (h.tab, (h.output, h.wakes, h.exit)))
            .unzip();
        let mut scene = replay_surfaces(tabs.into_iter().chain([tab]));
        let push = |scene: &mut crate::window::Surfaces, now, bytes: &str| {
            for chunk in bytes
                .as_bytes()
                .chunks(if bytewise { 1 } else { bytes.len() })
            {
                for (i, (out, wake, _exit)) in noise.iter().enumerate() {
                    let noise_id = i as u64 + 1;
                    out.send(format!("\r\x1b[?2026hnoise-{now}").into_bytes())
                        .unwrap();
                    assert!(matches!(recv(wake), UserEvent::PtyOutput { tab } if tab == noise_id));
                    let other = scene.get_mut(noise_id).unwrap();
                    other.take_wake(now);
                    other.poll_io(now, true);
                }
                output.send(chunk.to_vec()).unwrap();
                assert!(matches!(recv(&wakes), UserEvent::PtyOutput { tab } if tab == id));
                let tab = scene.get_mut(id).unwrap();
                tab.take_wake(now);
                tab.poll_io(now, true);
            }
        };

        let size = Size::cells(80, 24);
        let small = Size::cells(64, 22);
        let mut shell = String::from("\x1b]2;Pond shell\x07");
        for n in 0..25 {
            shell.push_str(&format!("sample {n:02}\r\n"));
        }
        shell.push_str(
            "\x1b[?2004h\x1b[>1u\x1b]133;A\x1b\\zeta> \x1b]133;B\x1b\\pond\
            \x1b]133;C\x1b\\\x1b[3;32m",
        );
        push(&mut scene, 0, &shell);
        let (primary, history, cur, modes, input) = replay_frame(&mut scene, 0, |t, look| {
            assert_eq!(look.identity, id);
            assert!(look.cursor_visible);
            assert_eq!(t.prompt_mark(), Some('C'));
            assert_eq!(t.screen_lines()[23], "zeta> pond");
            (
                (0..t.rows())
                    .map(|r| t.row_cells(r).iter().map(visible).collect::<Vec<_>>())
                    .collect::<Vec<_>>(),
                t.scrollback_lines(),
                *t.cursor(),
                *t.modes(),
                t.input_modes(),
            )
        })
        .unwrap();
        assert_eq!(history, ["sample 00", "sample 01"]);

        let frame = |scene: &mut crate::window::Surfaces, now, size: Size, value: &str| {
            assert_eq!(
                replay_frame(scene, now, |t, look| {
                    assert_eq!(look.identity, id);
                    assert!(!look.cursor_visible);
                    assert!(t.alt_screen());
                    assert_eq!(t.title(), "Pond monitor");
                    assert_eq!(
                        (t.cols(), t.rows()),
                        (usize::from(size.cols), usize::from(size.rows))
                    );
                    assert_eq!(t.modes().mouse(), xiu_term::MouseMode::Button);
                    assert!(t.modes().sgr_mouse && t.modes().pixel_mouse && t.modes().focus);
                    assert!(t.modes().bracketed_paste && t.modes().app_keypad);
                    assert_eq!(t.input_modes().kitty, 3);
                    let lines = t.screen_lines();
                    assert_eq!(
                        lines[..3],
                        ["┌──────┐", &format!("│池 {value} │"), "└──────┘"]
                    );
                    assert!(lines[3..].iter().all(String::is_empty));
                    for row in 0..3 {
                        for c in &t.row_cells(row)[..8] {
                            assert_eq!(
                                (c.fg, c.bg),
                                (Color::rgb(32, 200, 160), Color::rgb(8, 24, 40))
                            );
                        }
                    }
                    assert!(t.row_cells(1)[1].is_wide() && t.row_cells(1)[2].is_spacer());
                }),
                Some(())
            );
        };
        let held = |scene: &mut crate::window::Surfaces, now| {
            assert_eq!(
                replay_frame(scene, now, |_, _| panic!("partial frame at {now}")),
                None::<()>
            );
        };
        push(&mut scene, 10, START);
        held(&mut scene, 10);
        push(&mut scene, 11, BODY);
        frame(&mut scene, 11, size, "01");

        push(&mut scene, 20, "\x1b[?2026h\x1b[2;5H0");
        held(&mut scene, 20);
        push(&mut scene, 22, "2");
        held(&mut scene, 22);
        scene.get_mut(id).unwrap().resize(23, small);
        frame(&mut scene, 23, small, "02");
        let tab = scene.get_mut(id).unwrap();
        assert!(sizes.try_recv().is_err());
        tab.program_key(24, &key("ArrowUp", "ArrowUp"));
        assert_eq!(recv(&sizes), small);
        assert_eq!(recv(&writes), b"\x1bOA");
        push(&mut scene, 25, "\x1b[?2026l\x1b[?2026h\x1b[2;5H0");
        held(&mut scene, 25);
        push(&mut scene, 26, "3");
        let tab = scene.get_mut(id).unwrap();
        tab.resize(26, Size::cells(72, 23));
        tab.resize(27, size);
        frame(&mut scene, 27, size, "03");
        let tab = scene.get_mut(id).unwrap();
        tab.poll_io(76, false);
        assert!(sizes.try_recv().is_err());
        tab.poll_io(77, false);
        assert_eq!(recv(&sizes), size);
        assert!(sizes.try_recv().is_err());

        push(&mut scene, 90, "\x1b[?2026l\x1b[?2026h\x1b[2;5H0");
        held(&mut scene, 90);
        push(&mut scene, 100, "4");
        held(&mut scene, 239);
        assert_eq!(scene.get_mut(id).unwrap().io_deadline(), Some(240));
        assert!(scene.get_mut(id).unwrap().poll_io(240, false));
        frame(&mut scene, 240, size, "04");

        if crash {
            // The foreground child dies while the shell and its PTY survive.
            // Neither the timeout nor OSC 133;D tears down its terminal state.
            push(&mut scene, 241, "\x1b]133;D;137\x1b\\");
            frame(&mut scene, 241, size, "04");
            push(&mut scene, 242, "\x1b[!p");
            let tab = scene.get_mut(id).unwrap();
            tab.state.with(|s| {
                assert_eq!(s.term.prompt_mark(), Some('D'));
                assert!(s.term.alt_screen());
                let m = s.term.modes();
                assert!(m.cursor_visible && !m.app_cursor && !m.app_keypad);
                assert!(m.sync && m.bracketed_paste && m.sgr_mouse && m.pixel_mouse && m.focus);
                assert_eq!(m.mouse(), xiu_term::MouseMode::Button);
                assert_eq!(s.term.input_modes().kitty, 3);
                assert_eq!(s.term.cursor().pen.fg, Color::DEFAULT);
            });
            push(&mut scene, 243, RECOVER);
        } else {
            push(&mut scene, 241, "\x1b[?2026l");
            push(&mut scene, 242, STOP);
            push(&mut scene, 243, "\x1b]133;D;0\x1b\\");
        }

        assert_eq!(
            replay_frame(&mut scene, 243, |t, look| {
                assert!(look.cursor_visible);
                assert!(!t.alt_screen());
                assert_eq!(t.prompt_mark(), Some('D'));
                assert_eq!(t.title(), "Pond shell");
                assert_eq!(t.scrollback_lines(), history);
                for (r, cells) in primary.iter().enumerate() {
                    assert!(
                        t.row_cells(r).iter().map(visible).eq(cells.iter().copied()),
                        "primary row {r}"
                    );
                }
                assert_eq!(*t.cursor(), cur);
                assert_eq!(*t.modes(), modes);
                assert_eq!(t.input_modes(), input);
            }),
            Some(())
        );
        assert_eq!(scene.get_mut(id).unwrap().title, "Pond shell");
        push(&mut scene, 244, PROMPT);
        assert_eq!(
            replay_frame(&mut scene, 244, |t, _| {
                assert_eq!(t.prompt_mark(), Some('B'));
                assert_eq!(t.screen_lines()[22..], ["zeta> pond", "zeta>"]);
                assert_eq!((t.cursor().row, t.cursor().col), (23, 6));
                assert_eq!(
                    t.scrollback_lines(),
                    ["sample 00", "sample 01", "sample 02"]
                );
            }),
            Some(())
        );
    }
}

#[test]
fn the_keyboard_protocol_uses_the_tabs_layout_and_replies_for_scans() {
    let mut h = Harness::new(Kind::Linux);
    owner(&mut h);
    for (raw, expected) in [
        (ctrl("KeyV", "v"), b"\x16".as_slice()),
        (ctrl("KeyA", "ф"), b"\x01"),
        (key("F10", "F10"), b"\x1b[21~"),
        (
            RawKey {
                numlock: Some(true),
                ..key("Numpad5", "5")
            },
            b"5",
        ),
        (
            RawKey {
                numlock: Some(false),
                ..key("Numpad5", "Clear")
            },
            b"\x1b[E",
        ),
    ] {
        h.tab.program_key(0, &raw);
        assert_eq!(recv(&h.writes), expected);
    }
    let alt = key("AltLeft", "Alt");
    h.tab.program_key(1, &alt);
    h.tab.program_key(
        2,
        &RawKey {
            pressed: false,
            ..alt
        },
    );
    h.tab.program_key(3, &key("KeyA", "a"));
    assert_eq!(recv(&h.writes), b"a");
    h.tab.state.with(|s| {
        s.term
            .keyboard_restore(xiu_term::layout::Layout::parse("german").unwrap())
    });
    let altgr = RawKey {
        altgr: true,
        mods: Mods {
            alt: true,
            ctrl: true,
            shift: false,
        },
        ..key("KeyQ", "q")
    };
    h.tab.program_key(4, &altgr);
    assert_eq!(recv(&h.writes), b"@");
    feed(&mut h, b"\x1b]20463;xiu-keyboard;1;scan\x1b\\");
    approve_keyboard(&mut h);
    assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 scan "));
    h.tab.program_key(5, &key("KeyA", "a"));
    assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 event 61 "));
}

#[test]
fn paste_holds_only_the_latest_question_and_sends_exactly_the_approved_bytes() {
    let mut h = Harness::new(Kind::Linux);
    h.tab.paste(1, "private\ncommand");
    let menu = h.tab.widget.as_ref().unwrap();
    assert_eq!(menu.items[menu.focus].action, Action::Cancel);
    assert_eq!(menu.title_lines, ["Paste 2 lines?", "private"]);
    h.tab.paste(2, "other\r\nline\nmore\x03");
    assert_eq!(
        h.tab.widget.as_ref().unwrap().title_lines,
        ["Paste 3 lines?", "other"]
    );
    assert!(h.writes.try_recv().is_err());
    h.tab.answer_widget(3, Action::Paste);
    assert_eq!(recv(&h.writes), b"other\rline\rmore");
    assert!(h.tab.widget.is_none());
    h.tab.paste(4, &"p".repeat(PASTE_MAX + 1));
    let menu = h.tab.widget.as_ref().unwrap();
    assert!(menu.title_lines[0].contains("1048577") && menu.title_lines[0].contains("1 MiB"));
    assert_eq!(menu.items.len(), 1);
    h.tab.answer_widget(5, Action::Ok);
    assert!(h.writes.try_recv().is_err());
    feed(&mut h, b"\x1b[?2004h");
    h.tab.paste(6, "a\nb\x03");
    assert!(h.tab.widget.is_none());
    assert_eq!(recv(&h.writes), b"\x1b[200~a\nb\x1b[201~");
}

#[test]
fn escape_cancel_interrupt_and_exit_each_discard_the_held_paste() {
    let mut h = Harness::new(Kind::Linux);
    h.tab.paste(1, "a\nb");
    let menu = h.tab.widget.as_mut().unwrap();
    menu_key(menu, MenuKey::Up);
    let MenuOutcome::Activate(cancel) = menu_key(menu, MenuKey::Escape) else {
        panic!("escape")
    };
    h.tab.answer_widget(2, cancel);
    assert!(h.tab.widget.is_none() && h.tab.io.held_paste.is_none());
    h.tab.paste(3, "a\nb");
    h.tab.answer_widget(4, Action::Cancel);
    assert!(h.tab.widget.is_none() && h.tab.io.held_paste.is_none());
    assert!(h.writes.try_recv().is_err());
    h.tab.paste(5, "a\nb");
    h.tab.interrupt(6);
    assert_eq!(recv(&h.writes), [3]);
    assert!(h.tab.widget.is_none() && h.tab.io.held_paste.is_none());
    assert_eq!(h.tab.status(), Some("paste stopped: 3 bytes not sent"));
    assert!(!h.tab.poll_io(5005, false));
    assert!(h.tab.poll_io(5006, false));
    assert_eq!(h.tab.status(), None);
    h.tab.paste(5007, "a\nb");
    h.exit.send(xiu_pty::Ended::Exit(0)).unwrap();
    recv(&h.wakes);
    h.tab.take_wake(5008);
    assert!(h.tab.widget.is_none() && h.tab.io.held_paste.is_none());
    h.tab.answer_widget(5009, Action::Paste);
    assert!(h.writes.try_recv().is_err());
}

#[test]
fn keyboard_approval_cannot_replace_a_paste_or_outlive_its_tab_request() {
    let mut h = Harness::new(Kind::Linux);
    let set = b"\x1b]20463;xiu-keyboard;1;set;german\x07";
    h.tab.paste(0, "one\ntwo");
    let paste = h.tab.widget.clone();
    feed(&mut h, set);
    h.tab.poll_io(1, true);
    assert_eq!(h.tab.widget, paste);
    assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 error "));
    h.tab.answer_widget(2, Action::Cancel);
    feed(&mut h, set);
    h.tab.poll_io(3, true);
    assert!(h.tab.asking_keyboard());
    h.tab.paste(4, "private");
    assert!(h.tab.asking_keyboard());
    // A second OSC arrives before the UI has handled its wake.
    feed(&mut h, b"\x1b]20463;xiu-keyboard;1;scan\x07");
    h.tab.answer_widget(5, Action::AllowKeyboard);
    assert_eq!(
        h.tab.state.with(|s| s.term.keyboard_activity(6)),
        Activity::Idle
    );
    assert!(h.writes.try_recv().is_err());
    h.tab.poll_io(7, true);
    assert!(h.tab.asking_keyboard());
    h.tab.state.with(|s| s.term.keyboard_release());
    h.tab.poll_io(8, false);
    assert!(h.tab.widget.is_none());
    feed(&mut h, set);
    approve_keyboard(&mut h);
    assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 ok "));
    assert_eq!(
        h.tab.state.with(|s| s.term.keyboard_saved_layout()),
        xiu_term::layout::Layout::German
    );
}

#[test]
fn the_key_that_ends_a_capture_owns_its_repeats_through_keyup() {
    for (request, press, expected) in [
        ("test;german", key("Enter", "Enter"), b"\r".as_slice()),
        ("scan", ctrl("KeyC", "c"), b"\x03"),
    ] {
        let mut h = Harness::new(Kind::Linux);
        owner(&mut h);
        feed(
            &mut h,
            format!("\x1b]20463;xiu-keyboard;1;{request}\x1b\\").as_bytes(),
        );
        approve_keyboard(&mut h);
        let _opened = recv(&h.writes);
        h.tab.program_key(1, &press);
        assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 done "));
        h.tab.program_key(
            2,
            &RawKey {
                repeat: true,
                ..press
            },
        );
        h.tab.program_key(
            3,
            &RawKey {
                pressed: false,
                ..press
            },
        );
        h.tab.ime_commit("after keyup");
        assert_eq!(recv(&h.writes), b"after keyup");
        h.tab.program_key(4, &press);
        assert_eq!(recv(&h.writes), expected);
    }
    let mut h = Harness::new(Kind::Linux);
    owner(&mut h);
    feed(&mut h, b"\x1b]20463;xiu-keyboard;1;test;german\x1b\\");
    approve_keyboard(&mut h);
    let _opened = recv(&h.writes);
    let chord = RawKey {
        mods: Mods {
            ctrl: true,
            shift: true,
            alt: false,
        },
        ..key("KeyW", "w")
    };
    h.tab.program_key(1, &chord);
    assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 done "));
    // Once the trial has ended, the shortcut router takes the chord's keyup.
    // Its next physical press is genuine even without seeing that release.
    h.tab.program_key(2, &key("KeyW", "w"));
    assert_eq!(recv(&h.writes), b"w");
}

#[test]
fn a_blocked_paste_waits_and_ctrl_c_closes_the_started_bracket_then_interrupts() {
    let (mut h, writes, release) = gated();
    owner(&mut h);
    feed(&mut h, b"\x1b[?2004h");
    let full = "x".repeat(PASTE_MAX);
    h.tab.paste(0, &full);
    assert!(h.tab.status().is_none());
    let first = recv(&writes);
    assert_eq!(first.len(), WRITE_CHUNK);
    assert!(first.starts_with(PASTE_START));
    h.tab.paste(1, &full);
    assert_eq!(
        h.tab.status(),
        Some("paste waiting for room · Ctrl+C cancels")
    );
    assert!(h.tab.widget.is_none());
    let waiting = h.tab.io.pending_paste.as_ref().unwrap().bytes.as_ptr();
    assert!(!h.tab.poll_io(49, false));
    assert_eq!(h.tab.io.pending_paste.as_ref().unwrap().retry_at, 51);
    assert!(!h.tab.poll_io(51, false));
    assert_eq!(
        h.tab.io.pending_paste.as_ref().map(|p| p.retry_at),
        Some(101)
    );
    assert_eq!(
        waiting,
        h.tab.io.pending_paste.as_ref().unwrap().bytes.as_ptr()
    );
    h.tab.program_key(52, &ctrl("KeyC", "c"));
    assert!(h.tab.io.pending_paste.is_none());
    assert_eq!(
        h.tab.io.dropped_paste_bytes as usize,
        2 * PASTE_MAX - WRITE_CHUNK + PASTE_START.len()
    );
    assert_eq!(
        h.tab.status().unwrap(),
        format!(
            "paste stopped: {} bytes not sent",
            h.tab.io.dropped_paste_bytes
        )
    );
    h.tab.program_key(52, &key("KeyZ", "z"));
    release.send(()).unwrap();
    assert_eq!(recv(&writes), PASTE_END);
    assert_eq!(recv(&writes), b"\x03");
    assert_eq!(recv(&writes), b"z");
    h.tab.program_key(53, &key("KeyA", "a"));
    assert_eq!(recv(&writes), b"a");
    assert_eq!(h.tab.status(), None);
}

#[test]
fn waiting_paste_rechecks_program_provenance_before_retry() {
    let mut h = Harness::new(Kind::Linux);
    feed(&mut h, b"\x1b[?2004h");
    let t = &mut h.tab;
    t.io.pending_paste = Some(WaitingPaste {
        text: "one\ntwo".into(),
        bytes: b"one\ntwo".to_vec(),
        bracketed: true,
        approved: false,
        retry_at: 50,
    });
    t.toggle_osc52();
    t.write_osc52(20, "one\ntwo".into(), |_| true);
    assert!(t.poll_io(50, false));
    assert!(t.io.pending_paste.is_none());
    assert_eq!(t.io.held_paste.as_deref(), Some("one\ntwo"));
    assert!(h.writes.try_recv().is_err());
    t.answer_widget(51, Action::Paste);
    assert_eq!(recv(&h.writes), b"\x1b[200~one\ntwo\x1b[201~");
}

#[test]
fn waiting_paste_rechecks_bracketed_mode_and_is_admitted_after_room_returns() {
    let (mut h, writes, release) = gated();
    feed(&mut h, b"\x1b[?2004h");
    h.tab.ime_commit("a");
    assert_eq!(recv(&writes), b"a");
    h.tab.ime_commit("b");
    let full = "\n".repeat(PASTE_MAX);
    h.tab.paste(1, &full);
    assert!(h.tab.status().unwrap().starts_with("paste waiting"));
    feed(&mut h, b"\x1b[?2004l");
    assert!(h.tab.poll_io(2, true));
    assert!(
        h.tab
            .widget
            .as_ref()
            .unwrap()
            .items
            .iter()
            .any(|i| i.action == Action::Paste)
    );
    assert!(h.tab.io.pending_paste.is_none());
    let single = "y".repeat(PASTE_MAX);
    h.tab.paste(3, &single);
    assert!(h.tab.status().unwrap().starts_with("paste waiting"));
    release.send(()).unwrap();
    assert_eq!(recv(&writes), b"b");
    assert!(h.tab.poll_io(53, false));
    assert_eq!(h.tab.status(), None);
    assert!(h.tab.io.pending_paste.is_none());
    let mut got = Vec::new();
    while got.len() < single.len() {
        got.extend(recv(&writes));
    }
    assert_eq!(got, single.as_bytes());
}

#[test]
fn a_second_paste_supersedes_the_waiter_and_a_full_queue_counts_a_dropped_key() {
    let (mut h, writes, release) = gated();
    owner(&mut h);
    h.tab.ime_commit("gate");
    assert_eq!(recv(&writes), b"gate");
    let full = "p".repeat(PASTE_MAX);
    h.tab.paste(1, &full);
    assert_eq!(h.tab.status(), None);
    h.tab.program_key(2, &key("KeyA", "a"));
    assert_eq!(h.tab.io.dropped_keys, 1);
    assert!(h.tab.flashing(2));
    h.tab.program_key(3, &key("KeyA", "a"));
    assert_eq!(h.tab.io.bell.until, Some(102));
    h.tab.paste(3, "old");
    assert!(h.tab.status().unwrap().starts_with("paste waiting"));
    h.tab.paste(4, "new");
    assert!(h.tab.status().unwrap().starts_with("paste waiting"));
    assert_eq!(h.tab.io.dropped_paste_bytes, 3);
    assert_eq!(h.tab.io.pending_paste.as_ref().unwrap().bytes, b"new");
    release.send(()).unwrap();
    let mut bytes = 0;
    while bytes < PASTE_MAX {
        bytes += recv(&writes).len();
    }
    assert!(h.tab.poll_io(54, false));
    assert_eq!(recv(&writes), b"new");
}

struct Foreground {
    id: Cell<u32>,
    calls: Cell<u32>,
}

impl ForegroundProbe for Foreground {
    fn sample(&self, _: &xiu_pty::session::Session) -> Option<Vec<u32>> {
        self.calls.set(self.calls.get() + 1);
        Some(vec![self.id.get()])
    }
}

#[test]
fn approval_rechecks_the_foreground_inside_the_conpty_sample_interval() {
    let mut h = Harness::new(Kind::Conpty);
    let fg = Foreground {
        id: Cell::new(71),
        calls: Cell::new(0),
    };
    feed(&mut h, b"\x1b]20463;xiu-keyboard;1;scan\x07");
    h.tab.probe_foreground(0, false, &fg);
    h.tab.poll_io(0, true);
    assert!(h.tab.asking_keyboard());
    fg.id.set(88);
    h.tab.probe_foreground(1, true, &fg);
    h.tab.answer_widget(1, Action::AllowKeyboard);
    assert_eq!(
        h.tab.state.with(|s| s.term.keyboard_activity(2)),
        Activity::Idle
    );
    assert!(h.writes.try_recv().is_err());
}

#[test]
fn a_changed_foreground_cancels_keep_and_renew_but_an_unchanged_job_keeps_its_scan() {
    for kind in [Kind::Linux, Kind::Conpty] {
        let mut h = Harness::new(kind);
        owner(&mut h);
        let fg = Foreground {
            id: Cell::new(71),
            calls: Cell::new(0),
        };
        h.tab.probe_foreground(0, true, &fg);
        assert_eq!(fg.calls.get(), 0);
        h.tab.probe_foreground(0, false, &fg);
        assert_eq!(fg.calls.get(), u32::from(kind == Kind::Linux));
        feed(&mut h, b"\x1b]20463;xiu-keyboard;1;scan\x1b\\");
        approve_keyboard(&mut h);
        assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 scan "));
        h.tab.probe_foreground(2, true, &fg);
        let count = fg.calls.get();
        h.tab.probe_foreground(501, false, &fg);
        assert_eq!(fg.calls.get(), count + u32::from(kind == Kind::Linux));
        assert_eq!(
            h.tab.state.with(|s| s.term.keyboard_activity(501)),
            Activity::Scan
        );
        fg.id.set(88);
        h.tab.probe_foreground(502, true, &fg);
        assert_eq!(h.tab.io.generation, 2);
        feed(
            &mut h,
            b"\x1b]20463;xiu-keyboard;1;keep\x1b\\\x1b]20463;xiu-keyboard;1;renew\x1b\\",
        );
        assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 done "));
        assert_eq!(
            h.tab.state.with(|s| s.term.keyboard_activity(503)),
            Activity::Idle
        );
    }
}

/// A child dies and says nothing. The shell's line editor (bytes made for this test, in the way of
/// zsh's redraw) then draws its line, with and without a recovery hook before it.
#[test]
fn the_line_editor_is_drawn_and_typed_in_after_a_child_that_left_modes_behind() {
    use crate::window::tests::{replay_frame, replay_surfaces};
    const HOOK: &str = "\x1b[!p\x1b[?2026;1000;1002;1003;1006;1016;1004l\x1b[<u\x1b[?1049l";
    const EDIT: &str = "\r\x1b[0m\x1b[J\x1b]133;A\x1b\\zeta> \x1b]133;B\x1b\\\x1b[K\x1b[?2004h";
    for (left, name) in [
        ("\x1b[?2026hhalf a frame", "synchronized output"),
        ("\x1b[?25l", "a hidden cursor"),
        ("\x1b[?1049h\x1b[H", "the alternate screen"),
        ("\x1b[3;5r\x1b[?6h", "margins and origin mode"),
        ("\x1b[?1003;1006;1004h", "mouse and focus reports"),
        ("\x1b[>31u", "kitty keys"),
        ("\x1b[?1h\x1b=", "application keys"),
        ("\x1b[31;7m", "colours"),
        ("\x1b]20463;xiu-keyboard;1;scan\x07", "a keyboard scan"),
        ("\x1b]20463;xiu-keyboard;1;test;german\x07", "a layout test"),
    ] {
        for hook in [true, false] {
            let mut h = Harness::new(Kind::Linux);
            owner(&mut h);
            let fg = Foreground {
                id: Cell::new(71),
                calls: Cell::new(0),
            };
            feed(&mut h, b"zeta> child\r\n");
            feed(&mut h, left.as_bytes());
            let captures = name.contains("keyboard") || name.contains("layout");
            if captures {
                h.tab.probe_foreground(0, false, &fg);
                approve_keyboard(&mut h);
                assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 "));
            }
            fg.id.set(88);
            let draw = format!("{}{EDIT}", if hook { HOOK } else { "" });
            feed(&mut h, draw.as_bytes());
            h.tab.probe_foreground(1, false, &fg);
            h.tab.poll_io(1, true);
            let Harness {
                tab,
                output,
                wakes,
                writes,
                exit: _exit,
                ..
            } = h;
            let mut scene = replay_surfaces([tab]);
            let line = |t: &xiu_term::Term| {
                let lines = t.screen_lines();
                (lines[t.cursor().row].clone(), t.cursor().col)
            };
            // An update that nobody ends holds the picture for 150 ms at most.
            let first = replay_frame(&mut scene, 1, |t, _| line(t));
            let held = name == "synchronized output" && !hook;
            assert_eq!(first.is_none(), held, "{name}");
            let shown = replay_frame(&mut scene, 151, |t, _| line(t)).expect(name);
            assert_eq!(shown, ("zeta>".into(), 6), "{name} hook {hook}");
            let tab = scene.get_mut(1).unwrap();
            assert_eq!(
                tab.state.with(|s| s.term.keyboard_activity(151)),
                Activity::Idle,
                "{name}"
            );
            tab.ime_commit("ls");
            assert_eq!(recv(&writes), b"ls", "{name}");
            output.send(b"ls".to_vec()).unwrap();
            recv(&wakes);
            scene.get_mut(1).unwrap().take_wake(152);
            let typed = replay_frame(&mut scene, 152, |t, look| {
                assert!(look.cursor_visible || (name == "a hidden cursor" && !hook));
                line(t)
            });
            assert_eq!(typed, Some(("zeta> ls".into(), 8)), "{name} hook {hook}");
            if hook {
                let tab = scene.get_mut(1).unwrap();
                tab.program_key(153, &key("ArrowUp", "ArrowUp"));
                assert_eq!(recv(&writes), b"\x1b[A", "{name}");
                tab.program_key(154, &key("KeyA", "a"));
                assert_eq!(recv(&writes), b"a", "{name}");
            }
        }
    }
}

/// `exec vim` keeps the shell's pid. Closing the native tab names that program instead of
/// treating the tab as an idle shell.
#[test]
fn closing_names_an_execd_program_at_the_shell_pid() {
    let mut h = Harness::new(Kind::Linux);
    h.tab.program = "/bin/bash".into();
    *h.running.lock().unwrap() = Some(vec![Proc {
        pid: 71,
        name: "vim".into(),
        idle_helper: false,
    }]);
    assert_eq!(h.tab.request_close(5, CloseTarget::Tab), CloseAction::Wait);
    let menu = h
        .tab
        .widget
        .as_ref()
        .expect("an exec'd program asks before the tab closes");
    assert!(
        menu.title_lines.iter().any(|line| line.contains("vim")),
        "the exec'd program was classified idle"
    );
    assert_eq!(h.tab.life.phase(), Phase::Running);
    assert!(h.closed.try_recv().is_err());
}

#[test]
fn idle_closes_at_once_and_busy_unknown_or_opaque_wait_for_an_answer() {
    let shell = Proc {
        pid: 71,
        name: "sh".into(),
        idle_helper: false,
    };
    for (processes, profile, expected) in [
        (
            Some(vec![
                shell.clone(),
                Proc {
                    pid: 72,
                    name: "vim".into(),
                    idle_helper: false,
                },
            ]),
            "sh",
            "vim",
        ),
        (None, "sh", "could not be read"),
        (Some(vec![shell.clone()]), "ssh", "ssh"),
    ] {
        let mut h = Harness::new(Kind::Linux);
        h.tab.program = "sh".into();
        h.tab.profile = profile.into();
        *h.running.lock().unwrap() = processes;
        assert_eq!(h.tab.request_close(5, CloseTarget::Tab), CloseAction::Wait);
        let menu = h.tab.widget.clone().unwrap();
        assert!(menu.title_lines[0].contains(expected));
        assert_eq!(
            menu.items.iter().map(|i| i.action).collect::<Vec<_>>(),
            [Action::InterruptAndClose, Action::CloseNow, Action::Cancel]
        );
        assert_eq!(menu.items[menu.default].action, Action::InterruptAndClose);
        assert_eq!(
            h.tab.request_close(6, CloseTarget::Window),
            CloseAction::Wait
        );
        assert_eq!(h.tab.close_target(), Some(CloseTarget::Window));
        let window = h.tab.widget.as_ref().unwrap();
        assert_eq!(window.title_lines[0], "Tab 1");
        assert!(window.title_lines[1].contains(expected));
        assert!(
            window
                .items
                .iter()
                .all(|i| i.scope == xiu_core::menu::Scope::Window)
        );
        h.tab.widget.as_mut().unwrap().focus = 2;
        h.tab.request_close(7, CloseTarget::Tab);
        h.tab.request_close(10007, CloseTarget::Window);
        assert_eq!(
            h.tab.widget.as_ref().unwrap().focus,
            2,
            "repeat focuses existing question"
        );
        h.tab.answer_widget(10008, Action::EndForcibly);
        assert_eq!(h.forced.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(h.tab.life.phase(), Phase::Running);
        h.tab.answer_widget(10009, Action::Cancel);
        assert!(h.tab.widget.is_none() && !h.tab.awaiting_close());
        assert!(h.closed.try_recv().is_err() && h.writes.try_recv().is_err());
    }
    let mut h = Harness::new(Kind::Linux);
    h.tab.program = "sh".into();
    *h.running.lock().unwrap() = Some(vec![shell]);
    feed(&mut h, b"ready");
    assert_eq!(h.tab.request_close(5, CloseTarget::Tab), CloseAction::Wait);
    assert_eq!(h.tab.life.phase(), Phase::Closing);
    loop {
        assert!(matches!(recv(&h.wakes), UserEvent::PtyOutput { tab: 1 }));
        if h.tab.take_wake(6).close_ack {
            break;
        }
    }
    assert_eq!(h.tab.finish_close(6, true), Some(CloseTarget::Tab));
    assert_eq!(h.forced.load(std::sync::atomic::Ordering::SeqCst), 0);

    // The pty has received its graceful close, but the writer has not yet
    // returned from its active write: Closed cannot acknowledge this request.
    let (mut h, writes, release) = gated();
    *h.running.lock().unwrap() = Some(Vec::new());
    h.tab.ime_commit("gate");
    assert_eq!(recv(&writes), b"gate");
    assert_eq!(
        h.tab.request_close(50, CloseTarget::Window),
        CloseAction::Wait
    );
    recv(&h.closed);
    assert_eq!(h.tab.finish_close(5049, false), None);
    assert_eq!(h.tab.finish_close(5050, false), Some(CloseTarget::Window));
    assert_eq!(h.forced.load(std::sync::atomic::Ordering::SeqCst), 0);
    release.send(()).unwrap();
}

fn busy(h: &Harness) {
    *h.running.lock().unwrap() = Some(vec![Proc {
        pid: 72,
        name: "editor".into(),
        idle_helper: false,
    }]);
}

/// A shell that waits with its helpers has nothing to lose, so its tab goes without a question. As soon as a helper
/// has started a program, closing asks, and names that program alone.
#[test]
fn a_tab_with_idle_helpers_closes_at_once_and_asks_for_what_one_of_them_started() {
    let process = |pid, name: &str, idle_helper| Proc {
        pid,
        name: name.into(),
        idle_helper,
    };
    for works in [false, true] {
        let mut h = Harness::new(Kind::Conpty);
        h.tab.program = "zeta.exe".into();
        let mut list = vec![process(71, "zeta.exe", false)];
        list.extend((72..78).map(|pid| process(pid, "zeta.exe", true)));
        if works {
            list.push(process(78, "cargo.exe", false));
        }
        *h.running.lock().unwrap() = Some(list);
        h.tab.request_close(5, CloseTarget::Tab);
        let asked = h.tab.widget.as_ref().map(|menu| &menu.title_lines[0]);
        if works {
            assert_eq!(asked.unwrap(), "this tab runs cargo.exe");
            assert!(h.closed.try_recv().is_err());
        } else {
            assert_eq!(asked, None);
            recv(&h.closed);
        }
    }
}

/// The shell went and left programs behind: they too are said once with their number, and its helpers not at all.
#[test]
fn what_a_shell_left_behind_is_named_once_and_without_its_helpers() {
    let mut h = Harness::new(Kind::Conpty);
    let left = [("job.exe", false), ("zeta.exe", true), ("job.exe", false)];
    let list = left
        .iter()
        .zip(72..)
        .map(|((name, idle_helper), pid)| Proc {
            pid,
            name: name.to_string(),
            idle_helper: *idle_helper,
        });
    *h.running.lock().unwrap() = Some(list.collect());
    h.exit.send(xiu_pty::Ended::Exit(0)).unwrap();
    recv(&h.wakes);
    h.tab.take_wake(1);
    let words = &h.tab.widget.as_ref().unwrap().title_lines[0];
    assert_eq!(words, "The shell exited. Still running: job.exe (2)");
}

#[test]
fn an_unscheduled_close_leaves_a_retryable_notice_in_the_tabs_chrome() {
    use crate::tab::closing::Hangup;
    use xiu_core::menu::{Identity, Reserved};
    for (from, words) in [
        (Hangup::Requested, "could not begin its close"),
        (Hangup::AfterExit, "could not close"),
    ] {
        let mut h = Harness::new(Kind::Linux);
        busy(&h);
        h.tab.request_close(0, CloseTarget::Window);
        h.tab
            .hangup_result(from, Err(std::io::ErrorKind::WouldBlock.into()));
        assert_eq!(h.tab.close_target(), None);
        let notice = h.tab.widget.as_ref().unwrap();
        assert_eq!(notice.identity, Identity::Reserved(Reserved::Notice));
        assert!(notice.title_lines[0].contains(words));
        assert_eq!(notice.items[0].action, Action::Ok);
        assert_eq!(notice.items[0].scope, xiu_core::menu::Scope::Tab);
        h.tab.answer_widget(1, Action::Ok);
        assert!(h.tab.widget.is_none());
        h.tab.request_close(2, CloseTarget::Tab);
        assert_eq!(
            h.tab.widget.as_ref().unwrap().identity,
            Identity::Reserved(Reserved::End)
        );
    }
}

#[test]
fn window_cancel_restores_the_unanswered_paste_without_sending_it() {
    let mut h = Harness::new(Kind::Linux);
    busy(&h);
    h.tab.paste(0, "first\nsecond");
    h.tab.widget.as_mut().unwrap().focus = 0;
    let before = h.tab.widget.clone();
    h.tab.request_close(1, CloseTarget::Window);
    assert_eq!(h.tab.close_target(), Some(CloseTarget::Window));
    h.tab.answer_widget(2, Action::Paste);
    h.tab.paste(3, "replacement\nignored");
    assert!(h.writes.try_recv().is_err());
    h.tab.answer_widget(4, Action::Cancel);
    assert_eq!(h.tab.widget, before);
    assert!(h.writes.try_recv().is_err());
    h.tab.answer_widget(5, Action::Paste);
    assert_eq!(recv(&h.writes), b"first\rsecond");

    h.tab.paste(6, "another\npaste");
    h.tab.request_close(7, CloseTarget::Window);
    h.tab.answer_widget(8, Action::InterruptAndClose);
    assert!(h.tab.io.held_paste.is_none());
    assert_eq!(recv(&h.writes), [3]);
}

#[test]
fn window_cancel_resumes_a_waiting_paste_after_room_returns() {
    let (mut h, writes, release) = gated();
    busy(&h);
    h.tab.ime_commit("gate");
    recv(&writes);
    h.tab.paste(0, &"a".repeat(PASTE_MAX));
    h.tab.paste(1, "wait");
    assert!(h.tab.io.pending_paste.is_some());
    h.tab.request_close(2, CloseTarget::Window);
    assert_eq!(h.tab.io_deadline(), Some(502));
    release.send(()).unwrap();
    let mut sent = 0;
    while sent < PASTE_MAX {
        sent += recv(&writes).len();
    }
    h.tab.poll_io(52, true);
    assert!(h.tab.io.pending_paste.is_some() && writes.try_recv().is_err());
    h.tab.answer_widget(53, Action::Cancel);
    h.tab.poll_io(53, false);
    assert_eq!(recv(&writes), b"wait");
    assert!(h.tab.io.pending_paste.is_none());
}

#[test]
fn window_cancel_restores_left_behind_but_never_a_stale_paste_or_job() {
    for exited_under_window in [false, true] {
        let mut h = Harness::new(Kind::Conpty);
        busy(&h);
        h.tab.paste(0, "stale\npaste");
        if exited_under_window {
            h.tab.request_close(1, CloseTarget::Window);
        }
        h.exit.send(xiu_pty::Ended::Exit(0)).unwrap();
        recv(&h.wakes);
        let update = h.tab.take_wake(2);
        assert!(!update.close_ack);
        if !exited_under_window {
            h.tab.request_close(3, CloseTarget::Window);
        }
        assert!(
            h.tab
                .widget
                .as_ref()
                .unwrap()
                .items
                .iter()
                .any(|i| i.action == Action::CloseNow)
        );
        h.tab.answer_widget(4, Action::Cancel);
        let menu = h.tab.widget.as_ref().unwrap();
        assert!(menu.title_lines[0].contains("editor"));
        assert_eq!(menu.items[menu.focus].action, Action::KeepTab);
        assert!(h.tab.io.held_paste.is_none());
        h.tab.answer_widget(5, Action::Paste);
        assert!(h.writes.try_recv().is_err());
        h.tab.request_close(6, CloseTarget::Window);
        *h.running.lock().unwrap() = Some(Vec::new());
        assert!(h.tab.poll_left_behind(502));
        h.tab.answer_widget(503, Action::Cancel);
        assert!(h.tab.widget.is_none());
        recv(&h.closed);
    }
}

#[test]
fn cancelling_the_window_question_preserves_an_already_authorized_tab_close() {
    for opaque in [true, false] {
        let (mut h, writes, release) = gated();
        busy(&h);
        if opaque {
            h.tab.profile = "ssh".into();
        }
        h.tab.ime_commit("gate");
        recv(&writes);
        h.tab.request_close(0, CloseTarget::Tab);
        h.tab.answer_widget(1, Action::CloseNow);
        recv(&h.closed);
        assert_eq!(h.tab.finish_close(5001, false), None);
        let previous = h.tab.widget.clone();
        assert_eq!(previous.is_none(), opaque);
        h.tab.request_close(5002, CloseTarget::Window);
        assert_eq!(h.tab.close_target(), Some(CloseTarget::Window));
        assert_eq!(h.tab.status(), Some("closing"));
        h.tab.answer_widget(5003, Action::Cancel);
        assert_eq!(h.tab.close_target(), Some(CloseTarget::Tab));
        assert_eq!(h.tab.status(), Some("closing"));
        assert_eq!(previous, h.tab.widget);
        assert_eq!(h.forced.load(std::sync::atomic::Ordering::SeqCst), 0);
        release.send(()).unwrap();
        while !h.tab.session.is_closed() {
            recv(&h.wakes);
            h.tab.take_wake(5004);
        }
        assert_eq!(h.tab.finish_close(5005, false), Some(CloseTarget::Tab));
    }
}

#[test]
fn only_a_failed_nonopaque_close_now_answers_end_forcibly() {
    for opaque in [false, true] {
        let (mut h, writes, release) = gated();
        busy(&h);
        if opaque {
            h.tab.profile = "ssh".into();
        }
        h.tab.ime_commit("gate");
        recv(&writes);
        h.tab.request_close(0, CloseTarget::Tab);
        h.tab.answer_widget(1, Action::CloseNow);
        recv(&h.closed); // The input is still open while the write is blocked.
        assert_eq!(h.tab.status(), Some("closing"));
        assert_eq!(h.tab.finish_close(5000, false), None);
        assert!(h.tab.widget.is_none());
        assert_eq!(h.tab.finish_close(5500, false), None);
        assert_eq!(h.forced.load(std::sync::atomic::Ordering::SeqCst), 0);
        if opaque {
            assert!(h.tab.widget.is_none());
            h.tab.request_close(5501, CloseTarget::Window);
            assert_eq!(h.tab.close_target(), Some(CloseTarget::Window));
            assert!(
                h.tab
                    .widget
                    .as_ref()
                    .unwrap()
                    .items
                    .iter()
                    .all(|i| i.action != Action::EndForcibly)
            );
            h.tab.answer_widget(5502, Action::CloseNow);
            h.tab.answer_widget(5503, Action::EndForcibly);
        } else {
            let menu = h.tab.widget.as_ref().unwrap();
            assert_eq!(
                menu.items.iter().map(|i| i.action).collect::<Vec<_>>(),
                [Action::EndForcibly, Action::Cancel]
            );
            assert_eq!(menu.items[menu.default].action, Action::Cancel);
            h.tab.answer_widget(5501, Action::EndForcibly);
            h.tab.answer_widget(5502, Action::EndForcibly);
        }
        assert_eq!(
            h.forced.load(std::sync::atomic::Ordering::SeqCst),
            usize::from(!opaque)
        );
        assert_eq!(h.tab.finish_close(6000, false), None);
        release.send(()).unwrap();
        while !h.tab.session.is_closed() {
            recv(&h.wakes);
            h.tab.take_wake(6001);
        }
        assert_eq!(
            h.tab.finish_close(6001, false),
            Some(if opaque {
                CloseTarget::Window
            } else {
                CloseTarget::Tab
            })
        );
    }
}

#[test]
fn interrupt_sends_ctrl_c_waits_for_the_job_and_only_reasks_at_ten_seconds() {
    for job_ends in [true, false] {
        let mut h = Harness::new(Kind::Linux);
        busy(&h);
        h.tab.request_close(0, CloseTarget::Tab);
        h.tab.answer_widget(5, Action::InterruptAndClose);
        assert_eq!(recv(&h.writes), [3]);
        assert_eq!(h.tab.status(), Some("closing"));
        assert!(h.closed.try_recv().is_err());
        if job_ends {
            *h.running.lock().unwrap() = Some(Vec::new());
            assert_eq!(h.tab.finish_close(504, false), None);
            assert!(h.closed.try_recv().is_err());
            assert_eq!(h.tab.finish_close(505, false), None);
            recv(&h.closed);
            assert_eq!(h.tab.finish_close(506, true), Some(CloseTarget::Tab));
        } else {
            for at in (505..=9505).step_by(500) {
                assert_eq!(h.tab.finish_close(at, false), None);
                assert!(h.tab.widget.is_none());
            }
            assert_eq!(h.tab.finish_close(10005, false), None);
            let menu = h.tab.widget.as_ref().unwrap();
            assert!(menu.title_lines[0].contains("editor"));
            assert_eq!(menu.items[menu.default].action, Action::InterruptAndClose);
            assert!(h.closed.try_recv().is_err());
            h.tab.answer_widget(10006, Action::Cancel);
            assert!(h.tab.accepts_input() && h.tab.status().is_none());
        }
        assert_eq!(h.forced.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}

#[test]
fn osc_prompt_marks_change_only_the_opaque_question_words() {
    let mut h = Harness::new(Kind::Linux);
    h.tab.profile = "ssh".into();
    for mark in [None, Some('A'), Some('B'), Some('C'), Some('D')] {
        if let Some(m) = mark {
            feed(&mut h, format!("\x1b]133;{m}\x07").as_bytes());
        }
        h.tab.request_close(1, CloseTarget::Tab);
        let menu = h.tab.widget.as_ref().unwrap();
        assert_eq!(
            menu.title_lines[0].contains("prompt is showing"),
            matches!(mark, Some('A' | 'B'))
        );
        h.tab.answer_widget(2, Action::Cancel);
        assert!(h.closed.try_recv().is_err());
    }
}

#[test]
fn a_left_behind_close_hangs_up_and_preserves_the_ended_tab() {
    let mut h = Harness::new(Kind::Conpty);
    busy(&h);
    h.exit.send(xiu_pty::Ended::Exit(0)).unwrap();
    recv(&h.wakes);
    let update = h.tab.take_wake(5);
    assert!(update.notices.is_empty() && !update.close_ack);
    let menu = h.tab.widget.as_ref().unwrap();
    assert!(menu.title_lines[0].contains("editor"));
    assert_eq!(menu.items[menu.default].action, Action::KeepTab);
    h.tab.answer_widget(6, Action::CloseThem);
    assert_eq!(h.tab.status(), Some("closing"));
    recv(&h.closed);
    while !h.tab.ended() {
        recv(&h.wakes);
        let update = h.tab.take_wake(7);
        assert_eq!(h.tab.finish_close(7, update.close_ack), None);
    }
    assert!(h.tab.widget.is_none());
    assert_eq!(h.forced.load(std::sync::atomic::Ordering::SeqCst), 0);
}

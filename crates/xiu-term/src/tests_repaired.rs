//! Cases that are easy to get wrong, each once a fault. None starts anything.

use std::collections::HashSet;
use std::sync::Arc;

use crate::grid::XIU_WROTE;
use crate::input::{Key, KeyInput, Mods, Named, encode_key};
use crate::select::{NoSubst, Point, RunSubst, SelKind};
use crate::tables::{LINK_BYTES_MAX, Link, Links};
use crate::testing::Rng;
use crate::{Config, Event, MouseMode, TabKind, Term, ViewerAction};

fn term(cols: usize, rows: usize) -> Term {
    of(TabKind::Program, cols, rows)
}

fn of(kind: TabKind, cols: usize, rows: usize) -> Term {
    Term::new(Config {
        cols,
        rows,
        kind,
        ..Default::default()
    })
}

fn feed(t: &mut Term, s: &str) {
    t.advance(s.as_bytes());
}

fn line(t: &Term, r: usize) -> String {
    t.screen_lines()[r].clone()
}

fn everything(t: &Term) -> String {
    let mut s = t.scrollback_lines().join("\n");
    s.push('\n');
    s.push_str(&t.screen_lines().join("\n"));
    s
}

// ---- a shorter screen with the cursor above rows that must go ----

/// The rows above the cursor go into the scrollback, never the cursor's own; what is still over goes from below
/// it. The cursor stays on the screen, and its row is kept.
#[test]
fn shorter_with_the_cursor_near_the_top() {
    for kind in [TabKind::Program, TabKind::ConptyInbox] {
        for cursor_row in [1usize, 3] {
            let mut t = of(kind, 20, 10);
            let text: Vec<String> = (0..10).map(|i| format!("l{i}")).collect();
            feed(&mut t, &text.join("\r\n"));
            feed(&mut t, &format!("\x1b[{cursor_row};1H"));
            t.resize(20, 5);
            feed(&mut t, "X");
            assert!(t.cursor().row < t.rows(), "{kind:?}");
            assert_eq!(
                t.cursor().row,
                0,
                "{kind:?}: the cursor's row is the screen's top"
            );
            let all = everything(&t);
            assert!(
                all.contains(&format!("X{}", cursor_row - 1)),
                "{kind:?}: the cursor's row lost: {all:?}"
            );
            // the rows above it are in the scrollback, in order
            for i in 0..cursor_row - 1 {
                assert_eq!(t.scrollback_lines()[i], format!("l{i}"), "{kind:?}");
            }
        }
    }
}

/// Only the height changes: random cursor rows with content below them, any number of shorter and taller
/// screens. Nothing panics, the cursor stays on the screen, and every line above and on the cursor's row is kept.
#[test]
fn random_heights_keep_the_cursor_and_the_lines_above_it() {
    let mut rng = Rng(0x0231_0231_BEEF);
    for round in 0..300 {
        let kind = if round % 2 == 0 {
            TabKind::Program
        } else {
            TabKind::ConptyInbox
        };
        let (cols, r0) = (12 + rng.below(30) as usize, 3 + rng.below(20) as usize);
        let mut t = of(kind, cols, r0);
        let n = r0 + rng.below(10) as usize;
        let words: Vec<String> = (0..n).map(|i| format!("w{round}x{i}")).collect();
        feed(&mut t, &words.join("\r\n"));
        let cr = rng.below(r0 as u64) as usize;
        feed(&mut t, &format!("\x1b[{};1H", cr + 1));
        // the words at and above the cursor's row: those a resize must keep
        let mut above = t.scrollback_lines();
        above.extend(t.screen_lines().into_iter().take(cr + 1));
        for _ in 0..4 {
            let rows = 1 + rng.below(30) as usize;
            t.resize(cols, rows);
            assert!(
                t.cursor().row < t.rows(),
                "round {round} ({kind:?}): cursor off the screen"
            );
        }
        let all = everything(&t);
        for w in above.iter().filter(|w| !w.is_empty()) {
            assert!(
                all.contains(w.as_str()),
                "round {round} ({kind:?}): {w} lost"
            );
        }
    }
}

// ---- ICH, DCH and insert mode move a wide character whole ----

#[test]
fn dch_ich_and_insert_mode_move_a_wide_character_whole() {
    let cases = [
        // DCH, ICH and insert mode
        ("ab修cd\r\x1b[2P", "修cd"),
        ("ab修cd\x1b[1;3H\x1b[@", "ab 修cd"),
        ("ab修cd\x1b[1;3H\x1b[4hX\x1b[4l", "abX修cd"),
        // the same with the wide character at the right edge
        ("abcdefgh修\x1b[1;7H\x1b[2P", "abcdef修"),
        ("abcdefg修\x1b[1;8H\x1b[@", "abcdefg 修"),
        ("abcdefg修\x1b[1;8H\x1b[4hX\x1b[4l", "abcdefgX修"),
    ];
    for (s, want) in cases {
        let mut t = term(10, 2);
        feed(&mut t, s);
        assert_eq!(line(&t, 0), want, "{s:?}");
    }
    // an edit that splits the pair still clears it: DCH from its right half, ICH at its right half
    let mut t = term(10, 2);
    feed(&mut t, "ab修cd\x1b[1;4H\x1b[P");
    assert_eq!(line(&t, 0), "ab cd");
    let mut t = term(10, 2);
    feed(&mut t, "ab修cd\x1b[1;4H\x1b[@");
    assert_eq!(line(&t, 0), "ab   cd");
}

// ---- a full table of live entries costs at most a scan per 8 KiB ----

#[test]
fn a_full_cluster_table_is_scanned_at_most_once_per_8_kib() {
    let mut t = term(240, 67);
    // 13,440 cells of 16 code points each: more live clusters than the table holds
    let cell = format!("e{}", "\u{301}".repeat(15));
    feed(&mut t, &cell.repeat(240 * 56));
    assert!(t.counts().clusters_full > 0);
    let scans = t.counts().cluster_scans;
    // 2,000 new clusters on fresh cells, 6,000 bytes: the table is still full of live ones
    feed(&mut t, &format!("\x1b[58;1H{}", "a\u{301}".repeat(2000)));
    assert!(
        t.counts().cluster_scans - scans <= 1,
        "{} scans for 6,000 bytes",
        t.counts().cluster_scans - scans
    );
    // and 8 KiB later a scan may run again
    let scans = t.counts().cluster_scans;
    feed(&mut t, &" ".repeat(8 << 10));
    feed(&mut t, "\x1b[64;1Ha\u{301}");
    assert_eq!(t.counts().cluster_scans - scans, 1);
}

/// A full table of entries nothing holds is still collected at once, and the marks are kept.
#[test]
fn a_full_table_of_dead_clusters_is_collected_at_once() {
    let mut t = term(40, 4);
    let mut dropped = 0;
    for round in 0..100 {
        // 160 cells of distinct clusters, then erased: dead entries pile up until the table is full
        let mut s = String::from("\x1b[H\x1b[2J");
        for k in 0..160u32 {
            s.push(char::from_u32(0x4E00 + round * 160 + k).unwrap_or('x'));
            s.push_str(&"\u{301}".repeat(14));
        }
        feed(&mut t, &s);
        dropped = t.counts().marks_dropped;
    }
    assert!(t.counts().clusters_full > 0, "the table filled");
    assert_eq!(dropped, 0, "no mark dropped while dead entries could go");
}

#[test]
fn a_full_link_table_is_scanned_at_most_once_per_8_kib() {
    let mut t = term(240, 67);
    let mut fill = String::new();
    for i in 0..crate::tables::LINKS_MAX {
        fill.push_str(&format!("\x1b]8;;https://h/{i}\x07x"));
    }
    fill.push_str("\x1b]8;;\x07");
    feed(&mut t, &fill);
    let scans = t.counts().link_scans;
    let mut more = String::new();
    for i in 0..300 {
        more.push_str(&format!("\x1b]8;;https://n/{i}\x07"));
    }
    assert!(more.len() < 8 << 10);
    feed(&mut t, &more);
    assert!(t.counts().link_scans - scans <= 1);
    assert!(t.counts().links_full > 0);
}

/// A full extras table of live underline colours is scanned at most once per 8 KiB, as clusters and links are.
#[test]
fn a_full_extras_table_is_scanned_at_most_once_per_8_kib() {
    let mut t = term(1000, 66);
    let mut fill = String::new();
    for i in 0..crate::tables::EXTRAS_MAX as u32 {
        fill.push_str(&format!(
            "\x1b[58;2;{};{};{}mx",
            i >> 16,
            (i >> 8) & 255,
            i & 255
        ));
    }
    feed(&mut t, &fill);
    let scans = t.counts().extra_scans;
    let mut more = String::new();
    for i in 0..300u32 {
        more.push_str(&format!("\x1b[58;2;200;{};{}m", i >> 8, i & 255));
    }
    assert!(more.len() < 8 << 10);
    feed(&mut t, &more);
    assert!(t.counts().extras_full > 0);
    assert!(t.counts().extra_scans - scans <= 1);
}

// ---- REP's work budget ----

/// 16 cells a byte read plus one screen, per read: past it a REP writes nothing more, and the clamp is counted.
#[test]
fn rep_has_a_work_budget_per_read() {
    // within one read: 200 × 13 bytes ask for about 200 screens; the budget is one screen and 41,600 cells
    let mut t = term(80, 24);
    let flood = "\x1b[Hx\x1b[65535b".repeat(200);
    feed(&mut t, &format!("{flood}\x1b[2J\x1b[Hy\x1b[5b"));
    assert_eq!(
        line(&t, 0),
        "y",
        "the budget is spent: the last REP wrote nothing"
    );
    assert!(t.counts().rep_clamped >= 200);
    // a new read earns 16 cells a byte: the same REP writes in full
    feed(&mut t, "\x1b[2J\x1b[Hy\x1b[5b");
    assert_eq!(line(&t, 0), "yyyyyy");
    // a program's REP to fill lines is never clamped: 24 lines of 79 repeats in one read
    let mut t = term(80, 24);
    let fill: String = (1..=24).map(|r| format!("\x1b[{r};1H-\x1b[79b")).collect();
    feed(&mut t, &fill);
    assert_eq!(t.counts().rep_clamped, 0);
    assert!((0..24).all(|r| line(&t, r) == "-".repeat(80)));
}

/// What a read leaves of the budget is carried to the next, so small reads earn what one large read does: 200 sequences
/// of `x CSI 65535 b`, read one sequence, one byte or three bytes at a time, write at most the first screen plus 16
/// cells a byte (and each `x`), and REP keeps writing at that rate.
#[test]
fn rep_budget_is_carried_across_small_reads() {
    let unit = "x\x1b[65535b";
    let reads = 200;
    let stream = unit.repeat(reads);
    for size in [unit.len(), 1, 3] {
        let mut t = term(80, 24);
        for chunk in stream.as_bytes().chunks(size) {
            t.advance(chunk);
        }
        let scrolled = t.line_of(0, 0) as usize;
        let earned = 80 * 24 + reads * (16 * unit.len() + 1);
        assert!(
            scrolled * 80 <= earned,
            "reads of {size}: {scrolled} rows scrolled, {earned} cells earned"
        );
        assert!(
            scrolled * 80 + 2 * 80 * 24 >= earned,
            "reads of {size}: REP still writes 16 cells a byte ({scrolled} rows scrolled)"
        );
        assert!(t.counts().rep_clamped >= reads as u64 - 1);
    }
}

/// At most one screen is carried. 10,000 bytes that write nothing earn 160,000 cells, but the next read's REP from the
/// top-left corner gets one screen plus its own 16 cells a byte: it fills the screen and three more rows, not the two
/// screens the clamp to the screen's size alone would let it.
#[test]
fn rep_budget_banks_at_most_one_screen() {
    let mut t = term(80, 24);
    feed(&mut t, &"\r".repeat(10_000));
    feed(&mut t, "\x1b[Hx\x1b[65535b");
    // 1 + (80 * 24 + 12 * 16) cells from (0, 0) (`ESC [ H x ESC [ 6 5 5 3 5 b` is 12 bytes): the screen, then 193
    // cells over three new rows
    assert_eq!(t.line_of(0, 0), 3);
    assert_eq!(t.counts().rep_clamped, 1);
    // a new tab starts with one screen banked: the same read alone does the same
    let mut t = term(80, 24);
    feed(&mut t, "\x1b[Hx\x1b[65535b");
    assert_eq!(t.line_of(0, 0), 3);
}

// ---- the scrollback's cap counts link addresses ----

/// Each row's links' addresses count in its bytes, so the cap holds what the scrollback really keeps.
#[test]
fn scrollback_bytes_count_link_addresses() {
    let cap = 256 << 10;
    let mut t = Term::new(Config {
        cols: 80,
        rows: 4,
        scrollback_bytes: cap,
        ..Default::default()
    });
    let long = "a".repeat(3800);
    for row in 0..120 {
        let mut s = String::new();
        for k in 0..40 {
            s.push_str(&format!("\x1b]8;;https://h/{row}/{k}/{long}\x1b\\x"));
        }
        s.push_str("\x1b]8;;\x1b\\\r\n");
        feed(&mut t, &s);
    }
    let mut seen: HashSet<usize> = HashSet::new();
    let mut held = 0usize;
    for r in t.scrollback().iter() {
        for run in r.runs.iter() {
            if let Some(l) = &run.link
                && seen.insert(Arc::as_ptr(&l.uri) as *const u8 as usize)
            {
                held += l.uri.len();
            }
        }
    }
    assert!(held > 0, "links reached the scrollback");
    assert!(
        t.scrollback().bytes() >= held && t.scrollback().bytes() <= cap,
        "bytes() {} against {held} held and the cap {cap}",
        t.scrollback().bytes()
    );
}

/// The link table is capped in bytes beside its count; collecting frees them.
#[test]
fn the_link_table_is_capped_in_bytes() {
    let mut l = Links::default();
    let big = "a".repeat(4000);
    let mut n = 0;
    while l
        .intern(Link {
            id: None,
            uri: format!("https://h/{n}/{big}").into(),
        })
        .is_some()
    {
        n += 1;
    }
    assert!(n < crate::tables::LINKS_MAX, "the bytes stopped it first");
    assert!(l.bytes() <= LINK_BYTES_MAX && l.bytes() + 4020 > LINK_BYTES_MAX);
    l.collect(&[]);
    assert_eq!(l.bytes(), 0);
}

// ---- a scroll keeps a selection ----

/// One line feed scrolls the screen; the selected row moves up with its absolute line, its cells unchanged.
#[test]
fn a_visible_selection_survives_a_scroll_and_decscnm() {
    let mut t = term(10, 4);
    feed(&mut t, "a\r\nkeep\r\nb\r\nc");
    let l = t.line_of(1, 0);
    t.select_start(Point { line: l, col: 0 }, SelKind::Lines);
    assert_eq!(t.selection_text().as_deref(), Some("keep"));
    feed(&mut t, "\r\nd");
    assert_eq!(line(&t, 0), "keep");
    assert_eq!(t.selection_text().as_deref(), Some("keep"));
    // the screen's colours inverted and back: no cell changed
    feed(&mut t, "\x1b[?5h\x1b[?5l");
    assert_eq!(t.selection_text().as_deref(), Some("keep"));
    // a selection on a row the scroll brings in new is cleared
    let last = t.line_of(3, 0) + 1;
    t.select_start(Point { line: last, col: 0 }, SelKind::Chars);
    feed(&mut t, "\r\ne");
    assert!(t.selection().is_none());
}

/// Where cells move under the selection, it goes: a scroll inside a region, and on the alternate screen.
#[test]
fn a_scroll_that_moves_cells_under_a_selection_clears_it() {
    let mut t = term(10, 4);
    feed(&mut t, "\x1b[?1049h\x1b[Ha\r\nkeep\r\nb\r\nc");
    t.select_start(Point { line: 1, col: 0 }, SelKind::Lines);
    assert_eq!(t.selection_text().as_deref(), Some("keep"));
    feed(&mut t, "\r\nd");
    assert!(t.selection().is_none(), "the alternate screen");
    let mut t = term(10, 4);
    feed(&mut t, "a\r\nkeep\r\nb\r\nc\x1b[1;3r\x1b[3;1H");
    let l = t.line_of(1, 0);
    t.select_start(Point { line: l, col: 0 }, SelKind::Lines);
    feed(&mut t, "\n");
    assert!(t.selection().is_none(), "a region");
}

// ---- copy, find and word edges through one door ----

/// A stand-in substitution: cells 1 and 2 of every row are "[pic]".
struct Pic;

impl RunSubst for Pic {
    fn run(&self, col: usize) -> Option<(usize, String)> {
        (col == 1).then(|| (2, "[pic]".to_string()))
    }
}

#[test]
fn find_sees_what_copy_gives() {
    let mut t = term(10, 2);
    feed(&mut t, "a\u{100000}\u{10B000}b");
    // without a substitution, find matches the code points themselves
    let m = t.find_all("\u{100000}\u{10B000}");
    assert_eq!(m.len(), 1);
    assert_eq!((m[0].start.col, m[0].end.col), (1, 2));
    // with one, copy and find both see the substitute, never the code points it replaced
    let l = t.line_of(0, 0);
    t.select_start(Point { line: l, col: 0 }, SelKind::Chars);
    t.select_extend(Point { line: l, col: 3 });
    assert_eq!(t.selection_text_with(&Pic).as_deref(), Some("a[pic]b"));
    assert!(t.find_all_with("\u{100000}", &Pic).is_empty());
    let m = t.find_all_with("[pic]b", &Pic);
    assert_eq!(m.len(), 1);
    assert_eq!((m[0].start.col, m[0].end.col), (1, 3));
    let mut s = String::new();
    t.row_text(l, 0..10, &NoSubst, &mut s);
    assert_eq!(s, "a\u{100000}\u{10B000}b");
}

// ---- the event queue ----

/// One clipboard write waits, the newest; titles too. The queue is capped in bytes.
#[test]
fn one_clipboard_write_and_one_title_wait() {
    let mut t = term(20, 2);
    let body = "QUJD".repeat((1 << 20) / 4 - 8);
    for k in 0..12 {
        feed(&mut t, &format!("\x1b]2;t{k}\x07\x1b]52;c;{body}\x07\x07"));
    }
    let ev = t.take_events();
    let clip = ev
        .iter()
        .filter(|e| matches!(e, Event::Viewer(ViewerAction::Clipboard(_))))
        .count();
    let titles: Vec<&Event> = ev.iter().filter(|e| matches!(e, Event::Title(_))).collect();
    assert_eq!(clip, 1);
    assert_eq!(titles, vec![&Event::Title("t11".into())]);
    assert_eq!(ev.iter().filter(|e| **e == Event::Bell).count(), 12);
    assert_eq!(t.counts().events_replaced, 22);
    // folders are not coalesced: past a waiting clipboard write the queue's bytes stop them
    let mut t = term(20, 2);
    feed(&mut t, &format!("\x1b]52;c;{body}\x07"));
    let folder = format!("file:///{}", "f".repeat(4000));
    for _ in 0..100 {
        feed(&mut t, &format!("\x1b]7;{folder}\x07"));
    }
    let ev = t.take_events();
    let bytes: usize = ev.iter().map(Event::bytes).sum();
    assert!(bytes <= crate::EVENTS_BYTES_MAX, "{bytes} bytes waiting");
    assert!(matches!(ev[0], Event::Viewer(ViewerAction::Clipboard(_))));
    assert_eq!(ev.len() as u64 - 1 + t.counts().events_dropped, 100);
    assert!(t.counts().events_dropped > 0);
}

// ---- the minors ----

/// One mouse mode at a time; resetting any turns reporting off.
#[test]
fn setting_a_mouse_mode_replaces_the_others() {
    let mut t = term(10, 2);
    feed(&mut t, "\x1b[?1003h\x1b[?1000h");
    assert_eq!(t.modes().mouse(), MouseMode::Press, "1003 then 1000");
    let mut t = term(10, 2);
    feed(&mut t, "\x1b[?1002h\x1b[?9h");
    assert_eq!(t.modes().mouse(), MouseMode::X10, "1002 then 9");
    feed(&mut t, "\x1b[?1000l");
    assert_eq!(t.modes().mouse(), MouseMode::Off, "any reset");
    let mut t = term(10, 2);
    let r = |t: &mut Term, s: &str| {
        feed(t, s);
        String::from_utf8(t.take_replies()).unwrap()
    };
    assert_eq!(
        r(&mut t, "\x1b[?1003h\x1b[?1002h\x1b[?1003$p"),
        "\x1b[?1003;2$y"
    );
    assert_eq!(r(&mut t, "\x1b[?1002$p"), "\x1b[?1002;1$y");
}

/// Every colour change reaches the renderer, once.
#[test]
fn every_colour_change_marks_the_palette() {
    for s in [
        "\x1b]4;1;#102030\x07",
        "\x1b]104\x07",
        "\x1b]10;#102030\x07",
        "\x1b]11;#102030\x07",
        "\x1b]12;#102030\x07",
        "\x1b]110\x07",
        "\x1b]111\x07",
        "\x1b]112\x07",
        "\x1b[?5h",
        "\x1bc",
    ] {
        let mut t = term(10, 2);
        assert!(!t.take_palette_dirty());
        feed(&mut t, s);
        assert!(t.take_palette_dirty(), "{s:?}");
        assert!(!t.take_palette_dirty(), "{s:?}: taken once");
    }
}

/// A narrower screen while 47 or 1047 shows the alternate screen keeps the primary's lines.
#[test]
fn a_resize_under_47_or_1047_keeps_the_primary_lines() {
    for mode in ["47", "1047", "1049"] {
        let mut t = term(10, 4);
        feed(&mut t, "0123456789\r\nabcdefghij\r\nABCDEFGHIJ\r\n$ ");
        feed(&mut t, &format!("\x1b[?{mode}h"));
        t.resize(5, 4);
        feed(&mut t, &format!("\x1b[?{mode}l"));
        let all = everything(&t);
        for w in ["01234", "56789", "abcde", "fghij", "ABCDE", "FGHIJ", "$"] {
            assert!(all.contains(w), "{mode}: {w} lost: {all:?}");
        }
    }
}

/// An erased row is a new row: no hidden tail, its first arrival anew, its flags gone.
#[test]
fn erasing_a_row_resets_it() {
    let mut t = term(6, 2);
    feed(&mut t, "abcdef\x1b#6");
    t.resize(3, 2);
    feed(&mut t, "\x1b[1;1H\x1b[2K");
    t.resize(6, 2);
    assert_eq!(line(&t, 0), "", "EL 2, then wider");
    let mut t = term(6, 2);
    feed(&mut t, "abcdef\x1b#6");
    t.resize(4, 2);
    feed(&mut t, "\x1b[1;2H\x1b[K");
    t.resize(6, 2);
    assert_eq!(line(&t, 0), "a", "EL 0 to the last column, then wider");

    let mut t = term(10, 3);
    t.advance_at(1000, b"old\r\n");
    t.advance_at(2000, b"\x1b[H\x1b[2J");
    t.advance_at(3000, b"new");
    assert_eq!(t.row(0).time, 3000, "ED 2, then new text");

    let mut t = term(10, 3);
    feed(&mut t, "x");
    t.core.primary.row_mut(0).set_flag(XIU_WROTE, true);
    feed(&mut t, "\x1b[2K");
    assert_eq!(t.row(0).flags & XIU_WROTE, 0);
}

/// The later of DECSCUSR and mode 12 decides the blink, when programs may choose it.
#[test]
fn the_later_of_decscusr_and_mode_12_decides_the_blink() {
    let blink = |s: &str| {
        let mut t = Term::new(Config {
            cols: 10,
            rows: 2,
            cursor_blink: false,
            programs_may_blink: true,
            ..Default::default()
        });
        feed(&mut t, s);
        t.cursor_style().1
    };
    assert!(blink("\x1b[1 q"));
    assert!(
        !blink("\x1b[1 q\x1b[?12l"),
        "?12l after a blinking DECSCUSR"
    );
    assert!(!blink("\x1b[?12h\x1b[2 q"), "a steady DECSCUSR after ?12h");
    assert!(blink("\x1b[2 q\x1b[?12h"));
    assert!(!blink("\x1b[?12h\x1b[0 q"), "DECSCUSR 0: the profile's");
}

/// OSC 52 text without controls, a line end kept.
#[test]
fn clipboard_text_loses_its_controls() {
    let mut t = term(10, 2);
    let text = "ls\r\nrm -rf x\x1b[201~\x00\u{9b}\tend\rnext";
    let b64 = b64(text.as_bytes());
    feed(&mut t, &format!("\x1b]52;c;{b64}\x07"));
    assert_eq!(
        t.take_events(),
        vec![Event::Viewer(ViewerAction::Clipboard(
            "ls\nrm -rf x[201~\tend\nnext".into()
        ))]
    );
    assert_eq!(t.counts().clipboard_controls_removed, 3);
}

fn b64(b: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A title keeps nothing of Unicode's default-ignorable set.
#[test]
fn titles_lose_every_default_ignorable() {
    let points = [
        0xAD, 0x34F, 0x61C, 0x115F, 0x1160, 0x17B4, 0x17B5, 0x180B, 0x180E, 0x180F, 0x200B, 0x200F,
        0x202A, 0x202E, 0x2060, 0x206A, 0x206F, 0x3164, 0xFE00, 0xFE0F, 0xFEFF, 0xFFA0, 0xFFF0,
        0x1BCA0, 0x1D173, 0x1D17A, 0xE0000, 0xE0041, 0xE007F, 0xE0FFF,
    ];
    let mut raw = String::from("a");
    for p in points {
        raw.push(char::from_u32(p).unwrap());
    }
    raw.push('b');
    assert_eq!(crate::clean_title(&raw), "ab");
    // visible neighbours stay
    assert_eq!(
        crate::clean_title("\u{3163}\u{FFA1}\u{17B6}x"),
        "\u{3163}\u{FFA1}\u{17B6}x"
    );
}

/// `+52` is no number: the reader capped it at 4 KiB, and the handler does not take it as OSC 52.
#[test]
fn an_osc_number_is_ascii_digits_only() {
    let mut t = term(10, 2);
    feed(&mut t, "\x1b]+52;c;aGVsbG8=\x07");
    assert!(t.take_events().is_empty());
    assert!(t.unsupported().any(|(s, _)| s.num == u32::MAX));
}

/// Ctrl+Alt+Backspace keeps its Alt.
#[test]
fn ctrl_alt_backspace_sends_esc_first() {
    let m = term(10, 2).input_modes();
    let k = KeyInput::with(
        Key::Named(Named::Backspace),
        Mods {
            ctrl: true,
            alt: true,
            shift: false,
        },
    );
    assert_eq!(encode_key(&k, &m).unwrap(), b"\x1b\x08");
}

// ---- glibc's widths on Linux tabs ----

/// A soft hyphen takes a column and a Hangul filler two on a Linux tab, as zsh and readline count them with glibc, so
/// the cursor stays where the program thinks it is; an inbox ConPTY tab keeps conhost's count.
#[test]
fn glibc_widths_keep_the_cursor_where_the_program_counts() {
    let mut t = term(20, 2);
    feed(&mut t, "a\u{00AD}b");
    assert_eq!(t.cursor().col, 3);
    assert_eq!(line(&t, 0), "a\u{00AD}b");
    feed(&mut t, "\r\n\u{3164}x");
    assert_eq!(t.cursor().col, 3);
    let mut t = of(TabKind::ConptyInbox, 20, 2);
    feed(&mut t, "\u{3164}x");
    assert_eq!(t.cursor().col, 2);
}

// ---- the same cases, more closely ----

/// A scan that freed an eighth of the table has paid for itself, so the next full table, in the same read, is
/// scanned again at once and no mark is dropped.
#[test]
fn a_paying_scan_lets_the_next_full_table_scan_at_once() {
    let mut t = term(80, 24);
    // one read: the same cell's cluster built 6,000 times over, so dead clusters fill the table several times
    let cell = format!("\re{}", "\u{301}".repeat(15));
    feed(&mut t, &cell.repeat(6000));
    assert!(
        t.counts().cluster_scans >= 2,
        "the table filled more than once"
    );
    assert_eq!(
        t.counts().marks_dropped,
        0,
        "no mark dropped while dead clusters could go"
    );
}

/// The row a whole-screen scroll brings in is news to a selection lying on its line.
#[test]
fn the_row_a_scroll_brings_in_clears_a_selection_on_it() {
    let mut t = term(10, 4);
    feed(&mut t, "a\r\nb\r\nc\r\nd");
    let next = t.line_of(3, 0) + 1;
    t.select_start(Point { line: next, col: 0 }, SelKind::Chars);
    feed(&mut t, "\r\n");
    assert!(
        t.selection().is_none(),
        "checked at the scroll, before any print"
    );
}

/// The window taking the events gives their bytes back, so a write after a large one still waits.
#[test]
fn taken_events_give_their_bytes_back() {
    let mut t = term(20, 2);
    let body = "QUJD".repeat((1 << 20) / 4 - 8);
    feed(&mut t, &format!("\x1b]52;c;{body}\x07"));
    assert_eq!(t.take_events().len(), 1);
    feed(&mut t, &format!("\x1b]52;c;{body}\x07"));
    assert_eq!(t.take_events().len(), 1, "the second write waits too");
    assert_eq!(t.counts().events_dropped, 0);
}

/// Under 1049 the primary's saved cursor follows the rewrap, so leaving puts the cursor where its text went.
#[test]
fn the_1049s_saved_cursor_follows_the_rewrap() {
    let mut t = term(10, 4);
    feed(&mut t, "0123456789abcde");
    feed(&mut t, "\x1b[?1049h");
    t.resize(20, 4);
    feed(&mut t, "\x1b[?1049lX");
    assert_eq!(line(&t, 0), "0123456789abcdeX");
}

/// A double row that wrapped is never joined to the row after it: narrower and wider again, that row's text stays.
#[test]
fn a_wrapped_double_row_takes_no_row_into_its_line() {
    let mut t = term(6, 4);
    feed(&mut t, "abcdefgh\x1b[1;1H\x1b#6");
    t.resize(3, 4);
    t.resize(6, 4);
    let all = everything(&t);
    assert!(all.contains("gh"), "{all:?}");
}

/// The same with the double row in the scrollback.
#[test]
fn a_wrapped_double_row_in_the_scrollback_takes_no_row_into_its_line() {
    let mut t = term(6, 2);
    feed(&mut t, "abcdefgh\x1b[1;1H\x1b#6\r\n\r\n\r\n");
    assert!(
        t.scrollback()
            .iter()
            .next()
            .is_some_and(|r| r.line_size().is_double())
    );
    t.resize(3, 2);
    t.resize(6, 2);
    let lines = t.scrollback_lines();
    assert!(
        lines.iter().any(|l| l == "gh"),
        "gh is a line of its own: {lines:?}"
    );
}

//! `xiu-term`'s tests, none of which starts anything: per family of sequences, every reply byte for byte with the
//! marker property, every mode's DECRQM answer, reflow and its a → b → a property, the caps, the OSC reader through the
//! emulator, the zero-width edges, what is never answered, generated streams, selection, copy and find, and what is
//! kept for a later use.

use crate::cell::{Color, flags};
use crate::scrollback::Budget;
use crate::select::{NoSubst, Point, SelKind};
use crate::testing::{Rng, random_bytes, structured};
use crate::{Config, Event, TabKind, Term, ViewerAction};

fn term(cols: usize, rows: usize) -> Term {
    Term::new(Config {
        cols,
        rows,
        ..Default::default()
    })
}

fn inbox(cols: usize, rows: usize) -> Term {
    Term::new(Config {
        cols,
        rows,
        kind: TabKind::ConptyInbox,
        ..Default::default()
    })
}

fn feed(t: &mut Term, s: &str) {
    t.advance(s.as_bytes());
}

fn lines(t: &Term) -> Vec<String> {
    t.screen_lines()
}

fn line(t: &Term, r: usize) -> String {
    lines(t)[r].clone()
}

fn at(t: &Term) -> (usize, usize) {
    (t.cursor().row, t.cursor().col)
}

fn replies(t: &mut Term, s: &str) -> String {
    feed(t, s);
    String::from_utf8(t.take_replies()).unwrap()
}

/// Every wide character has its spacer, every spacer its wide character, the cursor is on the screen, and every
/// row's written-cells mark holds on both screens.
pub(crate) fn invariants(t: &Term) {
    t.core.primary.check_marks().unwrap();
    t.core.alt.check_marks().unwrap();
    t.core.sb.check_charge();
    assert!(
        t.cursor().row < t.rows() && t.cursor().col < t.cols(),
        "cursor {:?}",
        at(t)
    );
    for r in 0..t.rows() {
        let cells = t.row_cells(r);
        for (c, cell) in cells.iter().enumerate() {
            if cell.is_wide() {
                assert!(
                    c + 1 < cells.len() && cells[c + 1].is_spacer(),
                    "row {r} col {c}: wide without spacer"
                );
            }
            if cell.is_spacer() {
                assert!(
                    c > 0 && cells[c - 1].is_wide(),
                    "row {r} col {c}: spacer without wide"
                );
            }
        }
    }
}

// ---- the cursor ----

#[test]
fn cursor_moves() {
    let mut t = term(20, 10);
    feed(&mut t, "\x1b[5;7H");
    assert_eq!(at(&t), (4, 6));
    feed(&mut t, "\x1b[2A");
    assert_eq!(at(&t), (2, 6));
    feed(&mut t, "\x1b[99B");
    assert_eq!(at(&t), (9, 6));
    feed(&mut t, "\x1b[3C\x1b[D");
    assert_eq!(at(&t), (9, 8));
    feed(&mut t, "\x1b[2F");
    assert_eq!(at(&t), (7, 0));
    feed(&mut t, "\x1b[E");
    assert_eq!(at(&t), (8, 0));
    feed(&mut t, "\x1b[12G\x1b[3d");
    assert_eq!(at(&t), (2, 11));
    feed(&mut t, "\x1b[2a\x1b[2e");
    assert_eq!(at(&t), (4, 13));
    feed(&mut t, "\x1b[4`\x1b[H");
    assert_eq!(at(&t), (0, 0));
    feed(&mut t, "\x1b[999;999f");
    assert_eq!(at(&t), (9, 19));
    feed(&mut t, "\r\x08\x08");
    assert_eq!(at(&t), (9, 0));
}

#[test]
fn tab_stops() {
    let mut t = term(40, 3);
    feed(&mut t, "\t");
    assert_eq!(at(&t), (0, 8));
    feed(&mut t, "\x1b[2I");
    assert_eq!(at(&t), (0, 24));
    feed(&mut t, "\x1b[Z");
    assert_eq!(at(&t), (0, 16));
    feed(&mut t, "\x1b[3G\x1bH\x1b[G\t");
    assert_eq!(at(&t), (0, 2));
    feed(&mut t, "\x1b[g\x1b[G\t");
    assert_eq!(at(&t), (0, 8));
    feed(&mut t, "\x1b[3g\x1b[G\t");
    assert_eq!(at(&t), (0, 39));
    feed(&mut t, "\x1b[?5W\x1b[G\t");
    assert_eq!(at(&t), (0, 8));
}

#[test]
fn origin_mode_and_regions() {
    let mut t = term(10, 10);
    feed(&mut t, "\x1b[3;6r");
    assert_eq!(at(&t), (0, 0));
    feed(&mut t, "\x1b[?6h");
    assert_eq!(at(&t), (2, 0));
    feed(&mut t, "\x1b[99;1H");
    assert_eq!(at(&t), (5, 0));
    // CPR is relative to the region under origin mode
    assert_eq!(replies(&mut t, "\x1b[6n"), "\x1b[4;1R");
    feed(&mut t, "\x1b[?6l\x1b[1;1H");
    // scrolling inside the region only
    let mut t = term(5, 5);
    feed(&mut t, "a\r\nb\r\nc\r\nd\r\ne\x1b[2;4r\x1b[4;1H\nX");
    assert_eq!(lines(&t), vec!["a", "c", "d", "X", "e"]);
    assert_eq!(t.scrollback().len(), 0);
    // RI at the region's top scrolls it down
    feed(&mut t, "\x1b[2;1H\x1bM");
    assert_eq!(lines(&t), vec!["a", "", "c", "d", "e"]);
    // CUU stops at the region's top from inside it
    feed(&mut t, "\x1b[3;1H\x1b[9A");
    assert_eq!(at(&t), (1, 0));
}

// ---- printing and wrapping ----

#[test]
fn autowrap_and_the_pending_wrap() {
    let mut t = term(5, 3);
    feed(&mut t, "abcde");
    assert_eq!(at(&t), (0, 4));
    assert!(t.cursor().pending);
    feed(&mut t, "f");
    assert_eq!(lines(&t), vec!["abcde", "f", ""]);
    assert!(t.row(0).wrapped());
    // CR clears the pending wrap
    let mut t = term(5, 3);
    feed(&mut t, "abcde\rX");
    assert_eq!(lines(&t), vec!["Xbcde", "", ""]);
    // without autowrap the last column is overwritten
    let mut t = term(5, 3);
    feed(&mut t, "\x1b[?7labcdefg");
    assert_eq!(lines(&t), vec!["abcdg", "", ""]);
    assert!(!t.cursor().pending);
}

#[test]
fn wide_characters_at_the_margins() {
    let mut t = term(5, 3);
    feed(&mut t, "abcd修");
    // it does not fit in the last column: a leading blank, and it wraps
    assert_eq!(lines(&t), vec!["abcd", "修", ""]);
    assert!(t.row(0).wrapped());
    assert!(t.row_cells(0)[4].flags & flags::LEADING != 0);
    invariants(&t);
    // overwriting either half clears both
    feed(&mut t, "\x1b[2;2Hx");
    assert_eq!(line(&t, 1), " x");
    invariants(&t);
    feed(&mut t, "\x1b[3;1H修\x1b[3;1Hy");
    assert_eq!(line(&t, 2), "y");
    invariants(&t);
    // with autowrap off a wide character at the last column is dropped, the cursor stays
    let mut t = term(5, 3);
    feed(&mut t, "\x1b[?7labcd修");
    assert_eq!(lines(&t), vec!["abcd", "", ""]);
    assert_eq!(at(&t), (0, 4));
    invariants(&t);
    // copy skips the spacer and keeps the character whole
    let mut t = term(6, 2);
    feed(&mut t, "a修b");
    assert_eq!(line(&t, 0), "a修b");
}

#[test]
fn zero_width_at_the_edges() {
    // after a pending wrap: it joins the last column's cell, not the cell left of the cursor
    let mut t = term(3, 2);
    feed(&mut t, "abc\u{301}");
    assert_eq!(line(&t, 0), "abc\u{301}");
    assert_eq!(at(&t), (0, 2));
    // after a wide spacer: it joins the wide character
    let mut t = term(5, 2);
    feed(&mut t, "修\u{FE0F}x");
    assert_eq!(line(&t, 0), "修\u{FE0F}x");
    invariants(&t);
    // at column 0: alone over a blank, the cursor stays
    let mut t = term(5, 2);
    feed(&mut t, "\u{301}");
    assert_eq!(at(&t), (0, 0));
    assert_eq!(line(&t, 0), " \u{301}");
    // a ZWJ sequence shows its parts side by side, as glibc counts it (4 columns)
    let mut t = term(10, 2);
    feed(&mut t, "👩\u{200D}💻|");
    assert_eq!(at(&t), (0, 5));
    // on inbox ConPTY tabs every code point takes a cell, as conhost counts
    let mut t = inbox(10, 2);
    feed(&mut t, "e\u{301}|");
    assert_eq!(at(&t), (0, 3));
}

#[test]
fn at_most_16_code_points_in_a_cell() {
    let mut t = term(5, 2);
    let s = format!("a{}", "\u{301}".repeat(40));
    feed(&mut t, &s);
    assert_eq!(line(&t, 0).chars().count(), 16);
    assert_eq!(t.counts().marks_dropped, 25);
}

#[test]
fn dec_special_graphics() {
    let mut t = term(10, 2);
    feed(&mut t, "\x1b(0lqk\x1b(Bq");
    assert_eq!(line(&t, 0), "┌─┐q");
    feed(&mut t, "\r\n\x1b)0a\x0eq\x0fq");
    assert_eq!(line(&t, 1), "a─q");
}

#[test]
fn rep_repeats_and_is_clamped() {
    let mut t = term(10, 3);
    feed(&mut t, "x\x1b[4b");
    assert_eq!(line(&t, 0), "xxxxx");
    let mut t = term(10, 3);
    let flood = "y\x1b[65535b".repeat(64);
    feed(&mut t, &flood);
    assert!(t.counts().rep_clamped > 0);
    invariants(&t);
    // the clamp: the cells left before the region's end (29 after the first) plus one screen (30), no more
    for (n, clamped) in [(59, 0), (60, 1)] {
        let mut t = term(10, 3);
        feed(&mut t, &format!("y\x1b[{n}b"));
        assert_eq!(t.counts().rep_clamped, clamped, "REP {n}");
        let written: usize = t.scrollback().iter().map(|r| r.text.len()).sum::<usize>()
            + lines(&t).iter().map(|l| l.len()).sum::<usize>();
        assert_eq!(written, 1 + n.min(59), "REP {n}");
    }
}

// ---- erasing, inserting, deleting ----

#[test]
fn erasing() {
    let mut t = term(6, 3);
    feed(&mut t, "abcdef\r\nghijkl\r\nmnopqr\x1b[2;3H\x1b[K");
    assert_eq!(line(&t, 1), "gh");
    feed(&mut t, "\x1b[1K");
    assert_eq!(line(&t, 1), "");
    feed(&mut t, "\x1b[1;4H\x1b[J");
    assert_eq!(lines(&t), vec!["abc", "", ""]);
    let mut t = term(6, 3);
    feed(&mut t, "abcdef\r\nghijkl\r\nmnopqr\x1b[2;3H\x1b[1J");
    assert_eq!(lines(&t), vec!["", "   jkl", "mnopqr"]);
    // erased cells take the pen's background (bce)
    feed(&mut t, "\x1b[44m\x1b[2K");
    assert_eq!(t.row_cells(1)[0].bg, Color::indexed(4));
    // ECH
    let mut t = term(6, 1);
    feed(&mut t, "abcdef\x1b[1;2H\x1b[2X");
    assert_eq!(line(&t, 0), "a  def");
}

#[test]
fn ed2_keeps_the_screen_in_the_scrollback_and_ed3_empties_it() {
    let mut t = term(5, 3);
    feed(&mut t, "one\r\ntwo\x1b[2J");
    assert_eq!(lines(&t), vec!["", "", ""]);
    assert_eq!(t.scrollback_lines(), vec!["one", "two"]);
    feed(&mut t, "\x1b[3J");
    assert_eq!(t.scrollback().len(), 0);
    // nothing from the alternate screen
    feed(&mut t, "\x1b[?1049halt\x1b[2J\x1b[?1049l");
    assert_eq!(t.scrollback().len(), 0);
}

#[test]
fn inserting_and_deleting() {
    let mut t = term(6, 1);
    feed(&mut t, "abcdef\x1b[1;2H\x1b[2@");
    assert_eq!(line(&t, 0), "a  bcd");
    feed(&mut t, "\x1b[3P");
    assert_eq!(line(&t, 0), "acd");
    // IRM
    feed(&mut t, "\x1b[4h\x1b[1;1HXY\x1b[4l");
    assert_eq!(line(&t, 0), "XYacd");
    let mut t = term(3, 4);
    feed(&mut t, "a\r\nb\r\nc\r\nd\x1b[2;1H\x1b[L");
    assert_eq!(lines(&t), vec!["a", "", "b", "c"]);
    feed(&mut t, "\x1b[2M");
    assert_eq!(lines(&t), vec!["a", "c", "", ""]);
    assert_eq!(t.scrollback().len(), 0);
    // counts are clamped to the screen
    feed(
        &mut t,
        "\x1b[65535@\x1b[65535P\x1b[65535L\x1b[65535M\x1b[65535X\x1b[65535S\x1b[65535T",
    );
    invariants(&t);
}

/// A row's style runs survive into the scrollback, plain ASCII in several styles included (the one-style fast path is
/// taken only when every cell shares the style).
#[test]
fn the_scrollback_keeps_every_style_run() {
    let mut t = term(10, 2);
    feed(&mut t, "a\x1b[1mb\x1b[0mc\r\n\x1b[31mxyz\x1b[0m\r\n\r\n");
    let sb: Vec<_> = t.scrollback().iter().collect();
    assert_eq!(&*sb[0].text, "abc");
    let runs: Vec<(u16, u16)> = sb[0]
        .runs
        .iter()
        .map(|r| (r.cells, r.flags & flags::BOLD))
        .collect();
    assert_eq!(runs, [(1, 0), (1, flags::BOLD), (1, 0)]);
    assert_eq!(sb[1].runs.len(), 1);
    assert_eq!(sb[1].runs[0].fg, Color::indexed(1));
}

#[test]
fn scroll_up_goes_into_the_scrollback_from_the_top_only() {
    let mut t = term(3, 3);
    feed(&mut t, "a\r\nb\r\nc\x1b[2S");
    assert_eq!(lines(&t), vec!["c", "", ""]);
    assert_eq!(t.scrollback_lines(), vec!["a", "b"]);
    feed(&mut t, "\x1b[T");
    assert_eq!(lines(&t), vec!["", "c", ""]);
}

#[test]
fn decaln() {
    let mut t = term(3, 2);
    feed(&mut t, "\x1b[2;2r\x1b#8");
    assert_eq!(lines(&t), vec!["EEE", "EEE"]);
    assert_eq!(at(&t), (0, 0));
}

// ---- SGR ----

#[test]
fn sgr_in_both_separators() {
    let mut t = term(20, 1);
    let cell = |t: &Term, c: usize| t.row_cells(0)[c];
    feed(&mut t, "\x1b[1;3;4;9;53;7ma\x1b[0m");
    let a = cell(&t, 0);
    for f in [
        flags::BOLD,
        flags::ITALIC,
        flags::STRIKE,
        flags::OVERLINE,
        flags::INVERSE,
    ] {
        assert!(a.flags & f != 0);
    }
    assert_eq!((a.flags & flags::UL_MASK) >> flags::UL_SHIFT, 1);
    feed(
        &mut t,
        "\x1b[38;2;1;2;3mb\x1b[48:2::4:5:6mc\x1b[38:2:7:8:9md\x1b[38;5;200;48:5:100me\x1b[0m",
    );
    assert_eq!(cell(&t, 1).fg, Color::rgb(1, 2, 3));
    assert_eq!(cell(&t, 2).bg, Color::rgb(4, 5, 6));
    assert_eq!(cell(&t, 3).fg, Color::rgb(7, 8, 9));
    assert_eq!(cell(&t, 4).fg, Color::indexed(200));
    assert_eq!(cell(&t, 4).bg, Color::indexed(100));
    feed(
        &mut t,
        "\x1b[4:3mf\x1b[21mg\x1b[24mh\x1b[31;42;95mi\x1b[39;49mj",
    );
    assert_eq!((cell(&t, 5).flags & flags::UL_MASK) >> flags::UL_SHIFT, 3);
    assert_eq!((cell(&t, 6).flags & flags::UL_MASK) >> flags::UL_SHIFT, 2);
    assert_eq!(cell(&t, 7).flags & flags::UL_MASK, 0);
    assert_eq!(cell(&t, 8).fg, Color::indexed(13));
    assert_eq!(cell(&t, 8).bg, Color::indexed(2));
    assert_eq!(cell(&t, 9).fg, Color::DEFAULT);
    // the underline colour goes into the cell's extras
    feed(&mut t, "\x1b[58;2;9;9;9mk\x1b[59ml");
    assert_ne!(cell(&t, 10).extra, 0);
    assert_eq!(cell(&t, 11).extra, 0);
    assert!(
        t.dump()
            .contains("a00 0-0 bold italic inverse strike overline ul1")
    );
}

// ---- the alternate screen and saved cursors ----

#[test]
fn alternate_screens() {
    let mut t = term(5, 3);
    feed(&mut t, "main\x1b[?1049h");
    assert!(t.alt_screen());
    assert_eq!(lines(&t), vec!["", "", ""]);
    feed(&mut t, "\x1b[3;3Hvim");
    feed(&mut t, "\x1b[?1049l");
    assert!(!t.alt_screen());
    assert_eq!(line(&t, 0), "main");
    assert_eq!(at(&t), (0, 4));
    // 47 keeps the alternate screen's content; 1047 clears it on leaving
    feed(&mut t, "\x1b[?47h\x1b[Hkeep\x1b[?47l\x1b[?47h");
    assert_eq!(line(&t, 0), "keep");
    feed(&mut t, "\x1b[?47l\x1b[?1047h\x1b[?1047l\x1b[?1047h");
    assert_eq!(line(&t, 0), "");
    feed(&mut t, "\x1b[?1047l");
    // 1048 saves and restores the cursor
    feed(&mut t, "\x1b[2;2H\x1b[?1048h\x1b[H\x1b[?1048l");
    assert_eq!(at(&t), (1, 1));
}

#[test]
fn saved_cursors_keep_the_pending_wrap_and_origin_mode() {
    let mut t = term(5, 5);
    feed(&mut t, "\x1b[2;4r\x1b[?6habcde\x1b7\x1b[?6l\x1b[H\x1b8");
    assert!(t.cursor().pending);
    assert!(t.modes().origin);
    feed(&mut t, "f");
    assert_eq!(line(&t, 2), "f");
    // SCOSC and SCORC
    let mut t = term(5, 5);
    feed(&mut t, "\x1b[3;3H\x1b[s\x1b[H\x1b[u");
    assert_eq!(at(&t), (2, 2));
}

#[test]
fn ris_and_decstr_item_by_item() {
    let mut t = term(10, 4);
    feed(
        &mut t,
        "\x1b[?25l\x1b[4h\x1b[?6h\x1b[?7l\x1b[?1h\x1b=\x1b[2;3r\x1b(0\x0e\x1b[1;31m\x1b7\x1b[!p",
    );
    let m = *t.modes();
    assert!(m.cursor_visible);
    assert!(!m.insert);
    assert!(!m.origin);
    assert!(m.autowrap);
    assert!(!m.app_cursor);
    assert!(!m.app_keypad);
    assert_eq!(t.cursor().g, [crate::Charset::Ascii; 2]);
    assert_eq!(t.cursor().gl, 0);
    assert_eq!(t.cursor().pen, Default::default());
    // the region is the whole screen again: a line feed at the last row scrolls the screen
    feed(&mut t, "\x1b[4;1Hx\n");
    assert_eq!(line(&t, 2), "x");
    // the saved cursor is home
    feed(&mut t, "\x1b8");
    assert_eq!(at(&t), (0, 0));
    // RIS: everything back to its start, alternate scroll on
    let mut t = term(10, 4);
    feed(
        &mut t,
        "text\x1b]2;title\x07\x1b[?1007l\x1b[?2004h\x1b[5;3H\x1bc",
    );
    assert_eq!(lines(&t), vec!["", "", "", ""]);
    assert_eq!(at(&t), (0, 0));
    assert_eq!(t.title(), "");
    assert!(t.modes().alt_scroll);
    assert!(!t.modes().bracketed_paste);
}

// ---- replies ----

#[test]
fn every_reply_byte_for_byte() {
    let mut t = term(80, 24);
    t.set_cell_pixels(9, 18);
    assert_eq!(replies(&mut t, "\x1b[c"), "\x1b[?62;22c");
    assert_eq!(replies(&mut t, "\x1b[0c"), "\x1b[?62;22c");
    assert_eq!(replies(&mut t, "\x1b[>c"), "\x1b[>1;277;0c");
    let v = env!("CARGO_PKG_VERSION");
    assert_eq!(
        replies(&mut t, "\x1b[>q"),
        format!("\x1bP>|liminal-xiu({v})\x1b\\")
    );
    assert_eq!(replies(&mut t, "\x1b[5n"), "\x1b[0n");
    assert_eq!(replies(&mut t, "\x1b[3;5H\x1b[6n"), "\x1b[3;5R");
    assert_eq!(replies(&mut t, "\x1b[?6n"), "\x1b[?3;5;1R");
    assert_eq!(
        replies(&mut t, "\x1b[1;34m\x1bP$qm\x1b\\"),
        "\x1bP1$r0;1;38;5;4m\x1b\\"
    );
    assert_eq!(
        replies(&mut t, "\x1b[0m\x1b[38;2;1;2;3;4:3m\x1bP$qm\x1b\\"),
        "\x1bP1$r0;4:3;38;2;1;2;3m\x1b\\"
    );
    assert_eq!(
        replies(&mut t, "\x1b[2;20r\x1bP$qr\x1b\\"),
        "\x1bP1$r2;20r\x1b\\"
    );
    assert_eq!(
        replies(&mut t, "\x1b[5 q\x1bP$q q\x1b\\"),
        "\x1bP1$r5 q\x1b\\"
    );
    assert_eq!(replies(&mut t, "\x1bP$qX\x1b\\"), "\x1bP0$r\x1b\\");
    // XTGETTCAP: names in hex
    assert_eq!(
        replies(&mut t, "\x1bP+q544E\x1b\\"),
        "\x1bP1+r544E=787465726D2D323536636F6C6F72\x1b\\"
    );
    assert_eq!(
        replies(&mut t, "\x1bP+q436F;636F6C6F7273\x1b\\"),
        "\x1bP1+r436F=323536\x1b\\\x1bP1+r636F6C6F7273=323536\x1b\\"
    );
    assert_eq!(
        replies(&mut t, "\x1bP+q524742\x1b\\"),
        "\x1bP1+r524742=38\x1b\\"
    );
    assert_eq!(replies(&mut t, "\x1bP+q6B637562\x1b\\"), "\x1bP0+r\x1b\\");
    // XTWINOPS
    assert_eq!(replies(&mut t, "\x1b[14t"), "\x1b[4;432;720t");
    assert_eq!(replies(&mut t, "\x1b[16t"), "\x1b[6;18;9t");
    assert_eq!(replies(&mut t, "\x1b[18t"), "\x1b[8;24;80t");
    // OSC queries end as they were asked
    let fg = "rgb:c4c4/c4c4/c4c4";
    assert_eq!(
        replies(&mut t, "\x1b]10;?\x07"),
        format!("\x1b]10;{fg}\x07")
    );
    assert_eq!(
        replies(&mut t, "\x1b]11;?\x1b\\"),
        "\x1b]11;rgb:0000/0000/0000\x1b\\"
    );
    assert_eq!(
        replies(&mut t, "\x1b]12;?\x07"),
        "\x1b]12;rgb:dcdc/dcdc/dcdc\x07"
    );
    assert_eq!(
        replies(&mut t, "\x1b]4;1;?;196;?\x07"),
        "\x1b]4;1;rgb:cdcd/3131/3131\x07\x1b]4;196;rgb:ffff/0000/0000\x07"
    );
    // set, then asked
    assert_eq!(
        replies(&mut t, "\x1b]4;1;#102030\x07\x1b]4;1;?\x07"),
        "\x1b]4;1;rgb:1010/2020/3030\x07"
    );
    assert_eq!(
        replies(&mut t, "\x1b]104;1\x07\x1b]4;1;?\x07"),
        "\x1b]4;1;rgb:cdcd/3131/3131\x07"
    );
    assert_eq!(
        replies(&mut t, "\x1b]11;rgb:ffff/8000/0\x07\x1b]11;?\x07"),
        "\x1b]11;rgb:ffff/8080/0000\x07"
    );
    assert_eq!(
        replies(&mut t, "\x1b]111\x07\x1b]11;?\x07"),
        "\x1b]11;rgb:0000/0000/0000\x07"
    );
}

/// No title report, no clipboard read, no answerback, nothing for window moves (kitty's keyboard query is answered).
#[test]
fn refusals_answer_nothing() {
    let mut t = term(80, 24);
    feed(&mut t, "\x1b]2;secret\x07");
    for q in [
        "\x1b[21t",
        "\x1b[20t",
        "\x1b]52;c;?\x07",
        "\x05",
        "\x1b[3;1;1t",
        "\x1b[8;5;5t",
        "\x1b[=c",
    ] {
        assert_eq!(replies(&mut t, q), "", "{q:?}");
    }
    assert_eq!(t.counts().clipboard_reads_refused, 1);
    assert_eq!((t.cols(), t.rows()), (80, 24));
}

/// kitty's keyboard flags, queried, pushed, popped and set, a stack per screen.
#[test]
fn kitty_keyboard_flags_per_screen() {
    let mut t = term(80, 24);
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?0u");
    feed(&mut t, "\x1b[>1u");
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?1u");
    assert_eq!(t.input_modes().kitty, 1);
    feed(&mut t, "\x1b[>9u\x1b[=8;3u");
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?1u");
    feed(&mut t, "\x1b[<u");
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?1u", "pop restores");
    // flags 4 and 16 are kept and answered
    feed(&mut t, "\x1b[>20u");
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?20u");
    feed(&mut t, "\x1b[=5;2u");
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?21u");
    feed(&mut t, "\x1b[<u");
    // the alternate screen has its own stack, reset on leaving it
    feed(&mut t, "\x1b[?1049h");
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?0u");
    feed(&mut t, "\x1b[>8u");
    assert_eq!(t.input_modes().kitty, 8);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?1u");
    feed(&mut t, "\x1b[?1049h");
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?0u");
    feed(&mut t, "\x1b[>8u\x1bc");
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?0u", "RIS resets both");
    feed(&mut t, "\x1b[<5u");
    assert_eq!(replies(&mut t, "\x1b[?u"), "\x1b[?0u");
}

/// The marker property: nothing of the stream comes back in a reply.
#[test]
fn no_stream_bytes_in_a_reply() {
    let marker = "MARK3R";
    let hexm = crate::dispatch::hex(marker.as_bytes());
    let queries = [
        format!("\x1bP+q{hexm}\x1b\\"),
        format!("\x1bP+q544E;{hexm}\x1b\\"),
        format!("\x1bP${marker}\x1b\\"),
        format!("\x1bP$q{marker}\x1b\\"),
        format!("\x1b]4;1;{marker}\x07\x1b]4;1;?\x07"),
        format!("\x1b]10;{marker}\x07\x1b]10;?\x07"),
        format!("\x1b]4;{marker};?\x07"),
        format!("\x1b]2;{marker}\x07\x1b[21t\x1b[22t\x1b[23t"),
        format!("\x1b]52;c;{marker}\x07"),
        format!("\x1b]20462;q;{marker}\x07"),
        format!("\x1b]8;id={marker};https://h/{marker}\x07"),
        format!("\x1b[6;{marker}n\x1b[{marker}c"),
        format!("\x1b[?1;{marker}$p"),
    ];
    let mut t = term(80, 24);
    for q in &queries {
        let r = replies(&mut t, q);
        assert!(!r.contains(marker), "{q:?} answered {r:?}");
        assert!(!r.contains(&hexm), "{q:?} answered {r:?}");
    }
}

/// Every mode's DECRQM answer, 3 and 4 included.
#[test]
fn decrqm_for_every_mode() {
    let mut t = term(80, 24);
    let q = |t: &mut Term, m: u16| replies(t, &format!("\x1b[?{m}$p"));
    let want: &[(u16, u8)] = &[
        (1, 2),
        (3, 4),
        (4, 4),
        (5, 2),
        (6, 2),
        (7, 1),
        (8, 3),
        (9, 2),
        (12, 2),
        (25, 1),
        (47, 2),
        (66, 2),
        (67, 2),
        (69, 2),
        (1000, 2),
        (1002, 2),
        (1003, 2),
        (1004, 2),
        (1005, 4),
        (1006, 2),
        (1007, 1),
        (1015, 4),
        (1016, 2),
        (1034, 4),
        (1036, 3),
        (1039, 3),
        (1047, 2),
        (1049, 2),
        (2004, 2),
        (2026, 2),
        (2027, 2),
        (2031, 0),
        (9001, 4),
        (31337, 0),
    ];
    for &(m, v) in want {
        assert_eq!(q(&mut t, m), format!("\x1b[?{m};{v}$y"), "mode {m}");
    }
    for m in [
        1u16, 5, 9, 12, 66, 67, 1000, 1002, 1003, 1004, 1006, 1016, 2004, 2026,
    ] {
        feed(&mut t, &format!("\x1b[?{m}h"));
        assert_eq!(q(&mut t, m), format!("\x1b[?{m};1$y"), "mode {m} set");
        feed(&mut t, &format!("\x1b[?{m}l"));
    }
    assert_eq!(q(&mut t, 1016), "\x1b[?1016;2$y");
    feed(&mut t, "\x1b[?1002;1006;1016h");
    assert!(t.input_modes().pixel_mouse);
    feed(&mut t, "\x1b[?1016l");
    assert!(!t.input_modes().pixel_mouse);
    assert!(t.input_modes().sgr_mouse);
    assert_eq!(t.input_modes().mouse, crate::MouseMode::Button);
    feed(&mut t, "\x1b[?1049h");
    assert_eq!(q(&mut t, 1049), "\x1b[?1049;1$y");
    feed(&mut t, "\x1b[?1049l\x1b[?1007l");
    assert_eq!(q(&mut t, 1007), "\x1b[?1007;2$y");
    assert_eq!(replies(&mut t, "\x1b[4$p"), "\x1b[4;2$y");
    assert_eq!(
        replies(&mut t, "\x1b[4h\x1b[4$p\x1b[20$p\x1b[2$p"),
        "\x1b[4;1$y\x1b[20;2$y\x1b[2;0$y"
    );
}

#[test]
fn grapheme_mode_replies_follow_pty_and_fixed_layout_policy() {
    const QUERY: &str = "\x1b[?2027$p";
    for kind in [TabKind::Program, TabKind::ConptyInbox] {
        let mut t = Term::new(Config {
            kind,
            ..Default::default()
        });
        for (command, expected) in [
            ("", 2),
            ("\x1b[?2027h", 1),
            ("\x1b[?2027l", 2),
            ("\x1b[?2027h\x1bc", 2),
        ] {
            feed(&mut t, command);
            assert_eq!(replies(&mut t, QUERY), format!("\x1b[?2027;{expected}$y"));
            assert_eq!(t.modes().grapheme, expected == 1);
        }
    }
    let mut t = Term::new(Config {
        grapheme_always_on: true,
        ..Default::default()
    });
    for command in ["", "\x1b[?2027l", "\x1b[?2027h", "\x1bc"] {
        feed(&mut t, command);
        assert_eq!(replies(&mut t, QUERY), "\x1b[?2027;3$y");
        assert!(t.modes().grapheme);
    }
}

#[test]
fn terminal_controls_end_an_open_grapheme() {
    for control in [
        "\x1b[1?2m",              // CSI ignored by vte without dispatch
        "\x07",                   // C0
        "\x1b7",                  // ESC
        "\x1b[0m",                // CSI
        "\x1b]0;title\x07",       // OSC intercepted by the reader
        "\x1bP$qm\x1b\\",         // DCS
        "\x1b[?2027l\x1b[?2027h", // width policy changed
    ] {
        let mut t = term(8, 1);
        feed(&mut t, "\x1b[?2027h👩\u{200d}");
        feed(&mut t, control);
        feed(&mut t, "💻");
        let mut text = String::new();
        t.cell_text(&t.row_cells(0)[0], &mut text);
        assert_eq!(text, "👩\u{200d}", "{control:?}");
        assert_eq!(t.row_cells(0)[2].char(), Some('💻'), "{control:?}");
        assert_eq!(t.cursor().col, 4, "{control:?}");
    }
}

#[test]
fn resizing_ends_an_open_grapheme_only_when_dimensions_change() {
    for (cols, end) in [(6, 2), (7, 4)] {
        let mut t = term(6, 1);
        feed(&mut t, "\x1b[?2027h👩\u{200d}");
        t.resize(cols, 1);
        feed(&mut t, "💻");
        assert_eq!(t.cursor().col, end);
    }
}

#[test]
fn dropped_continuations_still_obey_grapheme_boundaries() {
    use crate::tables::CLUSTER_MAX;
    // Overflow repeatedly, then exercise long lookbehind in GB11 and GB9c. The next ASCII
    // character starts its own cell exactly after the retained prefix.
    for (base, mark, tail, width) in [
        ("👩", "\u{301}", "\u{200d}💻", 2),
        ("क", "\u{93c}", "्क", 1),
        ("क्", "\u{93c}", "क", 1),
        ("\u{1100}", "\u{1161}", "\u{11a8}", 2),
        ("\u{605}", "\u{605}", "🇸🇪", 1),
    ] {
        let mut t = term(10, 1);
        let kept = format!("{base}{}", mark.repeat(CLUSTER_MAX - base.chars().count()));
        feed(&mut t, &format!("\x1b[?2027h{kept}"));
        feed(&mut t, &mark.repeat(200));
        assert!(t.core.grapheme_tail.len() <= 4 * CLUSTER_MAX);
        for c in tail.chars() {
            feed(&mut t, &c.to_string());
        }
        assert_eq!(t.cursor().col, width);
        assert_eq!(t.counts().marks_dropped, 200 + tail.chars().count() as u64);
        feed(&mut t, "x");
        assert_eq!(line(&t, 0), format!("{kept}x"));
        assert_eq!(t.row_cells(0)[width].char(), Some('x'));
    }
}

#[test]
fn the_reply_queue_is_capped() {
    let mut t = term(80, 24);
    feed(&mut t, &"\x1b[c".repeat(20_000));
    let r = t.take_replies();
    assert!(r.len() <= crate::REPLIES_MAX);
    assert!(t.counts().replies_dropped > 0);
}

// ---- OSC ----

#[test]
fn titles_are_cleaned_and_stacked() {
    let mut t = term(80, 24);
    feed(&mut t, "\x1b]0;a;b;c\x07");
    assert_eq!(t.title(), "a;b;c");
    feed(&mut t, "\x1b]2;x\u{202E}y\u{200B}z\u{2028}\u{85}w\x07");
    assert_eq!(t.title(), "xyzw");
    let long = "é".repeat(2000);
    feed(&mut t, &format!("\x1b]2;{long}\x07"));
    assert!(t.title().len() <= crate::term::TITLE_MAX);
    feed(&mut t, "\x1b]2;one\x07\x1b[22;0t\x1b]2;two\x07\x1b[23;0t");
    assert_eq!(t.title(), "one");
    for i in 0..15 {
        feed(&mut t, &format!("\x1b]2;t{i}\x07\x1b[22t"));
    }
    assert_eq!(t.core.title_stack.len(), crate::term::TITLE_STACK_MAX);
    // one title waits, the newest
    let ev = t.take_events();
    assert_eq!(ev, vec![Event::Title("t14".into())]);
}

#[test]
fn links_clipboard_folder_and_marks() {
    let mut t = term(20, 2);
    feed(
        &mut t,
        "\x1b]8;id=x;https://h/a;b\x1b\\link\x1b]8;;\x1b\\ no",
    );
    let c = t.row_cells(0)[0];
    let e = t.core.extras.get(c.extra);
    assert_eq!(&*t.core.links.get(e.link).unwrap().uri, "https://h/a;b");
    assert_eq!(t.row_cells(0)[5].extra, 0);
    t.request_open_link(0, 5);
    assert!(
        t.take_events().is_empty(),
        "printing a link must not open it"
    );
    t.request_open_link(0, 1);
    feed(
        &mut t,
        "\x1b]52;c;aGVsbG8=\x07\x1b]7;file://host/tmp\x07\x1b]133;A\x07",
    );
    let ev = t.take_events();
    assert_eq!(
        ev,
        [
            Event::Viewer(ViewerAction::Open("https://h/a;b".into())),
            Event::Viewer(ViewerAction::Clipboard("hello".into())),
            Event::Viewer(ViewerAction::Folder("file://host/tmp".into())),
        ]
    );
    assert_eq!(t.folder(), Some("file://host/tmp"));
    assert_eq!(t.prompt_mark(), Some('A'));
    // the bell
    feed(&mut t, "\x07");
    assert_eq!(t.take_events(), vec![Event::Bell]);
}

#[test]
fn the_link_table_fills_then_is_collected() {
    let mut t = term(10, 2);
    for i in 0..(crate::tables::LINKS_MAX + 50) {
        feed(&mut t, &format!("\x1b]8;;https://h/{i}\x07\x1b[H\x1b[2K"));
    }
    assert!(t.counts().links_full > 0);
    assert!(t.core.links.len() <= crate::tables::LINKS_MAX);
}

/// An 8 MiB OSC 52 leaves the screen and the scrollback unchanged, and the next prompt draws normally.
#[test]
fn an_8_mib_osc_52_changes_nothing() {
    let mut t = term(20, 3);
    feed(&mut t, "before\r\n");
    let screen = t.dump();
    let mut s = b"\x1b]52;c;".to_vec();
    s.extend(std::iter::repeat_n(b'A', 8 << 20));
    s.push(0x07);
    for chunk in s.chunks(65536) {
        t.advance(chunk);
    }
    assert_eq!(t.dump(), screen);
    assert_eq!(t.scrollback().len(), 0);
    assert_eq!(t.counts().osc_capped, 1);
    assert!(t.take_events().is_empty());
    feed(&mut t, "$ ");
    assert_eq!(line(&t, 1), "$");
    assert_eq!(at(&t), (1, 2));
}

// ---- kept for a later use: an OSC number, substitutions, data beside a row ----

/// OSC 20462 is kept: a `q`, a `b` and a 4 KiB `d` give no reply, no change on screen, one shape count each.
#[test]
fn osc_20462_is_claimed_and_never_answered() {
    let mut t = term(20, 3);
    feed(&mut t, "x");
    let screen = t.dump();
    let d = format!("\x1b]20462;d;i=1;o=0;{}\x1b\\", "QUJD".repeat(1000));
    assert!(d.len() > 4000 && d.len() - 4 <= crate::osc::CAP_OTHER);
    for s in [
        "\x1b]20462;q\x1b\\",
        "\x1b]20462;b;i=1;t=png;n=3;h=00;c=2;r=1;a=YQ==\x07",
        &d,
    ] {
        feed(&mut t, s);
    }
    assert_eq!(t.take_replies(), b"");
    assert_eq!(t.dump(), screen);
    let counts: Vec<u64> = t
        .unsupported()
        .filter(|(s, _)| s.num == 20462)
        .map(|(_, n)| *n)
        .collect();
    assert_eq!(counts, vec![1, 1, 1]);
    assert_eq!(t.counts().osc_capped, 0);
}

/// Copy and find read a row through `row_text`, and plane 16's code points come back as themselves.
#[test]
fn copy_and_find_give_plane_16_code_points_themselves() {
    let mut t = term(10, 2);
    feed(&mut t, "a\u{100000}\u{10B000}b");
    let mut s = String::new();
    t.row_text(t.line_of(0, 0), 0..10, &NoSubst, &mut s);
    assert_eq!(s, "a\u{100000}\u{10B000}b");
    t.select_start(
        Point {
            line: t.line_of(0, 0),
            col: 0,
        },
        SelKind::Chars,
    );
    t.select_extend(Point {
        line: t.line_of(0, 0),
        col: 3,
    });
    assert_eq!(t.selection_text().unwrap(), "a\u{100000}\u{10B000}b");
    let m = t.find_all("\u{10B000}b");
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].start.col, 2);
    // a substitution replaces a run through the same door (nothing uses one yet; a stand-in here)
    struct Two;
    impl crate::select::RunSubst for Two {
        fn run(&self, col: usize) -> Option<(usize, String)> {
            (col == 1).then(|| (2, "[picture]".to_string()))
        }
    }
    let mut s = String::new();
    t.row_text(t.line_of(0, 0), 0..10, &Two, &mut s);
    assert_eq!(s, "a[picture]b");
}

/// Reflow keeps a double row: narrower it is clipped, wider again it is whole, and it is never joined into or split
/// from a wrap.
#[test]
fn double_rows_are_clipped_and_come_back_whole() {
    let mut t = term(10, 5);
    feed(&mut t, "abcdefghijklm\r\n0123456789\x1b#6\r\nxy");
    let before = lines(&t);
    t.resize(4, 5);
    // the flagged row is one row, clipped; the wrapped line around it rewraps
    let now = t.screen_lines();
    assert!(now.contains(&"0123".to_string()), "{now:?}");
    assert!(!now.contains(&"4567".to_string()), "{now:?}");
    t.resize(10, 5);
    assert_eq!(lines(&t), before);
    assert!(t.line_size(2).is_double());
    // double rows inside a wrap: the wrap ends at them
    let mut t = term(5, 4);
    feed(&mut t, "abcdefgh\x1b#6");
    t.resize(3, 4);
    t.resize(5, 4);
    assert_eq!(&lines(&t)[..2], &["abcde".to_string(), "fgh".to_string()]);
}

/// The same in the scrollback: a double row there is clipped, never split, never joined into the wrap before it, and
/// whole again wider.
#[test]
fn double_rows_in_the_scrollback_are_clipped_and_never_split() {
    let sb_text =
        |t: &Term| -> Vec<String> { t.scrollback().iter().map(|r| r.text.to_string()).collect() };
    let mut t = term(5, 4);
    feed(&mut t, "abcdefgh\x1b#6\r\n01234\x1b#6\r\n\r\n\r\n\r\n");
    assert_eq!(sb_text(&t), ["abcde", "fgh", "01234"]);
    t.resize(3, 4);
    // the wrap before "fgh" ends at it, and "01234" is one row, clipped
    assert_eq!(sb_text(&t), ["abc", "de", "fgh", "01234"]);
    t.resize(5, 4);
    assert_eq!(sb_text(&t), ["abcde", "fgh", "01234"]);
}

/// Through the emulator: plane 16 takes one column, two with the profile's wide setting.
#[test]
fn plane_16_widths_through_the_emulator() {
    for cp in ['\u{100000}', '\u{10B000}', '\u{10E1FF}', '\u{10EEEE}'] {
        let mut t = term(10, 1);
        t.advance(cp.to_string().as_bytes());
        assert_eq!(at(&t), (0, 1), "U+{:X}", cp as u32);
        let mut t = Term::new(Config {
            cols: 10,
            rows: 1,
            ambiguous_wide: true,
            ..Default::default()
        });
        t.advance(cp.to_string().as_bytes());
        assert_eq!(at(&t), (0, 2), "U+{:X} wide", cp as u32);
        let mut t = inbox(10, 1);
        t.advance(cp.to_string().as_bytes());
        assert_eq!(at(&t), (0, 1), "U+{:X} inbox", cp as u32);
    }
}

// ---- reflow ----

#[test]
fn reflow_keeps_the_cursor_in_its_line() {
    let mut t = term(10, 4);
    feed(&mut t, "0123456789abcde");
    assert_eq!(at(&t), (1, 5));
    t.resize(5, 4);
    assert_eq!(lines(&t), vec!["01234", "56789", "abcde", ""]);
    assert_eq!(at(&t), (2, 4));
    assert!(t.cursor().pending);
    t.resize(20, 4);
    assert_eq!(line(&t, 0), "0123456789abcde");
    assert_eq!(at(&t), (0, 15));
    feed(&mut t, "!");
    assert_eq!(line(&t, 0), "0123456789abcde!");
}

#[test]
fn narrower_moves_rows_into_the_scrollback_and_wider_brings_them_back() {
    let mut t = term(10, 3);
    feed(&mut t, "aaaaaaaaaa\r\nbbbbbbbbbb\r\n$ ");
    t.resize(5, 3);
    assert_eq!(lines(&t), vec!["bbbbb", "bbbbb", "$"]);
    assert_eq!(t.scrollback_lines(), vec!["aaaaa", "aaaaa"]);
    t.resize(10, 3);
    assert_eq!(lines(&t), vec!["aaaaaaaaaa", "bbbbbbbbbb", "$"]);
    assert_eq!(t.scrollback().len(), 0);
    assert_eq!(at(&t), (2, 2));
}

/// The a → b → a property: every logical line, and the cursor's place in its line, come back.
#[test]
fn reflow_a_b_a_restores_every_logical_line() {
    let mut rng = Rng(0xA_B_A);
    let words = [
        "ab",
        "修改",
        "x",
        "   ",
        "e\u{301}",
        "😀",
        "─",
        "longerword",
    ];
    for round in 0..60 {
        let a = 8 + rng.below(30) as usize;
        let b = 3 + rng.below(40) as usize;
        let mut t = Term::new(Config {
            cols: a,
            rows: 6,
            ..Default::default()
        });
        let mut s = String::new();
        for _ in 0..rng.below(60) {
            s.push_str(rng.pick::<&str>(&words));
            if rng.below(6) == 0 {
                s.push_str("\r\n");
            }
        }
        feed(&mut t, &s);
        let logical = |t: &Term| -> Vec<String> {
            let mut out = Vec::new();
            let mut cur = String::new();
            for l in t.first_line()..=t.last_line() {
                let wraps = t.row_text(l, 0..usize::MAX, &NoSubst, &mut cur);
                if !wraps {
                    // trailing blanks are no content: an erased cell and a written space look alike
                    out.push(std::mem::take(&mut cur).trim_end().to_string());
                }
            }
            while out.last().is_some_and(|l| l.is_empty()) {
                out.pop();
            }
            out
        };
        let before = logical(&t);
        let c = at(&t);
        let pending = t.cursor().pending;
        t.resize(b, 6);
        invariants(&t);
        t.resize(a, 6);
        invariants(&t);
        assert_eq!(
            logical(&t),
            before,
            "round {round}: {a} -> {b} -> {a}: {s:?}"
        );
        // the cursor's place within its line (rows may have moved into or out of the scrollback)
        assert_eq!(t.cursor().col, c.1, "round {round}");
        assert_eq!(t.cursor().pending, pending, "round {round}");
    }
}

/// The rule on inbox ConPTY tabs: shorter with the prompt on the last row drops the top rows into
/// the scrollback; taller never pulls them back.
#[test]
fn inbox_resizes_follow_conhost() {
    let mut t = inbox(20, 5);
    for i in 1..=8 {
        feed(&mut t, &format!("line {i:02}\r\n"));
    }
    feed(&mut t, "PS> ");
    assert_eq!(
        lines(&t),
        vec!["line 05", "line 06", "line 07", "line 08", "PS>"]
    );
    t.resize(20, 3);
    assert_eq!(lines(&t), vec!["line 07", "line 08", "PS>"]);
    assert_eq!(t.scrollback_lines().last().unwrap(), "line 06");
    t.resize(20, 5);
    assert_eq!(lines(&t), vec!["line 07", "line 08", "PS>", "", ""]);
    assert_eq!(at(&t), (2, 4));
    // the same on a Linux tab pulls rows back
    let mut t = term(20, 5);
    for i in 1..=8 {
        feed(&mut t, &format!("line {i:02}\r\n"));
    }
    feed(&mut t, "$ ");
    t.resize(20, 3);
    t.resize(20, 5);
    assert_eq!(
        lines(&t),
        vec!["line 05", "line 06", "line 07", "line 08", "$"]
    );
    // shorter with blank rows below the cursor drops those first
    let mut t = inbox(20, 5);
    feed(&mut t, "one\r\ntwo");
    t.resize(20, 2);
    assert_eq!(lines(&t), vec!["one", "two"]);
    assert_eq!(t.scrollback().len(), 0);
    // narrower: rewrapped together, anchored at the cursor; wider again: nothing comes back
    let mut t = inbox(10, 3);
    feed(&mut t, "0123456789\r\nabcdefghij\r\n> ");
    t.resize(5, 3);
    assert_eq!(lines(&t), vec!["abcde", "fghij", ">"]);
    t.resize(10, 3);
    assert_eq!(line(&t, 2), "");
    assert_eq!(line(&t, 1), ">");
}

/// On inbox tabs the screen's top row begins a line for conhost: a line wrapped into it from the scrollback is not
/// joined across, so a wider screen keeps the line's head in the scrollback and shows the tail as conhost repaints it
/// (as in tests/conhost/inbox.jsonl).
#[test]
fn inbox_never_joins_a_line_across_the_scrollback() {
    let mut t = inbox(10, 3);
    feed(&mut t, "head-tail-x\r\nb\r\n> ");
    assert_eq!(t.scrollback_lines(), vec!["head-tail-"]);
    assert_eq!(lines(&t), vec!["x", "b", ">"]);
    t.resize(20, 3);
    assert_eq!(t.scrollback_lines(), vec!["head-tail-"]);
    assert_eq!(lines(&t), vec!["x", "b", ">"]);
    // a Linux tab joins it, and pulls the line back
    let mut t = term(10, 3);
    feed(&mut t, "head-tail-x\r\nb\r\n> ");
    t.resize(20, 3);
    assert_eq!(lines(&t), vec!["head-tail-x", "b", ">"]);
}

#[test]
fn the_alternate_screen_is_cut_or_padded() {
    let mut t = term(10, 3);
    feed(&mut t, "\x1b[?1049h0123456789\r\nx");
    t.resize(4, 2);
    assert_eq!(lines(&t), vec!["0123", "x"]);
    t.resize(10, 4);
    assert_eq!(lines(&t), vec!["0123", "x", "", ""]);
    feed(&mut t, "\x1b[?1049l");
    assert!(!t.alt_screen());
}

// ---- generated streams ----

#[test]
fn generated_streams_never_panic_and_keep_their_invariants() {
    let mut rng = Rng(0x0231_0231);
    let budget = Budget::new(1 << 20);
    for round in 0..40 {
        let cfg = Config {
            cols: 2 + rng.below(100) as usize,
            rows: 1 + rng.below(40) as usize,
            kind: if round % 3 == 0 {
                TabKind::ConptyInbox
            } else {
                TabKind::Program
            },
            ambiguous_wide: round % 5 == 0,
            scrollback_rows: 200,
            budget: Some(budget.clone()),
            ..Default::default()
        };
        let mut t = Term::new(cfg);
        let s = if round % 2 == 0 {
            structured(&mut rng, 64 << 10)
        } else {
            random_bytes(&mut rng, 64 << 10)
        };
        let mut i = 0;
        while i < s.len() {
            let n = 1 + rng.below(5000) as usize;
            let end = (i + n).min(s.len());
            t.advance(&s[i..end]);
            invariants(&t);
            if rng.below(20) == 0 {
                t.resize(2 + rng.below(100) as usize, 1 + rng.below(40) as usize);
                invariants(&t);
            }
            i = end;
        }
        assert!(t.scrollback().len() <= 200);
        assert!(t.take_replies().len() <= crate::REPLIES_MAX);
        assert!(t.core.clusters.len() <= crate::tables::CLUSTERS_MAX);
        assert!(t.core.links.len() <= crate::tables::LINKS_MAX);
        assert!(t.unsupported().count() <= crate::term::SHAPES_MAX);
        let _ = t.take_events();
    }
    assert!(budget.total() <= 1 << 20);
}

/// The same stream in any chunking gives the same screen.
#[test]
fn chunking_never_changes_the_screen() {
    let mut rng = Rng(77);
    let s = structured(&mut rng, 20_000);
    let mut whole = term(40, 10);
    whole.advance(&s);
    let mut parts = term(40, 10);
    for chunk in s.chunks(7) {
        parts.advance(chunk);
    }
    assert_eq!(whole.dump(), parts.dump());
    assert_eq!(whole.scrollback_lines(), parts.scrollback_lines());
}

// ---- golden streams (hand-written first) ----

#[test]
fn golden_a_shell_session() {
    let mut t = term(20, 4);
    feed(
        &mut t,
        "\x1b]0;~\x07\x1b[32m$\x1b[0m ls\r\n\x1b[1;34mdir\x1b[0m  file.txt\r\n\x1b[32m$\x1b[0m ",
    );
    let want = "20x4 cursor 2,2 primary scrollback 0\n\
                r00 |$ ls|\n\
                r01 |dir  file.txt|\n\
                r02 |$|\n\
                r03 ||\n\
                a00 0-0 fg=2\n\
                a01 0-2 bold fg=4\n\
                a02 0-0 fg=2\n";
    assert_eq!(t.dump(), want);
}

#[test]
fn golden_a_full_screen_program() {
    let mut t = term(12, 4);
    feed(&mut t, "$ less\r\n");
    feed(
        &mut t,
        "\x1b[?1049h\x1b[?1h\x1b=\x1b[H\x1b[2J\x1b[7mfile\x1b[27m\x1b[2;1H(END)\x1b[4;1H:",
    );
    assert_eq!(
        t.dump(),
        "12x4 cursor 3,1 alt scrollback 0\nmodes decckm deckpam\nr00 |file|\nr01 |(END)|\nr02 ||\nr03 |:|\n\
         a00 0-3 inverse\n"
    );
    feed(&mut t, "\x1b[?1l\x1b>\x1b[?1049l");
    assert_eq!(
        t.dump(),
        "12x4 cursor 1,0 primary scrollback 0\nr00 |$ less|\nr01 ||\nr02 ||\nr03 ||\n"
    );
}

// ---- selection, copy and find ----

#[test]
fn selection_and_copy() {
    let mut t = term(10, 4);
    feed(&mut t, "hello world!\r\nfoo(bar) \r\n修a");
    let l0 = t.line_of(0, 0);
    // a word across the wrap
    t.select_start(Point { line: l0, col: 8 }, SelKind::Words);
    assert_eq!(t.selection_text().unwrap(), "world!");
    // a word stops at separators
    t.select_start(
        Point {
            line: l0 + 2,
            col: 5,
        },
        SelKind::Words,
    );
    assert_eq!(t.selection_text().unwrap(), "bar");
    // the logical line, across its wrap, trailing blanks trimmed
    t.select_start(
        Point {
            line: l0 + 1,
            col: 0,
        },
        SelKind::Lines,
    );
    assert_eq!(t.selection_text().unwrap(), "hello world!");
    // characters over lines: wrapped rows join, others end with a newline
    t.select_start(Point { line: l0, col: 6 }, SelKind::Chars);
    t.select_extend(Point {
        line: l0 + 3,
        col: 2,
    });
    assert_eq!(t.selection_text().unwrap(), "world!\nfoo(bar)\n修a");
    // a block, line by line
    t.select_start(Point { line: l0, col: 0 }, SelKind::Block);
    t.select_extend(Point {
        line: l0 + 2,
        col: 2,
    });
    assert_eq!(t.selection_text().unwrap(), "hel\nd!\nfoo");
    // it survives new output elsewhere, and goes when output changes its cells
    t.select_start(Point { line: l0, col: 0 }, SelKind::Chars);
    feed(&mut t, "\x1b[4;5Hz");
    assert!(t.selection().is_some());
    feed(&mut t, "\x1b[1;1Hq");
    assert!(t.selection().is_none());
}

#[test]
fn selection_survives_scrolling() {
    let mut t = term(10, 2);
    feed(&mut t, "keep\r\n");
    let l = t.line_of(0, 0);
    t.select_start(Point { line: l, col: 0 }, SelKind::Lines);
    feed(&mut t, "a\r\nb\r\nc");
    assert_eq!(t.selection_text().unwrap(), "keep");
}

#[test]
fn find_over_the_scrollback_and_the_screen() {
    let mut t = term(8, 2);
    feed(&mut t, "Alpha beta\r\nGAMMA\r\nalpha");
    let all = t.find_all("ALPHA");
    assert_eq!(all.len(), 2);
    // across a wrap: "beta" begins on the first row's continuation
    let beta = t.find_all("a beta");
    assert_eq!(beta.len(), 1);
    assert_eq!(beta[0].start.line + 1, beta[0].end.line);
    let first = all[0].start;
    let next = t.find_next("alpha", first, false).unwrap();
    assert_eq!(next, all[1]);
    assert_eq!(t.find_next("alpha", next.start, false).unwrap(), all[0]);
    assert_eq!(t.find_next("alpha", first, true).unwrap(), all[1]);
    assert!(t.find_all("zeta").is_empty());
    assert!(t.find_all("").is_empty());
}

// ---- damage and times ----

#[test]
fn rows_carry_their_damage_and_first_arrival() {
    let mut t = term(10, 3);
    t.advance_at(1000, b"a\r\n");
    let g = t.generation();
    assert_eq!(t.row(0).damage, g);
    assert_eq!(t.row(0).time, 1000);
    t.advance_at(2000, b"b");
    assert_eq!(t.row(0).time, 1000);
    assert_eq!(t.row(1).time, 2000);
    assert!(t.row(1).damage > g);
    assert!(t.row(0).damage == g);
    // a scroll moves every row: one mark for the whole screen
    let before = t.screen_damage();
    t.advance(b"\r\n\r\n");
    assert!(t.screen_damage() > before);
    assert_eq!(t.screen_damage(), t.generation());
}

#[test]
fn unsupported_sequences_are_kept_by_shape_only() {
    let mut t = term(10, 3);
    feed(
        &mut t,
        "\x1b[?1;2;3y\x1b[?1;2;3y\x1b[1;2&w\x1bP1;2zdata\x1b\\\x1b]50;font\x07",
    );
    let shapes: Vec<_> = t
        .unsupported()
        .map(|(s, n)| (s.intro, s.private, s.inter, s.fin, s.params, *n))
        .collect();
    assert!(shapes.contains(&(b'[', b'?', 0, b'y', 3, 2)));
    assert!(shapes.contains(&(b'[', 0, b'&', b'w', 2, 1)));
    assert!(shapes.contains(&(b'P', 0, 0, b'z', 2, 1)));
    assert!(t.unsupported().any(|(s, _)| s.num == 50));
    // at most 256 shapes, the rest counted
    for i in 0..400 {
        feed(&mut t, &format!("\x1b]{}0;x\x07", 1000 + i));
    }
    assert_eq!(t.unsupported().count(), crate::term::SHAPES_MAX);
    assert!(t.counts().shapes_overflow > 0);
}

// ---- scrollback ring reuse and plain-ASCII span equivalence ----

/// At capacity, pushing N lines into the scrollback through `Term` reuses evicted storage with zero
/// new line allocations (plain ASCII, multi-run SGR, and bytes-capped scrollbacks).
#[test]
fn scrollback_at_capacity_pushes_zero_allocs_through_term() {
    // 1. Plain ASCII at `max_rows` capacity: every evicted text buffer is reused around the ring.
    let cap = 16;
    let mut t = Term::new(Config {
        cols: 80,
        rows: 4,
        scrollback_rows: cap,
        ..Default::default()
    });
    for i in 0..(cap + 4) {
        feed(&mut t, &format!("init-{i:04}-{}\r\n", "x".repeat(50)));
    }
    assert_eq!(t.scrollback().len(), cap);
    let ptrs: std::collections::HashSet<usize> = t
        .scrollback()
        .iter()
        .map(|r| r.text.as_ptr() as usize)
        .collect();
    let allocs_before = t.core.sb.push_allocs;
    let n = 200;
    for i in 0..n {
        let pad = 20 + (i % 30);
        feed(&mut t, &format!("line-{i:04}-{}\r\n", "y".repeat(pad)));
    }
    assert_eq!(
        t.core.sb.push_allocs,
        allocs_before,
        "plain ASCII scrollback allocated {} times across {n} pushes at capacity",
        t.core.sb.push_allocs - allocs_before
    );
    assert_eq!(t.scrollback().len(), cap);
    for (idx, row) in t.scrollback().iter().enumerate() {
        assert!(
            ptrs.contains(&(row.text.as_ptr() as usize)),
            "row {idx} did not reuse a pre-existing scrollback buffer"
        );
    }
    invariants(&t);

    // 2. Multi-run SGR lines at `max_rows` capacity: both `text` and `Runs::Many` reuse storage.
    let mut t = Term::new(Config {
        cols: 80,
        rows: 4,
        scrollback_rows: cap,
        ..Default::default()
    });
    for i in 0..(cap + 4) {
        feed(
            &mut t,
            &format!("\x1b[31mred{i:04}\x1b[32mgrn\x1b[34mblu\x1b[0mend\r\n"),
        );
    }
    assert_eq!(t.scrollback().len(), cap);
    let allocs_before = t.core.sb.push_allocs;
    for i in 0..n {
        feed(
            &mut t,
            &format!("\x1b[31mrun{i:04}\x1b[32mgrn\x1b[34mblu\x1b[0mend\r\n"),
        );
    }
    assert_eq!(
        t.core.sb.push_allocs,
        allocs_before,
        "SGR scrollback allocated {} times across {n} pushes at capacity",
        t.core.sb.push_allocs - allocs_before
    );
    assert_eq!(t.scrollback().get(cap - 1).unwrap().runs.len(), 4);
    invariants(&t);

    // 3. Bytes-capped scrollback (`max_bytes` hit before `max_rows`): reuses evicted rows via `spare`.
    let mut t = Term::new(Config {
        cols: 80,
        rows: 4,
        scrollback_rows: 1000,
        scrollback_bytes: 2048,
        ..Default::default()
    });
    // Warm up until the bytes cap has evicted rows and the ring + spare are populated.
    for i in 0..40 {
        feed(&mut t, &format!("byte-{i:04}-{}\r\n", "z".repeat(40)));
    }
    assert!(t.counts().scrollback_evicted > 0);
    assert!(t.scrollback().len() < 1000);
    let allocs_before = t.core.sb.push_allocs;
    for i in 0..100 {
        feed(&mut t, &format!("keep-{i:04}-{}\r\n", "z".repeat(40)));
    }
    assert_eq!(
        t.core.sb.push_allocs,
        allocs_before,
        "bytes-capped scrollback allocated {} times across 100 pushes",
        t.core.sb.push_allocs - allocs_before
    );
    invariants(&t);
}

/// Rows recycled from wide or many-coloured lines do not keep those lines' memory, and what a row does keep is in the
/// charge the caps go by.
#[test]
fn short_lines_give_back_the_room_of_the_wide_ones_they_replace() {
    let styled = (0..60).fold(String::new(), |s, i| s + &format!("\x1b[3{}mab", i % 8));
    for wide in ["x".repeat(1000), styled, "e\u{301}\u{302}".repeat(400)] {
        let rows = 300;
        let mut t = Term::new(Config {
            cols: 1000,
            rows: 2,
            scrollback_rows: rows,
            ..Default::default()
        });
        feed(&mut t, &format!("{wide}\x1b[m\r\n").repeat(rows + 2));
        invariants(&t);
        let full = t.memory().history;
        feed(&mut t, &"$ ls\r\n".repeat(rows + 2));
        invariants(&t);
        let m = t.memory().history;
        assert_eq!(t.scrollback().len(), rows);
        assert!(full > 5 * m, "{full} then {m}");
        let used = t.scrollback().bytes();
        assert!(m <= used + rows * 64, "{m} held for {used}");
    }
}

/// Several tabs share one limit: whatever each one shows, a round over the tabs brings what they hold under it.
#[test]
fn tabs_together_stay_within_the_shared_limit() {
    let mut rng = Rng(1767);
    let cap = 300 << 10;
    let budget = Budget::new(cap);
    let mut tabs: Vec<Term> = (0..5)
        .map(|_| {
            Term::new(Config {
                cols: 120,
                rows: 10,
                scrollback_bytes: 150 << 10,
                budget: Some(budget.clone()),
                ..Default::default()
            })
        })
        .collect();
    let mut trimmed = 0;
    for _ in 0..200 {
        let i = rng.below(5) as usize;
        let line = match rng.below(4) {
            0 => "x".repeat(400),
            1 => "\x1b[31ma\x1b[32mb".repeat(30),
            2 => "\u{754c}e\u{301}".repeat(50),
            _ => "$".into(),
        };
        let n = 1 + rng.below(200) as usize;
        feed(&mut tabs[i], &format!("{line}\x1b[m\r\n").repeat(n));
        if rng.below(3) == 0 {
            tabs[i].resize(2 + rng.below(300) as usize, 10);
        }
        tabs.iter_mut().for_each(Term::apply_budget);
        tabs.iter().for_each(invariants);
        let held: usize = tabs.iter().map(|t| t.memory().history).sum();
        assert!(held <= cap, "{held} held in all");
        assert_eq!(budget.total(), held);
        trimmed = tabs.iter().map(|t| t.scrollback().budget_evicted).sum();
    }
    assert!(trimmed > 0, "the shared limit was reached");
    drop(tabs);
    assert_eq!(budget.total(), 0);
}

#[test]
fn a_narrowed_screen_gives_back_its_cells() {
    let mut t = term(1000, 20);
    feed(&mut t, &"\u{754c}".repeat(3000));
    t.resize(20, 20);
    assert_eq!(
        t.memory().cells,
        2 * 20 * 20 * std::mem::size_of::<crate::cell::Cell>()
    );
}

/// An oversized multi-byte cluster line does not stay pinned in a recycled scrollback slot once
/// evicted by ordinary ASCII lines.
#[test]
fn scrollback_oversized_line_buffer_is_not_pinned() {
    let mut t = Term::new(Config {
        cols: 200,
        rows: 3,
        scrollback_rows: 4,
        ..Default::default()
    });
    // 200 cells * (1 + 12 combining marks * 2 bytes) > 4000 bytes UTF-8 in one row.
    let cluster = format!("e{}", "\u{0301}".repeat(12));
    feed(&mut t, &format!("{}\r\n", cluster.repeat(200)));
    for i in 0..12 {
        feed(&mut t, &format!("short-{i}\r\n"));
    }
    for row in t.scrollback().iter() {
        assert!(
            row.text.capacity() <= 2048,
            "oversized buffer stayed pinned: cap {}",
            row.text.capacity()
        );
    }
    invariants(&t);
}

fn assert_terms_equal_cell_by_cell(a: &Term, b: &Term, check_time: bool, ctx: &str) {
    invariants(a);
    invariants(b);
    assert_eq!(a.cursor(), b.cursor(), "{ctx}: cursor");
    assert_eq!(a.core.last_char, b.core.last_char, "{ctx}: last_char");
    assert_eq!(a.alt_screen(), b.alt_screen(), "{ctx}: alt_screen");
    assert_eq!(a.selection(), b.selection(), "{ctx}: selection");
    for (name, ga, gb) in [
        ("primary", &a.core.primary, &b.core.primary),
        ("alt", &a.core.alt, &b.core.alt),
    ] {
        assert_eq!(ga.len(), gb.len(), "{ctx}: {name} rows");
        for r in 0..ga.len() {
            let (ra, rb) = (ga.row(r), gb.row(r));
            assert_eq!(ra.cells.len(), rb.cells.len(), "{ctx}: {name} row {r} len");
            for (c, (ca, cb)) in ra.cells.iter().zip(&rb.cells).enumerate() {
                assert_eq!(ca, cb, "{ctx}: {name} row {r} col {c}");
            }
            assert_eq!(ra.flags, rb.flags, "{ctx}: {name} row {r} flags");
            if check_time {
                assert_eq!(ra.time, rb.time, "{ctx}: {name} row {r} time");
            }
        }
    }
    let (sba, sbb) = (a.scrollback(), b.scrollback());
    assert_eq!(sba.len(), sbb.len(), "{ctx}: scrollback len");
    assert_eq!(
        sba.first_abs(),
        sbb.first_abs(),
        "{ctx}: scrollback first_abs"
    );
    assert_eq!(sba.bytes(), sbb.bytes(), "{ctx}: scrollback bytes");
    for i in 0..sba.len() {
        let (ra, rb) = (sba.get(i).unwrap(), sbb.get(i).unwrap());
        if check_time {
            assert_eq!(ra, rb, "{ctx}: scrollback row {i}");
        } else {
            assert_eq!(
                (&ra.text, &ra.runs, ra.flags),
                (&rb.text, &rb.runs, rb.flags),
                "{ctx}: scrollback row {i}"
            );
        }
    }
}

enum CorpusToken<'a> {
    Ascii(&'a str),
    Raw(&'a [u8]),
}

/// The ASCII span print path produces the exact same cells, wrap state, cursor, and scrollback as
/// the per-char print path over a mixed corpus (ASCII, tabs, CR/LF, margin wraps, mid-run SGR,
/// hyperlinks, wide chars, combining marks, nowrap, insert mode, graphics charset, scroll regions,
/// alt screen, selection, stale erases, and scrollback eviction).
#[test]
fn ascii_span_matches_per_char_over_mixed_corpus() {
    use CorpusToken::{Ascii, Raw};

    let corpus: &[CorpusToken<'_>] = &[
        // Fresh (pristine) screen -> ASCII span right across margin + pending wrap.
        Ascii("0123456789"),
        Ascii("abcdef"),
        Raw(b"\t"),
        Ascii("aftertab"),
        Raw(b"\r\n"),
        // Mid-run SGR and OSC 8 hyperlinks.
        Ascii("plain"),
        Raw(b"\x1b[1;31m"),
        Ascii("boldred-wraps-across-margin!"),
        Raw(b"\x1b[48;2;10;20;30;4:3;58;5;200m"),
        Ascii("styled"),
        Raw(b"\x1b]8;;https://example.com/a\x07"),
        Ascii("linked"),
        Raw(b"\x1b]8;;\x07\x1b[0m\r\n"),
        // Wide characters overwritten on left half, right half (spacer), and straddled by ASCII spans.
        Raw("a修b日本語c😀d".as_bytes()),
        Raw(b"\x1b[G"),
        Ascii("X"),
        Raw(b"\x1b[2G"),
        Ascii("Y"),
        Raw(b"\x1b[5G"),
        Ascii("ZZZ"),
        Raw(b"\r\n"),
        // Combining marks right after an ASCII span, including at the right margin (pending wrap).
        Ascii("012345678e"),
        Raw("\u{0301}".as_bytes()),
        Ascii("nextline"),
        Raw(b"\r\n"),
        // Autowrap off: ASCII span longer than the row overwrites the last column only.
        Raw(b"\x1b[?7l"),
        Ascii("abcdefghijklmno"),
        Raw(b"\x1b[?7h\r\n"),
        // Insert mode on/off with ASCII span.
        Ascii("hello"),
        Raw(b"\x1b[3G\x1b[4h"),
        Ascii("XX"),
        Raw(b"\x1b[4l\r\n"),
        // DEC Special Graphics charset with ASCII span.
        Raw(b"\x1b(0"),
        Ascii("lqk"),
        Raw(b"\x1b(B"),
        Ascii("normal"),
        Raw(b"\r\n"),
        // Scroll region with wrapping ASCII spans.
        Raw(b"\x1b[2;4r\x1b[4;1H"),
        Ascii("in-region-wrapping-past-margin"),
        Raw(b"\x1b[r\r\n"),
        // Alternate screen with ASCII spans.
        Raw(b"\x1b[?1049h\x1b[H"),
        Ascii("alt-screen-span-wrapping"),
        Raw(b"\x1b[?1049l"),
        // Scrollback eviction past `scrollback_rows = 8` with multiple lines and styles.
        Ascii("scroll-01-wrap-beyond-ten-cols"),
        Raw(b"\r\n"),
        Ascii("scroll-02"),
        Raw(b"\r\n"),
        Raw(b"\x1b[32m"),
        Ascii("scroll-03-green-long-line"),
        Raw(b"\x1b[0m\r\n"),
        Ascii("scroll-04"),
        Raw(b"\r\n"),
        Ascii("scroll-05"),
        Raw(b"\r\n"),
        Ascii("scroll-06"),
        Raw(b"\r\n"),
        Ascii("scroll-07"),
        Raw(b"\r\n"),
        Ascii("scroll-08"),
        Raw(b"\r\n"),
        Ascii("scroll-09"),
        Raw(b"\r\n"),
        Ascii("scroll-10"),
        // RIS (grid pristine again) followed immediately by an ASCII span.
        Raw(b"\x1bc"),
        Ascii("after-ris-span"),
    ];

    let mk = || {
        Term::new(Config {
            cols: 10,
            rows: 5,
            scrollback_rows: 8,
            ..Default::default()
        })
    };
    let mut span_t = mk();
    let mut char_t = mk();
    let mut vte_t = mk();
    let mut whole = Vec::new();

    for (idx, tok) in corpus.iter().enumerate() {
        let ts = (idx as u64 + 1) * 10;
        span_t.core.now = ts;
        char_t.core.now = ts;
        match tok {
            Ascii(s) => {
                span_t.core.print_ascii_span(s.as_bytes());
                for &b in s.as_bytes() {
                    char_t.core.print_char(b as char);
                }
                whole.extend_from_slice(s.as_bytes());
            }
            Raw(b) => {
                span_t.advance(b);
                char_t.advance(b);
                whole.extend_from_slice(b);
            }
        }
    }
    span_t.core.settle();
    char_t.core.settle();
    vte_t.advance(&whole);

    assert_terms_equal_cell_by_cell(&span_t, &char_t, true, "span vs per-char");
    assert_terms_equal_cell_by_cell(&span_t, &vte_t, false, "span vs full advance");

    // Also test stale (deferred background erase) + active selection directly before a span.
    let mut span_s = mk();
    let mut char_s = mk();
    for t in [&mut span_s, &mut char_s] {
        feed(t, "row0\r\nrow1\r\nrow2");
        feed(t, "\x1b[44m");
        // Leave rows stale without calling `settle()`, then select row 1 (Chars does not read row cells).
        t.core.erase_display(2);
        t.core.goto(0, 0);
        let l1 = t.line_of(1, 0);
        t.select_start(Point { line: l1, col: 0 }, SelKind::Chars);
    }
    // Span on row 0 only keeps the selection on row 1.
    span_s.core.print_ascii_span(b"01234");
    for &b in b"01234" {
        char_s.core.print_char(b as char);
    }
    assert!(span_s.selection().is_some());
    assert_eq!(span_s.selection(), char_s.selection());
    // Wrapping into row 1 clears the selection.
    span_s.core.print_ascii_span(b"56789abc");
    for &b in b"56789abc" {
        char_s.core.print_char(b as char);
    }
    span_s.core.settle();
    char_s.core.settle();
    assert!(span_s.selection().is_none());
    assert_terms_equal_cell_by_cell(&span_s, &char_s, true, "stale+selection");
}

/// Randomized cell-by-cell equivalence between `print_ascii_span` and `print_char` across varied
/// terminal dimensions, wrapping, wide chars, combining marks, SGR, tabs, CR/LF, and modes.
#[test]
fn ascii_span_matches_per_char_randomized() {
    let mut rng = Rng(0x51A4_0005);
    let raw_ops: &[&[u8]] = &[
        b"\r\n",
        b"\n",
        b"\r",
        b"\t",
        b"\x08",
        b"\x1b[31m",
        b"\x1b[44m",
        b"\x1b[1;4m",
        b"\x1b[0m",
        b"\x1b[?7l",
        b"\x1b[?7h",
        b"\x1b[4h",
        b"\x1b[4l",
        b"\x1b(0",
        b"\x1b(B",
        b"\x1b[H",
        b"\x1b[2;3H",
        b"\x1b[K",
        b"\x1b[2J",
        b"\x1b[?1049h",
        b"\x1b[?1049l",
        "修".as_bytes(),
        "日本語".as_bytes(),
        "e\u{0301}".as_bytes(),
        "\u{0301}".as_bytes(),
        "😀".as_bytes(),
    ];
    for round in 0..40 {
        let cols = 2 + rng.below(35) as usize;
        let rows = 1 + rng.below(10) as usize;
        let mk = || {
            Term::new(Config {
                cols,
                rows,
                scrollback_rows: 8,
                ..Default::default()
            })
        };
        let mut span_t = mk();
        let mut char_t = mk();
        for _ in 0..120 {
            if rng.below(2) == 0 {
                let len = 1 + rng.below(60) as usize;
                let buf: Vec<u8> = (0..len).map(|_| b' ' + (rng.below(95) as u8)).collect();
                span_t.core.print_ascii_span(&buf);
                for &b in &buf {
                    char_t.core.print_char(b as char);
                }
            } else {
                let op = *rng.pick(raw_ops);
                span_t.advance(op);
                char_t.advance(op);
            }
        }
        span_t.core.settle();
        char_t.core.settle();
        assert_terms_equal_cell_by_cell(
            &span_t,
            &char_t,
            true,
            &format!("round {round} ({cols}x{rows})"),
        );
    }
}

// ---- ground-state printable ASCII span routing through Term::advance ----

/// `Term::advance` routes Ground-state printable ASCII runs straight into `print_ascii_span` and
/// produces the exact same cells, cursor, `last_char`, wrap state, scrollback, title, replies,
/// damage, arrival times, and selection clearing as per-char printing across every split point of a
/// mixed corpus. Fails if the span routing is undone or broken.
#[test]
fn advance_routes_ascii_spans_and_matches_per_char_across_all_splits() {
    let mut corpus = Vec::new();
    let parts: &[&[u8]] = &[
        // Fresh (pristine) screen -> ASCII span across margin + pending wrap + controls.
        b"0123456789abcdef\taftertab\x08!\x7f\r\n",
        // Mid-run SGR and OSC 2 title + OSC 8 hyperlinks.
        b"plain\x1b[1;31mboldred-wraps-across-margin!\x1b[48;2;10;20;30;4:3;58;5;200mstyled",
        b"\x1b]2;span-title\x07\x1b]8;id=1;https://example.com/a\x1b\\linked\x1b]8;;\x1b\\\x1b[0m\r\n",
        // Wide characters overwritten on left half, spacer, and straddled by ASCII spans.
        "a修b日本語c😀d".as_bytes(),
        b"\x1b[GX\x1b[2GY\x1b[5GZZZ\r\n",
        // Combining mark right after an ASCII span at the right margin (pending wrap).
        b"012345678e",
        "\u{0301}".as_bytes(),
        b"nextline\r\n",
        // Broken UTF-8 immediately followed by an ASCII run.
        b"a\xe2\x82bcdef\r\n",
        // Autowrap off: overflowing ASCII span overwrites only the last column.
        b"\x1b[?7labcdefghijklmno\x1b[?7h\r\n",
        // Insert mode on/off with ASCII span.
        b"hello\x1b[3G\x1b[4hXX\x1b[4l\r\n",
        // DEC Special Graphics via G0 and G1 (SO/SI).
        b"\x1b(0lqk\x1b(Bnorm\x1b)0\x0exq\x0fnorm\r\n",
        // REP immediately after an ASCII span.
        b"hello\x1b[4b\r\n",
        // DCS and APC strings mid-stream followed by ASCII spans.
        b"\x1bP$qm\x1b\\afterdcs\x1b_Gi=1;AAAA\x1b\\afterapc\r\n",
        // Scroll region with wrapping ASCII spans.
        b"\x1b[2;4r\x1b[4;1Hin-region-wrapping-past-margin\x1b[r\r\n",
        // Alternate screen with ASCII spans.
        b"\x1b[?1049h\x1b[Halt-screen-span-wrapping\x1b[?1049l",
        // Scrollback eviction past `scrollback_rows = 8`.
        b"scroll-01-wrap-beyond-ten\r\nscroll-02\r\n\x1b[32mscroll-03-green-long\x1b[0m\r\n",
        b"scroll-04\r\nscroll-05\r\nscroll-06\r\nscroll-07\r\nscroll-08\r\nscroll-09\r\n",
        // RIS (grid pristine again) followed immediately by an ASCII span.
        b"\x1bcafter-ris-span",
    ];
    for p in parts {
        corpus.extend_from_slice(p);
    }

    let mk = || {
        Term::new(Config {
            cols: 10,
            rows: 5,
            scrollback_rows: 8,
            ..Default::default()
        })
    };

    let mut whole = mk();
    whole.advance(&corpus);
    assert!(
        whole.core.ascii_span_calls > 0,
        "Term::advance did not route ASCII runs through print_ascii_span"
    );
    assert!(
        whole.core.ascii_span_bytes > whole.core.ascii_span_calls * 2,
        "ASCII runs were not batched as multi-byte spans: {} bytes in {} calls",
        whole.core.ascii_span_bytes,
        whole.core.ascii_span_calls
    );
    let whole_replies = whole.take_replies();

    // 1-byte chunks route every single ASCII byte through `print_char`, pinning span vs per-char.
    let mut one_byte = mk();
    for b in &corpus {
        one_byte.advance(std::slice::from_ref(b));
    }
    assert_terms_equal_cell_by_cell(&whole, &one_byte, false, "whole vs 1-byte");
    assert_eq!(whole.title(), one_byte.title());
    assert_eq!(whole_replies, one_byte.take_replies());

    // Every single split point `0..=corpus.len()`.
    for k in 0..=corpus.len() {
        let mut t = mk();
        t.advance(&corpus[..k]);
        t.advance(&corpus[k..]);
        assert_terms_equal_cell_by_cell(&whole, &t, false, &format!("split at {k}"));
        assert_eq!(t.title(), whole.title(), "split at {k}: title");
        assert_eq!(t.take_replies(), whole_replies, "split at {k}: replies");
        assert_eq!(
            t.core.ascii_span_bytes, whole.core.ascii_span_bytes,
            "split at {k}: span bytes"
        );
    }

    // Varied multi-chunk sizes.
    for chunk_size in [2usize, 3, 5, 7, 13, 31] {
        let mut t = mk();
        for chunk in corpus.chunks(chunk_size) {
            t.advance(chunk);
        }
        assert_terms_equal_cell_by_cell(&whole, &t, false, &format!("chunks({chunk_size})"));
        assert_eq!(t.title(), whole.title(), "chunks({chunk_size}): title");
        assert_eq!(
            t.take_replies(),
            whole_replies,
            "chunks({chunk_size}): replies"
        );
    }

    // Non-OSC corpus compared directly against `advance_vte_only` (bypassing `OscReader`).
    let non_osc = b"0123456789abcdef\t\x1b[1;32mstyled-wrap-text\x1b[0m\r\n\
                    a\xe4\xbf\xaeb\xe2\x82xyz\x1b[?7lnowrap-overflow\x1b[?7h\r\n\
                    \x1b[4hins\x1b[4l\x1b(0lqk\x1b(Brep\x1b[4b\x1bP$qm\x1b\\done";
    let mut routed = mk();
    routed.advance(non_osc);
    let mut vte_only = mk();
    vte_only.advance_vte_only(non_osc);
    assert!(routed.core.ascii_span_calls > 0);
    assert_eq!(vte_only.core.ascii_span_calls, 0);
    assert_terms_equal_cell_by_cell(&routed, &vte_only, false, "routed vs advance_vte_only");
    assert_eq!(routed.take_replies(), vte_only.take_replies());

    // Damage, arrival times, and selection clearing through `Term::advance`.
    let mut span_sel = mk();
    let mut byte_sel = mk();
    for t in [&mut span_sel, &mut byte_sel] {
        t.advance_at(100, b"row0\r\nrow1\r\nrow2");
        let l1 = t.line_of(1, 0);
        t.select_start(Point { line: l1, col: 0 }, SelKind::Chars);
    }
    span_sel.advance_at(200, b"\x1b[1;1H01234");
    for b in b"\x1b[1;1H01234" {
        byte_sel.advance_at(200, std::slice::from_ref(b));
    }
    assert!(span_sel.selection().is_some());
    assert_eq!(span_sel.row(0).time, 100);
    assert_eq!(span_sel.row(0).damage, span_sel.generation());
    assert_terms_equal_cell_by_cell(&span_sel, &byte_sel, true, "selection kept on row 0");

    // Wrapping into row 1 clears the selection.
    span_sel.advance_at(300, b"56789abc");
    for b in b"56789abc" {
        byte_sel.advance_at(300, std::slice::from_ref(b));
    }
    assert!(span_sel.selection().is_none());
    assert_eq!(span_sel.row(1).damage, span_sel.generation());
    assert_terms_equal_cell_by_cell(&span_sel, &byte_sel, true, "selection cleared on wrap");

    // Fresh row arrival time set through `print_ascii_span`.
    span_sel.advance_at(400, b"\x1b[4;1Hfresh");
    for b in b"\x1b[4;1Hfresh" {
        byte_sel.advance_at(400, std::slice::from_ref(b));
    }
    assert_eq!(span_sel.row(3).time, 400);
    assert_terms_equal_cell_by_cell(&span_sel, &byte_sel, true, "fresh row arrival time");
}

/// REP (`CSI n b`) immediately after a routed printable ASCII span repeats the span's last byte
/// (plain, wrapping across the right margin, nowrap overflow, and split across `advance` calls).
#[test]
fn advance_rep_after_ascii_span() {
    // Plain span followed by REP.
    let mut t = term(20, 3);
    t.advance(b"abcdef\x1b[4b");
    assert_eq!(t.core.ascii_span_calls, 1);
    assert_eq!(t.core.ascii_span_bytes, 6);
    assert_eq!(line(&t, 0), "abcdefffff");
    assert_eq!(at(&t), (0, 10));
    assert_eq!(t.core.last_char, Some('f'));
    let mut vte_only = term(20, 3);
    vte_only.advance_vte_only(b"abcdef\x1b[4b");
    assert_terms_equal_cell_by_cell(&t, &vte_only, false, "plain REP");

    // Wrapping span followed by REP.
    let mut t = term(5, 3);
    t.advance(b"01234xy\x1b[3b");
    assert_eq!(t.core.ascii_span_calls, 1);
    assert_eq!(t.core.ascii_span_bytes, 7);
    assert_eq!(lines(&t), vec!["01234", "xyyyy", ""]);
    assert_eq!(t.core.last_char, Some('y'));
    let mut vte_only = term(5, 3);
    vte_only.advance_vte_only(b"01234xy\x1b[3b");
    assert_terms_equal_cell_by_cell(&t, &vte_only, false, "wrapping REP");

    // Nowrap overflowing span followed by REP on the next row.
    let mut t = term(5, 3);
    t.advance(b"\x1b[?7l0123456z\x1b[?7h\r\n\x1b[3b");
    assert_eq!(t.core.ascii_span_calls, 1);
    assert_eq!(t.core.ascii_span_bytes, 8);
    assert_eq!(lines(&t), vec!["0123z", "zzz", ""]);
    assert_eq!(t.core.last_char, Some('z'));
    let mut vte_only = term(5, 3);
    vte_only.advance_vte_only(b"\x1b[?7l0123456z\x1b[?7h\r\n\x1b[3b");
    assert_terms_equal_cell_by_cell(&t, &vte_only, false, "nowrap REP");

    // Split across two `advance` calls between the span and the CSI REP.
    let mut split = term(20, 3);
    split.advance(b"abcdef");
    split.advance(b"\x1b[4b");
    assert_eq!(split.core.ascii_span_calls, 1);
    assert_eq!(split.core.ascii_span_bytes, 6);
    assert_eq!(line(&split, 0), "abcdefffff");
    assert_eq!(split.core.last_char, Some('f'));
}

/// DEC Special Graphics charset (G0 via `ESC ( 0`, G1 via `ESC ) 0` + SO/SI) maps `0x5F..=0x7E`
/// identically when routed through the ASCII span path, including across chunk splits and REP.
#[test]
fn advance_dec_graphics_charset_with_ascii_span() {
    let stream = b"\x1b(0lqqk A0\x1b(Blqqk\r\n\x1b)0abc\x0exmqj\x0fxmqj";
    let mut whole = term(20, 3);
    whole.advance(stream);
    assert_eq!(whole.core.ascii_span_calls, 5);
    assert_eq!(whole.core.ascii_span_bytes, 22);
    assert_eq!(line(&whole, 0), "┌──┐ A0lqqk");
    assert_eq!(line(&whole, 1), "abc│└─┘xmqj");

    let mut vte_only = term(20, 3);
    vte_only.advance_vte_only(stream);
    assert_terms_equal_cell_by_cell(&whole, &vte_only, false, "graphics vs vte_only");

    for k in 0..=stream.len() {
        let mut t = term(20, 3);
        t.advance(&stream[..k]);
        t.advance(&stream[k..]);
        assert_terms_equal_cell_by_cell(&whole, &t, false, &format!("graphics split {k}"));
        assert_eq!(t.core.ascii_span_bytes, 22, "graphics split {k}");
    }

    // REP after a DEC graphics span repeats the mapped box-drawing character.
    let mut rep = term(10, 2);
    rep.advance(b"\x1b(0lq\x1b[3b");
    assert_eq!(rep.core.ascii_span_calls, 1);
    assert_eq!(rep.core.ascii_span_bytes, 2);
    assert_eq!(line(&rep, 0), "┌────");
    let mut vte_rep = term(10, 2);
    vte_rep.advance_vte_only(b"\x1b(0lq\x1b[3b");
    assert_terms_equal_cell_by_cell(&rep, &vte_rep, false, "graphics REP");
}

/// ESC, CSI, OSC, and DCS arriving mid-ASCII-run terminate the span at the exact ESC byte, route
/// only Ground printable ASCII bytes into `print_ascii_span`, and match per-char dispatch across
/// every split point.
#[test]
fn advance_esc_and_csi_mid_ascii_run() {
    let cases: &[(&str, &[u8], u64, u64)] = &[
        ("sgr mid-run", b"hello\x1b[31mworld\x1b[0m!", 3, 11),
        ("esc save/restore mid-run", b"abcde\x1b7XY\x1b8Z", 3, 8),
        ("cup mid-run", b"left\x1b[2;3Hmid\x1b[1;1HTOP", 3, 10),
        (
            "can and esc interrupting csi",
            b"pre\x1b[1;2\x18mid\x1b[1;2\x1b[32mgreen",
            3,
            11,
        ),
    ];

    for &(name, stream, want_calls, want_bytes) in cases {
        let mut whole = term(20, 4);
        whole.advance(stream);
        assert_eq!(whole.core.ascii_span_calls, want_calls, "{name}: calls");
        assert_eq!(whole.core.ascii_span_bytes, want_bytes, "{name}: bytes");

        let mut vte_only = term(20, 4);
        vte_only.advance_vte_only(stream);
        assert_terms_equal_cell_by_cell(&whole, &vte_only, false, name);

        for k in 0..=stream.len() {
            let mut t = term(20, 4);
            t.advance(&stream[..k]);
            t.advance(&stream[k..]);
            assert_terms_equal_cell_by_cell(&whole, &t, false, &format!("{name} split {k}"));
            assert_eq!(
                t.core.ascii_span_bytes, want_bytes,
                "{name} split {k}: span bytes"
            );
        }
    }

    // Verify SGR colour boundaries and cursor positioning from the mid-run cases.
    let mut sgr = term(20, 2);
    sgr.advance(b"hello\x1b[31mworld\x1b[0m!");
    assert_eq!(line(&sgr, 0), "helloworld!");
    assert_eq!(sgr.row_cells(0)[4].fg, Color::DEFAULT);
    assert_eq!(sgr.row_cells(0)[5].fg, Color::indexed(1));
    assert_eq!(sgr.row_cells(0)[9].fg, Color::indexed(1));
    assert_eq!(sgr.row_cells(0)[10].fg, Color::DEFAULT);

    let mut esc = term(20, 2);
    esc.advance(b"abcde\x1b7XY\x1b8Z");
    assert_eq!(line(&esc, 0), "abcdeZY");

    // OSC and DCS arriving mid-ASCII-run (with every split point).
    let osc_dcs = b"pre\x1b]2;mid-title\x07mid\x1bP$qm\x1b\\post";
    let mut whole = term(20, 2);
    whole.advance(osc_dcs);
    assert_eq!(whole.core.ascii_span_calls, 3);
    assert_eq!(whole.core.ascii_span_bytes, 10);
    assert_eq!(line(&whole, 0), "premidpost");
    assert_eq!(whole.title(), "mid-title");
    assert_eq!(whole.take_replies(), b"\x1bP1$r0m\x1b\\");
    for k in 0..=osc_dcs.len() {
        let mut t = term(20, 2);
        t.advance(&osc_dcs[..k]);
        t.advance(&osc_dcs[k..]);
        assert_terms_equal_cell_by_cell(&whole, &t, false, &format!("osc/dcs split {k}"));
        assert_eq!(t.title(), "mid-title", "osc/dcs split {k}");
        assert_eq!(t.take_replies(), b"\x1bP1$r0m\x1b\\", "osc/dcs split {k}");
        assert_eq!(t.core.ascii_span_bytes, 10, "osc/dcs split {k}");
    }
}

/// DEL (0x7F) in Ground is discarded, as VT terminals do: it joins no cell and takes no column.
#[test]
fn del_is_ignored_in_ground() {
    for kind in [TabKind::Program, TabKind::ConptyInbox] {
        let mut t = Term::new(Config {
            cols: 10,
            rows: 2,
            kind,
            ..Default::default()
        });
        feed(&mut t, "ab\x7fc");
        assert_eq!(line(&t, 0).trim_end(), "abc");
        assert_eq!(at(&t), (0, 3));
    }
}

#[test]
fn vt52_keypad_encoding() {
    use crate::input::{InputModes, Key, KeyInput, Keypad, Named, encode_key};
    let m = InputModes {
        vt52: true,
        app_keypad: true,
        ..Default::default()
    };
    let kp = |p, numlock| KeyInput {
        numlock,
        ..KeyInput::plain(Key::Keypad(p))
    };
    assert_eq!(
        encode_key(&kp(Keypad::Digit(5), true), &m).unwrap(),
        b"\x1b?u"
    );
    assert_eq!(encode_key(&kp(Keypad::Plus, false), &m).unwrap(), b"\x1b?k");
    // NumLock off: digits stay navigation keys, VT52 cursor keys
    assert_eq!(
        encode_key(&kp(Keypad::Digit(8), false), &m).unwrap(),
        b"\x1bA"
    );
    let f4 = KeyInput::plain(Key::Named(Named::F(4)));
    assert_eq!(encode_key(&f4, &m).unwrap(), b"\x1bS");
    let plain = InputModes {
        vt52: true,
        ..Default::default()
    };
    assert_eq!(encode_key(&kp(Keypad::Divide, true), &plain).unwrap(), b"/");
}

/// A wide prefix that wrapped at the right margin (scrolling at the bottom one) and is then narrowed by a
/// presentation selector is undone inside narrowed left and right margins: only the rectangle scrolls back, the cells
/// outside stay, no history is rolled back, and a selector widening it again wraps it to the left margin as an
/// ordinary wide cell does.
#[test]
fn rewinding_a_wrapped_cluster_inside_left_right_margins() {
    for decom in ["", "\x1b[?6h"] {
        for (row, d_row) in [(4, 3), (2, 1)] {
            let col = if decom.is_empty() { 5 } else { 3 };
            let mut t = Term::new(Config {
                cols: 8,
                rows: 4,
                scrollback_rows: 4,
                grapheme_always_on: true,
                ..Default::default()
            });
            feed(
                &mut t,
                "old\r\nAAAAAAAA\r\nBBBBBBBB\r\nCCCCCCCC\r\nDDDDDDDD",
            );
            let sb = t.scrollback_lines();
            let evicted = t.counts().scrollback_evicted;
            feed(
                &mut t,
                &format!("\x1b[?69h\x1b[3;5s{decom}\x1b[{row};{col}H\u{231a}"),
            );
            let wrapped = t.screen_lines();
            feed(&mut t, "\u{fe0e}");
            let mut expected = ["AAAAAAAA", "BBBBBBBB", "CCCCCCCC", "DDDDDDDD"].map(String::from);
            expected[d_row] = format!(
                "{}\u{231a}\u{fe0e}{}",
                &expected[d_row][..4],
                &expected[d_row][5..]
            );
            assert_eq!(t.screen_lines(), expected, "{decom:?} {row}");
            assert_eq!(at(&t), (d_row, 4));
            assert_eq!(t.scrollback_lines(), sb);
            assert_eq!(t.counts().scrollback_evicted, evicted);
            invariants(&t);
            // a narrow prefix widened at the right margin wraps to the left margin as an ordinary wide cell
            feed(&mut t, &format!("\x1b[{row};{col}H\u{2764}\u{fe0f}"));
            let as_wide: Vec<String> = wrapped
                .iter()
                .map(|l| l.replace('\u{231a}', "\u{2764}\u{fe0f}"))
                .collect();
            assert_eq!(t.screen_lines(), as_wide, "{decom:?} {row}");
            assert_eq!(t.scrollback_lines(), sb);
            invariants(&t);
        }
    }
}

/// A terminal left half done by a panic is replaced by a sound one that keeps what can still be read.
#[test]
fn a_broken_terminal_is_rebuilt_with_its_readable_text_and_its_keyboard() {
    use crate::layout::Layout;
    let broken = || {
        let mut t = term(20, 4);
        t.keyboard_restore(Layout::French);
        t.set_cell_pixels(9, 18);
        feed(
            &mut t,
            "\x1b]2;job\x07one\r\ntwo\r\nthree\r\n\x1b[31mfour\r\n\x1b[?2004h修\x1b[",
        );
        t
    };
    let sound = |mut t: Term| {
        assert_eq!((t.cols(), t.rows()), (20, 4));
        assert_eq!(t.keyboard_saved_layout(), Layout::French);
        assert_eq!(t.title(), "job");
        assert!(!t.modes().bracketed_paste);
        // everything works again, from a clean parser
        t.resize(30, 6);
        feed(&mut t, "\r\nnext");
        assert!(t.screen_lines().join("\n").contains("next"));
        t.scrollback_lines().join("\n") + "\n" + &t.screen_lines().join("\n")
    };
    let before = broken().generation();
    let whole = broken().rebuilt();
    assert!(whole.generation() > before);
    let text = sound(whole);
    for line in ["one", "two", "three", "four", "修"] {
        assert!(text.contains(line), "{line}: {text:?}");
    }
    // a screen row cut short: what comes before it is kept
    let mut t = broken();
    t.core.primary.row_mut(1).cells.clear();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.row_cells(1).len())).is_err()
    );
    let text = sound(t.rebuilt());
    assert!(text.contains("one") && !text.contains("修"), "{text:?}");
    let mut t = broken();
    t.core.cur.row = 99;
    assert!(sound(t.rebuilt()).contains("four"));
    // the text fails the new one as well: it starts empty
    let t = Term::filled(Config::default(), |t| {
        feed(t, "half");
        panic!("the text fails again (this panic is the test's)");
    });
    assert!(t.screen_lines().iter().all(|l| l.trim().is_empty()));
}

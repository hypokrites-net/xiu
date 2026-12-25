//! DEC mode 2027 through the same byte-stream entry point as a pty.

use xiu_term::cell::flags;
use xiu_term::select::{Point, SelKind};
use xiu_term::{Config, Term};

const ON: &[u8] = b"\x1b[?2027h";
const OFF: &[u8] = b"\x1b[?2027l";
const TECHNOLOGIST: &str = "👩‍💻";

fn term(cols: usize, rows: usize) -> Term {
    let mut t = Term::new(Config {
        cols,
        rows,
        ..Default::default()
    });
    t.advance(ON);
    t
}

fn cell_text(t: &Term, row: usize, col: usize) -> String {
    let mut text = String::new();
    t.cell_text(&t.row_cells(row)[col], &mut text);
    text
}

fn assert_cluster(t: &Term, row: usize, col: usize, text: &str, width: usize) {
    let cells = t.row_cells(row);
    assert_eq!(cell_text(t, row, col), text);
    assert!(cells[col].is_cluster());
    assert_eq!(cells[col].is_wide(), width == 2);
    if width == 2 {
        assert!(cells[col + 1].is_spacer());
    }
}

// At every cut (including inside a UTF-8 scalar), the base may already be visible to
// the renderer between reads. Both cursor placement and REP use the completed cluster.
fn check_at_every_cut(s: &str, width: usize) {
    for cut in 0..=s.len() {
        let mut t = term(16, 2);
        let (a, b) = s.as_bytes().split_at(cut);
        t.advance(a);
        t.advance(b);
        assert_cluster(&t, 0, 0, s, width);
        assert_eq!(t.cursor().col, width, "{s:?} at byte {cut}");
        t.advance(b"\x1b[2b!");
        assert_cluster(&t, 0, width, s, width);
        assert_cluster(&t, 0, 2 * width, s, width);
        assert_eq!(cell_text(&t, 0, 3 * width), "!");
    }
}

#[test]
fn zwj_technologist() {
    check_at_every_cut(TECHNOLOGIST, 2);
}

#[test]
fn rainbow_flag() {
    check_at_every_cut("🏳️‍🌈", 2);
}

#[test]
fn skin_tone() {
    check_at_every_cut("👍🏽", 2);
}

#[test]
fn emoji_presentation() {
    check_at_every_cut("❤️", 2);
}

#[test]
fn text_presentation() {
    check_at_every_cut("☺︎", 1);
    check_at_every_cut("⌚︎", 1); // a wide prefix shrinks
}

#[test]
fn ascii_base_and_accent() {
    check_at_every_cut("e\u{301}", 1);
    let mut t = term(16, 2);
    t.advance(b"0123456789e");
    t.advance("\u{301}!".as_bytes());
    assert_cluster(&t, 0, 10, "e\u{301}", 1);
    assert_eq!(cell_text(&t, 0, 11), "!");
}

#[test]
fn decomposed_hangul() {
    check_at_every_cut("각", 2);
}

#[test]
fn regional_indicators_pair_from_the_left() {
    let mut t = term(16, 2);
    t.advance("🇺🇸🇨🇦".as_bytes());
    assert_cluster(&t, 0, 0, "🇺🇸", 2);
    assert_cluster(&t, 0, 2, "🇨🇦", 2);
    assert_eq!(t.cursor().col, 4);
}

#[test]
fn reflow_keeps_clusters_and_the_cursor() {
    let mut t = term(10, 3);
    t.advance("👩‍💻🏳️‍🌈👍🏽".as_bytes());
    t.resize(5, 3);
    assert_cluster(&t, 0, 0, TECHNOLOGIST, 2);
    assert_cluster(&t, 0, 2, "🏳️‍🌈", 2);
    assert_ne!(t.row_cells(0)[4].flags & flags::LEADING, 0);
    assert_cluster(&t, 1, 0, "👍🏽", 2);
    assert_eq!((t.cursor().row, t.cursor().col), (1, 2));
    t.resize(10, 3);
    assert_cluster(&t, 0, 4, "👍🏽", 2);
    assert_eq!((t.cursor().row, t.cursor().col), (0, 6));
}

#[test]
fn selection_search_and_dump_use_cluster_columns() {
    let mut t = term(10, 1);
    t.advance("a\x1b[1m👩‍💻❤️\x1b[0mz".as_bytes());
    t.select_start(Point { line: 0, col: 1 }, SelKind::Chars);
    t.select_extend(Point { line: 0, col: 3 });
    assert_eq!(t.selection_text().as_deref(), Some("👩‍💻❤️"));
    let found = t.find_all("💻❤");
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].start.col, found[0].end.col), (1, 3));
    assert_eq!(
        t.dump(),
        "10x1 cursor 0,6 primary scrollback 0\nmodes 2027\nr00 |a👩‍💻❤️z|\na00 1-4 bold\n"
    );
}

#[test]
fn scrollback_preserves_mixed_mode_cell_boundaries() {
    let mut t = term(12, 1);
    t.advance(TECHNOLOGIST.as_bytes());
    t.advance(OFF);
    t.advance(TECHNOLOGIST.as_bytes());
    t.advance(b"!\r\n");
    assert_eq!(t.scrollback_lines(), ["👩‍💻👩‍💻!"]);
    t.select_start(Point { line: 0, col: 0 }, SelKind::Chars);
    assert_eq!(t.selection_text().as_deref(), Some(TECHNOLOGIST));
    let matches = t.find_all("💻");
    assert_eq!(
        matches.iter().map(|m| m.start.col).collect::<Vec<_>>(),
        [0, 4]
    );
    t.resize(12, 2);
    assert_cluster(&t, 0, 0, TECHNOLOGIST, 2);
    assert_cluster(&t, 0, 2, "👩‍", 2);
    assert_eq!(cell_text(&t, 0, 4), "💻");
    assert_eq!(cell_text(&t, 0, 6), "!");
}

#[test]
fn legacy_scrollback_keeps_one_style_run_and_its_byte_budget() {
    use xiu_term::scrollback::{Runs, SbRow};
    let text = "abc\u{301}👩‍💻xyz";
    let mut t = Term::new(Config {
        cols: 16,
        rows: 1,
        ..Default::default()
    });
    t.advance(text.as_bytes());
    t.advance(b"\r\n");
    let row = t.scrollback().get(0).unwrap();
    assert_eq!(row.text, text);
    assert!(matches!(row.runs, Runs::One(_)));
    assert_eq!(row.bytes(), std::mem::size_of::<SbRow>() + text.len());
    t.resize(16, 2);
    assert_cluster(&t, 0, 2, "c\u{301}", 1);
    assert_cluster(&t, 0, 3, "👩‍", 2);
    assert_eq!(cell_text(&t, 0, 5), "💻");
}

#[test]
fn a_wide_cluster_damages_the_row_it_wraps_from() {
    let mut t = term(4, 2);
    t.advance(b"abc");
    let previous = t.row(0).damage;
    t.advance(TECHNOLOGIST.as_bytes());
    assert_ne!(t.row(0).damage, previous);
    assert_eq!(t.row(0).damage, t.row(1).damage);
    assert_ne!(t.row_cells(0)[3].flags & flags::LEADING, 0);
    assert_cluster(&t, 1, 0, TECHNOLOGIST, 2);
}

#[test]
fn vs16_promotion_at_margin_wraps_and_damages_both_rows() {
    let mut t = term(4, 2);
    t.advance("abc❤".as_bytes());
    let old_damage = t.row(0).damage;
    t.advance("\u{fe0f}".as_bytes());
    assert!(t.row(0).wrapped());
    assert_ne!(t.row_cells(0)[3].flags & flags::LEADING, 0);
    assert_ne!(t.row(0).damage, old_damage);
    assert_eq!(t.row(0).damage, t.row(1).damage);
    assert_cluster(&t, 1, 0, "❤️", 2);
    assert_eq!((t.cursor().row, t.cursor().col), (1, 2));
}

#[test]
fn cursor_backspace_erase_and_column_edits_preserve_pairs() {
    let mut t = term(12, 1);
    t.advance("a👩‍💻z\x1b[3D\x1b[@".as_bytes());
    assert_cluster(&t, 0, 2, TECHNOLOGIST, 2);
    t.advance(b"\x1b[P");
    assert_cluster(&t, 0, 1, TECHNOLOGIST, 2);
    assert_eq!(cell_text(&t, 0, 3), "z");
    t.advance(b"\x1b[2C\x08\x1b[X"); // ECH on the spacer erases its head too
    assert_eq!(t.screen_lines(), ["a  z"]);
    assert!(!t.row_cells(0).iter().any(|c| c.is_wide() || c.is_spacer()));
}

#[test]
fn stored_cluster_obeys_the_codepoint_cap() {
    use xiu_term::tables::CLUSTER_MAX;
    let mut t = term(12, 2);
    let marks = "\u{301}".repeat(CLUSTER_MAX);
    t.advance(format!("{TECHNOLOGIST}{marks}!").as_bytes());
    let kept = format!("{TECHNOLOGIST}{}", "\u{301}".repeat(CLUSTER_MAX - 3));
    assert_cluster(&t, 0, 0, &kept, 2);
    assert_eq!(cell_text(&t, 0, 2), "!");
    assert_eq!(t.counts().marks_dropped, 3);
}

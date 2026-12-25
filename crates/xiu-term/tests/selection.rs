//! A selection is measured on the same cells for highlighting, copy and hit testing.

use xiu_term::scrollback::{Budget, SbRow};
use xiu_term::select::{MarkMove, Point, SelKind};
use xiu_term::{Config, Term};

fn term(cols: usize, rows: usize, text: &str) -> Term {
    let mut t = Term::new(Config {
        cols,
        rows,
        ..Config::default()
    });
    t.advance(b"\x1b[?2027h");
    t.advance(text.as_bytes());
    t
}

fn p(line: u64, col: usize) -> Point {
    Point { line, col }
}

#[test]
fn both_halves_follow_the_saved_grapheme_and_link_into_history() {
    let mut t = term(
        12,
        1,
        "a\x1b]8;;https://example.org/a\x07👩‍💻\x1b]8;;\x07\x1b[?2027l👩‍💻!",
    );
    for step in 0..2 {
        assert_eq!(t.scrollback().len(), step);
        // The second instance was printed in scalar mode, using four columns.
        for (col, lead) in [(1, 1), (2, 1), (3, 3), (4, 3), (5, 5), (6, 5), (7, 7)] {
            assert_eq!(t.selection_point(0, col), Some(p(0, lead)));
        }
        for col in 1..=2 {
            assert_eq!(t.link_at_point(p(0, col)), Some("https://example.org/a"));
        }
        assert_eq!(t.link_at_point(p(0, 3)), None);
        assert_eq!(t.link_at_point(p(0, 11)), None);
        t.select_start(t.selection_point(0, 2).unwrap(), SelKind::Chars);
        assert_eq!(t.selected_columns(0), Some(1..3));
        assert_eq!(t.selection_text().as_deref(), Some("👩‍💻"));
        if step == 0 {
            t.advance(b"\r\n\x1b]8;;https://example.org/b\x07abc\x1b]8;;\x07");
            assert_eq!(t.link_at_point(p(1, 2)), Some("https://example.org/b"));
        }
    }
    assert_eq!(t.selection_point(0, 12), None);
    assert_eq!(t.selection_point(2, 0), None);
    assert_eq!(t.selection_point(u64::MAX, 0), None);
}

#[test]
fn a_reverse_block_includes_whole_clusters_at_both_edges_of_each_row() {
    let mut t = term(8, 2, "abcdef\r\nA👩‍💻x❤️B\r\n1界z👍🏽2\r\nuvwxyz");
    assert_eq!(t.scrollback().len(), 2);
    for (a, b) in [(p(3, 2), p(0, 4)), (p(0, 4), p(3, 2))] {
        t.select_start(a, SelKind::Block);
        t.select_extend(b);
        let sel = t.selection().unwrap();
        assert_eq!(sel.columns(1), Some(2..5));
        assert_eq!(sel.columns(4), None);
        assert_eq!(t.selected_columns(0), Some(2..5));
        assert_eq!(t.selected_columns(1), Some(1..6));
        assert_eq!(t.selected_columns(2), Some(1..6));
        assert_eq!(t.selected_columns(3), Some(2..5));
        assert_eq!(
            t.selection_text().as_deref(),
            Some("cde\n👩‍💻x❤️\n界z👍🏽\nwxy")
        );
    }
    t.clear_selection();
    assert_eq!(t.selected_columns(2), None);
}

#[test]
fn dragging_back_through_a_wrapped_word_or_line_keeps_the_original_unit() {
    let mut t = term(6, 2, "first\r\nab c👩‍💻d\u{3000}z\r\nlast");
    assert_eq!(t.scrollback().len(), 2);
    t.select_start(p(2, 0), SelKind::Words);
    assert_eq!(t.selection_text().as_deref(), Some("c👩‍💻d"));
    t.select_extend(p(1, 0));
    assert_eq!(t.selection_text().as_deref(), Some("ab c👩‍💻d"));
    t.select_extend(p(3, 2));
    assert_eq!(t.selection_text().as_deref(), Some("c👩‍💻d\u{3000}z\nlast"));
    t.select_start(p(2, 2), SelKind::Lines);
    assert_eq!(t.selection_text().as_deref(), Some("ab c👩‍💻d\u{3000}z"));
    t.select_extend(p(0, 4));
    assert_eq!(
        t.selection_text().as_deref(),
        Some("first\nab c👩‍💻d\u{3000}z")
    );
    t.select_extend(p(3, 1));
    assert_eq!(t.selected_columns(0), None);
    assert_eq!(t.selected_columns(1), Some(0..usize::MAX));
    assert_eq!(t.selected_columns(3), Some(0..usize::MAX));
    assert_eq!(
        t.selection_text().as_deref(),
        Some("ab c👩‍💻d\u{3000}z\nlast")
    );
}

#[test]
fn padding_stays_blank_after_compaction_and_history_never_shadows_alt() {
    let mut t = term(8, 1, "a界\r\n");
    assert_eq!(t.selection_point(0, 7), Some(p(0, 7)));
    t.select_start(p(0, 6), SelKind::Words);
    assert_eq!(t.selected_columns(0), Some(3..8));
    assert_eq!(t.selection_text().as_deref(), Some(""));
    t.select_start(p(0, 2), SelKind::Words);
    assert_eq!(t.selection_text().as_deref(), Some("a界"));
    t.advance(b"\x1b[?1049halt");
    assert_eq!(t.selected_columns(0), None);
    assert_eq!(t.selection_point(0, 2), Some(p(0, 2)));
    t.select_start(p(0, 2), SelKind::Chars);
    assert_eq!(t.selection_text().as_deref(), Some("t"));
}

#[test]
fn reflowed_history_pieces_keep_their_absolute_rows_and_ignore_wrap_gaps() {
    let mut t = term(8, 1, "abc👩‍💻def");
    t.resize(4, 1);
    assert_eq!(t.scrollback().len(), 2);
    assert_eq!(t.selection_point(1, 1), Some(p(1, 0)));
    t.select_start(p(2, 0), SelKind::Chars);
    t.select_extend(p(0, 2));
    assert_eq!(t.selected_columns(0), Some(2..usize::MAX));
    assert_eq!(t.selected_columns(1), Some(0..usize::MAX));
    assert_eq!(t.selected_columns(2), Some(0..1));
    assert_eq!(t.selection_text().as_deref(), Some("c👩‍💻def"));
    t.select_start(p(1, 0), SelKind::Words);
    assert_eq!(t.selection_text().as_deref(), Some("abc👩‍💻def"));
}

#[test]
fn eviction_retires_selection_on_local_and_shared_history_limits() {
    for shared in [false, true] {
        let cfg = Config {
            cols: 8,
            rows: 1,
            scrollback_rows: 2,
            budget: shared.then(|| Budget::new(2 * std::mem::size_of::<SbRow>() + 8)),
            ..Config::default()
        };
        let mut t = Term::new(cfg.clone());
        t.advance(b"one\r\ntwo\r\n");
        t.select_start(p(1, 2), SelKind::Chars);
        t.select_extend(p(0, 0));
        assert_eq!(t.selection_text().as_deref(), Some("one\ntwo"));
        if shared {
            let mut other = Term::new(cfg);
            other.advance(b"other\r\n");
            t.apply_budget();
        } else {
            t.advance(b"more\r\n");
        }
        assert_eq!(t.first_line(), 1);
        assert_eq!(t.selection_point(0, 0), None);
        assert!(t.selection().is_none());
        assert_eq!(t.selected_columns(1), None);
        assert_eq!(t.selection_text(), None);
    }
}

#[test]
fn clear_is_local_and_respects_active_screen_modes_and_split_input() {
    let mut t = Term::new(Config {
        cols: 8,
        rows: 2,
        ..Default::default()
    });
    t.advance(b"past\r\nhere\r\nnow\x1b[?2004h\x1b[?1049hother");
    let generation = t.generation();
    t.clear_display();
    assert_ne!(t.generation(), generation);
    assert!(t.alt_screen());
    assert_eq!(t.screen_lines(), ["", ""]);
    t.advance(b"\x1b[?1049l");
    assert_eq!(t.scrollback_lines(), ["past"]);
    assert_eq!(t.screen_lines(), ["here", "now"]);
    t.advance(b"\x1b]2;split");
    t.clear_display();
    t.advance(b" title\x07new");
    assert_eq!(t.title(), "split title");
    assert!(t.scrollback().is_empty());
    assert!(t.input_modes().bracketed_paste);
    assert_eq!(t.screen_lines(), ["new", ""]);
    assert!(t.take_replies().is_empty());
}

/// Select everything from (a) to (b) in character mode and copy it.
fn copy(t: &mut Term, a: Point, b: Point, kind: SelKind) -> String {
    t.select_start(a, kind);
    t.select_extend(b);
    t.selection_text().unwrap()
}

/// The same bytes (exactly `rows` screen rows) on the primary screen (rows pushed into history) and on the alternate screen.
fn both_screens(cols: usize, rows: usize, text: &str, check: impl Fn(&mut Term, u64)) {
    let mut primary = term(cols, rows, &format!("{}{text}", "h\r\n".repeat(rows)));
    let base = primary.scrollback().len() as u64;
    assert!(base > 0);
    check(&mut primary, base);
    // push the text itself into history too: copy must read the same from compact rows
    primary.advance("\r\n".repeat(rows).as_bytes());
    check(&mut primary, base);
    let mut alt = term(cols, rows, &format!("\x1b[?1049h\x1b[H{text}"));
    check(&mut alt, 0);
}

#[test]
fn soft_wraps_join_and_hard_breaks_split_on_both_screens() {
    both_screens(4, 3, "abcdefg\r\nxy", |t, l| {
        let s = copy(t, p(l, 0), p(l + 2, 3), SelKind::Chars);
        assert_eq!(s, "abcdefg\nxy");
        let s = copy(t, p(l + 1, 1), p(l + 1, 0), SelKind::Lines);
        assert_eq!(s, "abcdefg");
    });
}

#[test]
fn trailing_blanks_trim_but_interior_and_tab_spaces_stay() {
    both_screens(12, 3, "a  b   \r\n\tc\r\nx\ty  ", |t, l| {
        let s = copy(t, p(l, 0), p(l + 2, 11), SelKind::Chars);
        assert_eq!(s, "a  b\n        c\nx       y");
    });
}

#[test]
fn a_wide_cluster_that_did_not_fit_leaves_no_blank_at_the_wrap() {
    both_screens(5, 3, "abcd界e\r\nz", |t, l| {
        let s = copy(t, p(l, 0), p(l + 2, 4), SelKind::Chars);
        assert_eq!(s, "abcd界e\nz");
        let s = copy(t, p(l + 1, 1), p(l, 2), SelKind::Chars);
        assert_eq!(s, "cd界");
    });
}

#[test]
fn spaces_typed_before_a_soft_wrap_are_text() {
    both_screens(4, 3, "ab  cd\r\nz", |t, l| {
        assert_eq!(copy(t, p(l, 0), p(l + 1, 3), SelKind::Chars), "ab  cd");
    });
}

#[test]
fn block_rows_trim_alike_and_split_on_every_row() {
    both_screens(6, 4, "ab    \r\nabcdefgh\r\na 界 b", |t, l| {
        let s = copy(t, p(l, 1), p(l + 3, 3), SelKind::Block);
        assert_eq!(s, "b\nbcd\nh\n 界");
    });
}

#[test]
fn a_block_trims_a_soft_wrapped_row_like_any_other() {
    both_screens(6, 3, "abc   xyz\r\nq", |t, l| {
        let s = copy(t, p(l, 1), p(l + 2, 5), SelKind::Block);
        assert_eq!(s, "bc\nyz\n");
        // a character selection keeps the typed spaces: the row continues
        assert_eq!(copy(t, p(l, 1), p(l + 1, 1), SelKind::Chars), "bc   xy");
    });
}

#[test]
fn the_mark_steps_wide_clusters_once_and_crosses_soft_wraps() {
    let t = term(4, 3, "ab語cd\r\nx y");
    let l = t.first_line();
    let walk = |from: Point, m: MarkMove, n: usize| (0..n).fold(from, |p, _| t.mark_move(p, m));
    assert_eq!(walk(p(l, 0), MarkMove::Right, 2), p(l, 2));
    assert_eq!(walk(p(l, 0), MarkMove::Right, 3), p(l + 1, 0));
    assert_eq!(t.mark_move(p(l + 1, 0), MarkMove::Left), p(l, 2));
    assert_eq!(t.mark_move(p(l + 1, 3), MarkMove::Up), p(l, 2));
    assert_eq!(t.mark_move(p(l, 3), MarkMove::Home), p(l, 0));
    assert_eq!(t.mark_move(p(l, 0), MarkMove::End), p(l, 2));
    // One word across the wrap, then the next word after the gap.
    assert_eq!(t.mark_move(p(l, 0), MarkMove::WordRight), p(l + 1, 1));
    assert_eq!(t.mark_move(p(l + 1, 1), MarkMove::WordLeft), p(l, 0));
    assert_eq!(t.mark_move(p(l + 2, 0), MarkMove::WordRight), p(l + 2, 1));
    // The edges hold.
    assert_eq!(t.mark_move(p(l, 0), MarkMove::Left), p(l, 0));
    assert_eq!(t.mark_move(p(l, 0), MarkMove::Up), p(l, 0));
    assert_eq!(t.mark_move(p(l + 2, 3), MarkMove::Down), p(l + 2, 3));
}

#[test]
fn the_mark_pages_through_history_and_starts_at_the_cursor() {
    let mut t = term(6, 3, "");
    for i in 0..10 {
        t.advance(format!("r{i}\r\n").as_bytes());
    }
    t.advance(b"ab");
    let start = t.mark_start();
    assert_eq!(start, p(t.last_line(), 2));
    let up = t.mark_move(start, MarkMove::PageUp);
    assert_eq!(up, p(start.line - 2, 2));
    assert_eq!(
        t.mark_move(p(t.first_line() + 1, 0), MarkMove::PageUp).line,
        t.first_line()
    );
    assert_eq!(t.mark_move(up, MarkMove::PageDown), start);
    assert_eq!(t.mark_move(start, MarkMove::PageDown), start);
    // A block between two marks copies its columns from each row.
    let a = p(t.first_line(), 0);
    let b = t.mark_move(t.mark_move(a, MarkMove::Down), MarkMove::Right);
    t.select_start(a, SelKind::Block);
    t.select_extend(b);
    assert_eq!(t.selection_text().as_deref(), Some("r0\nr1"));
}

fn replay(mut check: impl FnMut(bool)) {
    for bytewise in [false, true] {
        check(bytewise);
    }
}

fn feed(t: &mut Term, text: &str, bytewise: bool) {
    if bytewise {
        for byte in text.as_bytes() {
            t.advance(std::slice::from_ref(byte));
        }
    } else {
        t.advance(text.as_bytes());
    }
}

#[test]
fn configured_word_characters_join_unicode_words_across_a_wrap() {
    replay(|bytewise| {
        let mut t = Term::new(Config {
            cols: 6,
            rows: 3,
            select_by_word_characters: Some(":@".into()),
            ..Config::default()
        });
        feed(&mut t, " x.é:界@z!", bytewise);
        t.select_start(p(1, 1), SelKind::Words);
        assert_eq!(t.selection_text().as_deref(), Some("é:界@z"));
        t.select_start(p(0, 2), SelKind::Words);
        assert_eq!(t.selection_text().as_deref(), Some("."));
    });
}

#[test]
fn line_selection_joins_a_double_size_row_without_its_hidden_columns() {
    replay(|bytewise| {
        let mut t = term(8, 2, "");
        feed(&mut t, "\x1b#6abcd界x", bytewise);
        t.select_start(p(1, 2), SelKind::Lines);
        assert_eq!(t.selection_text().as_deref(), Some("abcd界x"));
        feed(&mut t, "\r\n\r\n", bytewise);
        assert_eq!(t.selection_text().as_deref(), Some("abcd界x"));
    });
}

#[test]
fn a_block_keeps_the_pointer_column_when_it_lands_on_a_wide_trailer() {
    replay(|bytewise| {
        let mut t = term(8, 3, "");
        feed(&mut t, "a界b\r\n1234\r\nxy界", bytewise);
        let a = t.view_selection_point(0, 2, SelKind::Block).unwrap();
        let b = t.view_selection_point(2, 2, SelKind::Block).unwrap();
        assert_eq!(copy(&mut t, b, a, SelKind::Block), "界\n3\n界");
        assert_eq!(t.selected_columns(1), Some(2..3));
    });
}

#[test]
fn a_selection_below_a_top_anchored_scroll_region_follows_its_text() {
    replay(|bytewise| {
        let mut t = term(8, 4, "");
        feed(&mut t, "one\r\ntwo\r\nthree\r\nkeep", bytewise);
        t.select_start(p(3, 1), SelKind::Chars);
        t.select_extend(p(3, 2));
        feed(&mut t, "\x1b[1;2r\x1b[2;1H\nnew", bytewise);
        assert_eq!(t.selection_text().as_deref(), Some("ee"));
        assert_eq!(t.selected_columns(4), Some(1..3));
    });
}

#[test]
fn a_selection_follows_wide_text_through_history_and_resize() {
    replay(|bytewise| {
        let mut t = term(8, 2, "");
        feed(&mut t, "abc界defgh\r\nend", bytewise);
        t.select_start(p(1, 1), SelKind::Chars);
        t.select_extend(p(0, 4));
        assert_eq!(t.selection_text().as_deref(), Some("界defgh"));
        for (cols, rows) in [(4, 2), (4, 4), (4, 1), (10, 3)] {
            t.resize(cols, rows);
            assert_eq!(t.selection_text().as_deref(), Some("界defgh"));
        }
    });
}

#[test]
fn a_block_keeps_disjoint_spans_when_reflow_joins_its_rows() {
    replay(|bytewise| {
        let mut t = term(6, 3, "");
        feed(&mut t, "a界bcdef界gh", bytewise);
        assert_eq!(copy(&mut t, p(0, 2), p(1, 2), SelKind::Block), "界\n界");
        t.resize(12, 3);
        assert_eq!(
            t.selected_ranges(t.first_line()).collect::<Vec<_>>(),
            [1..3, 8..10]
        );
        assert_eq!(t.selection_text().as_deref(), Some("界\n界"));
        t.resize(4, 3);
        assert_eq!(t.selection_text().as_deref(), Some("界\n界"));
    });
}

#[test]
fn osc8_parts_share_an_explicit_id_and_target_through_history() {
    replay(|bytewise| {
        let mut t = term(8, 2, "");
        feed(
            &mut t,
            "\x1b]8;id=pair;https://h.test/a\x07界\x1b]8;;\x07\r\n\x1b]8;x=y:id=pair;https://h.test/a\x1b\\b\x1b]8;;\x07\r\n\x1b]8;id=pair;https://h.test/b\x07c",
            bytewise,
        );
        let first = t.hyperlink_at_point(p(0, 1)).unwrap();
        assert_eq!(first.id.as_deref(), Some("pair"));
        assert_eq!(t.hyperlink_at_point(p(1, 0)), Some(first));
        assert_ne!(t.hyperlink_at_point(p(2, 0)), Some(first));
        assert_eq!(t.hyperlink_at_point(p(1, 1)), None);
    });
}

#[test]
fn a_link_tells_the_addresses_it_shows_under_the_point_and_in_its_own_text() {
    let to = "https://real.test/";
    let shown = |text: &str, cols, at: (u64, usize)| {
        let mut found = Vec::new();
        replay(|bytewise| {
            let mut t = term(cols, 6, "");
            feed(&mut t, text, bytewise);
            found = t.addresses_shown_at(p(at.0, at.1));
        });
        found
    };
    let link = |text: &str| format!("\x1b]8;;{to}\x07{text}\x1b]8;;\x07");
    // The address itself, its place in a sentence, and its closing punctuation.
    assert_eq!(
        shown(&link("https://a.test/x"), 60, (0, 3)),
        ["https://a.test/x"]
    );
    let sentence = link("See HTTPS://a.test/x, or www.b.test/y.");
    for col in [0, 20, 37] {
        assert_eq!(
            shown(&sentence, 60, (0, col)),
            ["HTTPS://a.test/x", "http://www.b.test/y"],
            "{col}"
        );
    }
    // A program that cuts the address into several links still shows it.
    let cut = format!(
        "\x1b]8;id=1;{to}\x07h\x1b]8;id=2;{to}\x07ttps://a.test\x1b]8;id=3;{to}\x07.\x1b]8;;\x07"
    );
    assert_eq!(shown(&cut, 60, (0, 2)), ["https://a.test"]);
    // Over the edge of the window, and over lines that the program broke itself.
    assert_eq!(
        shown(&link("https://a.test/a-long-way"), 10, (2, 1)),
        ["https://a.test/a-long-way"]
    );
    let broken = format!("{}\r\n  {}", link("https://a.test/a"), link("long/way"));
    assert_eq!(shown(&broken, 60, (1, 4)), ["https://a.test/a"]);
    let below = format!("{}\r\n{}", link("Your bank:"), link("https://a.test/a"));
    assert_eq!(shown(&below, 60, (0, 1)), ["https://a.test/a"]);
    // Words are no address, neighbours are not the link's, and a printed address leads where it says.
    for text in ["here", "www", "www.", "awww.b.test", "main.rs", "https://"] {
        assert!(shown(&link(text), 60, (0, 0)).is_empty(), "{text}");
    }
    let beside = format!("https://a.test {} https://b.test", link("here"));
    assert!(shown(&beside, 60, (0, 16)).is_empty());
    assert!(shown("https://a.test", 60, (0, 3)).is_empty());
}

#[test]
fn detected_urls_keep_balanced_brackets_and_exclude_surrounding_punctuation() {
    replay(|bytewise| {
        let mut t = term(80, 2, "");
        let uri = "https://[::1]/あ(a[b])?x=1";
        let text = format!("({uri}), https://h.test/a(b]!");
        feed(&mut t, &text, bytewise);
        assert_eq!(t.detected_url_at_point(p(0, 1)).as_deref(), Some(uri));
        let end = 2 + uri.chars().count(); // あ occupies two columns
        for col in [0, end, end + 1] {
            assert_eq!(t.detected_url_at_point(p(0, col)), None);
        }
        assert_eq!(
            t.detected_url_at_point(p(0, end + 3)).as_deref(),
            Some("https://h.test/a")
        );
        feed(&mut t, "\r\n<https://h.test/z\u{2026}>", bytewise);
        assert_eq!(
            t.detected_url_at_point(p(1, 1)).as_deref(),
            Some("https://h.test/z")
        );
        assert_eq!(t.detected_url_at_point(p(1, 17)), None);
    });
}

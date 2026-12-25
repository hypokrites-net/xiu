//! Tests of the screen-wide sequences: ED 2, ED 0, DECALN, SU, SD, IL and DL cost the cells written since a row was
//! last erased, never the screen's width, and the moves of a region cost the region once, whatever the count. Each pins
//! a cost with the grid's own counters (test builds only), so a loss of speed fails here and not only in the bench.
//! None starts anything.

use crate::testing::{Rng, random_bytes, structured};
use crate::{Config, TabKind, Term};

fn term(cols: usize, rows: usize) -> Term {
    Term::new(Config {
        cols,
        rows,
        kind: TabKind::Program,
        ..Default::default()
    })
}

fn feed(t: &mut Term, s: &str) {
    t.advance(s.as_bytes());
}

/// The cells the primary screen's erasing and scanning calls went over since the last call.
fn work(t: &Term) -> u64 {
    t.core.primary.work.replace(0) + t.core.alt.work.replace(0)
}

fn moves(t: &Term) -> u64 {
    t.core.primary.moves.replace(0) + t.core.alt.moves.replace(0)
}

/// ED 2 and ED 0 over a screen already erased cost nothing per row; the first ED 2 after text costs the cells the
/// text wrote, not the screen's width.
#[test]
fn erasing_rows_already_erased_costs_nothing() {
    let mut t = term(240, 67);
    work(&t);
    for _ in 0..100 {
        feed(&mut t, "\x1b[2J\x1b[H\x1b[J\x1b[1J");
    }
    assert_eq!(work(&t), 0, "ED over erased rows went over cells");
    // three short lines, then ED 2: the keep and the erase go over the cells written (and a few at the margins)
    feed(&mut t, "\x1b[Hab\r\ncd\r\nef");
    work(&t);
    feed(&mut t, "\x1b[2J");
    let w = work(&t);
    assert!(
        w <= 3 * 2 * 4,
        "ED 2 after 6 characters went over {w} cells"
    );
    assert!(
        t.scrollback_lines()
            .ends_with(&["ab".into(), "cd".into(), "ef".into()])
    );
}

/// A row whose only mark is the pad a wide character left when it wrapped holds no output, so ED 2
/// keeps no row for it: a row is kept when it holds a character or extras.
#[test]
fn ed2_keeps_no_row_for_a_wide_characters_pad() {
    let mut t = term(12, 6);
    feed(&mut t, "\x1b[3;12H\u{6c49}\x1b[2K\x1b[H\x1b[2J");
    let kept: Vec<String> = t
        .scrollback()
        .iter()
        .map(|r| format!("{:?}|{}", r.text, r.flags))
        .collect();
    assert_eq!(
        kept.len(),
        0,
        "ED 2 kept rows that hold no character: {kept:?}"
    );
    // a character above the pad is still kept, and nothing below it
    let mut t = term(12, 6);
    feed(&mut t, "x\x1b[3;12H\u{6c49}\x1b[2K\x1b[H\x1b[2J");
    assert_eq!(
        t.scrollback().iter().count(),
        1,
        "ED 2 keeps the row with the x, and no row for the pad"
    );
}

/// A row erased with the pen's background and not written since is erased again at no cost, and holds no output:
/// ED 2 lets it go rather than keeping it in the scrollback.
#[test]
fn rows_erased_with_a_background_cost_nothing_the_second_time_and_are_not_kept() {
    let mut t = term(240, 67);
    feed(&mut t, "\x1b[41m\x1b[2J");
    let first = work(&t);
    assert!(
        first >= 240 * 67,
        "the first erase writes the background: {first}"
    );
    for _ in 0..50 {
        feed(&mut t, "\x1b[2J");
    }
    assert_eq!(
        work(&t),
        0,
        "erasing rows already erased with the same background"
    );
    assert_eq!(t.scrollback().len(), 0, "background-only rows were kept");
    // written text is kept, its row's background cells around it are not counted as output
    feed(&mut t, "\x1b[5;10Hkept\x1b[2J");
    assert_eq!(t.scrollback_lines().last().map(|l| l.trim()), Some("kept"));
    // cells a program wrote, then erased with a background, are erased blanks: the row holds no output any more
    feed(&mut t, "\x1b[0m\x1b[2J");
    let kept = t.scrollback().len();
    feed(&mut t, "\x1b[3;1Habc\x1b[44m\x1b[1K\x1b[0m\x1b[2J");
    assert_eq!(
        t.scrollback().len(),
        kept,
        "a row of erased blanks with a background was kept"
    );
    feed(&mut t, "\x1b[41m\x1b[2J");
    // and the screen holds the background everywhere
    assert!((0..67).all(|r| {
        t.row_cells(r)
            .iter()
            .all(|c| c.bg == crate::cell::Color::indexed(1))
    }));
}

/// SU, SD, IL and DL over erased rows: the rows that leave and come in cost nothing, and a region's rows move once
/// per sequence, not once per row of its count.
#[test]
fn scrolling_erased_rows_costs_their_cells_and_a_region_moves_once() {
    let mut t = term(240, 67);
    work(&t);
    feed(&mut t, "\x1b[67S\x1b[67T\x1b[H\x1b[67L\x1b[67M");
    assert_eq!(work(&t), 0);
    // a region of 60 rows: SD of 59 moves its rows once (three reversals: at most twice its rows' count)
    feed(&mut t, "\x1b[3;62r");
    moves(&t);
    feed(&mut t, "\x1b[59T");
    let m = moves(&t);
    assert!(m <= 2 * 60, "SD 59 in a region of 60 moved {m} rows");
    feed(&mut t, "\x1b[59S\x1b[5;1H\x1b[50L\x1b[50M");
    let m = moves(&t);
    assert!(m <= 3 * 2 * 60, "SU, IL and DL moved {m} rows");
    assert_eq!(work(&t), 0);
}

/// The region's moves keep the rows' order and content, the same as one row at a time.
#[test]
fn a_regions_rotation_is_the_same_as_rows_moved_one_at_a_time() {
    for (seq, n) in [("S", 3), ("T", 3), ("L", 2), ("M", 2), ("S", 9), ("T", 1)] {
        let mut t = term(6, 10);
        for r in 0..10 {
            feed(&mut t, &format!("\x1b[{};1Hrow{r}", r + 1));
        }
        feed(&mut t, &format!("\x1b[3;8r\x1b[4;1H\x1b[{n}{seq}"));
        let mut one = term(6, 10);
        for r in 0..10 {
            feed(&mut one, &format!("\x1b[{};1Hrow{r}", r + 1));
        }
        feed(&mut one, "\x1b[3;8r\x1b[4;1H");
        for _ in 0..n {
            feed(&mut one, &format!("\x1b[{seq}"));
        }
        assert_eq!(t.screen_lines(), one.screen_lines(), "{n} {seq}");
        crate::tests::invariants(&t);
    }
}

/// DECALN's fill takes a screen of cells from the work budget REP shares: a flood fills the screen about as often
/// as its bytes pay for, and each fill left out is counted. The region and the cursor still reset every time.
#[test]
fn a_flood_of_decaln_fills_as_often_as_its_bytes_pay_for() {
    let mut t = term(80, 24);
    feed(&mut t, &"\x1b#8".repeat(1000));
    // one screen banked plus 16 cells a byte: 1 + 3,000 * 16 / 1,920 = 26 fills at most
    let clamped = t.counts().work_clamped;
    assert!(
        clamped >= 1000 - 26,
        "only {clamped} of 1,000 fills left out"
    );
    assert!(t.screen_lines().iter().all(|l| l == &"E".repeat(80)));
    // the region and the cursor reset even when the fill is left out
    feed(&mut t, "\x1b[5;10r\x1b[7;7H\x1b#8");
    assert_eq!((t.cursor().row, t.cursor().col), (0, 0));
    feed(&mut t, "\x1b[24;1H\n");
    assert_eq!(
        t.scrollback().len(),
        1,
        "the region is the whole screen again"
    );
    // a read of its own earns the next fill: a single DECALN after plain text always fills
    let mut t = term(80, 24);
    feed(&mut t, "x\x1b[2J\x1b#8");
    assert!(t.screen_lines().iter().all(|l| l == &"E".repeat(80)));
    assert_eq!(t.counts().work_clamped, 0);
}

/// SU and SD of 65,535 rows in a flood move at most what their bytes pay for, past the screen banked; LF and RI
/// are never cut, and a program's ordinary scroll is never clamped.
#[test]
fn a_flood_of_su_and_sd_moves_what_its_bytes_pay_for_and_lf_is_never_cut() {
    let mut t = term(80, 24);
    let flood = "\x1b[65535S".repeat(1000);
    feed(&mut t, &flood);
    let pushed = t.scrollback().len() as u64 + t.counts().scrollback_evicted;
    // the first SU of each is always allowed; the rest at 16 cells a row: one screen plus 16 a byte
    let paid = (80 * 24 + flood.len() * 16) as u64 / 16 + 1000;
    assert!(pushed <= paid, "{pushed} rows pushed, {paid} paid for");
    assert!(t.counts().work_clamped > 0);
    // SD's flood is cut the same way (its rows leave at the bottom and go nowhere, so only the count shows it)
    let mut t = term(80, 24);
    feed(&mut t, &"\x1b[65535T".repeat(1000));
    assert!(t.counts().work_clamped > 0, "SD's flood was never cut");
    let mut t = term(80, 24);
    let lfs = "\n".repeat(10_000);
    feed(&mut t, &lfs);
    assert_eq!(t.counts().work_clamped, 0);
    assert_eq!(
        t.scrollback().len() as u64 + t.counts().scrollback_evicted,
        10_000 - 23
    );
    // a program's scroll of a screen, with its text, is never cut
    let mut t = term(80, 24);
    for _ in 0..100 {
        feed(&mut t, &format!("{}\x1b[24S\x1b[24T", "y".repeat(80 * 24)));
    }
    assert_eq!(t.counts().work_clamped, 0);
}

/// Every row's mark holds after any stream, in any chunking, with resizes between: the cells past a row's mark are
/// exactly its fill (the invariants check it after each read).
#[test]
fn the_written_cells_mark_holds_after_generated_streams() {
    let mut rng = Rng(0x0232_0232);
    for round in 0..30 {
        let mut t = term(2 + rng.below(90) as usize, 1 + rng.below(30) as usize);
        let s = if round % 2 == 0 {
            structured(&mut rng, 32 << 10)
        } else {
            random_bytes(&mut rng, 32 << 10)
        };
        // a stream that leans on the screen-wide sequences and the pen's background
        let extra = [
            "\x1b[2J",
            "\x1b[J",
            "\x1b[1J",
            "\x1b[K",
            "\x1b[1K",
            "\x1b[2K",
            "\x1b[3X",
            "\x1b[4S",
            "\x1b[3T",
            "\x1b[2L",
            "\x1b[2M",
            "\x1b#8",
            "\x1b[44m",
            "\x1b[0m",
            "\x1b[2;5r",
            "\x1b[r",
            "\x1b[4@",
            "\x1b[3P",
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1bc",
            "wide 修 text",
            "\r\n",
        ];
        let mut i = 0;
        while i < s.len() {
            let n = 1 + rng.below(3000) as usize;
            let end = (i + n).min(s.len());
            t.advance(&s[i..end]);
            for _ in 0..rng.below(6) {
                feed(&mut t, rng.pick::<&str>(&extra));
            }
            crate::tests::invariants(&t);
            if rng.below(15) == 0 {
                t.resize(2 + rng.below(90) as usize, 1 + rng.below(30) as usize);
                crate::tests::invariants(&t);
            }
            i = end;
        }
    }
}

// ---- the background changed between erases, RIS, and what the budgets charge ----

/// Erases that change the background cost one write a row a read, not one an erase: a burst of ED 2, ED 0, ED 1 and
/// 1049 with the background alternating, all in one read, writes about a screen in all.
#[test]
fn erases_with_the_background_alternating_cost_one_write_a_row_a_read() {
    let screen = 240 * 67;
    for unit in [
        "\x1b[41m\x1b[2J\x1b[42m\x1b[2J",
        "\x1b[H\x1b[41m\x1b[J\x1b[42m\x1b[J",
        "\x1b[999;999H\x1b[41m\x1b[1J\x1b[42m\x1b[1J",
        "\x1b[48;2;1;2;3m\x1b[2J\x1b[48;2;1;2;4m\x1b[2J",
        "\x1b[41m\x1b[?1049h\x1b[42m\x1b[?1049l",
    ] {
        let mut t = term(240, 67);
        feed(&mut t, &unit.repeat(5));
        work(&t);
        feed(&mut t, &unit.repeat(200));
        let w = work(&t);
        assert!(
            w <= 2 * screen as u64,
            "{unit:?} x 200 in one read went over {w} cells (a screen is {screen})"
        );
        crate::tests::invariants(&t);
    }
    // the screen holds the last background everywhere, as an erase each time would have left it
    let mut t = term(240, 67);
    feed(&mut t, &"\x1b[41m\x1b[2J\x1b[42m\x1b[2J".repeat(50));
    assert!((0..67).all(|r| {
        t.row_cells(r)
            .iter()
            .all(|c| c.bg == crate::cell::Color::indexed(2) && c.ch == ' ' as u32)
    }));
}

/// SU, SD and IL over rows erased with another background cost their rows, not the screen's width each: on the
/// alternate screen (nothing goes into the scrollback) a flood in one read writes about a screen.
#[test]
fn scrolls_with_the_background_alternating_cost_their_rows() {
    for unit in [
        "\x1b[41m\x1b[67S\x1b[42m\x1b[67S",
        "\x1b[41m\x1b[67T\x1b[42m\x1b[67T",
        "\x1b[H\x1b[41m\x1b[67L\x1b[42m\x1b[67L",
        "\x1b[H\x1b[41m\x1b[67M\x1b[42m\x1b[67M",
    ] {
        let mut t = term(240, 67);
        feed(&mut t, "\x1b[?1049h");
        work(&t);
        feed(&mut t, &unit.repeat(100));
        let w = work(&t);
        assert!(w <= 2 * 240 * 67, "{unit:?} x 100 went over {w} cells");
        crate::tests::invariants(&t);
    }
}

/// Rows with a background pushed into the scrollback keep every cell, and the budget charges them so: SU of coloured
/// rows in a flood is cut, while a screen's worth of them in its own read never is.
#[test]
fn a_scroll_into_the_scrollback_is_charged_the_cells_it_keeps() {
    let mut t = term(240, 67);
    let flood = "\x1b[41m\x1b[67S\x1b[42m\x1b[67S".repeat(200);
    feed(&mut t, &flood);
    let pushed = t.scrollback().len() as u64 + t.counts().scrollback_evicted;
    // a screen banked plus 16 cells a byte, 256 cells a coloured row (the first of each SU always goes); the first
    // SU lets the screen's 67 empty rows go at 16 each
    let paid = (240 * 67 + flood.len() * 16) as u64 / (16 + 240) + 400 + 67;
    assert!(
        pushed <= paid,
        "{pushed} coloured rows pushed, {paid} paid for"
    );
    assert!(t.counts().work_clamped > 0);
    let kept = t.scrollback().get(t.scrollback().len() - 1).unwrap();
    assert_eq!(kept.cells(), 240, "a coloured row keeps its cells");
}

/// A row erased with a background is kept whole when it scrolls into the scrollback, though nothing was written in it
/// (its fill is its last cell): the scan of its written cells alone would keep none.
#[test]
fn a_row_with_a_background_scrolls_into_the_scrollback_whole() {
    let mut t = term(40, 5);
    feed(&mut t, "\x1b[44m\x1b[2J\x1b[0m");
    feed(&mut t, "\x1b[5;1H\n");
    let row = t.scrollback().get(t.scrollback().len() - 1).unwrap();
    assert_eq!(row.cells(), 40, "the background's cells were dropped");
    assert!(
        row.runs
            .iter()
            .all(|r| r.bg == crate::cell::Color::indexed(4))
    );
}

/// A budgeted row costs the cells written in the row it lets go, besides its 16; SU, IL and DL over a screen of text in
/// a short read of their own are cut, where 16 a row would let every row go.
#[test]
fn a_scroll_over_written_rows_is_charged_their_cells_su_il_and_dl_alike() {
    for seq in ["\x1b[67S", "\x1b[H\x1b[67L", "\x1b[H\x1b[67M", "\x1b[67T"] {
        let mut t = term(240, 67);
        let text: String = (0..67)
            .map(|r| format!("\x1b[{};1H{}", r + 1, "w".repeat(240)))
            .collect();
        feed(&mut t, &text);
        // a few reads of nothing, so only the screen banked is left: about a screen, 67 rows of 256 are past it
        for _ in 0..3 {
            feed(&mut t, "\x1b[0m");
        }
        let before = t.counts().work_clamped;
        feed(&mut t, seq);
        assert_eq!(
            t.counts().work_clamped,
            before + 1,
            "{seq:?} over 67 written rows was not cut"
        );
    }
}

/// RIS over screens already new resets no row; after a character, the one row it wrote.
#[test]
fn ris_resets_only_the_rows_that_changed() {
    let mut t = term(240, 67);
    let resets = |t: &Term| t.core.primary.resets.replace(0) + t.core.alt.resets.replace(0);
    feed(&mut t, "\x1bc");
    resets(&t);
    feed(&mut t, &"\x1bc".repeat(100));
    assert_eq!(resets(&t), 0, "RIS over new screens reset rows");
    feed(&mut t, "\x1b[5;5Hx\x1bc");
    assert_eq!(resets(&t), 1);
    assert_eq!(t.row_cells(4)[4].ch, ' ' as u32);
    // a background, a flag or a time each make a row changed
    feed(&mut t, "\x1b[44m\x1b[2K\x1bc");
    assert!(resets(&t) >= 1);
    assert!(
        t.row_cells(0)
            .iter()
            .all(|c| *c == crate::cell::Cell::BLANK)
    );
    crate::tests::invariants(&t);
}

/// The deferred erases are invisible: a stream fed in one read leaves both screens and the scrollback exactly as
/// the same stream fed a byte at a time (each byte its own read, so nothing is ever deferred past it).
#[test]
fn a_stream_in_one_read_matches_it_a_byte_at_a_time() {
    let mut rng = Rng(0x0232_0003);
    let parts = [
        "\x1b[41m",
        "\x1b[42m",
        "\x1b[0m",
        "\x1b[48;2;9;8;7m",
        "\x1b[2J",
        "\x1b[J",
        "\x1b[1J",
        "\x1b[K",
        "\x1b[1K",
        "\x1b[2K",
        "\x1b[3X",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1bc",
        "\x1b[H",
        "\x1b[3;7H",
        "\x1b[9;1H",
        "ab",
        "修x",
        "e\u{301}",
        "\r\n",
        "\n",
        "\x1b[2;4r",
        "\x1b[r",
        "\x1b[5@",
        "\x1b[2P",
        "\x1b[4h",
        "\x1b[4l",
        "\x1b[?7l",
        "\x1b[?7h",
        // a region's moves
        "\x1b[S",
        "\x1b[2T",
        "\x1b[L",
        "\x1b[2M",
    ];
    for _ in 0..40 {
        let s: String = (0..300).map(|_| *rng.pick(&parts)).collect();
        let mut one = term(30, 9);
        one.advance(s.as_bytes());
        let mut each = term(30, 9);
        for b in s.as_bytes() {
            each.advance(std::slice::from_ref(b));
        }
        crate::tests::invariants(&one);
        for (a, b) in [
            (&one.core.primary, &each.core.primary),
            (&one.core.alt, &each.core.alt),
        ] {
            for r in 0..9 {
                let (x, y) = (a.row(r), b.row(r));
                assert_eq!(
                    (&x.cells, x.flags),
                    (&y.cells, y.flags),
                    "row {r} after {s:?}"
                );
            }
        }
        assert_eq!(one.scrollback_lines(), each.scrollback_lines(), "{s:?}");
        assert_eq!(
            one.scrollback().iter().collect::<Vec<_>>(),
            each.scrollback().iter().collect::<Vec<_>>()
        );
    }
}

/// Rows erased to two backgrounds in one read, then a region's LF, SU, SD, IL or DL in the same
/// read: each moved row keeps the blank it wants, as when the stream comes a byte at a time.
#[test]
fn a_regions_move_carries_each_stale_rows_wanted_blank() {
    for s in [
        "\x1b[41m\x1b[2J\x1b[42m\x1b[3;1H\x1b[J\x1b[2;4r\x1b[4;1H\n",
        "\x1b[41m\x1b[2J\x1b[42m\x1b[3;1H\x1b[J\x1b[2;4r\x1b[S",
        "\x1b[41m\x1b[2J\x1b[42m\x1b[3;1H\x1b[J\x1b[2;4r\x1b[T",
        "\x1b[41m\x1b[2J\x1b[42m\x1b[3;1H\x1b[J\x1b[2;1H\x1b[L",
        "\x1b[41m\x1b[2J\x1b[42m\x1b[3;1H\x1b[J\x1b[2;1H\x1b[M",
    ] {
        let mut one = term(30, 9);
        one.advance(s.as_bytes());
        let mut each = term(30, 9);
        for b in s.as_bytes() {
            each.advance(std::slice::from_ref(b));
        }
        crate::tests::invariants(&one);
        for r in 0..9 {
            let (x, y) = (one.core.primary.row(r), each.core.primary.row(r));
            assert_eq!(&x.cells, &y.cells, "row {r} after {s:?}");
        }
    }
}

#[test]
fn a_flood_of_rectangle_fills_is_cut_by_the_work_budget() {
    let mut t = Term::new(Config {
        cols: 400,
        rows: 200,
        ..Config::default()
    });
    t.advance(b"\x1b[88;1;1;200;400$x");
    assert_eq!(t.counts().work_clamped, 0);
    assert!(t.screen_lines()[199].starts_with("XXX"));
    t.advance(&b"\x1b[89;1;1;200;400$x".repeat(5000));
    assert!(t.counts().work_clamped > 0);
}

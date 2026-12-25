//! Character width policies (default and DEC mode 2027) for Program and inbox ConPTY tabs.

use xiu_term::cell::flags;
use xiu_term::select::{Point, SelKind};
use xiu_term::{Config, TabKind, Term};

const MODE_2027_ON: &[u8] = b"\x1b[?2027h";

const CJK: &str = "修";
const COMBINING: &str = "e\u{0301}";
const FLAG: &str = "🇺🇸";
const VS16: &str = "\u{2764}\u{fe0f}";
const ZWJ: &str = "👩‍💻";

fn make_term(cols: usize, rows: usize, kind: TabKind, mode_2027: bool) -> Term {
    let mut t = Term::new(Config {
        cols,
        rows,
        kind,
        ..Default::default()
    });
    if mode_2027 {
        t.advance(MODE_2027_ON);
    }
    t
}

fn pt(t: &Term, row: usize, col: usize) -> Point {
    let line = t.line_of(row, 0);
    Point { line, col }
}

fn copy_line(t: &mut Term, row: usize) -> String {
    let p = pt(t, row, 0);
    t.select_start(p, SelKind::Lines);
    t.selection_text().unwrap()
}

fn copy_chars(t: &mut Term, start: (usize, usize), end: (usize, usize)) -> String {
    let a = pt(t, start.0, start.1);
    let b = pt(t, end.0, end.1);
    t.select_start(a, SelKind::Chars);
    t.select_extend(b);
    t.selection_text().unwrap()
}

fn check_policy_samples(kind: TabKind, cases: &[(&str, &str, usize, usize)]) {
    for &(name, sample, default_col, mode_2027_col) in cases {
        for (mode_2027, expected_col) in [(false, default_col), (true, mode_2027_col)] {
            let mut t = make_term(16, 2, kind, mode_2027);
            let label = format!("{name} {kind:?} 2027={mode_2027}");
            assert_eq!(t.modes().grapheme, mode_2027, "{label}");
            t.advance(sample.as_bytes());
            assert_eq!(t.cursor().row, 0, "{label}");
            assert_eq!(t.cursor().col, expected_col, "{label}");
            assert!(!t.cursor().pending, "{label}");
            assert_eq!(copy_line(&mut t, 0), sample, "{label}");
            let copied = copy_chars(&mut t, (0, 0), (0, expected_col - 1));
            assert_eq!(copied, sample, "{label}");
        }
    }
}

#[test]
fn program_widths_default_and_mode_2027() {
    // Expected columns from xiu-term/src/width.rs:
    // - default (2027 off): glibc/unicode-width per scalar, zero-width joins the prior cell
    //   (CJK=2, e+U+0301=1+0, flag RI+RI=1+1, U+2764+U+FE0F=1+0, ZWJ emoji=2+0+2)
    // - DEC 2027 on: cluster_width over extended grapheme clusters
    //   (CJK=2, e+U+0301=1, flag=2, U+2764+U+FE0F=2, ZWJ emoji=2)
    let cases = [
        ("cjk", CJK, 2, 2),
        ("combining", COMBINING, 1, 1),
        ("flag", FLAG, 2, 2),
        ("vs16", VS16, 1, 2),
        ("zwj", ZWJ, 4, 2),
    ];
    check_policy_samples(TabKind::Program, &cases);

    // Flag pairs occupy 2 columns in both modes, but as two narrow scalars by default and
    // one wide grapheme cluster in DEC mode 2027.
    let mut default = make_term(16, 2, TabKind::Program, false);
    default.advance(FLAG.as_bytes());
    let cells = default.row_cells(0);
    assert_eq!(cells[0].char(), Some('🇺'));
    assert!(!cells[0].is_wide());
    assert_eq!(cells[1].char(), Some('🇸'));
    assert!(!cells[1].is_spacer());

    let mut grapheme = make_term(16, 2, TabKind::Program, true);
    grapheme.advance(FLAG.as_bytes());
    let cells = grapheme.row_cells(0);
    assert!(cells[0].is_cluster());
    assert!(cells[0].is_wide());
    assert!(cells[1].is_spacer());
}

#[test]
fn conhost_widths_default_and_mode_2027() {
    // Expected columns from xiu-term/src/width.rs:
    // - default (2027 off): inbox conhost counts per code point, zero-width takes 1 cell,
    //   and each regional indicator is 2 cells
    //   (CJK=2, e+U+0301=1+1, flag RI+RI=2+2, U+2764+U+FE0F=1+1, ZWJ emoji=2+1+2)
    // - DEC 2027 on: cluster_width over extended grapheme clusters
    //   (CJK=2, e+U+0301=1, flag=2, U+2764+U+FE0F=2, ZWJ emoji=2)
    let cases = [
        ("cjk", CJK, 2, 2),
        ("combining", COMBINING, 2, 1),
        ("flag", FLAG, 4, 2),
        ("vs16", VS16, 2, 2),
        ("zwj", ZWJ, 5, 2),
    ];
    check_policy_samples(TabKind::ConptyInbox, &cases);

    // U+2764 + U+FE0F occupies 2 columns in both modes, but as two narrow scalars by default
    // and one wide grapheme cluster in DEC mode 2027.
    let mut default = make_term(16, 2, TabKind::ConptyInbox, false);
    default.advance(VS16.as_bytes());
    let cells = default.row_cells(0);
    assert_eq!(cells[0].char(), Some('\u{2764}'));
    assert!(!cells[0].is_wide());
    assert_eq!(cells[1].char(), Some('\u{fe0f}'));
    assert!(!cells[1].is_spacer());

    let mut grapheme = make_term(16, 2, TabKind::ConptyInbox, true);
    grapheme.advance(VS16.as_bytes());
    let cells = grapheme.row_cells(0);
    assert!(cells[0].is_cluster());
    assert!(cells[0].is_wide());
    assert!(cells[1].is_spacer());
}

struct LastColCase {
    name: &'static str,
    kind: TabKind,
    mode_2027: bool,
    sample: &'static str,
    row: usize,
    col: usize,
    pending: bool,
    wrapped: bool,
    leading: bool,
}

const LAST_COL_CASES: &[LastColCase] = &[
    LastColCase {
        name: "cjk",
        kind: TabKind::Program,
        mode_2027: false,
        sample: CJK,
        row: 1,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "cjk",
        kind: TabKind::Program,
        mode_2027: true,
        sample: CJK,
        row: 1,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "cjk",
        kind: TabKind::ConptyInbox,
        mode_2027: false,
        sample: CJK,
        row: 1,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "cjk",
        kind: TabKind::ConptyInbox,
        mode_2027: true,
        sample: CJK,
        row: 1,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "combining",
        kind: TabKind::Program,
        mode_2027: false,
        sample: COMBINING,
        row: 0,
        col: 3,
        pending: true,
        wrapped: false,
        leading: false,
    },
    LastColCase {
        name: "combining",
        kind: TabKind::Program,
        mode_2027: true,
        sample: COMBINING,
        row: 0,
        col: 3,
        pending: true,
        wrapped: false,
        leading: false,
    },
    LastColCase {
        name: "combining",
        kind: TabKind::ConptyInbox,
        mode_2027: false,
        sample: COMBINING,
        row: 1,
        col: 1,
        pending: false,
        wrapped: true,
        leading: false,
    },
    LastColCase {
        name: "combining",
        kind: TabKind::ConptyInbox,
        mode_2027: true,
        sample: COMBINING,
        row: 0,
        col: 3,
        pending: true,
        wrapped: false,
        leading: false,
    },
    LastColCase {
        name: "flag",
        kind: TabKind::Program,
        mode_2027: false,
        sample: FLAG,
        row: 1,
        col: 1,
        pending: false,
        wrapped: true,
        leading: false,
    },
    LastColCase {
        name: "flag",
        kind: TabKind::Program,
        mode_2027: true,
        sample: FLAG,
        row: 1,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "flag",
        kind: TabKind::ConptyInbox,
        mode_2027: false,
        sample: FLAG,
        row: 1,
        col: 3,
        pending: true,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "flag",
        kind: TabKind::ConptyInbox,
        mode_2027: true,
        sample: FLAG,
        row: 1,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "vs16",
        kind: TabKind::Program,
        mode_2027: false,
        sample: VS16,
        row: 0,
        col: 3,
        pending: true,
        wrapped: false,
        leading: false,
    },
    LastColCase {
        name: "vs16",
        kind: TabKind::Program,
        mode_2027: true,
        sample: VS16,
        row: 1,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "vs16",
        kind: TabKind::ConptyInbox,
        mode_2027: false,
        sample: VS16,
        row: 1,
        col: 1,
        pending: false,
        wrapped: true,
        leading: false,
    },
    LastColCase {
        name: "vs16",
        kind: TabKind::ConptyInbox,
        mode_2027: true,
        sample: VS16,
        row: 1,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "zwj",
        kind: TabKind::Program,
        mode_2027: false,
        sample: ZWJ,
        row: 1,
        col: 3,
        pending: true,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "zwj",
        kind: TabKind::Program,
        mode_2027: true,
        sample: ZWJ,
        row: 1,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "zwj",
        kind: TabKind::ConptyInbox,
        mode_2027: false,
        sample: ZWJ,
        row: 2,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
    LastColCase {
        name: "zwj",
        kind: TabKind::ConptyInbox,
        mode_2027: true,
        sample: ZWJ,
        row: 1,
        col: 2,
        pending: false,
        wrapped: true,
        leading: true,
    },
];

#[test]
fn last_column_wrap_cursor_and_copy() {
    // Prefix "abc" leaves the cursor at column 3 (the last column of a 4-column screen).
    for case in LAST_COL_CASES {
        let text = format!("abc{}", case.sample);
        for cut in 0..=text.len() {
            let mut t = make_term(4, 3, case.kind, case.mode_2027);
            let (first, rest) = text.as_bytes().split_at(cut);
            t.advance(first);
            t.advance(rest);
            let label = format!(
                "{} {:?} 2027={} cut={cut}",
                case.name, case.kind, case.mode_2027
            );
            assert_eq!(t.cursor().row, case.row, "{label}");
            assert_eq!(t.cursor().col, case.col, "{label}");
            assert_eq!(t.cursor().pending, case.pending, "{label}");
            assert_eq!(t.row(0).wrapped(), case.wrapped, "{label}");
            let leading = t.row_cells(0)[3].flags & flags::LEADING != 0;
            assert_eq!(leading, case.leading, "{label}");
            assert_eq!(copy_line(&mut t, 0), text, "{label}");
            let last_col = if case.pending { case.col } else { case.col - 1 };
            let copied = copy_chars(&mut t, (0, 0), (case.row, last_col));
            assert_eq!(copied, text, "{label}");
            // A real print resolves pending wrap. Neither the deferred wrap nor
            // the gap before a wide head should contribute a byte to a drag.
            t.advance(b"!");
            let row = case.row + usize::from(case.pending);
            let col = if case.pending { 0 } else { case.col };
            assert_eq!(
                (t.cursor().row, t.cursor().col),
                (row, (col + 1).min(3)),
                "{label}"
            );
            assert_eq!(t.cursor().pending, col == 3, "{label}");
            assert_eq!(
                copy_chars(&mut t, (row, col), (0, 3)),
                format!("{}!", case.sample),
                "{label}"
            );
        }
    }
}

const KINDS: [TabKind; 2] = [TabKind::Program, TabKind::ConptyInbox];

// Each entry describes one independently selectable head and its physical
// span. Equal cursor advances can hide different selection and erase units.
fn check_cells(kind: TabKind, negotiated: bool, sample: &str, heads: &[(&str, usize)]) {
    let input = format!("<{sample}>");
    let mut t = make_term(20, 2, kind, negotiated);
    for byte in input.as_bytes() {
        t.advance(std::slice::from_ref(byte));
    }
    let label = format!("{kind:?} 2027={negotiated} {sample:?}");
    let mut start = 1;
    for &(text, span) in heads {
        let end = start + span;
        let head = t.row_cells(0)[start];
        assert_eq!(head.is_wide(), span == 2, "{label} head={start}");
        assert_eq!(head.is_cluster(), text.chars().count() > 1, "{label}");
        for col in start..end {
            assert_eq!(t.row_cells(0)[col].is_spacer(), col != start, "{label}");
            assert_eq!(
                copy_chars(&mut t, (0, col), (0, col)),
                text,
                "{label} col={col}"
            );
            assert_eq!(
                t.selected_columns(t.line_of(0, 0)),
                Some(start..end),
                "{label}"
            );
        }
        start = end;
    }
    assert_eq!(t.cursor().col, start + 1, "{label}");
    assert_eq!(
        copy_chars(&mut t, (0, start - 1), (0, 1)),
        sample,
        "{label}"
    );
    assert_eq!(copy_line(&mut t, 0), input, "{label}");
}

#[test]
fn bytewise_input_selects_each_scalar_or_completed_cluster() {
    for kind in KINDS {
        for (sample, width) in [
            (COMBINING, 1),
            (VS16, 2),
            ("⌚\u{fe0e}", 1),
            (FLAG, 2),
            (ZWJ, 2),
            ("👍🏽", 2),
            ("7\u{fe0f}\u{20e3}", 2),
        ] {
            check_cells(kind, true, sample, &[(sample, width)]);
        }
        check_cells(kind, false, "👍🏽", &[("👍", 2), ("🏽", 2)]);
    }
    use TabKind::{ConptyInbox, Program};
    check_cells(Program, false, COMBINING, &[(COMBINING, 1)]);
    check_cells(ConptyInbox, false, COMBINING, &[("e", 1), ("\u{301}", 1)]);
    check_cells(Program, false, VS16, &[(VS16, 1)]);
    check_cells(ConptyInbox, false, VS16, &[("❤", 1), ("\u{fe0f}", 1)]);
    check_cells(Program, false, "⌚\u{fe0e}", &[("⌚\u{fe0e}", 2)]);
    check_cells(
        ConptyInbox,
        false,
        "⌚\u{fe0e}",
        &[("⌚", 2), ("\u{fe0e}", 1)],
    );
    check_cells(Program, false, FLAG, &[("🇺", 1), ("🇸", 1)]);
    check_cells(ConptyInbox, false, FLAG, &[("🇺", 2), ("🇸", 2)]);
    check_cells(Program, false, ZWJ, &[("👩\u{200d}", 2), ("💻", 2)]);
    check_cells(
        ConptyInbox,
        false,
        ZWJ,
        &[("👩", 2), ("\u{200d}", 1), ("💻", 2)],
    );
}

#[test]
fn profile_widths_at_the_margin_survive_combining_marks() {
    for (kind, ambiguous_wide, ambiguous) in [
        (TabKind::Program, false, 1),
        (TabKind::Program, true, 2),
        (TabKind::ConptyInbox, false, 1),
        (TabKind::ConptyInbox, true, 1),
    ] {
        let inbox = kind == TabKind::ConptyInbox;
        for negotiated in [false, true] {
            for (base, width) in [
                ('Ω', 1), // unicode-width excludes letters from CJK widening
                ('│', ambiguous),
                ('±', ambiguous),
                ('\u{10eeee}', ambiguous),
                ('\u{3248}', if inbox { 1 } else { 2 }),
                ('\u{3164}', if inbox { 1 } else { 2 }),
            ] {
                let mut t = Term::new(Config {
                    cols: 6,
                    rows: 2,
                    kind,
                    ambiguous_wide,
                    ..Default::default()
                });
                if negotiated {
                    t.advance(MODE_2027_ON);
                }
                let label = format!("{kind:?} wide={ambiguous_wide} 2027={negotiated} {base:?}");
                t.advance(format!("12345{base}").as_bytes());
                assert_eq!(t.cursor().pending, width == 1, "{label}");
                t.advance("\u{301}".as_bytes());
                let expected = if inbox && !negotiated {
                    (1, 1, false)
                } else if width == 2 {
                    (1, 2, false)
                } else {
                    (0, 5, true)
                };
                let c = t.cursor();
                assert_eq!((c.row, c.col, c.pending), expected, "{label}");
                assert_eq!(t.row(0).wrapped(), expected.0 == 1, "{label}");
                assert_eq!(
                    t.row_cells(0)[5].flags & flags::LEADING != 0,
                    width == 2,
                    "{label}"
                );
                assert_eq!(
                    copy_line(&mut t, 0),
                    format!("12345{base}\u{301}"),
                    "{label}"
                );
            }
        }
    }
}

#[test]
fn erase_one_column_respects_the_cell_under_the_cursor() {
    // ECH at the second column of the sample, between two sentinels.
    for (kind, sample, scalar_copy, cluster_copy) in [
        (TabKind::Program, FLAG, "<🇺 >", "<  >"),
        (TabKind::ConptyInbox, FLAG, "<  🇸>", "<  >"),
        (TabKind::Program, ZWJ, "<  💻>", "<  >"),
        (TabKind::ConptyInbox, ZWJ, "<  \u{200d}💻>", "<  >"),
        (TabKind::ConptyInbox, VS16, "<❤ >", "<  >"),
    ] {
        for (negotiated, expected) in [(false, scalar_copy), (true, cluster_copy)] {
            let mut t = make_term(12, 2, kind, negotiated);
            t.advance(format!("<{sample}>\x1b[3G\x1b[X").as_bytes());
            assert_eq!(t.cursor().col, 2);
            assert_eq!(
                copy_line(&mut t, 0),
                expected,
                "{kind:?} {sample} 2027={negotiated}"
            );
            for cell in &t.row_cells(0)[1..=2] {
                assert!(!cell.is_wide() && !cell.is_spacer() && !cell.is_cluster());
            }
        }
    }
}

#[test]
fn negotiating_and_resetting_only_changes_future_prints() {
    for (kind, scalar_width) in [(TabKind::Program, 4), (TabKind::ConptyInbox, 5)] {
        let mut t = make_term(20, 2, kind, false);
        t.advance(ZWJ.as_bytes());
        t.advance(MODE_2027_ON);
        t.advance(ZWJ.as_bytes());
        t.advance(b"\x1b[?2027l");
        t.advance(ZWJ.as_bytes());
        assert!(!t.modes().grapheme);
        assert_eq!(t.cursor().col, 2 * scalar_width + 2);
        assert_eq!(copy_line(&mut t, 0), ZWJ.repeat(3));
        let middle = scalar_width + 1;
        assert_eq!(copy_chars(&mut t, (0, middle), (0, middle)), ZWJ);
        for col in [scalar_width - 1, 2 * scalar_width + 1] {
            assert_eq!(copy_chars(&mut t, (0, col), (0, col)), "💻");
        }
    }
}

// ---- every kind of wide text, by rules ----

/// How a tab counts.
#[derive(Clone, Copy, Debug)]
struct Policy {
    kind: TabKind,
    /// The program asked for DEC mode 2027.
    negotiated: bool,
    /// `Config::ambiguous_wide`, which only counts for Linux tabs.
    wide: bool,
}

const fn policy(kind: TabKind, negotiated: bool, wide: bool) -> Policy {
    Policy {
        kind,
        negotiated,
        wide,
    }
}

const POLICIES: [Policy; 6] = [
    policy(TabKind::Program, false, false),
    policy(TabKind::Program, true, false),
    policy(TabKind::Program, false, true),
    policy(TabKind::Program, true, true),
    policy(TabKind::ConptyInbox, false, false),
    policy(TabKind::ConptyInbox, true, false),
];

impl Policy {
    fn term(self, cols: usize, rows: usize) -> Term {
        let mut t = Term::new(Config {
            cols,
            rows,
            kind: self.kind,
            ambiguous_wide: self.wide,
            ..Default::default()
        });
        if self.negotiated {
            t.advance(MODE_2027_ON);
        }
        t
    }
}

/// The cells a text takes: what each holds and its columns.
type Units = &'static [(&'static str, usize)];

/// A text as its bytes arrive and as each policy divides it. What the bytes say is what the units hold, except
/// where they are no UTF-8 (U+FFFD) and past the marks one cell keeps.
struct Text {
    name: &'static str,
    bytes: &'static [u8],
    linux: Units,
    conpty: Units,
    clusters: Units,
}

const fn text(
    name: &'static str,
    bytes: &'static [u8],
    linux: Units,
    conpty: Units,
    clusters: Units,
) -> Text {
    Text {
        name,
        bytes,
        linux,
        conpty,
        clusters,
    }
}

/// A text that every tab divides alike.
const fn same(name: &'static str, bytes: &'static [u8], units: Units) -> Text {
    text(name, bytes, units, units, units)
}

impl Text {
    fn units(&self, policy: Policy) -> Vec<(&'static str, usize)> {
        let units = match (policy.kind, policy.negotiated) {
            // a lone regional indicator is the one scalar whose cluster is as wide as the tab counts it
            (TabKind::ConptyInbox, true) if self.name == "odd flag" => &[("🇺🇸", 2), ("🇨", 2)],
            (_, true) => self.clusters,
            (TabKind::Program, false) => self.linux,
            (TabKind::ConptyInbox, false) => self.conpty,
        };
        let mut units = units.to_vec();
        for (text, width) in &mut units {
            let ambiguous = text.starts_with(['±', '│', '☎', '\u{e0a0}', '\u{10eeee}', '\u{fffd}']);
            // VS15 asks for the narrow sign, where it is heard
            if policy.wide && ambiguous && !(policy.negotiated && text.ends_with('\u{fe0e}')) {
                *width = 2;
            }
        }
        units
    }
}

const TEXTS: &[Text] = &[
    same("cjk", "修理".as_bytes(), &[("修", 2), ("理", 2)]),
    text(
        "hangul from jamo",
        "\u{1112}\u{1161}\u{11ab}\u{1100}".as_bytes(),
        &[("\u{1112}\u{1161}\u{11ab}", 2), ("\u{1100}", 2)],
        &[
            ("\u{1112}", 2),
            ("\u{1161}", 1),
            ("\u{11ab}", 1),
            ("\u{1100}", 2),
        ],
        &[("\u{1112}\u{1161}\u{11ab}", 2), ("\u{1100}", 2)],
    ),
    text(
        "one mark",
        "e\u{301}".as_bytes(),
        &[("e\u{301}", 1)],
        &[("e", 1), ("\u{301}", 1)],
        &[("e\u{301}", 1)],
    ),
    text(
        "several marks",
        "a\u{301}\u{323}\u{308}b".as_bytes(),
        &[("a\u{301}\u{323}\u{308}", 1), ("b", 1)],
        &[
            ("a", 1),
            ("\u{301}", 1),
            ("\u{323}", 1),
            ("\u{308}", 1),
            ("b", 1),
        ],
        &[("a\u{301}\u{323}\u{308}", 1), ("b", 1)],
    ),
    text(
        "marks on a wide sign",
        "修\u{301}\u{323}".as_bytes(),
        &[("修\u{301}\u{323}", 2)],
        &[("修", 2), ("\u{301}", 1), ("\u{323}", 1)],
        &[("修\u{301}\u{323}", 2)],
    ),
    same("ambiguous", "±│".as_bytes(), &[("±", 1), ("│", 1)]),
    text(
        "flags",
        "🇺🇸🇨🇦".as_bytes(),
        &[("🇺", 1), ("🇸", 1), ("🇨", 1), ("🇦", 1)],
        &[("🇺", 2), ("🇸", 2), ("🇨", 2), ("🇦", 2)],
        &[("🇺🇸", 2), ("🇨🇦", 2)],
    ),
    text(
        "odd flag",
        "🇺🇸🇨".as_bytes(),
        &[("🇺", 1), ("🇸", 1), ("🇨", 1)],
        &[("🇺", 2), ("🇸", 2), ("🇨", 2)],
        &[("🇺🇸", 2), ("🇨", 1)],
    ),
    text(
        "vs15",
        "⌚\u{fe0e}☎\u{fe0e}".as_bytes(),
        &[("⌚\u{fe0e}", 2), ("☎\u{fe0e}", 1)],
        &[("⌚", 2), ("\u{fe0e}", 1), ("☎", 1), ("\u{fe0e}", 1)],
        &[("⌚\u{fe0e}", 1), ("☎\u{fe0e}", 1)],
    ),
    text(
        "vs16",
        "❤\u{fe0f}⌚\u{fe0f}".as_bytes(),
        &[("❤\u{fe0f}", 1), ("⌚\u{fe0f}", 2)],
        &[("❤", 1), ("\u{fe0f}", 1), ("⌚", 2), ("\u{fe0f}", 1)],
        &[("❤\u{fe0f}", 2), ("⌚\u{fe0f}", 2)],
    ),
    text(
        "keycap",
        "7\u{fe0f}\u{20e3}".as_bytes(),
        &[("7\u{fe0f}\u{20e3}", 1)],
        &[("7", 1), ("\u{fe0f}", 1), ("\u{20e3}", 1)],
        &[("7\u{fe0f}\u{20e3}", 2)],
    ),
    text(
        "skin tone",
        "👍🏽".as_bytes(),
        &[("👍", 2), ("🏽", 2)],
        &[("👍", 2), ("🏽", 2)],
        &[("👍🏽", 2)],
    ),
    text(
        "family",
        "👨\u{200d}👩\u{200d}👧".as_bytes(),
        &[("👨\u{200d}", 2), ("👩\u{200d}", 2), ("👧", 2)],
        &[
            ("👨", 2),
            ("\u{200d}", 1),
            ("👩", 2),
            ("\u{200d}", 1),
            ("👧", 2),
        ],
        &[("👨\u{200d}👩\u{200d}👧", 2)],
    ),
    text(
        "lone joiner",
        "a\u{200d}b".as_bytes(),
        &[("a\u{200d}", 1), ("b", 1)],
        &[("a", 1), ("\u{200d}", 1), ("b", 1)],
        &[("a\u{200d}", 1), ("b", 1)],
    ),
    text(
        "devanagari",
        "क\u{94d}ष\u{93f}न".as_bytes(),
        &[("क\u{94d}", 1), ("ष", 1), ("\u{93f}", 1), ("न", 1)],
        &[("क", 1), ("\u{94d}", 1), ("ष", 1), ("\u{93f}", 1), ("न", 1)],
        &[("क\u{94d}ष\u{93f}", 2), ("न", 1)],
    ),
    // the vowel sign joins its letter's cluster, and yet glibc gives it a column
    text(
        "bengali",
        "ব\u{9be}\u{982}ল\u{9be}".as_bytes(),
        &[
            ("ব", 1),
            ("\u{9be}", 1),
            ("\u{982}", 1),
            ("ল", 1),
            ("\u{9be}", 1),
        ],
        &[
            ("ব", 1),
            ("\u{9be}", 1),
            ("\u{982}", 1),
            ("ল", 1),
            ("\u{9be}", 1),
        ],
        &[("ব\u{9be}\u{982}", 2), ("ল\u{9be}", 1)],
    ),
    text(
        "thai",
        "ท\u{e35}\u{e48}น\u{e33}".as_bytes(),
        &[("ท\u{e35}\u{e48}", 1), ("น", 1), ("\u{e33}", 1)],
        &[
            ("ท", 1),
            ("\u{e35}", 1),
            ("\u{e48}", 1),
            ("น", 1),
            ("\u{e33}", 1),
        ],
        &[("ท\u{e35}\u{e48}", 1), ("น\u{e33}", 2)],
    ),
    same(
        "private use",
        "\u{e0a0}\u{10eeee}".as_bytes(),
        &[("\u{e0a0}", 1), ("\u{10eeee}", 1)],
    ),
    // a lone byte from 0x80 to 0x9f, as after the surrogate's first two, is an 8-bit control and does nothing
    same(
        "malformed",
        b"\xff\xc0\xafz\xed\xa0\x80",
        &[
            ("\u{fffd}", 1),
            ("\u{fffd}", 1),
            ("\u{fffd}", 1),
            ("z", 1),
            ("\u{fffd}", 1),
            ("\u{fffd}", 1),
        ],
    ),
    // 修 without its last byte, 👍 without its last and without its last two
    same(
        "cut short",
        b"\xe4\xbfz\xf0\x9f\x91z\xf0\x9f\xe4\xbf\xae",
        &[
            ("\u{fffd}", 1),
            ("z", 1),
            ("\u{fffd}", 1),
            ("z", 1),
            ("\u{fffd}", 1),
            ("修", 2),
        ],
    ),
];

/// One column of a row: blank, the first of a cell that holds a text, the second of a wide one, or the gap a wide
/// one left at the edge.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Col {
    Blank,
    Head(String, usize),
    Tail,
    Gap,
}

/// A line's rows, each with whether it goes on in the next, and the cursor: row, column and pending wrap.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Laid {
    rows: Vec<(Vec<Col>, bool)>,
    cursor: (usize, usize, bool),
}

const COLS: usize = 8;

/// The rule for printing: a cell goes where the last one ended, on the next row when it does not fit, and never on
/// two rows.
fn lay(units: &[(&str, usize)], cols: usize) -> Laid {
    let blank = || (vec![Col::Blank; cols], false);
    let mut rows = vec![blank()];
    let mut col = 0;
    for &(text, width) in units {
        if col + width > cols {
            let row = rows.last_mut().unwrap();
            if col < cols {
                row.0[col] = Col::Gap;
            }
            row.1 = true;
            rows.push(blank());
            col = 0;
        }
        let row = &mut rows.last_mut().unwrap().0;
        row[col] = Col::Head(text.into(), width);
        if width == 2 {
            row[col + 1] = Col::Tail;
        }
        col += width;
    }
    Laid {
        cursor: (rows.len() - 1, col.min(cols - 1), col == cols),
        rows,
    }
}

fn seen_row(t: &Term, row: usize) -> (Vec<Col>, bool) {
    let cols = t
        .row_cells(row)
        .iter()
        .map(|c| {
            let mut text = String::new();
            t.cell_text(c, &mut text);
            if c.flags & flags::LEADING != 0 {
                Col::Gap
            } else if c.is_spacer() {
                Col::Tail
            } else if text == " " && !c.is_wide() {
                Col::Blank
            } else {
                Col::Head(text, 1 + usize::from(c.is_wide()))
            }
        })
        .collect();
    (cols, t.row(row).wrapped())
}

/// The screen's rows from `top` to the cursor's.
fn seen(t: &Term, top: usize) -> Laid {
    let c = t.cursor();
    Laid {
        rows: (top..=c.row).map(|row| seen_row(t, row)).collect(),
        cursor: (c.row - top, c.col, c.pending),
    }
}

/// A line with `text` from column `at` on: digits before it, one letter after it when `after`.
fn line_of(text: &Text, policy: Policy, at: usize, after: bool) -> Vec<(&'static str, usize)> {
    const DIGITS: [&str; COLS] = ["0", "1", "2", "3", "4", "5", "6", "7"];
    let mut units: Vec<_> = DIGITS[..at].iter().map(|&d| (d, 1)).collect();
    units.extend(text.units(policy));
    if after {
        units.push(("!", 1));
    }
    units
}

fn bytes_of(text: &Text, at: usize, after: bool) -> Vec<u8> {
    let mut bytes = b"01234567"[..at].to_vec();
    bytes.extend(text.bytes);
    if after {
        bytes.push(b'!');
    }
    bytes
}

/// The middle of a row, one before the last column, and the last.
const PLACES: [usize; 3] = [2, COLS - 2, COLS - 1];

/// Every text of the table under every policy, at every place.
fn each(mut check: impl FnMut(&Text, Policy, usize, &str)) {
    for text in TEXTS {
        for policy in POLICIES {
            for at in PLACES {
                let label = format!("{} {policy:?} at {at}", text.name);
                check(text, policy, at, &label);
            }
        }
    }
}

fn whole(units: &[(&str, usize)]) -> String {
    units.iter().map(|u| u.0).collect()
}

/// Rules: the cells, the cursor and the wrap are the same however the bytes were cut, and also when the line starts
/// on the last row and scrolls. A line copied whole is what came, once.
#[test]
fn wide_text_takes_its_cells_however_its_bytes_arrive() {
    each(|text, policy, at, label| {
        let bytes = bytes_of(text, at, false);
        let units = line_of(text, policy, at, false);
        let want = lay(&units, COLS);
        let rows = 5;
        for top in [0, rows - 1] {
            let scrolled = (top + want.rows.len()).saturating_sub(rows);
            for cut in 0..=bytes.len() + 1 {
                let mut t = policy.term(COLS, rows);
                t.advance(&b"\n".repeat(top));
                if cut > bytes.len() {
                    bytes.iter().for_each(|b| t.advance(&[*b]));
                } else {
                    t.advance(&bytes[..cut]);
                    t.advance(&bytes[cut..]);
                }
                let label = format!("{label} from row {top} cut={cut}");
                assert_eq!(t.scrollback().len(), scrolled, "{label}");
                assert_eq!(seen(&t, top - scrolled), want, "{label}");
                assert_eq!(copy_line(&mut t, top - scrolled), whole(&units), "{label}");
            }
        }
    });
}

/// Blanks the whole cell that owns column `col`: no half of a wide one stays.
fn blank_cell(row: &mut [Col], col: usize) {
    match row[col] {
        Col::Tail => row[col - 1..=col].fill(Col::Blank),
        Col::Head(_, 2) => row[col..=col + 1].fill(Col::Blank),
        _ => row[col] = Col::Blank,
    }
}

/// What an edit at column `col` leaves of a row, column by column: each cell it touches goes whole, the others stay
/// whole and move together.
fn edited(row: &[Col], col: usize, edit: &str) -> Vec<Col> {
    let mut row = row.to_vec();
    match edit {
        "\x1b[X" => blank_cell(&mut row, col),
        "\x1b[2X" => (col..(col + 2).min(COLS)).for_each(|c| blank_cell(&mut row, c)),
        "\x1b[K" => (col..COLS).for_each(|c| blank_cell(&mut row, c)),
        "\x1b[1K" => (0..=col).for_each(|c| blank_cell(&mut row, c)),
        "\x1b[P" => {
            blank_cell(&mut row, col);
            if row[COLS - 1] == Col::Gap {
                row[COLS - 1] = Col::Blank; // away from the edge it is a blank like any other
            }
            row.remove(col);
            row.push(Col::Blank);
        }
        "\x1b[@" => {
            if row[col] == Col::Tail {
                blank_cell(&mut row, col);
            }
            if matches!(row[COLS - 1], Col::Tail) {
                blank_cell(&mut row, COLS - 1);
            }
            row.pop();
            row.insert(col, Col::Blank);
        }
        "x" | "z" => {
            blank_cell(&mut row, col);
            row[col] = Col::Head(edit.into(), 1);
        }
        "修" => {
            blank_cell(&mut row, col);
            blank_cell(&mut row, col + 1);
            row[col] = Col::Head("修".into(), 2);
            row[col + 1] = Col::Tail;
        }
        _ => unreachable!(),
    }
    row
}

/// Rules: an edit at either half of a wide cell takes the whole cell, an edit beside it leaves it whole, and what is
/// left is copied as it stands.
#[test]
fn an_edit_at_either_half_leaves_no_half() {
    each(|text, policy, at, label| {
        let bytes = bytes_of(text, at, false);
        let laid = lay(&line_of(text, policy, at, false), COLS);
        for (r, (row, _)) in laid.rows.iter().enumerate() {
            for col in 0..COLS {
                for edit in [
                    "\x1b[X", "\x1b[2X", "\x1b[K", "\x1b[1K", "\x1b[P", "\x1b[@", "x", "修",
                ] {
                    if edit == "修" && col + 1 == COLS {
                        continue; // it wraps
                    }
                    let mut t = policy.term(COLS, 5);
                    t.advance(&bytes);
                    t.advance(format!("\x1b[{};{}H{edit}", r + 1, col + 1).as_bytes());
                    let label = format!("{label}: {edit:?} at {r},{col}");
                    let want = edited(row, col, edit);
                    assert_eq!(seen_row(&t, r).0, want, "{label}");
                    // a letter at the edge, so that no blank before it is trimmed
                    t.advance(format!("\x1b[{};{COLS}Hz", r + 1).as_bytes());
                    let mut text = String::new();
                    for c in edited(&want, COLS - 1, "z") {
                        match c {
                            Col::Blank => text.push(' '),
                            Col::Head(s, _) => text.push_str(&s),
                            Col::Tail | Col::Gap => {}
                        }
                    }
                    assert_eq!(copy_chars(&mut t, (r, 0), (r, COLS - 1)), text, "{label}");
                }
            }
        }
    });
}

/// Rules: a cell is selected and copied whole from either half; a word, and the line, from any of its columns on
/// either side of a wrap. The same once the line is in the history, and after the window was made narrower.
#[test]
fn a_selection_takes_whole_cells_words_and_lines() {
    each(|text, policy, at, label| {
        let units = line_of(text, policy, at, true);
        let mut t = policy.term(COLS, 5);
        t.advance(&bytes_of(text, at, true));
        for step in [
            "on the screen",
            "in the history",
            "narrower",
            "narrower, on the screen",
        ] {
            let label = format!("{label} {step}");
            match step {
                "in the history" => t.advance(b"\r\n\n\n\n\n\n\n\n"),
                "narrower" => t.resize(COLS - 3, 5),
                "narrower, on the screen" => {
                    t = policy.term(COLS, 5);
                    t.advance(&bytes_of(text, at, true));
                    t.resize(COLS - 3, 5);
                }
                _ => {}
            }
            let cols = t.cols();
            let first = t.first_line();
            let (mut line, mut col) = (first, 0);
            for &(cell, width) in &units {
                if col + width > cols {
                    (line, col) = (line + 1, 0);
                }
                for c in col..col + width {
                    let p = Point { line, col: c };
                    let label = format!("{label}: {line},{c}");
                    t.select_start(p, SelKind::Chars);
                    assert_eq!(t.selected_columns(line), Some(col..col + width), "{label}");
                    assert_eq!(t.selection_text().as_deref(), Some(cell), "{label}");
                    for kind in [SelKind::Words, SelKind::Lines] {
                        t.select_start(p, kind);
                        assert_eq!(t.selection_text(), Some(whole(&units)), "{label} {kind:?}");
                    }
                }
                col += width;
            }
        }
    });
}

/// Rules: without autowrap the cursor stays on the last column. Each narrow cell printed there takes the place of the
/// one before, a wide one is dropped, and marks go with their letter, never to the one beside it.
#[test]
fn without_autowrap_marks_stay_with_the_letter_in_the_last_column() {
    each(|text, policy, at, label| {
        // also over a row that was full, as a program paints it anew
        for (bytewise, old) in [(false, " "), (true, " "), (true, "#")] {
            let mut row = vec![Col::Head("#".into(), 1); COLS];
            let mut t = policy.term(COLS, 2);
            t.advance(b"\x1b[?7l");
            if old == "#" {
                t.advance(format!("{}\r", old.repeat(COLS)).as_bytes());
            } else {
                row.fill(Col::Blank);
            }
            let bytes = bytes_of(text, at, false);
            if bytewise {
                bytes.iter().for_each(|b| t.advance(&[*b]));
            } else {
                t.advance(&bytes);
            }
            let mut col = 0;
            for (cell, width) in line_of(text, policy, at, false) {
                if col + width > COLS {
                    continue;
                }
                (col..col + width).for_each(|c| blank_cell(&mut row, c));
                row[col] = Col::Head(cell.into(), width);
                if width == 2 {
                    row[col + 1] = Col::Tail;
                }
                col = (col + width).min(COLS - 1);
            }
            let want = Laid {
                rows: vec![(row, false)],
                cursor: (0, col, false),
            };
            assert_eq!(seen(&t, 0), want, "{label} over {old:?}");
        }
    });
    for (sent, line) in [
        // a run of letters longer than the row
        ("0123456789e\u{301}", "0123456e\u{301}"),
        // the full column is no longer the last thing that was printed, or was erased
        ("01234567\x1b[3G\u{301}", "01\u{301}234567"),
        ("abcdefg\x1b[2;1H01234567\x1b[1;8H\u{301}", "abcdefg\u{301}"),
        ("01234567\x1b[K\u{301}", "0123456\u{301}"),
    ] {
        let mut t = make_term(COLS, 2, TabKind::Program, false);
        t.advance(format!("\x1b[?7l{sent}").as_bytes());
        assert_eq!(t.screen_lines()[0], line);
    }
}

/// Rules: a cell keeps `CLUSTER_MAX` scalars. Marks past them are dropped wherever the bytes were cut, and neither
/// move the cursor nor reach the next cell. conhost gives each mark a cell, so there none is dropped.
#[test]
fn marks_past_the_limit_move_nothing() {
    use xiu_term::tables::CLUSTER_MAX;
    let marks = "\u{301}\u{323}".repeat(CLUSTER_MAX);
    for (base, width) in [("a", 1), ("修", 2)] {
        let sent = format!("{base}{marks}b");
        let kept: String = sent.chars().take(CLUSTER_MAX).collect();
        for policy in POLICIES {
            let units: Vec<_> = if policy.kind == TabKind::ConptyInbox && !policy.negotiated {
                let marks = marks.split_inclusive(['\u{301}', '\u{323}']);
                std::iter::once((base, width))
                    .chain(marks.map(|m| (m, 1)))
                    .chain([("b", 1)])
                    .collect()
            } else {
                vec![(&*kept, width), ("b", 1)]
            };
            for cut in 0..=sent.len() {
                let mut t = policy.term(40, 2);
                t.advance(&sent.as_bytes()[..cut]);
                t.advance(&sent.as_bytes()[cut..]);
                let label = format!("{base} {policy:?} cut={cut}");
                assert_eq!(seen(&t, 0), lay(&units, 40), "{label}");
                assert_eq!(copy_line(&mut t, 0), whole(&units), "{label}");
            }
        }
    }
}

/// The line editors, by what they send. bash 5.2 (readline 8.2) and zsh 5.9 (`combining_chars` set) sent these bytes
/// for wide, marked and joined letters in a UTF-8 locale, PSReadLine 2.0 through Windows' ConPTY.
#[derive(Clone, Copy, Debug)]
enum Editor {
    Readline,
    Zle,
    PsReadLine,
}

impl Editor {
    /// Over a cell of `width` columns to its first, column `to`.
    fn left(self, width: usize, to: usize) -> String {
        match self {
            Editor::PsReadLine if width > 1 => format!("\x1b[1;{}H", to + 1),
            _ => "\x08".repeat(width),
        }
    }

    fn right(self, width: usize) -> String {
        match self {
            Editor::Readline => "\x1b[C".repeat(width),
            _ => format!("\x1b[{width}C"),
        }
    }

    /// Backspace over that cell, with `line` before it and one letter, `rest`, after the cursor.
    fn rub_out(self, width: usize, to: usize, line: &str, rest: &str) -> String {
        let back = "\x08".repeat(width);
        let blanks = " ".repeat(width);
        match self {
            Editor::Readline => format!("{back}\x1b[{width}P{rest}\x08"),
            Editor::Zle => format!("{back}{rest}{blanks}{back}\x08"),
            Editor::PsReadLine => format!("\x1b[1;1H{line}{rest}{blanks}\x1b[1;{}H", to + 1),
        }
    }
}

/// Rules: an editor that counts a text as its tab does, scalar by scalar or in clusters once it asked for mode 2027,
/// finds its cursor where it left it, and what it deletes is gone with nothing left behind.
#[test]
fn a_shell_editor_leaves_a_clean_line() {
    for text in TEXTS {
        if str::from_utf8(text.bytes).is_err() {
            continue; // a shell shows such bytes in letters of its own
        }
        for policy in POLICIES {
            let editors: &[Editor] = match policy.kind {
                TabKind::Program => &[Editor::Readline, Editor::Zle],
                TabKind::ConptyInbox => &[Editor::PsReadLine],
            };
            for &editor in editors {
                let mut units = vec![("$", 1), ("x", 1)];
                let first = units.len();
                units.extend(text.units(policy));
                let last = units.len();
                units.push(("y", 1));
                let col = |units: &[(&str, usize)], n| units[..n].iter().map(|u| u.1).sum();
                let mut t = policy.term(40, 2);
                t.advance(whole(&units).as_bytes());
                let check = |t: &mut Term, units: &[(&str, usize)], n: usize, step: &str| {
                    let label = format!("{} {editor:?} {policy:?}: {step} to {n}", text.name);
                    let mut want = lay(units, 40);
                    want.cursor.1 = col(units, n);
                    assert_eq!(seen(t, 0), want, "{label}");
                    assert_eq!(copy_line(t, 0), whole(units), "{label}");
                };
                check(&mut t, &units, last + 1, "typed");
                for n in (first..=last).rev() {
                    t.advance(editor.left(units[n].1, col(&units, n)).as_bytes());
                    check(&mut t, &units, n, "left");
                }
                for n in first..last {
                    t.advance(editor.right(units[n].1).as_bytes());
                    check(&mut t, &units, n + 1, "right");
                }
                for n in (first..last).rev() {
                    let (_, width) = units.remove(n);
                    let to = col(&units, n);
                    let line = whole(&units[..n]);
                    t.advance(editor.rub_out(width, to, &line, "y").as_bytes());
                    check(&mut t, &units, n, "rubbed out");
                }
            }
        }
    }
}

/// Rules: a mark sent at the start of a row that the row above wrapped into goes to the last letter up there, past
/// the gap that a wide letter left and at half the columns of a double-width row. After a line end, inside left and
/// right margins, and where the row above ends in a blank that nothing printed, it stands alone.
#[test]
fn a_mark_after_the_wrap_goes_to_the_letter_before_it() {
    for (sent, above, below) in [
        ("01234567 \r\u{301}\u{323}x", "01234567\u{301}\u{323}", "x"),
        ("012345修 \r\u{301}x", "012345修\u{301}", "x"),
        ("0123456修\r\u{301}", "0123456\u{301}", "修"),
        ("\x1b#60123 \r\u{301}x", "0123\u{301}", "x"),
        ("01234567\r\n\u{301}", "01234567", " \u{301}"),
        ("\x1b[?69h\x1b[1;4s0123 \r\u{301}", "0123", " \u{301}"),
        (
            "01234567\x1b[?69h\x1b[1;4sabcd \r\u{301}",
            "abcd4567",
            " \u{301}",
        ),
        (
            "\x1b[?69h\x1b[1;4s0123x\x1b[?69l\x1b[2;1H\u{301}",
            "0123",
            " \u{301}",
        ),
        ("0123456  \r\u{301}x", "0123456 \u{301}", "x"),
    ] {
        for bytewise in [false, true] {
            let mut t = make_term(COLS, 3, TabKind::Program, false);
            if bytewise {
                sent.bytes().for_each(|b| t.advance(&[b]));
            } else {
                t.advance(sent.as_bytes());
            }
            let lines = t.screen_lines();
            assert_eq!(lines[0].trim_end(), above, "{sent:?}");
            assert_eq!(lines[1], below, "{sent:?}");
        }
    }
    // a gap that DCH moved to the only column of a double-width row has no letter before it
    let mut t = make_term(3, 2, TabKind::Program, false);
    t.advance("\x1b[?69h\x1b[1;2sa修\x1b[?69l\x1b[1;1H\x1b[P".as_bytes());
    t.advance("\x1b[1;3Hxy\x1b[1;1H\x1b#6\x1b[2;1H\u{301}".as_bytes());
    assert_eq!(t.screen_lines()[0], " x");
}

/// The row above is not the cursor's row: it has to be painted again, and a selection there no longer holds.
#[test]
fn a_mark_after_the_wrap_changes_the_row_above() {
    let mut t = make_term(COLS, 3, TabKind::Program, false);
    t.advance(b"01234567 \r");
    assert_eq!(copy_chars(&mut t, (0, 6), (0, 7)), "67");
    t.advance("\u{301}".as_bytes());
    assert_eq!(t.row(0).damage, t.generation());
    assert!(t.selection().is_none());
}

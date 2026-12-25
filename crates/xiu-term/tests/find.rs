use xiu_term::select::{Match, NoSubst, Point};
use xiu_term::{Config, Term};

fn find(term: &Term, query: &str, sensitive: bool, first: u64, last: u64) -> Vec<Match> {
    let mut hits = vec![];
    term.find_rows(query, sensitive, first..=last, &NoSubst, |m| hits.push(m));
    hits
}

#[test]
fn case_and_bounds_apply_on_both_sides_of_a_wrapped_grapheme() {
    let mut term = Term::new(Config {
        cols: 5,
        rows: 1,
        ..Config::default()
    });
    term.advance("\x1b[?2027hÄx👩‍💻e\u{301}中\r\näx👩‍💻e\u{301}中".as_bytes());
    assert_eq!(term.line_of(0, 0), 3);
    let hit = |line| Match {
        start: Point { line, col: 0 },
        end: Point {
            line: line + 1,
            col: 0,
        },
    };
    let q = "äx👩‍💻e\u{301}中";
    assert_eq!(find(&term, q, false, 0, u64::MAX), [hit(0), hit(2)]);
    assert_eq!(find(&term, q, true, 0, 3), [hit(2)]);
    assert_eq!(find(&term, q, false, 0, 2), [hit(0)]);
    assert!(find(&term, q, false, 1, 2).is_empty());
    assert!(find(&term, "中ä", false, 0, 3).is_empty());
    assert_eq!(
        find(&term, "💻e", true, 0, 3),
        [0, 2].map(|line| Match {
            start: Point { line, col: 2 },
            end: Point { line, col: 4 },
        })
    );
}

#[test]
fn overlapping_prefixes_continue_through_wraps_and_stop_at_hard_breaks() {
    let mut term = Term::new(Config {
        cols: 3,
        rows: 1,
        ..Config::default()
    });
    term.advance(b"ABabababac\r\nab");
    let starts = |q: &str| {
        term.find_all(q)
            .iter()
            .map(|m| m.start.line * 3 + m.start.col as u64)
            .collect::<Vec<_>>()
    };
    assert_eq!(starts("ababa"), [0, 2, 4]);
    assert_eq!(starts("ababac"), [4]);
    assert!(starts("acab").is_empty());
    assert!(starts("").is_empty());
}

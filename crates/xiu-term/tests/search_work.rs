//! Count allocations on the searching thread only, after history has settled.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use xiu_term::select::{NoSubst, RunSubst};
use xiu_term::{Config, Term};

struct Count;
thread_local! {static ALLOCS: Cell<usize> = const { Cell::new(0) };}
// SAFETY: pointer and layout are forwarded unchanged to the system allocator.
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.set(ALLOCS.get() + 1);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
}
#[global_allocator]
static GLOBAL: Count = Count;

#[test]
fn plain_history_needs_no_per_row_scratch() {
    let mut term = Term::new(Config::default());
    term.advance(&b"foo \x1b[32mABaba\x1b[m\r\n".repeat(1024));
    let history = term.scrollback().len();
    let search = |rows: usize| {
        let mut hits = 0;
        ALLOCS.set(0);
        term.find_rows("aba", false, 0..=rows as u64 - 1, &NoSubst, |_| hits += 1);
        let count = ALLOCS.get();
        assert_eq!(hits, 2 * rows);
        count
    };
    search(1);
    let short = search(10);
    let full = search(history);
    assert_eq!(full, short, "allocations for {history} vs 10 saved rows");
}

#[test]
fn plain_and_mapped_search_agree_at_wraps_and_style_changes() {
    struct Mapped;
    impl RunSubst for Mapped {
        fn run(&self, _: usize) -> Option<(usize, String)> {
            None
        }
    }
    let mut term = Term::new(Config {
        cols: 8,
        rows: 2,
        ..Default::default()
    });
    term.advance("a\x1b[31mBaBa\r\n1234567aba\r\nabc界aba\r\naba\r\nend\r\n".as_bytes());
    for query in ["aba", "aBa", "7aba", "界a", "a123", "ab", "A", "a ", " "] {
        for sensitive in [true, false] {
            let hits = |subst: &dyn RunSubst| {
                let mut result = Vec::new();
                term.find_rows(query, sensitive, 0..=term.last_line(), subst, |m| {
                    result.push(m)
                });
                result
            };
            assert_eq!(hits(&NoSubst), hits(&Mapped), "{query}");
        }
    }
}

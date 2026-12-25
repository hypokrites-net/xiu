//! A history cleared, replaced by short lines or closed with its tab gives its memory back to the system while another
//! tab stays open. One test in a process of its own: it
//! reads what the process holds. The figures for full histories come from the `memory` example.
#![cfg(any(windows, target_os = "linux"))]
use xiu_term::{Config, Term};

#[test]
fn history_that_went_goes_back_to_the_system() {
    let rss = || xiu_perf::rss().unwrap().now;
    let mut quiet = Term::new(Config::default());
    let before = rss();
    for how in ["prompts", "clear", "close"] {
        let mut busy = Term::new(Config {
            cols: 1000,
            ..Default::default()
        });
        // rows of some 1.5 KiB, far below the size malloc maps by itself
        let line = format!("{}\r\n", "\x1b[31ma\x1b[32mb".repeat(20));
        busy.advance(line.repeat(10_000).as_bytes());
        let history = busy.memory().history as u64;
        assert!(history > 16 << 20);
        // the other tab goes on, so its memory lies beyond the busy one's
        quiet.advance(b"$ ls\r\n".repeat(1000).as_slice());
        assert!(rss() - before >= history);
        match how {
            "prompts" => busy.advance(b"\x1b[m$\r\n".repeat(10_100).as_slice()),
            "clear" => busy.advance(b"\x1b[3J"),
            _ => drop(busy),
        }
        let left = rss().saturating_sub(before);
        assert!(
            left < history * 2 / 3,
            "{how}: {left} bytes left of {history}"
        );
    }
}

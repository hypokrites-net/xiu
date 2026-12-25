//! Recordings of Windows' ConPTY, replayed through the emulator: after every resize each `line NN` is still in the
//! scrollback or on the screen, and conhost's repaint lands on a screen that already shows what it paints.
//!
//! `conhost/` holds two of them, with the console host of Windows and with Microsoft's newer one, from line 01 through
//! the last resize and repaint at 120x30. Only numbered test text, the prompt, control sequences and notes on the size
//! are in them. XIU_RECORDINGS names folders with more recordings, for a longer run.

use xiu_term::recording::{Frame, read_frame};
use xiu_term::{Config, TabKind, Term};

/// One record of a recording: its kind and its data (bytes for output and input, text for the rest).
fn records(text: &str) -> Vec<(String, Vec<u8>)> {
    let mut input = text.as_bytes();
    std::iter::from_fn(|| read_frame(&mut input).unwrap())
        .map(|Frame { kind, data }| (kind, data))
        .collect()
}

fn all_lines(t: &Term) -> String {
    let mut s = t.scrollback_lines().join("\n");
    s.push('\n');
    s.push_str(&t.screen_lines().join("\n"));
    s
}

fn recorded_resizes() {
    for (text, kind, count) in [
        (
            include_str!("conhost/inbox.jsonl"),
            TabKind::ConptyInbox,
            28,
        ),
        (include_str!("conhost/msft.jsonl"), TabKind::Program, 50),
    ] {
        let events = records(text);
        assert_eq!(events.len(), count);
        let mut term = Term::new(Config {
            cols: 120,
            rows: 30,
            kind,
            ..Default::default()
        });
        let mut sizes = ["60x30", "120x30", "120x20", "120x40", "120x30"].into_iter();
        let mut before = None;
        let mut repaints = 0;
        for (k, d) in events {
            match k.as_str() {
                "o" => {
                    assert!(!d.is_empty());
                    term.advance(&d);
                    if let Some(screen) = before.take() {
                        assert_eq!(screen, term.screen_lines());
                        repaints += 1;
                    }
                }
                "n" => assert!(before.is_none()),
                "r" => {
                    let size = sizes.next().unwrap();
                    assert_eq!(d, size.as_bytes());
                    check_lines(&term);
                    let (c, r) = size.split_once('x').unwrap();
                    term.resize(c.parse().unwrap(), r.parse().unwrap());
                    check_lines(&term);
                    if kind == TabKind::ConptyInbox {
                        before = Some(term.screen_lines());
                    }
                }
                _ => panic!("unexpected capture record"),
            }
        }
        assert_eq!(sizes.next(), None);
        assert_eq!(repaints, if kind == TabKind::ConptyInbox { 5 } else { 0 });
        check_lines(&term);
    }
}

fn check_lines(t: &Term) {
    let text = all_lines(t);
    for n in 1..=40 {
        assert_eq!(
            text.matches(&format!("line {n:02} ")).count(),
            1,
            "line {n}"
        );
    }
}

#[test]
fn inbox_recordings_keep_every_line_through_resizes() {
    recorded_resizes();
    let Some(dirs) = std::env::var_os("XIU_RECORDINGS") else {
        return;
    };
    let dirs = dirs.into_string().unwrap();
    let mut seen = 0;
    for dir in dirs.split(';').filter(|d| !d.is_empty()) {
        let previous = seen;
        for name in [
            "ps-resize-inbox",
            "cmd-session-inbox",
            "ps-shrink-inbox",
            "cmd-shrink-inbox",
        ] {
            let path = std::path::Path::new(dir).join(format!("{name}.jsonl"));
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            seen += 1;
            let recs = records(&text);
            let size = recs
                .iter()
                .find_map(|(kind, data)| (kind == "s").then(|| str::from_utf8(data).unwrap()))
                .and_then(|d| {
                    d.split(", ").find_map(|p| {
                        let (a, b) = p.split_once('x')?;
                        Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))
                    })
                })
                .unwrap_or((120, 30));
            let mut t = Term::new(Config {
                cols: size.0,
                rows: size.1,
                kind: TabKind::ConptyInbox,
                ..Default::default()
            });
            let mut printed: Vec<String> = Vec::new();
            let mut after_resize: Option<Vec<String>> = None;
            let mut report = Vec::new();
            for (k, d) in &recs {
                match k.as_str() {
                    "o" => t.advance(d),
                    "r" => {
                        if let Some(before) = after_resize.take() {
                            report.push(compare(&before, &t.screen_lines()));
                        }
                        let s = String::from_utf8_lossy(d);
                        let (c, r) = s.split_once('x').unwrap();
                        let have = all_lines(&t);
                        for n in 1..=40 {
                            let l = format!("line {n:02}");
                            if have.contains(&l) && !printed.contains(&l) {
                                printed.push(l);
                            }
                        }
                        t.resize(c.parse().unwrap(), r.parse().unwrap());
                        let now = all_lines(&t);
                        for l in &printed {
                            assert!(
                                now.contains(l.as_str()),
                                "{name}: {l} lost by the resize to {s}"
                            );
                        }
                        after_resize = Some(t.screen_lines());
                    }
                    "i" | "n" => {
                        if let Some(before) = after_resize.take() {
                            report.push(compare(&before, &t.screen_lines()));
                        }
                    }
                    _ => {}
                }
            }
            if let Some(before) = after_resize {
                report.push(compare(&before, &t.screen_lines()));
            }
            assert!(
                !report.is_empty() && !printed.is_empty(),
                "{name}: missing resize or numbered output"
            );
            eprintln!(
                "{name}: {} resizes; the rows conhost's repaint changed: {:?}",
                report.len(),
                report
            );
            assert!(
                report.iter().all(|r| r.is_empty()),
                "{name}: conhost's repaint changed the reflowed screen"
            );
        }
        assert!(seen > previous, "no recordings in {dir}");
    }
    eprintln!("replayed {seen} recordings");
    assert!(seen > 0, "no recordings found in {dirs}");
}

/// The rows conhost's repaint changed on the screen Xiu had reflowed (an empty list: it already matched).
fn compare(before: &[String], after: &[String]) -> Vec<usize> {
    (0..before.len().max(after.len()))
        .filter(|&i| before.get(i) != after.get(i))
        .collect()
}

//! vttest-like screens: fixed byte streams with the screen, cursor, attributes and replies xterm gives, one
//! family per file in `tests/vttest/`. The cases are written from xterm's ctlseqs and the subjects of vttest's menus
//! 1-4, 6, 8 and 11, in our own words and streams (no vttest source). It starts nothing.
//!
//! A fixture is a list of cases:
//!
//! ```text
//! == name
//! size: 10x5            (cols x rows; 10x5 when left out)
//! diverge: reason       (Xiu differs on purpose: the case must still differ, so a change is noticed)
//! in: escaped bytes     (several `in:` lines are joined)
//! screen:               (then one `|row` line per row; trailing spaces do not count)
//! cursor: row,col       (0-based)
//! attr: row,col,bold+inverse   (the cell's style exactly; `none` for none)
//! reply: escaped bytes  (everything the terminal answered; empty when the line is left out)
//! ```
//!
//! Escapes: `\e`, `\r`, `\n`, `\t`, `\b`, `\\`, `\xHH`.

use std::path::Path;

use xiu_term::cell::flags;
use xiu_term::{Config, TabKind, Term};

#[derive(Default, Debug)]
struct Case {
    file: String,
    name: String,
    cols: usize,
    rows: usize,
    diverge: Option<String>,
    input: Vec<u8>,
    screen: Option<Vec<String>>,
    cursor: Option<(usize, usize)>,
    attrs: Vec<(usize, usize, u16)>,
    reply: Vec<u8>,
}

fn unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let e = *b.get(i + 1).expect("a lone backslash");
        i += 2;
        match e {
            b'e' => out.push(0x1b),
            b'r' => out.push(b'\r'),
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'b' => out.push(0x08),
            b'\\' => out.push(b'\\'),
            b'x' => {
                let h = std::str::from_utf8(&b[i..i + 2]).unwrap();
                out.push(u8::from_str_radix(h, 16).expect("\\xHH"));
                i += 2;
            }
            _ => panic!("unknown escape \\{}", e as char),
        }
    }
    out
}

fn style_bits(s: &str) -> u16 {
    s.split('+')
        .map(|n| match n.trim() {
            "none" => 0,
            "bold" => flags::BOLD,
            "faint" => flags::FAINT,
            "italic" => flags::ITALIC,
            "underline" => 1 << flags::UL_SHIFT,
            "blink" => flags::BLINK,
            "inverse" => flags::INVERSE,
            "invisible" => flags::INVISIBLE,
            "strike" => flags::STRIKE,
            other => panic!("unknown attribute {other}"),
        })
        .fold(0, |a, b| a | b)
}

const STYLE_CHECKED: u16 = flags::BOLD
    | flags::FAINT
    | flags::ITALIC
    | flags::UL_MASK
    | flags::BLINK
    | flags::INVERSE
    | flags::INVISIBLE
    | flags::STRIKE;

fn parse(file: &str, text: &str) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut cur: Option<Case> = None;
    let mut in_screen = false;
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            in_screen = false;
            continue;
        }
        if let Some(name) = line.strip_prefix("== ") {
            cases.extend(cur.take());
            cur = Some(Case {
                file: file.to_string(),
                name: name.trim().to_string(),
                cols: 10,
                rows: 5,
                ..Default::default()
            });
            in_screen = false;
            continue;
        }
        let c = cur.as_mut().expect("a line before the first case");
        if in_screen {
            if let Some(row) = line.strip_prefix('|') {
                c.screen.as_mut().unwrap().push(row.trim_end().to_string());
                continue;
            }
            in_screen = false;
        }
        let (key, val) = line.split_once(':').expect("key: value");
        let val = val.strip_prefix(' ').unwrap_or(val);
        match key {
            "size" => {
                let (w, h) = val.split_once('x').unwrap();
                c.cols = w.trim().parse().unwrap();
                c.rows = h.trim().parse().unwrap();
            }
            "diverge" => c.diverge = Some(val.to_string()),
            "in" => c.input.extend(unescape(val)),
            "screen" => {
                c.screen = Some(Vec::new());
                in_screen = true;
            }
            "cursor" => {
                let (r, col) = val.split_once(',').unwrap();
                c.cursor = Some((r.trim().parse().unwrap(), col.trim().parse().unwrap()));
            }
            "attr" => {
                let mut p = val.splitn(3, ',');
                let r = p.next().unwrap().trim().parse().unwrap();
                let col = p.next().unwrap().trim().parse().unwrap();
                c.attrs.push((r, col, style_bits(p.next().unwrap())));
            }
            "reply" => c.reply.extend(unescape(val)),
            _ => panic!("{file}: unknown key {key}"),
        }
    }
    cases.extend(cur);
    cases
}

/// Every difference between the case and what Xiu did; empty when they agree.
fn run(c: &Case) -> Vec<String> {
    let mut t = Term::new(Config {
        cols: c.cols,
        rows: c.rows,
        kind: TabKind::Program,
        screen_checksums: true,
        ..Default::default()
    });
    t.advance(&c.input);
    let mut diffs = Vec::new();
    if let Some(want) = &c.screen {
        assert_eq!(want.len(), c.rows, "{}/{}: screen rows", c.file, c.name);
        let got: Vec<String> = t
            .screen_lines()
            .into_iter()
            .map(|l| l.trim_end().to_string())
            .collect();
        for (i, (w, g)) in want.iter().zip(&got).enumerate() {
            if w != g {
                diffs.push(format!("row {i}: want {w:?}, got {g:?}"));
            }
        }
    }
    if let Some(want) = c.cursor {
        let got = (t.cursor().row, t.cursor().col);
        if want != got {
            diffs.push(format!("cursor: want {want:?}, got {got:?}"));
        }
    }
    for &(r, col, want) in &c.attrs {
        let got = t.row_cells(r)[col].flags & STYLE_CHECKED;
        if got != want {
            diffs.push(format!("attr {r},{col}: want {want:#x}, got {got:#x}"));
        }
    }
    let got = t.take_replies();
    if got != c.reply {
        diffs.push(format!(
            "reply: want {:?}, got {:?}",
            String::from_utf8_lossy(&c.reply),
            String::from_utf8_lossy(&got)
        ));
    }
    diffs
}

fn load() -> Vec<Case> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vttest");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect();
    files.sort();
    let mut all = Vec::new();
    for f in files {
        let name = f.file_stem().unwrap().to_string_lossy().to_string();
        all.extend(parse(&name, &std::fs::read_to_string(&f).unwrap()));
    }
    all
}

#[test]
fn vttest_cases() {
    let cases = load();
    assert!(cases.len() >= 60, "only {} cases", cases.len());
    let mut failures = Vec::new();
    let (mut pass, mut diverge) = (0, 0);
    for c in &cases {
        let diffs = run(c);
        match (&c.diverge, diffs.is_empty()) {
            (None, true) => pass += 1,
            (None, false) => failures.push(format!("{}/{}: {}", c.file, c.name, diffs.join("; "))),
            (Some(_), false) => diverge += 1,
            (Some(why), true) => failures.push(format!(
                "{}/{}: marked diverge ({why}) but now agrees: drop the mark",
                c.file, c.name
            )),
        }
    }
    eprintln!(
        "vttest cases: {pass} pass, {diverge} diverge, {} fail",
        failures.len()
    );
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn fixture_parser() {
    let cs = parse(
        "t",
        "== a\nsize: 3x2\nin: x\\e[1;2H\\x41\nscreen:\n|xA\n|\ncursor: 0,2\nattr: 0,0,bold+inverse\nreply: \\e[0n\n",
    );
    assert_eq!(cs.len(), 1);
    let c = &cs[0];
    assert_eq!((c.cols, c.rows), (3, 2));
    assert_eq!(c.input, b"x\x1b[1;2HA");
    assert_eq!(
        c.screen.as_deref(),
        Some(&["xA".to_string(), String::new()][..])
    );
    assert_eq!(c.attrs, vec![(0, 0, flags::BOLD | flags::INVERSE)]);
    assert_eq!(c.reply, b"\x1b[0n");
}

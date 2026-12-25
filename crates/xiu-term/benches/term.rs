//! The emulator alone: an in-process bench on generated buffers, release build (`cargo bench -p
//! xiu-term`). It starts nothing and writes nothing; it prints one line a measure.

use std::time::Instant;

use xiu_term::testing::{Rng, structured};
use xiu_term::{Config, Term};

const COLS: usize = 240;
const ROWS: usize = 67;

fn term() -> Term {
    Term::new(Config {
        cols: COLS,
        rows: ROWS,
        ..Default::default()
    })
}

/// The best of `runs` passes over `buf`, in MB/s (10^6 bytes), each pass in 64 KiB reads as a pty gives them.
fn speed(buf: &[u8], runs: usize, reader: bool) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..runs {
        let mut t = term();
        let start = Instant::now();
        for chunk in buf.chunks(64 << 10) {
            if reader {
                t.advance(chunk);
            } else {
                t.advance_vte_only(chunk);
            }
        }
        best = best.min(start.elapsed().as_secs_f64());
        std::hint::black_box(&t);
    }
    buf.len() as f64 / best / 1e6
}

fn repeat_to(unit: &str, size: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(size + unit.len());
    while v.len() < size {
        v.extend_from_slice(unit.as_bytes());
    }
    v
}

fn ascii_lines(size: usize) -> Vec<u8> {
    let mut rng = Rng(1);
    let mut v = Vec::with_capacity(size + 200);
    while v.len() < size {
        let n = 20 + rng.below(140) as usize;
        for _ in 0..n {
            v.push(b' ' + (rng.below(95) as u8));
        }
        v.extend_from_slice(b"\r\n");
    }
    v
}

fn sgr_text(size: usize) -> Vec<u8> {
    let mut rng = Rng(2);
    let mut v = Vec::with_capacity(size + 200);
    while v.len() < size {
        let sgr = match rng.below(5) {
            0 => format!("\x1b[{}m", 30 + rng.below(8)),
            1 => format!("\x1b[38;5;{}m", rng.below(256)),
            2 => format!(
                "\x1b[38;2;{};{};{}m",
                rng.below(256),
                rng.below(256),
                rng.below(256)
            ),
            3 => "\x1b[1;4m".to_string(),
            _ => "\x1b[0m".to_string(),
        };
        v.extend_from_slice(sgr.as_bytes());
        for _ in 0..(2 + rng.below(5)) {
            v.push(b'a' + rng.below(26) as u8);
        }
        if rng.below(30) == 0 {
            v.extend_from_slice(b"\r\n");
        }
    }
    v
}

/// vtebench's dense cells: every cell addressed, with a colour, frame after frame.
fn dense_cells(size: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(size + 4096);
    let mut frame = 0usize;
    while v.len() < size {
        for r in 1..=ROWS {
            for c in 1..=COLS {
                let ch = (b'A' + ((r + c + frame) % 26) as u8) as char;
                v.extend_from_slice(
                    format!("\x1b[{r};{c}H\x1b[38;5;{}m{ch}", (r * c + frame) % 256).as_bytes(),
                );
            }
        }
        frame += 1;
    }
    v
}

fn cjk_emoji(size: usize) -> Vec<u8> {
    let words = [
        "修改文件",
        "日本語のテキスト",
        "한국어",
        "😀😃😄",
        "👩\u{200D}💻",
        "🇺🇸",
        "e\u{301}",
        "abc ",
    ];
    let mut rng = Rng(3);
    let mut v = Vec::with_capacity(size + 64);
    while v.len() < size {
        v.extend_from_slice(rng.pick(&words).as_bytes());
        if rng.below(12) == 0 {
            v.extend_from_slice(b"\r\n");
        }
    }
    v
}

fn main() {
    // `cargo test --benches` runs this once with no arguments of its own: keep that quick
    let quick = std::env::args().all(|a| a != "--bench");
    let size = if quick { 1 << 20 } else { 32 << 20 };
    let runs = if quick { 1 } else { 5 };
    println!(
        "xiu-term bench: {COLS} x {ROWS}, 64 KiB reads, best of {runs}, {} MiB a measure",
        size >> 20
    );
    // `cargo bench -p xiu-term -- screen`: the screen-wide sequences alone
    if std::env::args().any(|a| a == "screen") {
        screen_wide();
        return;
    }
    let ascii = ascii_lines(size);
    let ascii_speed = speed(&ascii, runs, true);
    println!("plain ASCII lines:          {ascii_speed:8.1} MB/s  (target >= 200)");
    // `cargo bench -p xiu-term -- ascii`: that measure alone, for trying a change
    if std::env::args().any(|a| a == "ascii") {
        return;
    }
    println!(
        "SGR every few characters:   {:8.1} MB/s  (target >= 80)",
        speed(&sgr_text(size), runs, true)
    );
    println!(
        "dense cells (vtebench's):   {:8.1} MB/s  (target >= 40)",
        speed(&dense_cells(size), runs, true)
    );
    println!(
        "CJK and emoji text:         {:8.1} MB/s  (target >= 50)",
        speed(&cjk_emoji(size), runs, true)
    );
    let without = speed(&ascii, runs, false);
    let cost = (without / ascii_speed - 1.0) * 100.0;
    println!(
        "the OSC reader's cost:      {cost:8.1} %     (ASCII lines, {without:.1} MB/s without it; target <= 5 %)"
    );
    let no_lf: Vec<u8> = ascii
        .iter()
        .map(|&b| if b == b'\n' { b'\r' } else { b })
        .collect();
    let printing = speed(&no_lf, runs, true);
    println!(
        "  the same, CR only:        {printing:8.1} MB/s  (printing alone: no line feeds, no scrolling)"
    );
    let mut rng = Rng(4);
    println!(
        "structured stream:          {:8.1} MB/s  (no target)",
        speed(&structured(&mut rng, size), runs, true)
    );
    let rep = repeat_to("x\x1b[65535b", 1 << 20);
    let start = Instant::now();
    let mut t = term();
    t.advance(&rep);
    println!(
        "1 MiB of CSI 65535 b:       {:8.1} ms     (REP clamped {} times; one read)",
        ms(start),
        t.counts().rep_clamped
    );
    // the worst case: every REP from the top-left corner, in 64 KiB reads
    let rep = repeat_to("\x1b[Hx\x1b[65535b", 1 << 20);
    let start = Instant::now();
    let mut t = term();
    for chunk in rep.chunks(64 << 10) {
        t.advance(chunk);
    }
    println!(
        "1 MiB of CSI H x CSI 65535 b: {:6.1} ms     (64 KiB reads; at most 100)",
        ms(start)
    );
    // the budget carried across reads, so reads of one sequence each cost what one read does
    for unit in ["x\x1b[65535b", "\x1b[Hx\x1b[65535b"] {
        let rep = repeat_to(unit, 1 << 20);
        let start = Instant::now();
        let mut t = term();
        for chunk in rep.chunks(unit.len()) {
            t.advance(chunk);
        }
        println!(
            "1 MiB of {:<20} {:6.1} ms     (reads of one sequence; question 3 (a))",
            if unit.starts_with('x') {
                "x CSI 65535 b:"
            } else {
                "CSI H x CSI 65535 b:"
            },
            ms(start)
        );
    }
    screen_wide();
    // a cluster table full of live clusters, then marks that each need a new one
    let mut t = term();
    t.advance(
        format!("e{}", "\u{301}".repeat(15))
            .repeat(COLS * 56)
            .as_bytes(),
    );
    let marks = format!("\x1b[62;1Ha{}", "\u{301}".repeat(20_000));
    let (scans, start) = (t.counts().cluster_scans, Instant::now());
    t.advance(marks.as_bytes());
    println!(
        "marks, cluster table full:  {:8.1} ms/MiB ({} scans for 20,000 marks)",
        ms(start) * (1 << 20) as f64 / marks.len() as f64,
        t.counts().cluster_scans - scans
    );
    let mut t = term();
    let fill: String = (0..xiu_term::tables::LINKS_MAX)
        .map(|i| format!("\x1b]8;;https://h/{i}\x07x"))
        .collect();
    t.advance(fill.as_bytes());
    let links: String = (0..20_000)
        .map(|i| format!("\x1b]8;;https://n/{i}\x07"))
        .collect();
    let (scans, start) = (t.counts().link_scans, Instant::now());
    t.advance(links.as_bytes());
    println!(
        "OSC 8, link table full:     {:8.1} ms/MiB ({} scans for 20,000 links)",
        ms(start) * (1 << 20) as f64 / links.len() as f64,
        t.counts().link_scans - scans
    );
    // memory per tab: the two screens' cells, then a full scrollback's bytes
    let t = term();
    let cells = 2 * COLS * ROWS * std::mem::size_of::<xiu_term::cell::Cell>();
    println!(
        "a tab's two screens:        {:8.2} MiB   (target <= 4 MiB plus its scrollback)",
        mib(cells)
    );
    let mut full = term();
    full.advance(&ascii_lines(16 << 20));
    let sb = full.scrollback();
    println!(
        "scrollback of {} rows:    {:8.2} MiB   ({} bytes a row; a full row of cells is {} bytes)",
        sb.len(),
        mib(sb.bytes()),
        sb.bytes() / sb.len().max(1),
        COLS * 16
    );
    let start = Instant::now();
    full.resize(COLS / 2, ROWS);
    let narrow = ms(start);
    let start = Instant::now();
    full.resize(COLS, ROWS);
    println!(
        "reflow with a full scrollback: {narrow:.1} ms narrower, {:.1} ms wider (no target)",
        ms(start)
    );
    std::hint::black_box(t);
}

/// The screen-wide sequences, each 1 MiB in 64 KiB reads (REP's lines above for scale). They share REP's work budget,
/// and erasing or scrolling a row costs the cells written in it. `cargo bench -p xiu-term -- screen`: these alone.
fn screen_wide() {
    for (label, unit) in SCREEN_WIDE {
        let stream = repeat_to(unit, 1 << 20);
        let start = Instant::now();
        let mut t = term();
        for chunk in stream.chunks(64 << 10) {
            t.advance(chunk);
        }
        let c = t.counts();
        println!(
            "1 MiB of {label:<20} {:6.1} ms     (64 KiB reads; work clamped {}, {} rows evicted; <= 100)",
            ms(start),
            c.work_clamped,
            c.scrollback_evicted
        );
    }
}

/// The screen-wide sequences, each with its bench label; and the background changed between erases, RIS, DECSTR and
/// insert mode.
const SCREEN_WIDE: [(&str, &str); 24] = [
    ("ESC # 8 (DECALN):", "\x1b#8"),
    ("CSI H CSI J (ED 0):", "\x1b[H\x1b[J"),
    ("CSI 2 J (ED 2):", "\x1b[2J"),
    ("ESC # 8 CSI 2 J:", "\x1b#8\x1b[2J"),
    ("CSI 65535 S (SU):", "\x1b[65535S"),
    ("ESC # 8 CSI 65535 S:", "\x1b#8\x1b[65535S"),
    ("CSI 65535 T (SD):", "\x1b[65535T"),
    ("CSI H CSI 65535 L:", "\x1b[H\x1b[65535L"),
    ("CSI 41 m CSI 2 J:", "\x1b[41m\x1b[2J"),
    ("ED 2, bg alternating:", "\x1b[41m\x1b[2J\x1b[42m\x1b[2J"),
    (
        "ED 0, bg alternating:",
        "\x1b[H\x1b[41m\x1b[J\x1b[42m\x1b[J",
    ),
    (
        "ED 1, bg alternating:",
        "\x1b[999;999H\x1b[41m\x1b[1J\x1b[42m\x1b[1J",
    ),
    (
        "ED 2, truecolor alt.:",
        "\x1b[48;2;1;2;3m\x1b[2J\x1b[48;2;1;2;4m\x1b[2J",
    ),
    (
        "1049, bg alternating:",
        "\x1b[41m\x1b[?1049h\x1b[42m\x1b[?1049l",
    ),
    (
        "SU, bg alternating:",
        "\x1b[41m\x1b[65535S\x1b[42m\x1b[65535S",
    ),
    (
        "SD, bg alternating:",
        "\x1b[41m\x1b[65535T\x1b[42m\x1b[65535T",
    ),
    (
        "IL, bg alternating:",
        "\x1b[H\x1b[41m\x1b[65535L\x1b[42m\x1b[65535L",
    ),
    ("EL 2, bg alternating:", "\x1b[41m\x1b[2K\x1b[42m\x1b[2K"),
    ("ESC c (RIS):", "\x1bc"),
    ("x ESC c (print, RIS):", "x\x1bc"),
    ("1049 x, RIS:", "\x1b[?1049hx\x1bc"),
    ("CSI ! p (DECSTR):", "\x1b[!p"),
    (
        "IRM on, printing:",
        "\x1b[4h\x1b[Hxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
    ),
    ("DECALN, ED 2 with bg:", "\x1b#8\x1b[41m\x1b[2J\x1b[0m"),
];

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e3
}

fn mib(bytes: usize) -> f64 {
    bytes as f64 / (1 << 20) as f64
}

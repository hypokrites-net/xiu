//! Interleaved paired terminal passes, including allocation of trace blocks.
use std::{hint::black_box, time::Instant};
use xiu_term::{Config, Term};
fn pass(input: &[u8], active: bool) -> f64 {
    xiu_perf::pause(!active);
    let mut term = Term::new(Config {
        cols: 120,
        rows: 40,
        ..Default::default()
    });
    let clock = Instant::now();
    for buf in input.chunks(64 * 1024) {
        xiu_perf::counter("pty.read.bytes", buf.len() as u64);
        term.advance(buf);
    }
    black_box(&term);
    clock.elapsed().as_secs_f64()
}
fn main() {
    let input =
        b"\x1b[32mterminal output\x1b[0m 0123456789abcdef0123456789abcdef\r\n".repeat(32_768);
    xiu_perf::start().unwrap();
    pass(&input, false);
    pass(&input, true);
    let mut ratios = Vec::new();
    for i in 0..32 {
        let first = pass(&input, i % 2 == 0);
        let second = pass(&input, i % 2 != 0);
        ratios.push(if i % 2 == 0 {
            first / second
        } else {
            second / first
        });
    }
    ratios.sort_by(f64::total_cmp);
    let overhead = ((ratios[15] + ratios[16]) / 2. - 1.) * 100.;
    println!("32 paired passes, 64 KiB reads, median enabled overhead {overhead:.3}%");
    assert!(overhead < 2., "exceeds 2% target");
}

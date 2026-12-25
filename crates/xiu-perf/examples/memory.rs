//! The process's resident memory over sessions opened, filled past the app's own limits, resized and closed again.
//! Opens no window and ends by itself, in failure when it holds more than PERF.md's limits.
//!
//! `cargo run --locked --release -p xiu-perf --example memory`, with `-- 20` for twenty sessions instead of six.
#[path = "../tests/cycle/mod.rs"]
mod cycle;
use cycle::{Limits, Window};
use xiu_term::scrollback::{BYTES_MAX, ROWS_MAX, TOTAL_MAX};

/// Ten tabs of the widest lines hold more than the shared limit lets them keep.
const LIMITS: Limits = Limits {
    tabs: 10,
    lines: ROWS_MAX,
    tab_bytes: BYTES_MAX,
    shared_bytes: TOTAL_MAX,
};
const CYCLES: usize = 6;
const MIB: u64 = 1 << 20;
/// About a fifth above the measured runs in PERF.md.
const PEAK: u64 = if cfg!(windows) { 448 } else { 640 } * MIB;
const SETTLED: u64 = 64 * MIB;

fn main() -> Result<(), String> {
    let rss = || xiu_perf::rss().ok_or("this system's resident memory is not known here");
    let mib = |bytes: u64| bytes as f64 / MIB as f64;
    println!("started: {:.1} MiB", mib(rss()?.now));
    let cycles = match std::env::args().nth(1) {
        Some(n) => n.parse().map_err(|_| "how many sessions?")?,
        None => CYCLES,
    };
    let mut window = Window::open();
    println!("window: {:.1} MiB", mib(rss()?.now));
    println!("cycle  peak MiB  settled MiB  history MiB  counted MiB  atlas MiB");
    for cycle in 0..cycles {
        let (mut history, mut counted) = (0, 0);
        let mut peak = 0;
        window.session(cycle, LIMITS, |_, level| {
            history = history.max(level.shared as u64);
            counted = counted.max(level.main_memory() as u64);
            peak = peak.max(xiu_perf::rss().map_or(0, |r| r.now));
        });
        println!(
            "{cycle:5}  {:8.1}  {:11.1}  {:11.1}  {:11.1}  {:9.1}",
            mib(peak),
            mib(rss()?.now),
            mib(history),
            mib(counted),
            mib(window.atlas().textures as u64),
        );
    }
    let end = rss()?;
    println!("process peak: {:.1} MiB", mib(end.peak));
    if end.peak > PEAK || end.now > SETTLED {
        return Err(format!(
            "over the limits of {} MiB at the peak and {} MiB settled",
            PEAK / MIB,
            SETTLED / MIB
        ));
    }
    Ok(())
}

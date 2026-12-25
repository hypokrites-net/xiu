//! One bounded, process-wide recording. Threads reserve independent blocks,
//! publishing individual samples so even a still-running worker can be read.
use std::{
    cell::Cell,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

pub mod input;
mod trace;
pub use trace::{Calibration, Check, Workload, create_unique, finish, finish_to, summary};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static START: OnceLock<Instant> = OnceLock::new();
const BLOCK: usize = 1024;
type Block = Box<[OnceLock<Event>]>;
static BLOCKS: [OnceLock<Block>; 512] = [const { OnceLock::new() }; 512];
static NEXT: AtomicUsize = AtomicUsize::new(0);
static THREAD: AtomicUsize = AtomicUsize::new(1);
static DROPPED: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static CURSOR: Cell<usize> = const {Cell::new(0)};
    static ID: usize = THREAD.fetch_add(1,Ordering::Relaxed);
}

#[derive(Clone, Copy)]
struct Event {
    name: &'static str,
    tid: usize,
    ns: u64,
    duration: Option<u64>,
    value: u64,
}

/// Call once from a native entry point before starting workers.
pub fn start() -> std::io::Result<()> {
    START.set(Instant::now()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "one recording per process",
        )
    })?;
    ACTIVE.store(true, Ordering::Release);
    memory();
    Ok(())
}

#[inline(always)]
pub fn enabled() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Pause or resume a recording between measured intervals.
pub fn pause(paused: bool) {
    assert!(START.get().is_some());
    ACTIVE.store(!paused, Ordering::Release);
}

fn now() -> u64 {
    // The relaxed gate does not publish the clock. Synchronize on the OnceLock.
    START.wait().elapsed().as_nanos() as u64
}

fn record(name: &'static str, ns: u64, duration: Option<u64>, value: u64) {
    CURSOR.with(|cursor| {
        let mut index = cursor.get();
        if index.is_multiple_of(BLOCK) {
            let block = NEXT.fetch_add(1, Ordering::Relaxed);
            if block >= BLOCKS.len() {
                DROPPED.fetch_add(1, Ordering::Relaxed);
                return;
            }
            index = block * BLOCK;
            BLOCKS[block].get_or_init(|| (0..BLOCK).map(|_| OnceLock::new()).collect());
        }
        let slot = &BLOCKS[index / BLOCK].get().unwrap()[index % BLOCK];
        slot.get_or_init(|| Event {
            name,
            tid: ID.with(|id| *id),
            ns,
            duration,
            value,
        });
        cursor.set(index + 1);
    })
}

/// A gauge or delta. Each series also has a value histogram in the summary.
#[inline]
pub fn counter(name: &'static str, value: u64) {
    if enabled() {
        record(name, now(), None, value)
    }
}

#[must_use]
pub struct Span(&'static str, Option<u64>);
#[inline]
pub fn span(name: &'static str) -> Span {
    Span(name, mark())
}
#[inline]
pub fn mark() -> Option<u64> {
    enabled().then(now)
}
#[inline]
pub fn since(name: &'static str, begin: Option<u64>) {
    if let Some(ns) = begin {
        record(name, ns, Some(now() - ns), 0)
    }
}
impl Drop for Span {
    #[inline]
    fn drop(&mut self) {
        since(self.0, self.1)
    }
}

pub fn memory() {
    if enabled()
        && let Some(rss) = rss()
    {
        counter("rss.bytes", rss.now);
    }
}

/// This process's resident memory in bytes.
#[derive(Clone, Copy, Debug)]
pub struct Rss {
    pub now: u64,
    /// The most there has been since the process began.
    pub peak: u64,
}

/// None where the system has no answer this crate knows to ask for.
pub fn rss() -> Option<Rss> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let bytes = |name: &str| {
            let line = status.lines().find_map(|l| l.strip_prefix(name))?;
            let kb: u64 = line.split_whitespace().next()?.parse().ok()?;
            Some(kb * 1024)
        };
        Some(Rss {
            now: bytes("VmRSS:")?,
            peak: bytes("VmHWM:")?,
        })
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        };
        let mut info = PROCESS_MEMORY_COUNTERS::default();
        // SAFETY: the pseudo handle is valid for this process and info is writable for cb bytes.
        let read = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut info,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            )
        };
        (read != 0).then_some(Rss {
            now: info.WorkingSetSize as u64,
            peak: info.PeakWorkingSetSize as u64,
        })
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    None
}

//! Sessions opened and closed again leave no memory behind, and stay within their limits while open. One test in a
//! process of its own: it counts every byte the process allocates.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

mod cycle;
use cycle::{Level, Limits, Window};
use xiu_term::Memory;
use xiu_term::tables::{CLUSTER_BYTES_MAX, CLUSTERS_MAX, LINK_BYTES_MAX, LINKS_MAX};

static LIVE: AtomicUsize = AtomicUsize::new(0);
struct Count;
// SAFETY: all requests are forwarded unchanged to the same system allocator.
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size(), Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static GLOBAL: Count = Count;

/// Small limits, so that every kind of line reaches them. The measured figures at the app's limits are in PERF.md.
const LIMITS: Limits = Limits {
    tabs: 3,
    lines: 550,
    tab_bytes: 512 << 10,
    shared_bytes: 1280 << 10,
};
/// From measured runs: 3 MiB of pages, and closed sessions within 64 bytes of each other.
const ATLAS: usize = 4 << 20;
const DRIFT: usize = 16 << 10;
/// The tables' own caps, and 20 bytes for each of a cluster table's at most 65,536 places, 40 for a link's 4,096.
const CLUSTERS: usize = CLUSTER_BYTES_MAX + CLUSTERS_MAX * 20;
const LINKS: usize = LINK_BYTES_MAX + LINKS_MAX * 40;
/// A tab beside its counted parts: allocations of a few bytes rounded up, its palettes and queues.
const TAB_REST: usize = 128 << 10;

#[test]
fn sessions_stay_within_their_limits_and_leave_nothing_behind() {
    let mut window = Window::open();
    // two to warm up: caches with a limit fill, the atlas gets its pages
    let mut settled = 0;
    for cycle in 0..4 {
        let mut last = Level::default();
        let (mut full, mut most) = (false, 0);
        window.session(cycle, LIMITS, |step, level| {
            let at = format!("cycle {cycle}, {step}: {level:?}");
            let live = LIVE.load(Relaxed);
            let tabs = level.tabs;
            assert!(tabs.history <= LIMITS.shared_bytes, "{at}");
            assert_eq!(tabs.history, level.shared, "{at}");
            assert!(tabs.clusters <= LIMITS.tabs * CLUSTERS, "{at}");
            assert!(tabs.links <= LIMITS.tabs * LINKS, "{at}");
            assert!(level.atlas.textures <= ATLAS, "{at}");
            assert!(level.atlas.bitmaps <= level.atlas.textures, "{at}");
            full |= tabs.history > LIMITS.shared_bytes * 9 / 10;
            most = most.max(live);
            if cycle >= 2 {
                // the counters miss nothing that grows with use
                let counted = level.main_memory() - last.atlas.bitmaps.min(level.atlas.bitmaps);
                assert!(
                    live <= settled + counted + LIMITS.tabs * TAB_REST,
                    "{live} live over {settled}, {at}"
                );
            }
            last = level;
        });
        assert!(full, "cycle {cycle} reached the shared limit");
        assert_eq!(last.tabs, Memory::default(), "cycle {cycle} closed");
        assert_eq!(last.shared, 0);
        let live = LIVE.load(Relaxed);
        println!(
            "cycle {cycle}: at most {most} bytes, closed {live}, {:?}",
            last.atlas
        );
        if cycle >= 2 {
            assert!(
                live.abs_diff(settled) <= DRIFT,
                "cycle {cycle} closed at {live} bytes, the one before at {settled}"
            );
        }
        settled = live;
    }
}

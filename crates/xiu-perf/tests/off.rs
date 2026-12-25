use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
struct Count;
thread_local! {static ALLOCS:Cell<usize>=const{Cell::new(0)};}
// SAFETY: all requests are forwarded unchanged to the same system allocator.
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.set(ALLOCS.get() + 1);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static GLOBAL: Count = Count;

#[test]
fn export_before_start_returns_an_error_without_creating_a_file() {
    let path = std::env::temp_dir().join(format!("xiu-off-{}.json", std::process::id()));
    assert!(xiu_perf::finish(&path, "off").is_err());
    assert!(!path.exists());
}

#[test]
fn disabled_from_first_call_allocates_nothing() {
    ALLOCS.set(0);
    for _ in 0..1000 {
        let _guard = xiu_perf::span("test");
        xiu_perf::counter("bytes", 1);
        xiu_perf::memory();
        assert!(xiu_perf::mark().is_none());
    }
    assert_eq!(ALLOCS.get(), 0);
}

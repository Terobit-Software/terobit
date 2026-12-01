//! a global allocator that records the largest single allocation each run
//! asks for. libFuzzer's `-malloc_limit_mb` needs a sanitizer's malloc hooks,
//! and these targets run with `-s none` (ASan breaks Bevy's link on macOS), so
//! the cap is enforced here instead. requests `try_reserve` would refuse count
//! too: asking is the bug, whether or not the allocator says yes

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

/// the most one allocation may ask for in a run. the largest legitimate one
/// is a `MAX_CHUNK_SIZE` (16 MiB) chunk's decompress buffer, plus one byte
pub const CAP: usize = 24 * 1024 * 1024;

static LARGEST: AtomicUsize = AtomicUsize::new(0);

struct Tracking;

// SAFETY: every call goes straight to `System`; recording the size doesn't
// touch the memory
unsafe impl GlobalAlloc for Tracking {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller's layout, unchanged
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller's layout, unchanged
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `System` with this layout
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LARGEST.fetch_max(new_size, Ordering::Relaxed);
        // SAFETY: `ptr` came from `System` with this layout
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Tracking = Tracking;

/// runs `f` and panics if any single allocation during it passed `CAP`
pub fn capped(f: impl FnOnce()) {
    LARGEST.store(0, Ordering::Relaxed);
    f();
    let largest = LARGEST.load(Ordering::Relaxed);
    assert!(largest <= CAP, "a run asked for {largest} bytes at once, the cap is {CAP}");
}

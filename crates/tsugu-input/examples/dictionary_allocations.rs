//! Single-threaded measurement worker for tests/dictionary_allocations.py.
//! Counting applies only to this executable. Never use this allocator in the IME.
#![deny(unsafe_op_in_unsafe_fn)]
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    io::{self, BufRead},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
use tsugu_input::Dictionary;

struct Counter;

#[global_allocator]
static ALLOCATOR: Counter = Counter;
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static REALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

// SAFETY: Every operation delegates directly to System with the original
// arguments and pointer provenance. The counters cannot allocate or unwind.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Relaxed);
        BYTES.fetch_add(layout.size(), Relaxed);
        // SAFETY: The caller supplied a valid nonzero allocation layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Relaxed);
        BYTES.fetch_add(layout.size(), Relaxed);
        // SAFETY: Same layout contract as alloc, with zero initialization.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        REALLOCATIONS.fetch_add(1, Relaxed);
        BYTES.fetch_add(size, Relaxed);
        // SAFETY: System owns the allocation. Forward the unchanged old
        // layout, valid new size and original pointer exactly once.
        unsafe { System.realloc(ptr, layout, size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: Every allocation came from System with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn counters() -> [usize; 3] {
    [
        ALLOCATIONS.load(Relaxed),
        REALLOCATIONS.load(Relaxed),
        BYTES.load(Relaxed),
    ]
}

fn main() -> io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let dict = Dictionary::open(path)?;
    let rows = io::stdin().lock().lines().collect::<io::Result<Vec<_>>>()?;
    if rows.is_empty() || rows.iter().any(String::is_empty) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for n in [1, 8, 16] {
        // Decode all touched rows first. Each subsequent convert still builds
        // a fresh lattice and returns owned candidates.
        let reference: Vec<_> = rows.iter().map(|s| dict.convert(s, n)).collect();
        for pass in 1..=3 {
            let mut totals = [0usize; 3];
            for (text, expected) in rows.iter().zip(&reference) {
                let start = counters();
                let actual = black_box(dict.convert(black_box(text), n));
                let end = counters();
                assert!(
                    !actual.is_empty() && actual == *expected,
                    "candidate order changed"
                );
                for i in 0..3 {
                    totals[i] += end[i].wrapping_sub(start[i]);
                }
            }
            let [allocs, reallocs, bytes] = totals;
            println!("{n} {pass} {allocs} {reallocs} {bytes}");
        }
    }
    Ok(())
}

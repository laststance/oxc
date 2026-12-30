//! Tells whether the recorded cases notice the mutant that `ESLINT_PARITY_MUTANT` turns on.
//!
//! `mutants.mjs` starts it once per mutant with the case files of the rules that run the changed code.
//! It stops at the first file with a difference and exits with 1. An exit code of 0 means that no
//! test noticed the mutant.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    env,
    path::Path,
    process::{abort, exit},
    sync::atomic::{AtomicUsize, Ordering},
};

use oxc_linter::eslint_parity::case::check_recorded_cases;

/// A mutant can make a loop that never ends and fills the memory of the machine.
const MEMORY_LIMIT: usize = 3 << 30;

struct LimitedAllocator;

static ALLOCATED: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to the system allocator with the same arguments
#[expect(clippy::undocumented_unsafe_blocks, reason = "the comment above covers all of them")]
unsafe impl GlobalAlloc for LimitedAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed) > MEMORY_LIMIT {
            abort();
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        ALLOCATED.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: LimitedAllocator = LimitedAllocator;

fn main() {
    // A panic is one way to notice a mutant, so its text is of no use
    std::panic::set_hook(Box::new(|_| {}));
    for file in env::args().skip(1) {
        let is_equal =
            std::panic::catch_unwind(|| check_recorded_cases(Path::new(&file), None).is_ok());
        if !is_equal.unwrap_or(false) {
            exit(1);
        }
    }
}

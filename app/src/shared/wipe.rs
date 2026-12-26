//! Memory is wiped before it goes back to the system, so that a typed
//! password does not stay behind in it: the toolkit holds copies (the text
//! field, its undo list, the event's text) that this program cannot reach.

use std::alloc::{GlobalAlloc, Layout, System};

pub struct Wiping;

// SAFETY: every call goes to the system allocator with the same arguments.
// `realloc` is the trait's own: a new block, a copy and `dealloc`, so the old
// block is wiped too.
unsafe impl GlobalAlloc for Wiping {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's promise about `layout` holds.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as above.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` is a block of `layout.size()` bytes that is given up.
        unsafe {
            ptr.write_bytes(0, layout.size());
            // Keeps the compiler from dropping the write before the free.
            std::hint::black_box(ptr);
            System.dealloc(ptr, layout);
        }
    }
}

//! Memory is wiped before it goes back to the system, so that a typed
//! password does not stay behind in it: the toolkit holds copies (the text
//! field, its undo list, the event's text) that this program cannot reach.

use std::alloc::{GlobalAlloc, Layout, System};
use std::mem::MaybeUninit;

#[derive(Debug)]
pub(crate) struct Wiping;

/// A plain fill, fast in a release build, and a barrier so that the compiler
/// may not drop it. The bytes need not have been written before.
fn wipe_slice(bytes: &mut [MaybeUninit<u8>]) {
    bytes.fill(MaybeUninit::new(0));
    zeroize::optimization_barrier(bytes);
}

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
        if layout.size() > 0 {
            // SAFETY: `ptr` is a block of `layout.size()` bytes that is given
            // up, so nothing else reads or writes it. Some may be unwritten,
            // hence `MaybeUninit`.
            wipe_slice(unsafe { std::slice::from_raw_parts_mut(ptr.cast(), layout.size()) });
        }
        // SAFETY: the caller's promise about `ptr` and `layout` holds.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_is_zeroed() {
        let mut bytes = [MaybeUninit::new(0xAA_u8); 100];
        wipe_slice(&mut bytes);
        // SAFETY: every byte was written.
        assert!(bytes.iter().all(|b| unsafe { b.assume_init() } == 0));
    }
}

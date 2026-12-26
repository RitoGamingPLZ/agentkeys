//! The allocator's settings, for both programs that stay open.

/// Make glibc give memory back. By default it keeps a heap for each thread,
/// and after one large block was freed it stops returning blocks of that size.
pub(crate) fn keep_memory_small() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: plain settings of the allocator, before any other thread.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
    }
}

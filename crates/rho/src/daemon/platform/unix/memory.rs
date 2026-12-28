//! Handing memory the daemon freed back to the system.

/// Asks the allocator to return the memory it holds free to the system.
/// glibc keeps freed memory in its arenas for reuse, so after a session
/// with a long transcript unloads, its pages stay resident although nothing
/// uses them. Other allocators return large blocks themselves, so this does
/// nothing elsewhere.
pub(crate) fn release_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim takes no pointers and only rearranges glibc's own
    // free lists, which are locked while it runs.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Caps glibc's memory arenas at one for each core and at 64, on a machine
/// with more than 8 cores. Each arena keeps the memory freed in it, and glibc
/// before 2.44 allows 8 for each core. From 2.44 on it allows one, so a
/// higher cap would raise its limit.
/// Call it before any other thread starts: glibc settles on its own limit
/// once a few arenas exist. A limit the user may have set stays.
pub(crate) fn limit_memory_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if let Ok(cores @ 9..) = std::thread::available_parallelism().map(usize::from) {
        if ["MALLOC_ARENA_MAX", "GLIBC_TUNABLES"]
            .iter()
            .all(|name| std::env::var_os(name).is_none())
        {
            // SAFETY: mallopt takes no pointers and only sets a number.
            unsafe {
                libc::mallopt(libc::M_ARENA_MAX, cores.min(64) as libc::c_int);
            }
        }
    }
}

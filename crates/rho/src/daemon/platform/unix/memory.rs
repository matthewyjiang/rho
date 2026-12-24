//! Handing memory the daemon freed back to the system.

/// The size from which glibc serves an allocation from a mapping of its
/// own, which it unmaps on free: glibc's own starting value.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const MMAP_THRESHOLD: libc::c_int = 128 * 1024;

/// Keeps glibc from holding large freed blocks for good, unless the
/// daemon's environment sets glibc's mmap threshold itself.
///
/// glibc serves an allocation above its mmap threshold from a mapping of
/// its own, and returns it to the system on free. But each time it frees
/// such a block, it raises the threshold to that block's size, up to
/// 32 MiB, and the size an arena's free top may reach before glibc trims it
/// to twice that. A daemon that read one large transcript then serves
/// every block up to that size from its arenas, of which glibc makes one
/// per thread, up to eight per core, and each keeps what it freed: on a
/// 192-core host, 286 arenas held 5 GB free against 2.5 GB in use.
/// Setting the threshold turns that adjustment off, so a transcript read,
/// a tool's output, or a request body goes back to the system once freed.
pub(crate) fn limit_retained_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        if threshold_set_by_environment(
            std::env::var_os("MALLOC_MMAP_THRESHOLD_").as_deref(),
            std::env::var_os("GLIBC_TUNABLES").as_deref(),
        ) {
            return;
        }
        // SAFETY: mallopt takes no pointers and sets glibc's own malloc
        // parameters under its lock; the value is within the range it takes.
        unsafe {
            libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD);
        }
    }
}

/// Whether `mmap_threshold`, the value of `MALLOC_MMAP_THRESHOLD_`, or
/// `tunables`, that of `GLIBC_TUNABLES`, sets glibc's mmap threshold, which
/// then is the person's to choose.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn threshold_set_by_environment(
    mmap_threshold: Option<&std::ffi::OsStr>,
    tunables: Option<&std::ffi::OsStr>,
) -> bool {
    mmap_threshold.is_some()
        || tunables.is_some_and(|tunables| {
            tunables
                .to_string_lossy()
                .split(':')
                .any(|tunable| tunable.starts_with("glibc.malloc.mmap_threshold="))
        })
}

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

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
#[path = "memory_tests.rs"]
mod tests;

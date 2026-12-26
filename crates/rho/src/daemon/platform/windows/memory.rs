//! Handing memory the daemon freed back to the system.

/// Does nothing: the Windows heap returns large freed blocks itself.
pub(crate) fn limit_retained_memory() {}

/// Does nothing: Windows has no counterpart to the glibc trim the daemon
/// asks for on Linux.
pub(crate) fn release_freed_memory() {}

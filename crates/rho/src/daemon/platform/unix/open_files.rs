//! How many files the daemon may have open.

use std::io;

/// The open files the daemon asks for, or its hard limit if that is lower.
///
/// Receipt (2026-12-22, Linux): each running subagent holds 3 open files. At
/// the common soft limit of 1,024, 332 of 512 started and the daemon then
/// exited; raised, 1,000 ran on 3,027. This is room for some 20,000, and few
/// enough that a program that closes every possible descriptor as it starts
/// stays quick.
#[cfg(not(target_os = "macos"))]
const OPEN_FILES: libc::rlim_t = 65_536;
/// macOS refuses a soft limit above its `OPEN_MAX`, whatever the hard one
/// says (setrlimit(2)).
#[cfg(target_os = "macos")]
const OPEN_FILES: libc::rlim_t = 10_240;

/// Raises this process's soft limit on open files to [`OPEN_FILES`], as far
/// as the hard limit lets it; a higher one stays. The processes it starts
/// inherit it.
pub(crate) fn raise_open_file_limit() -> io::Result<()> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid rlimit for the call to fill in.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let wanted = OPEN_FILES.min(limit.rlim_max);
    if limit.rlim_cur >= wanted {
        return Ok(());
    }
    limit.rlim_cur = wanted;
    // SAFETY: `limit` is a valid rlimit, which the call only reads.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

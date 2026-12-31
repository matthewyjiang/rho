//! How many files a process that runs agents or serves clients may have open.

use std::io;

/// The open files asked for, or its hard limit if that is lower.
///
/// Receipt (2026-12-22, Linux): each running subagent holds 3 open files,
/// so 512 do not fit the common soft limit of 1,024. This is room for some
/// 20,000, and few enough that a program that closes every possible
/// descriptor as it starts stays quick.
#[cfg(not(target_os = "macos"))]
const OPEN_FILES: libc::rlim_t = 65_536;
/// macOS refuses a soft limit above its `OPEN_MAX`, whatever the hard one
/// says (setrlimit(2)).
#[cfg(target_os = "macos")]
const OPEN_FILES: libc::rlim_t = 10_240;

/// Raises this process's soft limit on open files to [`OPEN_FILES`], as far
/// as the hard limit lets it; a higher one stays. Logs a warning when the
/// limit stays lower than that. The processes it starts inherit it.
pub fn raise_open_file_limit() {
    match raised() {
        Ok(limit) if limit < OPEN_FILES => {
            tracing::warn!(target: "rho_coding_agent::daemon::platform::unix::open_files",
                limit,
                wanted = OPEN_FILES,
                "the hard limit on open files is low; many agents or connections at once may run out"
            )
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(target: "rho_coding_agent::daemon::platform::unix::open_files",
                %error,
                "could not raise the limit on open files; many agents or connections at once may run out"
            )
        }
    }
}

/// Raises the limit; returns the soft one now in force.
fn raised() -> io::Result<libc::rlim_t> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid rlimit for the call to fill in.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let wanted = OPEN_FILES.min(limit.rlim_max);
    if limit.rlim_cur < wanted {
        limit.rlim_cur = wanted;
        // SAFETY: `limit` is a valid rlimit, which the call only reads.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(limit.rlim_cur)
}

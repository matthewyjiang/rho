//! The two anonymous pipes of `--remote-debugging-pipe`, and how the browser
//! receives its ends.
//!
//! - **Unix:** the browser reads CDP from fd 3 and writes to fd 4.
//! - **Windows:** the browser gets inheritable handles and their values in
//!   `--remote-debugging-io-pipes=<read>,<write>` (Chromium's
//!   `content_switches.cc`), so `std::process::Command` can pass them.
//!
//! rho's ends are never inheritable (`std::io::pipe` creates them
//! close-on-exec on Unix and non-inheritable on Windows), so no other child of
//! the daemon keeps the browser's input open after rho is gone.

use std::io::{self, PipeReader, PipeWriter};
use tokio::process::{Child, Command};

/// rho's ends: what the browser writes, and what it reads.
pub(crate) struct OurEnds {
    pub(crate) from_browser: PipeReader,
    pub(crate) to_browser: PipeWriter,
}

/// The browser's ends, until [`BrowserEnds::spawn`] hands them to the
/// browser and drops rho's copies.
pub(crate) struct BrowserEnds {
    #[cfg(unix)]
    read: std::os::fd::OwnedFd,
    #[cfg(unix)]
    write: std::os::fd::OwnedFd,
    #[cfg(windows)]
    read: std::os::windows::io::OwnedHandle,
    #[cfg(windows)]
    write: std::os::windows::io::OwnedHandle,
}

pub(crate) fn create() -> io::Result<(OurEnds, BrowserEnds)> {
    let (browser_read, to_browser) = io::pipe()?;
    let (from_browser, browser_write) = io::pipe()?;
    let ours = OurEnds {
        from_browser,
        to_browser,
    };
    Ok((ours, BrowserEnds::new(browser_read, browser_write)?))
}

impl BrowserEnds {
    /// Spawns the browser with these ends, then drops rho's copies, so the
    /// browser holds the only ones.
    pub(crate) fn spawn(self, command: &mut Command) -> io::Result<Child> {
        self.pass_to(command)?;
        command.spawn()
    }
}

#[cfg(unix)]
impl BrowserEnds {
    fn new(read: PipeReader, write: PipeWriter) -> io::Result<Self> {
        Ok(Self {
            read: above_browser_fds(read.into())?,
            write: above_browser_fds(write.into())?,
        })
    }

    /// Makes the browser's ends its fds 3 and 4.
    fn pass_to(&self, command: &mut Command) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let (read, write) = (self.read.as_raw_fd(), self.write.as_raw_fd());
        // SAFETY: the closure runs in the forked child before exec and only
        // calls dup2, which is async-signal-safe. Both source fds are above 4
        // (`above_browser_fds`), so the first dup2 cannot overwrite the second
        // source. dup2 clears close-on-exec on the new fds, so they survive
        // exec while the originals close.
        //
        // If fd 3 or 4 was free in the parent, std may have put the pipe that
        // reports a failed exec there, and dup2 replaces it in the child. A
        // failed exec then looks like a child that exited at once, which
        // `Browser::launch` reports as `LaunchError::Exited`. In the daemon,
        // the Tokio runtime holds the low fds.
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(read, 3) == -1 || libc::dup2(write, 4) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(())
    }
}

/// Moves a close-on-exec fd above 4, so moving the browser's ends onto fds 3
/// and 4 cannot clobber either of them.
#[cfg(unix)]
fn above_browser_fds(fd: std::os::fd::OwnedFd) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: F_DUPFD_CLOEXEC returns a new fd that nothing else owns, or -1.
    let moved = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5) };
    if moved == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `moved` is a fresh, open fd owned by nothing else.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(moved) })
}

#[cfg(windows)]
impl BrowserEnds {
    fn new(read: PipeReader, write: PipeWriter) -> io::Result<Self> {
        Ok(Self {
            read: read.into(),
            write: write.into(),
        })
    }

    /// Makes the browser's handles inheritable and names them on its command
    /// line. `std::process::Command` lets the child inherit every inheritable
    /// handle, these two included. They become inheritable only here, just
    /// before the spawn, and close just after it.
    ///
    /// Another child spawned in that window inherits them too. That keeps
    /// rho's read end, and the thread reading it, open after the browser
    /// exits, until that child exits; the browser's exit still closes the
    /// connection.
    fn pass_to(&self, command: &mut Command) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        inheritable(&self.read)?;
        inheritable(&self.write)?;
        let read = self.read.as_raw_handle() as usize;
        let write = self.write.as_raw_handle() as usize;
        command.arg(format!("--remote-debugging-io-pipes={read},{write}"));
        Ok(())
    }
}

#[cfg(windows)]
fn inheritable(handle: &std::os::windows::io::OwnedHandle) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    // SAFETY: the handle is open and owned by `handle` for the whole call.
    let ok = unsafe {
        SetHandleInformation(
            handle.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

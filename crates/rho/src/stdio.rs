//! Process standard-stream helpers.

use std::{
    io::IsTerminal,
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
};

/// Whether a TUI holds the terminal, also while it lends it to an editor or
/// a login.
static TUI_DRAWS: AtomicBool = AtomicBool::new(false);

/// Says whether a TUI draws on the terminal from now on, as it takes the
/// terminal and gives it back.
pub(crate) fn set_tui_draws(draws: bool) {
    TUI_DRAWS.store(draws, Ordering::Relaxed);
}

/// Warns on stderr, or in the log while a TUI draws on the terminal, where
/// the text would land on top of its frame.
pub(crate) fn warn(warning: &str) {
    if TUI_DRAWS.load(Ordering::Relaxed) {
        tracing::warn!("{warning}");
    } else {
        eprintln!("warning: {warning}");
    }
}

/// Whether stdin is a terminal, probed once per process.
///
/// Call this instead of `std::io::stdin().is_terminal()`. On Windows that
/// probe asks a pipe for its name, and the query waits behind any pending
/// synchronous read on the same handle. `rho acp` keeps such a read open on
/// stdin for its whole life, so probing during a session hung `session/new`.
/// `rho acp` primes the cache before its transport reads stdin, and stdin's
/// kind never changes afterwards.
pub(crate) fn stdin_is_terminal() -> bool {
    static STDIN_IS_TERMINAL: OnceLock<bool> = OnceLock::new();
    *STDIN_IS_TERMINAL.get_or_init(|| std::io::stdin().is_terminal())
}

/// Whether stdin is a terminal this process may read: one it runs in the
/// foreground of. A background job that reads its terminal is stopped, so a
/// command that only takes input when someone can type it asks this first.
/// Windows has no background jobs, so there any terminal counts.
pub(crate) fn stdin_is_foreground_terminal() -> bool {
    if !stdin_is_terminal() {
        return false;
    }
    #[cfg(unix)]
    {
        // SAFETY: both only read the calling process's state; `tcgetpgrp`
        // takes any descriptor and reports an error as -1.
        unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) == libc::getpgrp() }
    }
    #[cfg(not(unix))]
    true
}

/// Makes reads of stdin return at once until dropped. The flag belongs to the
/// open terminal, which stdout usually shares, so writes are affected too.
#[cfg(unix)]
pub(crate) struct NonblockingStdin {
    flags: libc::c_int,
}

#[cfg(unix)]
impl NonblockingStdin {
    pub(crate) fn acquire() -> std::io::Result<Self> {
        // SAFETY: these `fcntl` commands take no pointers.
        let flags = unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_GETFL) };
        if flags < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let set =
            unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_SETFL, flags | libc::O_NONBLOCK) };
        if set < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self { flags })
    }
}

#[cfg(unix)]
impl Drop for NonblockingStdin {
    fn drop(&mut self) {
        // SAFETY: as in `acquire`.
        let _ = unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_SETFL, self.flags) };
    }
}

/// True when stdin is a pipe, socket, or redirected file rather than a TTY or
/// null device.
///
/// Automation uses this so `rho run` can reject redirected stdin unless
/// `--stdin` is set, without forcing the flag for terminal or `/dev/null` input.
pub(crate) fn stdin_is_redirected() -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;

        // Inspect stdin's open file description directly. `/dev/fd/0` metadata
        // is unreliable on macOS CI, which made piped `rho run` input look like
        // a terminal/null device and skip the `--stdin` guard.
        let fd = std::io::stdin().as_raw_fd();
        // SAFETY: `libc::stat` is a plain POD out-parameter, and `fstat` only
        // reads the borrowed stdin descriptor for the duration of the call.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut stat) } != 0 {
            return false;
        }
        let mode = stat.st_mode & libc::S_IFMT;
        mode == libc::S_IFIFO || mode == libc::S_IFREG || mode == libc::S_IFSOCK
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Storage::FileSystem::{GetFileType, FILE_TYPE_DISK, FILE_TYPE_PIPE, FILE_TYPE_REMOTE},
            System::Console::{GetStdHandle, STD_INPUT_HANDLE},
        };

        // SAFETY: GetStdHandle/GetFileType read the process standard handle type
        // without retaining the handle beyond this call.
        unsafe {
            let handle = GetStdHandle(STD_INPUT_HANDLE);
            matches!(
                GetFileType(handle),
                FILE_TYPE_PIPE | FILE_TYPE_DISK | FILE_TYPE_REMOTE
            )
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

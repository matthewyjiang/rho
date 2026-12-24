//! Unix session isolation shared by shell tools and the application host.
//!
//! Internal cross-crate support for Rho, not a supported downstream API.

use std::os::unix::process::CommandExt;

/// Start the child with no controlling terminal, as the leader of its own
/// process group.
///
/// Use for every child that must not interact with the host terminal. The
/// child's process group id is its pid, so `kill(-pid, ..)` still reaches its
/// descendants.
///
/// A child that shares the host's controlling terminal can take the terminal's
/// foreground group (an interactive shell does), which stops the TUI with
/// SIGTTIN on its next read. Without a controlling terminal, the child cannot do
/// that or change terminal modes, and opening `/dev/tty` fails fast with ENXIO
/// instead of stopping the child until its timeout.
///
/// A host with a controlling terminal, such as the TUI, starts the child in a
/// new session, which leaves the terminal behind. That needs a `pre_exec`
/// hook, so std forks the host to start the child. A host without one, such
/// as the daemon, has no terminal to leave: its session has none, and a child
/// that is not a session leader cannot acquire one. A new process group is
/// then enough, and std starts it with `posix_spawn`. Forking copies the whole
/// address space's page tables while the host's other threads wait, which in a
/// daemon of several GB took about 25 ms a child against 0.5 ms for
/// `posix_spawn`, and a daemon starts a child for every git call and shell
/// command its sessions run.
pub fn start_new_session(command: &mut std::process::Command) {
    if !has_controlling_terminal() {
        command.process_group(0);
        return;
    }
    // SAFETY: the hook only calls `setsid`, which is async-signal-safe and does
    // not allocate, as required between fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Whether this process has a controlling terminal: `/dev/tty` opens, or
/// fails for another reason than ENXIO, the one that says there is none.
/// Asked at each start, since a process can gain or lose its terminal.
fn has_controlling_terminal() -> bool {
    // SAFETY: a NUL-terminated path; `O_NOCTTY` keeps the open from making
    // a terminal this process's, and the descriptor is closed at once.
    let fd = unsafe {
        libc::open(
            c"/dev/tty".as_ptr(),
            libc::O_RDONLY | libc::O_NOCTTY | libc::O_CLOEXEC,
        )
    };
    if fd >= 0 {
        // SAFETY: `fd` was opened above and is not used again.
        unsafe { libc::close(fd) };
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ENXIO)
}

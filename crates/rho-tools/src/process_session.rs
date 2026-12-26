//! Unix session isolation shared by shell tools and the application host.
//!
//! Internal cross-crate support for Rho, not a supported downstream API.

use std::{
    ffi::{CString, OsStr},
    fs::File,
    io::{ErrorKind, Read},
    os::unix::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
};

/// Start the child with no controlling terminal, as the leader of its own
/// process group.
///
/// Use for every child that must not interact with the host terminal. The
/// child's process group id is its pid, so `kill(-pid, ..)` still reaches its
/// descendants, but for those that moved to another group, which
/// [`process_tree`](crate::process_tree) finds.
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
/// command its sessions run. std forks too for a bare program name when the
/// child's `PATH` differs from this process's, as when its environment is
/// cleared; [`program_on_path`] finds such a program first.
///
/// Without a session of its own, the child is in the host's session, so a
/// job-control stop it receives, such as SIGTSTP, stops it as it would any
/// process, where an orphaned new session's leader ignored it.
pub fn start_new_session(command: &mut std::process::Command) {
    if !has_controlling_terminal() {
        command.process_group(0);
        return;
    }
    start_in_own_session(command);
}

/// Start the child as the leader of a session of its own, so that it outlives
/// the end of a tool that started this process ([`crate::process_tree`]). This
/// always forks, where [`start_new_session`] may not have to.
pub fn start_in_own_session(command: &mut std::process::Command) {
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

/// Where the child's `execvp` would find `program` on `path`, the `PATH` it
/// will run with, or the default search path when it has none; relative
/// entries count from `cwd`, the folder it will run in.
///
/// For a program in none of the folders searched, its place in the last:
/// starting that fails with the error the child's search would end with,
/// where starting the bare name would fork first. `None` for a program that
/// names a folder, which needs no search, and for one the child's `execvp`
/// must judge: a match it may not run, or may have to run with `sh`
/// (`starts_without_execvp`). Unlike `execvp`, it does not go on to a later
/// entry when the program it found has no interpreter to run it.
///
/// std looks a bare name up itself, with `posix_spawn`, only on this
/// process's `PATH`: for a child whose environment sets or clears `PATH` it
/// forks, so the child's exec searches the child's. Starting the program
/// this finds, under its own name as `arg0`, keeps the search the child's
/// and the start a `posix_spawn` (see [`start_new_session`]).
pub fn program_on_path(program: &OsStr, path: Option<&OsStr>, cwd: &Path) -> Option<PathBuf> {
    if program.is_empty() || program.as_bytes().contains(&b'/') {
        return None;
    }
    // glibc's and the BSDs' `execvp` with no `PATH`.
    let path = path.unwrap_or(OsStr::new(if cfg!(target_os = "linux") {
        "/bin:/usr/bin"
    } else {
        "/usr/bin:/bin"
    }));
    let mut last = None;
    let mut missing = true;
    for dir in path.as_bytes().split(|byte| *byte == b':') {
        // An empty entry is the working folder, as for the shell.
        let candidate = cwd.join(OsStr::from_bytes(dir)).join(program);
        if is_executable_file(&candidate) {
            return starts_without_execvp(&candidate).then_some(candidate);
        }
        // Anything else, such as a file that may not be run, can make the
        // child's search end with another error.
        missing &= candidate
            .metadata()
            .is_err_and(|error| error.kind() == ErrorKind::NotFound);
        last = Some(candidate);
    }
    last.filter(|_| missing)
}

/// Whether the kernel starts `path` by itself, as a `#!` script or a native
/// binary. The child's `execvp` runs a script without `#!` with `sh`, so
/// anything else, or a file this process cannot read, is left to it: that
/// costs a fork rather than a failed start.
///
/// Reads the file's first 4 bytes, which the start itself reads next.
fn starts_without_execvp(path: &Path) -> bool {
    let mut magic = [0; 4];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && matches!(
            &magic,
            [b'#', b'!', ..]
                | b"\x7fELF"
                // Mach-O, 64-bit and universal.
                | [0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe]
        )
}

/// Whether `path` is a regular file this process may execute, as `execvp`
/// takes a candidate: `access(X_OK)` checks with the real ids, as it does.
fn is_executable_file(path: &Path) -> bool {
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: a NUL-terminated path, read and not kept.
    let executable = unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } == 0;
    executable && path.metadata().is_ok_and(|metadata| metadata.is_file())
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell, ffi::OsStr, fs, os::unix::fs::PermissionsExt, path::Path, process::Command,
    };

    use super::program_on_path;

    fn program(dir: &Path, name: &str, mode: u32) {
        let path = dir.join(name);
        fs::write(&path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }

    // Covers: a bare program the child's `PATH` finds is not found, or found
    // where the child's exec would not find it, so the daemon either forks
    // to start it or starts another program than the child would; or one
    // that is there but may not run is taken for a missing one.
    // Owner: process start lookup.
    #[test]
    fn finds_a_program_as_the_childs_exec_would() {
        let root = tempfile::tempdir().unwrap();
        let (first, second, cwd) = (
            root.path().join("a"),
            root.path().join("b"),
            root.path().join("w"),
        );
        for dir in [&first, &second, &cwd] {
            fs::create_dir(dir).unwrap();
        }
        program(&first, "tool", 0o644); // not executable: skipped
        program(&second, "tool", 0o755);
        program(&first, "locked", 0o644);
        program(&cwd, "here", 0o755);
        // Without `#!`, only the child's `execvp` starts it, with `sh`.
        program(&second, "plain", 0o755);
        fs::write(second.join("plain"), "echo plain\n").unwrap();
        fs::create_dir(first.join("folder")).unwrap(); // a folder: skipped
        program(&second, "folder", 0o755);
        let path = format!("{}:{}", first.display(), second.display());

        for (name, path, expected) in [
            ("tool", Some(path.as_str()), Some(second.join("tool"))),
            ("folder", Some(path.as_str()), Some(second.join("folder"))),
            ("missing", Some(path.as_str()), Some(second.join("missing"))),
            ("locked", Some(path.as_str()), None),
            ("plain", Some(path.as_str()), None),
            // An empty entry is the child's working folder.
            ("here", Some(":"), Some(cwd.join("here"))),
            ("here", Some(path.as_str()), Some(second.join("here"))),
            // A name with a folder needs no search.
            ("./here", Some(":"), None),
            ("", Some(path.as_str()), None),
        ] {
            assert_eq!(
                program_on_path(name.as_ref(), path.map(AsRef::as_ref), &cwd),
                expected,
                "{name} on {path:?}"
            );
        }
        // No `PATH` at all searches the default, which has `sh`.
        let sh = program_on_path("sh".as_ref(), None, &cwd).expect("sh on the default path");
        assert!(sh.is_absolute() && sh.ends_with("sh"), "{}", sh.display());
    }

    thread_local! {
        static FORKS: Cell<usize> = const { Cell::new(0) };
    }

    extern "C" fn count_fork() {
        FORKS.with(|forks| forks.set(forks.get() + 1));
    }

    // Covers: a program that is not installed forks the daemon to find out,
    // or fails to start with another error than the child's search gives.
    // Owner: process start lookup.
    #[test]
    fn a_missing_program_fails_as_the_childs_search_would_without_a_fork() {
        // SAFETY: the handler only counts, on the thread that forks.
        assert_eq!(
            unsafe { libc::pthread_atfork(Some(count_fork), None, None) },
            0
        );
        let root = tempfile::tempdir().unwrap();
        let start = |program: &OsStr| {
            let before = FORKS.get();
            let error = Command::new(program)
                .env("PATH", root.path())
                .current_dir(root.path())
                .spawn()
                .unwrap_err();
            (error.raw_os_error(), FORKS.get() - before)
        };

        let searched_by_child = start("missing".as_ref());
        let found = program_on_path(
            "missing".as_ref(),
            Some(root.path().as_os_str()),
            root.path(),
        );
        let searched_first = start(found.expect("its place").as_os_str());

        assert_eq!(
            (searched_by_child, searched_first),
            ((Some(libc::ENOENT), 1), (Some(libc::ENOENT), 0))
        );
    }
}

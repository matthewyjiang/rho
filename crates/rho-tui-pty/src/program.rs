//! Programs a test puts in place and then runs.
//!
//! A child process writes them. A file this process holds open for writing
//! is inherited by any child a concurrent test forks meanwhile, until that
//! child runs its own program, and Linux refuses to run a file that is open
//! for writing (`ETXTBSY`, "Text file busy").

use std::path::Path;

/// Whether a test process still runs. A killed grandchild can remain a
/// zombie until its new parent reaps it.
#[cfg(unix)]
pub fn process_is_running(pid: libc::pid_t) -> bool {
    // On macOS getpgid looks up live processes only, unlike kill(pid, 0).
    // SAFETY: getpgid takes a plain process ID.
    if unsafe { libc::getpgid(pid) } == -1 {
        return false;
    }
    // Linux still reports a zombie's process group.
    if !cfg!(target_os = "linux") {
        return true;
    }
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(") ")
            .is_none_or(|(_, fields)| !fields.starts_with("Z ")),
        Err(error) => {
            error.kind() != std::io::ErrorKind::NotFound
                && error.raw_os_error() != Some(libc::ESRCH)
        }
    }
}

/// Writes `script` to `path` and makes it executable.
#[cfg(unix)]
pub fn write_program(path: &Path, script: &str) {
    let written = std::process::Command::new("/bin/sh")
        .args(["-c", r#"printf '%s' "$1" > "$2" && chmod +x "$2""#, "sh"])
        .arg(script)
        .arg(path)
        .status()
        .unwrap();
    assert!(written.success(), "writing {}", path.display());
}

/// Copies the program at `from` to `to`.
pub fn copy_program(from: &Path, to: &Path) {
    #[cfg(unix)]
    {
        let copied = std::process::Command::new("/bin/cp")
            .args([from, to])
            .status()
            .unwrap();
        assert!(copied.success(), "copying to {}", to.display());
    }
    #[cfg(windows)]
    std::fs::copy(from, to).unwrap();
}

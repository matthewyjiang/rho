use std::{
    env,
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

/// Finds a bare executable name on this process's `PATH` without spawning
/// it; see [`find_on`].
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    find_on(program, env::var_os("PATH").as_deref())
}

/// Finds a bare executable name on `path`, a `PATH`-style list such as a
/// daemon session's client's (#1659), without spawning it: the first of
/// [`candidates_on`] that is an executable file. No `path` finds nothing.
pub fn find_on(program: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    candidates_on(program, path).find(|candidate| is_executable_file(candidate))
}

pub(crate) fn is_bare(program: &str) -> bool {
    let mut components = Path::new(program).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

/// Where a bare executable name may be on `path`, in search order, whether
/// or not the files exist. Anything but a bare name has no candidates, and
/// neither does a missing `path`.
///
/// Relative entries are skipped ([`search_folders`]).
///
/// On Windows, a bare name may omit only the `.exe` extension, matching
/// `std::process::Command`. Shell-only `PATHEXT` entries such as `.cmd` and
/// `.bat` must be named explicitly.
pub fn candidates_on<'a>(
    program: &'a str,
    path: Option<&'a OsStr>,
) -> impl Iterator<Item = PathBuf> + 'a {
    path.filter(|_| is_bare(program))
        .into_iter()
        .flat_map(search_folders)
        .map(move |directory| executable_path(&directory, program))
}

/// The folders `path` names, a `PATH`-style list, in order, but for its
/// relative entries, such as the empty or `.` entries a client's `PATH` may
/// carry: they would resolve against this process's working directory,
/// which for a daemon is not the client's (#1659).
pub fn search_folders(path: &OsStr) -> impl Iterator<Item = PathBuf> + '_ {
    env::split_paths(path).filter(|directory| directory.is_absolute())
}

#[cfg(windows)]
fn executable_path(directory: &Path, program: &str) -> PathBuf {
    let mut path = directory.join(program);
    if !program.contains('.') {
        path.set_extension("exe");
    }
    path
}

#[cfg(not(windows))]
fn executable_path(directory: &Path, program: &str) -> PathBuf {
    directory.join(program)
}

/// Whether `path` is a file this process may run.
#[cfg(unix)]
pub fn is_executable_file(path: &Path) -> bool {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    if !path.is_file() {
        return false;
    }
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is a live, NUL-terminated C string. `faccessat` does not
    // retain the pointer. `AT_EACCESS` checks access with effective IDs.
    unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
}

#[cfg(not(unix))]
pub fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

#[cfg(all(test, unix))]
pub(crate) use rho_tui_pty::write_program;

#[cfg(test)]
#[path = "executable_tests.rs"]
mod tests;

/// The path this process was started from, as the daemon watches it:
/// `argv[0]` when it names one, made absolute, as a service manager's
/// `ExecStart` or a re-execution does, so a symlink an installer switches
/// stays the path; otherwise the binary the OS reports, which on Linux
/// reads `/…/rho (deleted)` once an upgrade replaced it.
pub fn started_path() -> std::io::Result<PathBuf> {
    match std::env::args_os().next().map(PathBuf::from) {
        Some(path) if path.components().count() > 1 => std::path::absolute(path),
        _ => std::env::current_exe(),
    }
}

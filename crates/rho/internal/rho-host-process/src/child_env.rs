//! Sanitized base environment for host-spawned children.
//!
//! Children that must not inherit provider credentials or ambient secrets start
//! from this fixed base set. Callers add their own allowlists and overlays on
//! top. Hooks and MCP stdio share this contract so the two cannot drift.

use anyhow::bail;
use rho_protocol::ClientEnvironment;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

/// Variables every sanitized child receives, on every platform.
#[cfg(unix)]
const BASE_NAMES: &[&str] = &["PATH", "HOME", "LANG", "LC_ALL", "LC_CTYPE", "TZ"];

/// Windows equivalents. `SystemRoot` and `ComSpec` are required by the loader
/// and by most interpreters; the rest keep path and locale behavior sane.
#[cfg(windows)]
const BASE_NAMES: &[&str] = &[
    "PATH",
    "SystemRoot",
    "SystemDrive",
    "ComSpec",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
];

// Together they locate the daemon serving the session (see [`apply_base`]).
const RHO_HOME_NAME: &str = "RHO_HOME";
const RUNTIME_DIR_NAME: &str = "XDG_RUNTIME_DIR";

/// A nested rho uses the serving daemon's runtime root without changing
/// XDG_RUNTIME_DIR for the rest of the command.
pub const DAEMON_RUNTIME_ENV: &str = "RHO_DAEMON_RUNTIME_DIR";

/// An empty override selects the home fallback even when the client has a runtime directory.
pub fn daemon_runtime_root(env: impl Fn(&str) -> Option<OsString>) -> Option<OsString> {
    env(DAEMON_RUNTIME_ENV).or_else(|| env(RUNTIME_DIR_NAME))
}

/// Names [`apply_base`] may give a child, part of the hook spawn contract
/// that diagnostics print before a project is trusted.
pub fn base_names() -> impl Iterator<Item = &'static str> {
    BASE_NAMES
        .iter()
        .copied()
        .chain([RHO_HOME_NAME, RUNTIME_DIR_NAME])
}

/// Creates `rho_home`, private to this user, if it is missing, then returns
/// its canonical path, which is what the daemon takes.
///
/// Every spelling of one home (relative, a trailing slash, `//`, `.`, `..`, a
/// symlink) shares the home's one lock, so it must also name the same socket.
/// Canonicalizing only after the home exists keeps that true for a daemon
/// that creates its home, and keeps two relative homes in different
/// directories apart.
pub fn real_home(rho_home: &Path) -> io::Result<PathBuf> {
    rho_atomic_file::create_private_dir(rho_home)?;
    std::fs::canonicalize(rho_home)
}

/// This process's rho home, as the daemon's spawner pins it: canonical, so
/// it names the same directory from a child's working directory, and created
/// first when it is missing. `None` when it does not resolve; only a nested
/// `rho` reads it, so that keeps no child from starting.
pub fn rho_home() -> Option<PathBuf> {
    rho_other_agents::paths::rho_dir()
        .ok()
        .and_then(|home| real_home(&home).ok())
}

/// Clears the child environment and installs only the base names that `read`
/// finds, such as a session's (see [`rho_other_agents::ambient::Ambient`]).
/// A base name `read` does not find is absent from the child, never invented.
///
/// Then sets `RHO_HOME` to `rho_home` (callers pass [`rho_home`]; `None`
/// leaves it unset) and passes on the `XDG_RUNTIME_DIR` `read` finds, which
/// together locate the daemon serving the session, so a nested `rho` reaches
/// it rather than the daemon of the default home or runtime directory. A
/// client whose `XDG_RUNTIME_DIR` differs from the daemon's could not have
/// reached it, so the session's is the daemon's.
pub fn apply_base<F>(command: &mut tokio::process::Command, rho_home: Option<&Path>, mut read: F)
where
    F: FnMut(&str) -> Option<OsString>,
{
    command.env_clear();
    for name in BASE_NAMES.iter().copied().chain([RUNTIME_DIR_NAME]) {
        if let Some(value) = read(name) {
            command.env(name, value);
        }
    }
    if let Some(rho_home) = rho_home {
        command.env(RHO_HOME_NAME, rho_home);
    }
}

/// Drop named variables using the same comparison as the client environment.
pub fn without_names(environment: ClientEnvironment, excluded: &[&str]) -> ClientEnvironment {
    environment
        .into_iter()
        .filter(|(name, _)| {
            !excluded
                .iter()
                .any(|key| rho_other_agents::client_variables::same_name(name, key))
        })
        .collect()
}

/// The child variable names set by literal and forwarded environment entries.
#[derive(Default)]
pub struct ChildVariables(Vec<String>);

impl ChildVariables {
    pub fn validate(
        env: &BTreeMap<String, String>,
        env_from_env: &BTreeMap<String, String>,
    ) -> anyhow::Result<Self> {
        let mut child_names = ChildVariables::default();
        for (name, value) in env {
            validate_process_env_name(name, "env")?;
            validate_process_env_value(value, name)?;
            if !child_names.insert(name) {
                bail!("stdio env repeats child variable `{name}`");
            }
        }
        for (name, source) in env_from_env {
            validate_process_env_name(name, "env_from_env")?;
            validate_process_env_name(source, "env_from_env source")?;
            if !child_names.insert(name) {
                bail!("stdio env repeats child variable `{name}` across env and env_from_env");
            }
        }
        Ok(child_names)
    }

    /// Adds `name`; `false` when a name already added sets the same variable.
    pub fn insert(&mut self, name: &str) -> bool {
        if self.0.iter().any(|seen| same_variable(seen, name)) {
            return false;
        }
        self.0.push(name.to_owned());
        true
    }
}

/// Whether `left` and `right` name one variable of a child process.
#[cfg(not(windows))]
fn same_variable(left: &str, right: &str) -> bool {
    left == right
}

/// Whether `left` and `right` name one variable of a child process: on
/// Windows, whether its ordinal case-insensitive comparison, which matches
/// environment names, finds them equal.
#[cfg(windows)]
fn same_variable(left: &str, right: &str) -> bool {
    use windows_sys::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};

    let left: Vec<u16> = left.encode_utf16().collect();
    let right: Vec<u16> = right.encode_utf16().collect();
    let (Ok(left_len), Ok(right_len)) = (i32::try_from(left.len()), i32::try_from(right.len()))
    else {
        return left == right;
    };
    // SAFETY: each pointer and length describe a buffer that outlives the
    // call, and the function only reads them.
    let compared = unsafe {
        CompareStringOrdinal(
            left.as_ptr(),
            left_len,
            right.as_ptr(),
            right_len,
            /*bIgnoreCase*/ 1,
        )
    };
    compared == CSTR_EQUAL
}

fn validate_process_env_name(name: &str, field: &str) -> anyhow::Result<()> {
    if name.is_empty() {
        bail!("stdio {field} variable name must not be empty");
    }
    if name.contains('=') {
        bail!("stdio {field} variable name must not contain '='");
    }
    if name.contains('\0') {
        bail!("stdio {field} variable name must not contain NUL");
    }
    Ok(())
}

fn validate_process_env_value(value: &str, name: &str) -> anyhow::Result<()> {
    if value.contains('\0') {
        bail!("stdio env value for `{name}` must not contain NUL");
    }
    Ok(())
}

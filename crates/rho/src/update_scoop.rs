//! What rho knows of Scoop: the commands that update a Scoop install, and,
//! for the daemon's update of a user's Scoop install on Windows, whether
//! Scoop can update rho now and how to run it.
//!
//! Scoop skips an app while any process runs from the app's folder
//! (`test_running_process` in Scoop's `lib/install.ps1`, matching
//! `apps\<app>\*`), and still exits successfully. The daemon runs from its
//! own copy, but an open `rho` session, the bridge (`rho daemon serve`), or
//! a daemon run from Scoop's folder by hand each hold it, so the daemon
//! looks before it runs anything, and names what holds the folder.

use std::path::{Path, PathBuf};

#[cfg(windows)]
use crate::installation::normalized_scoop_path;
use crate::installation::{scoop_current, ScoopInstallScope};

/// Whether Scoop can update rho in its folder now, as the daemon's update
/// finds it before it runs anything ([`folder`]). Only a Scoop install on
/// Windows asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScoopFolder {
    /// Scoop's own script is where rho looks, and no process runs from
    /// Scoop's rho folder.
    Free,
    /// A process runs from Scoop's rho folder, which makes Scoop skip rho
    /// (as an open `rho` session, the bridge, or a daemon run from there
    /// by hand), or rho cannot tell, as when Scoop's script is not where
    /// rho looks.
    Blocked,
}

/// The command a person runs to update rho in `scope`: [`steps`], one
/// `scoop` command each, in order.
pub(super) fn command_display(scope: ScoopInstallScope) -> String {
    steps(scope)
        .map(|step| format!("scoop {}", step.join(" ")))
        .join("; ")
}

/// The Scoop commands that update rho in `scope`, each as the arguments
/// to `scoop`: first `update`, which refreshes Scoop and its buckets so a
/// just-published release is visible even when Scoop's own outdated check
/// (every 3 hours) would still skip a bucket sync, then the update of rho.
pub(super) fn steps(scope: ScoopInstallScope) -> [&'static [&'static str]; 2] {
    match scope {
        ScoopInstallScope::User => [&["update"], &["update", super::SCOOP_PACKAGE]],
        ScoopInstallScope::Global => [&["update"], &["update", "-g", super::SCOOP_PACKAGE]],
    }
}

/// Whether Scoop can update rho in the Scoop folder `root` now: `Err` says
/// what keeps it from doing so, for a person to close or fix.
#[cfg(windows)]
pub(super) fn folder(root: &Path) -> Result<(), String> {
    let script = script(root);
    if !script.is_file() {
        return Err(format!(
            "Scoop's own script is not at {}, in the Scoop folder that holds rho",
            script.display()
        ));
    }
    let app = root.join("apps").join(super::SCOOP_PACKAGE);
    let holding = processes_under(&app)?;
    if holding.is_empty() {
        return Ok(());
    }
    let named = holding
        .iter()
        .map(|(pid, path)| format!("{} (pid {pid})", path.display()))
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "Scoop skips rho while a program runs from {}: {named}. Close it, or update in a terminal once it exits",
        app.display()
    ))
}

/// Off Windows Scoop is never run, so nothing holds its folder.
#[cfg(not(windows))]
pub(super) fn folder(_root: &Path) -> Result<(), String> {
    Ok(())
}

/// Scoop's own script in the Scoop folder `root`, which finds that folder
/// from where it is when `SCOOP` is unset (`$scoopdir` in Scoop's
/// `lib/core.ps1`).
#[cfg(windows)]
pub(super) fn script(root: &Path) -> PathBuf {
    scoop_current(root, "scoop").join("bin").join("scoop.ps1")
}

/// The rho Scoop runs from the Scoop folder `root`.
pub(super) fn current_rho(root: &Path) -> PathBuf {
    scoop_current(root, super::SCOOP_PACKAGE).join(format!("rho{}", std::env::consts::EXE_SUFFIX))
}

/// The arguments PowerShell runs Scoop's `script` with to do `step`: as
/// Scoop's own `scoop.cmd` shim runs it, but non-interactive, so a prompt
/// fails rather than waits for a person who is not there.
#[cfg(windows)]
pub(super) fn powershell_args(script: &Path, step: &[&str]) -> Vec<std::ffi::OsString> {
    use std::ffi::OsString;

    [
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Unrestricted",
        "-File",
    ]
    .into_iter()
    .map(OsString::from)
    .chain([script.as_os_str().to_owned()])
    .chain(step.iter().map(OsString::from))
    .collect()
}

/// The processes this user can see whose executable is under `dir`, by pid
/// and path, as Scoop compares them: by path, ignoring case. Fails when the
/// processes cannot be listed, which leaves the folder's state unknown.
#[cfg(windows)]
fn processes_under(dir: &Path) -> Result<Vec<(u32, PathBuf)>, String> {
    use std::os::windows::ffi::OsStringExt as _;

    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    };

    // The longest path Windows names, an extended-length one, in UTF-16
    // units with its terminator (Naming Files, Paths, and Namespaces).
    const IMAGE_NAME_MAX_UNITS: usize = 32_768;

    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
    let prefix = format!(
        "{}/",
        normalized_scoop_path(&canonical.to_string_lossy()).trim_end_matches('/')
    );
    let image = |pid: u32| -> Option<PathBuf> {
        // SAFETY: the call takes no pointers.
        let process = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION,
                /*bInheritHandle*/ 0,
                pid,
            )
        };
        if process.is_null() {
            // Gone, or another user's, which Scoop's own check cannot
            // see either.
            return None;
        }
        let mut name = vec![0_u16; IMAGE_NAME_MAX_UNITS];
        let mut length = u32::try_from(name.len()).unwrap_or(u32::MAX);
        // SAFETY: `name` holds `length` u16s, which the call fills and
        // shortens `length` to; `process` is open and closed once, after.
        let named = unsafe {
            let named = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                name.as_mut_ptr(),
                &mut length,
            );
            CloseHandle(process);
            named
        };
        (named != 0).then(|| {
            name.truncate(length as usize);
            PathBuf::from(std::ffi::OsString::from_wide(&name))
        })
    };

    // SAFETY: the call takes no pointers.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(format!(
            "could not list the running programs to see whether one runs from {}: {}",
            dir.display(),
            std::io::Error::last_os_error()
        ));
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: `entry` is a PROCESSENTRY32W whose `dwSize` names its size,
    // as the calls require; `snapshot` is open and closed once, after.
    let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) } != 0;
    while more {
        if let Some(path) = image(entry.th32ProcessID) {
            if normalized_scoop_path(&path.to_string_lossy()).starts_with(&prefix) {
                found.push((entry.th32ProcessID, path));
            }
        }
        more = unsafe { Process32NextW(snapshot, &raw mut entry) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
    Ok(found)
}

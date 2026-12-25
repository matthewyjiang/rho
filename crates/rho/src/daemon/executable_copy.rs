//! Copies of the rho executable for a daemon or its bridge to run instead of
//! the installed file, so no process runs from the installation directory.
//! Scoop refuses to update an app while a process runs from the app's
//! directory, so without one the daemon or the bridge would block every
//! `scoop update`.
//!
//! Each role's copies live in a directory of their own, which holds nothing
//! else (`DaemonPaths::copies_dir`, `DaemonPaths::bridge_copies_dir`). Each
//! copy's name comes from the length and modification time of the file it
//! copies, so starting from the same install again reuses its copy, and an
//! update gets a new one. Each time a copy is staged, the others are
//! removed. A copy that a process still runs may resist removal, as Windows
//! refuses to delete a running program's file; a later start removes it.

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use super::platform;

/// Returns the path of a copy of `executable` in `dir`, copying it there
/// first unless a copy of the file as it is now is already there, and
/// removes every other file in `dir`.
pub(crate) fn stage(executable: &Path, dir: &Path) -> io::Result<PathBuf> {
    let name = copy_name(executable)?;
    let copy = dir.join(&name);
    platform::create_private_dir(dir)?;
    if !copy.try_exists()? {
        // Copied under another name first, so `copy` never names a partial
        // file that a later start would trust.
        let partial = dir.join(format!(".partial-{}", std::process::id()));
        let staged = fs::copy(executable, &partial).and_then(|_| fs::rename(&partial, &copy));
        if let Err(error) = staged {
            let _ = fs::remove_file(&partial);
            // Another process staged the same copy meanwhile, as two bridges
            // upgrading together do; Windows refuses to rename over it once
            // it runs.
            if !copy.try_exists().unwrap_or(false) {
                return Err(error);
            }
        }
    }
    remove_others(dir, &name);
    Ok(copy)
}

/// Whether `executable` is one of the copies in `copies`, the directory
/// a daemon or a bridge runs copies of rho from ([`super::RunFrom::Copy`]).
pub(crate) fn is_copy(executable: &Path, copies: &Path) -> bool {
    let dir = |path: &Path| fs::canonicalize(path).ok();
    let copies = dir(copies);
    copies.is_some() && executable.parent().and_then(dir) == copies
}

/// Whether `image`, a process's executable, is a rho: `rho` itself, also one
/// an update moved aside as `rho.old-…` while it ran, or one of the copies in
/// `copies`.
pub(crate) fn runs_rho(image: &Path, copies: &Path) -> bool {
    let named_rho = image.file_name().is_some_and(|name| {
        let name = name.to_string_lossy();
        let program = name.split_once('.').map_or(&*name, |(program, _)| program);
        program.eq_ignore_ascii_case("rho")
    });
    named_rho || is_copy(image, copies)
}

/// `rho-<length>-<modified ns>`, keeping `executable`'s extension.
fn copy_name(executable: &Path) -> io::Result<OsString> {
    let metadata = fs::metadata(executable)?;
    // Signed, so distinct modification times before 1970 stay distinct.
    let modified = match metadata.modified()?.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).unwrap_or(i128::MAX),
        Err(before) => {
            i128::try_from(before.duration().as_nanos()).map_or(i128::MIN, |nanos| -nanos)
        }
    };
    let mut name = OsString::from(format!("rho-{}-{modified}", metadata.len()));
    if let Some(extension) = executable.extension() {
        name.push(".");
        name.push(extension);
    }
    Ok(name)
}

fn remove_others(dir: &Path, keep: &OsString) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten().filter(|entry| entry.file_name() != *keep) {
        if let Err(error) = fs::remove_file(entry.path()) {
            tracing::debug!(path = %entry.path().display(), %error, "kept an earlier rho executable copy");
        }
    }
}

#[cfg(test)]
#[path = "executable_copy_tests.rs"]
mod tests;

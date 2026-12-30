//! Filesystems mounted inside a folder, whose files deleting the folder
//! would delete though they live elsewhere, such as an `sshfs` mount.

use std::path::{Path, PathBuf};

use super::folder::Unfit;

/// Where something is mounted on `dir`, canonical, or inside it, if
/// anything is. Only Linux says; elsewhere there never is.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn inside(dir: &Path) -> Result<Option<PathBuf>, Unfit> {
    const MOUNTS: &str = "/proc/self/mountinfo";
    let mounts = std::fs::read(MOUNTS)
        .map_err(|error| Unfit::Unreadable(format!("could not read {MOUNTS}: {error}")))?;
    let inside = mount_points(&mounts).find(|mount| mount.starts_with(dir));
    Ok(inside)
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(super) fn inside(_dir: &Path) -> Result<Option<PathBuf>, Unfit> {
    Ok(None)
}

/// The mount points `mountinfo` lists: the fifth field of each line, in
/// which spaces, tabs, newlines and backslashes are octal escapes.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn mount_points(mountinfo: &[u8]) -> impl Iterator<Item = PathBuf> + '_ {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};
    mountinfo.split(|byte| *byte == b'\n').filter_map(|line| {
        let field = line.split(|byte| *byte == b' ').nth(4)?;
        let mut path = Vec::with_capacity(field.len());
        let mut rest = field;
        while let Some((&byte, after)) = rest.split_first() {
            let escaped = (byte == b'\\')
                .then(|| after.get(..3))
                .flatten()
                .and_then(|octal| u8::from_str_radix(std::str::from_utf8(octal).ok()?, 8).ok());
            rest = match escaped {
                Some(_) => &after[3..],
                None => after,
            };
            path.push(escaped.unwrap_or(byte));
        }
        Some(PathBuf::from(OsString::from_vec(path)))
    })
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
#[path = "mounts_tests.rs"]
mod tests;

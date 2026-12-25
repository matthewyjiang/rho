//! The swap on Windows, which has no call that exchanges two files.

use std::{
    fs::{self, File, FileTimes, OpenOptions},
    io,
    os::windows::fs::{FileTimesExt as _, MetadataExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES, READ_CONTROL, WRITE_DAC,
};

use super::{
    super::access::AccessList, discard, move_to_free_path, unique_temp_path, ReplaceError,
    StagedAccess, StagedFile, WriteDurability,
};

/// Writes `contents` to a new file beside the one at `path`, which from its
/// first byte is for whom that one lets. `None` where that is not possible:
/// the swap then gives it the list.
pub(super) fn stage(path: &Path, contents: &[u8]) -> Option<PathBuf> {
    let staged = || {
        let file = open_to_describe(path, READ_CONTROL)?;
        let list = AccessList::of(&file)?;
        StagedFile::beside(
            path,
            contents,
            StagedAccess::Listed(&list),
            WriteDurability::Durable,
        )?
        .into_path()
    };
    staged()
        .inspect_err(|error: &io::Error| {
            tracing::debug!(path = %path.display(), "could not stage a file under the old one's list: {error}");
        })
        .ok()
}

/// Puts the file at `new` at `path`, keeping the one that was there, and
/// returns where that is now.
///
/// A reader finds the old file or the new one, never none, unless the file,
/// its file system or a program that has it open does not allow that: then
/// `ReplaceFileW` does it, or refuses.
pub(super) fn displace(new: &Path, path: &Path) -> Result<PathBuf, ReplaceError> {
    displace_by(|from, to| fs::hard_link(from, to), new, path)
}

/// [`displace`] through `link`, which a test wraps to fail or to have someone
/// save right after.
fn displace_by(
    link: impl Fn(&Path, &Path) -> io::Result<()>,
    new: &Path,
    path: &Path,
) -> Result<PathBuf, ReplaceError> {
    match rename_over(link, new, path) {
        Ok(old) => Ok(old),
        Err(error) => {
            tracing::debug!(path = %path.display(), "could not replace a file in one step: {error}");
            replace_in_two_steps(new, path)
        }
    }
}

/// Gives the file at `path` a second name and renames `new` over the first.
/// `new` may then be used by whom the old file let, and no one else. When it
/// fails, the file at `path` is as it was and `new` is still there.
fn rename_over(
    link: impl Fn(&Path, &Path) -> io::Result<()>,
    new: &Path,
    path: &Path,
) -> io::Result<PathBuf> {
    let replaced = open_to_describe(path, READ_CONTROL)?;
    let file = open_to_describe(new, READ_CONTROL | WRITE_DAC | FILE_WRITE_ATTRIBUTES)?;
    let before = replaced.metadata()?;
    let not_renamed = FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_REPARSE_POINT;
    if before.file_attributes() & not_renamed != 0 {
        return Err(unsupported("it is read-only or a link"));
    }
    AccessList::of(&replaced)?.give_to(&file)?;
    // All its attributes, such as hidden. One that cannot be set this way, such
    // as encrypted, is for `ReplaceFileW` to keep.
    file.set_permissions(before.permissions())?;
    if file.metadata()?.file_attributes() != before.file_attributes() {
        return Err(unsupported("a new file cannot have its attributes"));
    }
    file.set_times(FileTimes::new().set_created(before.created()?))?;
    drop(file);
    let old = unique_temp_path(path);
    link(path, &old)?;
    fs::rename(new, path).inspect_err(|_| discard(&old))?;
    Ok(old)
}

/// Opens the file at `path` itself, also where it is a link, for its
/// attributes and `access`, but none to what it holds: so it keeps no program
/// from opening the file, and none that has it open keeps this from it.
fn open_to_describe(path: &Path, access: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | access)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn unsupported(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, why)
}

/// `ReplaceFileW` keeps the file it replaces under a third name, where it
/// stays: moving it again could be refused while a program has it open. For
/// a moment nothing is at `path`, and for another it cannot be read.
fn replace_in_two_steps(new: &Path, path: &Path) -> Result<PathBuf, ReplaceError> {
    let old = unique_temp_path(path);
    let Err(error) = super::super::replace_file_w(new, path, Some(&old)) else {
        return Ok(old);
    };
    // It can fail after it moved the file at `path` away.
    if old.symlink_metadata().is_ok() {
        move_to_free_path(&old, path)
            .map_err(|error| ReplaceError::Stranded { kept: old, error })?;
    }
    Err(error.into())
}

#[cfg(test)]
#[path = "replace_windows_tests.rs"]
mod tests;

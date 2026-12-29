//! The swap on Windows, which has no call that exchanges two files.

use std::{
    fs::{self, File, FileTimes, OpenOptions},
    io,
    os::windows::{
        fs::{FileTimesExt as _, MetadataExt as _, OpenOptionsExt as _},
        io::AsRawHandle as _,
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
use windows_sys::Win32::Storage::FileSystem::{
    FileStreamInfo, GetFileInformationByHandleEx, DELETE, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_STREAM_INFO, FILE_WRITE_ATTRIBUTES, READ_CONTROL, WRITE_DAC,
};

use super::{
    super::access::AccessList, discard, move_to_free_path, unique_temp_path, ReplaceError,
};

/// How often a read is tried again while it is refused, and after how long. A
/// file the user may not read is refused every time.
const REFUSED_READS: u32 = 20;
const REFUSED_READ_WAIT: Duration = Duration::from_millis(1);

pub(super) fn access_list(path: &Path) -> io::Result<AccessList> {
    AccessList::of(&open_to_describe(path, READ_CONTROL)?)
}

// An interactive save can spend a fraction of a second waiting for a reader,
// not seconds. Check in short steps so a brief conflict doesn't cost the lot.
const SAVE_WAIT: Duration = Duration::from_millis(200);
const RETRY_STEP: Duration = Duration::from_millis(5);

#[derive(Debug, thiserror::Error)]
#[error(transparent)]
struct Refused(io::Error);

#[derive(Debug, thiserror::Error)]
#[error("another program has the file open after {wait} ms; the original file is still in place: {0}", wait = SAVE_WAIT.as_millis())]
struct Busy(#[source] io::Error);

fn refused(error: io::Error) -> io::Error {
    io::Error::new(error.kind(), Refused(error))
}

/// Retry only a refused one-step swap, never a possibly partial ReplaceFileW.
pub(super) fn displace_if_unchanged(
    displace: &impl Fn(&Path, &Path) -> Result<PathBuf, ReplaceError>,
    new: &Path,
    path: &Path,
    expected: &[u8],
    access: super::ReplacedAccess,
) -> Option<Result<PathBuf, ReplaceError>> {
    let start = Instant::now();
    while super::holds(path, expected) {
        let result = displace(new, path);
        let Err(ReplaceError::Io(error)) = result else {
            return Some(result);
        };
        let refused = match error.downcast::<Refused>() {
            Ok(refused) => refused.0,
            Err(other) => return Some(Err(other.into())),
        };
        if start.elapsed() >= SAVE_WAIT {
            let error = if refused.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) {
                io::Error::new(refused.kind(), Busy(refused))
            } else {
                refused
            };
            return Some(Err(error.into()));
        }
        std::thread::sleep(RETRY_STEP.min(SAVE_WAIT.saturating_sub(start.elapsed())));
        if !super::holds(path, expected) {
            return None;
        }
        if access != super::ReplacedAccess::Private {
            if let Err(error) = super::ensure_writable(path) {
                return Some(Err(error.into()));
            }
        }
    }
    None
}

/// Puts the file at `new` at `path`, keeping the one that was there, and
/// returns where that is now.
///
/// A reader finds the old file or the new one, never none, unless the file
/// or its file system requires `ReplaceFileW`, which can leave a brief gap.
/// Opening it can be refused for an instant ([`read_past_refusals`]).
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
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
            ) || error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
                || error.get_ref().is_some_and(|e| e.is::<Refused>()) =>
        {
            Err(error.into())
        }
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
    require_single_stream(&replaced)?;
    // Reserve shared deletion before making a second name: a reader refusing
    // deletion would also prevent cleanup of that name on a failed rename.
    let _deletion = open_to_describe(path, DELETE).map_err(|error| {
        match error.raw_os_error().map(i32::cast_unsigned) {
            Some(ERROR_SHARING_VIOLATION) => refused(error),
            _ => error,
        }
    })?;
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
    fs::rename(new, path)
        .inspect_err(|_| discard(&old))
        .map_err(|error| match error.raw_os_error().map(i32::cast_unsigned) {
            Some(ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED) => refused(error),
            _ => error,
        })?;
    Ok(old)
}

/// What `read` returns once it is not refused, or its refusal when that lasts.
pub(super) fn read_past_refusals(read: impl Fn() -> io::Result<String>) -> io::Result<String> {
    for _ in 0..REFUSED_READS {
        match read() {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                std::thread::sleep(REFUSED_READ_WAIT);
            }
            done => return done,
        }
    }
    read()
}

/// Only `ReplaceFileW` carries named streams over. Leave it any list that
/// doesn't fit the header and the unnamed stream's `::$DATA` name.
fn require_single_stream(file: &File) -> io::Result<()> {
    let mut streams = [FILE_STREAM_INFO::default(); 2];
    // SAFETY: the handle is live and the aligned buffer writable for its full size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            streams.as_mut_ptr().cast(),
            std::mem::size_of_val(&streams) as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let unnamed_bytes = 2 * b"::$DATA".len() as u32;
    if streams[0].NextEntryOffset != 0 || streams[0].StreamNameLength != unnamed_bytes {
        return Err(unsupported("the file has named streams"));
    }
    Ok(())
}

/// Opens the file at `path` itself, even if it is a link. Metadata access
/// alone does not conflict with other opens. Requesting `DELETE` reserves
/// shared deletion and briefly blocks new opens that do not share it.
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

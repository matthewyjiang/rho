//! What the daemon's methods that let a client read and replace one of the
//! user's text files share: a file's revision, the errors a client tells
//! apart by code, and writing a file that may be a link.
//!
//! A write checks the revision and replaces the file under a lock every
//! rho writer of the file takes; which lock that is, its owner says. An
//! editor takes no lock, so the file is replaced or deleted only while it
//! holds what the check read: see [`replace_if_unchanged`].

use std::{
    fmt::Display,
    fs, io,
    path::{Component, Path, PathBuf},
};

use rho_protocol::{ConfigRevision, ErrorCode, RpcError, MAX_LINE_BYTES};
use serde::Serialize;
use sha2::{Digest, Sha256};

use rho_atomic_file::{
    remove_if_unchanged, replace_if_unchanged, ReplaceError, ReplacedAccess, Replacement,
};

/// The most bytes an answer's result may take: a message less what wraps
/// the result, the JSON-RPC envelope, about 40 bytes, and the request id a
/// client chose.
pub(super) const ANSWER_LIMIT: usize = MAX_LINE_BYTES - 1024;

/// The revision of an absent file, which no hex digest equals, so it differs
/// from an empty file's.
const ABSENT: &str = "absent";

/// The revision of a file holding `bytes`, or of no file: the SHA-256 of
/// its bytes, so any byte changes it.
pub(super) fn revision(bytes: Option<&[u8]>) -> ConfigRevision {
    ConfigRevision::new(bytes.map_or_else(
        || ABSENT.to_owned(),
        |bytes| hex::encode(Sha256::digest(bytes)),
    ))
}

/// The bytes of the file at `path`; `None` when there is no file.
pub(super) fn read(path: &Path) -> Result<Option<Vec<u8>>, RpcError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unreadable(path, &error)),
    }
}

/// What the file at `path` holds, while it is there and still at `expected`;
/// `None` for a link that leads nowhere, which has an absent file's
/// revision.
pub(super) fn current(path: &Path, expected: &ConfigRevision) -> Result<Option<Vec<u8>>, RpcError> {
    let bytes = read(path)?;
    let there = bytes.is_some() || path.is_symlink();
    if !there || revision(bytes.as_deref()) != *expected {
        return Err(changed(path));
    }
    Ok(bytes)
}

/// The name of the file at `path`, as a list gives it to a client.
pub(super) fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// `path` for showing, what isn't Unicode in it replaced: JSON holds no such
/// path, and one must not cost the client the whole answer.
pub(super) fn shown(path: &Path) -> PathBuf {
    let path = rho_other_agents::paths::without_verbatim_prefix(path.to_owned());
    match path.to_str() {
        Some(_) => path,
        None => path.to_string_lossy().into_owned().into(),
    }
}

/// Whether `file`, which a client sent, can name only an entry directly in
/// the folder it is joined to.
pub(super) fn is_plain_name(file: &str) -> bool {
    let path = Path::new(file);
    let mut components = path.components();
    let plain = matches!(
        (components.next(), components.next()),
        // Unequal when a separator or a `.` was dropped.
        (Some(Component::Normal(name)), None) if name == path.as_os_str()
    );
    // On Windows, `a.md:b.md` is another stream of `a.md`.
    plain && !(cfg!(windows) && file.contains(':'))
}

/// The file or folder at `path` was not read.
pub(super) fn unreadable(path: &Path, error: &io::Error) -> RpcError {
    RpcError::new(
        ErrorCode::InternalError,
        format!("could not read {}: {error}", path.display()),
    )
}

/// The client's params cannot be done, for the reason `message` gives people.
pub(super) fn invalid(message: String) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
}

/// `answer`, unless it is over [`ANSWER_LIMIT`]: a longer message would end
/// the connection. `what` names what it holds.
pub(super) fn fitting<T: Serialize>(
    answer: T,
    what: impl FnOnce() -> String,
) -> Result<T, RpcError> {
    let size = serde_json::to_vec(&answer)
        .map_err(|error| RpcError::new(ErrorCode::InternalError, error.to_string()))?
        .len();
    if size > ANSWER_LIMIT {
        return Err(RpcError::new(
            ErrorCode::InternalError,
            format!(
                "{} take {size} bytes in an answer, over the {ANSWER_LIMIT}-byte limit \
                 (ANSWER_LIMIT); make them smaller on the daemon's machine",
                what()
            ),
        ));
    }
    Ok(answer)
}

/// `bytes`, the file at `path`, as text. Only a hand edit fixes other bytes.
pub(super) fn utf8<'a>(path: &Path, bytes: &'a [u8]) -> Result<&'a str, RpcError> {
    std::str::from_utf8(bytes).map_err(|_| {
        RpcError::new(
            ErrorCode::ConfigInvalid,
            format!("{} is not UTF-8 text", path.display()),
        )
    })
}

/// The file at `path` is not at the revision a write named.
pub(super) fn changed(path: &Path) -> RpcError {
    RpcError::new(
        ErrorCode::ConfigConflict,
        format!(
            "{} changed since it was read; read it again",
            path.display()
        ),
    )
}

/// The lock of the file or folder at `path` was not taken: a conflict the
/// client can retry after reading again when another writer holds it.
pub(super) fn not_locked(path: &Path, error: &io::Error) -> RpcError {
    if error.kind() == io::ErrorKind::WouldBlock {
        RpcError::new(
            ErrorCode::ConfigConflict,
            format!("{} is being edited; read it again", path.display()),
        )
    } else {
        RpcError::new(
            ErrorCode::InternalError,
            format!("could not lock {}: {error}", path.display()),
        )
    }
}

/// The file at `path` was not written, and is as it was unless `error` says
/// otherwise.
pub(super) fn not_written(path: &Path, error: impl Display) -> RpcError {
    RpcError::new(
        ErrorCode::InternalError,
        format!("could not write {}: {error}", path.display()),
    )
}

/// Makes `contents` the text of the file at `path`, or of the one it links
/// to, if that still holds `read`; `None` expects no file there, or a link
/// whose target is missing, which this creates. The link and the file's
/// permissions stay, and a new file gets the umask's. A file its user may not
/// write is refused.
pub(super) fn save(path: &Path, read: Option<&[u8]>, contents: &[u8]) -> Result<(), RpcError> {
    saved(
        path,
        replace_if_unchanged(path, read, contents, ReplacedAccess::KeptOrUmask),
    )
}

/// The answer to a client for what became of its save of the file at `path`.
pub(super) fn saved(
    path: &Path,
    replaced: Result<Replacement, ReplaceError>,
) -> Result<(), RpcError> {
    match replaced {
        Ok(Replacement::Done) => Ok(()),
        Ok(Replacement::Changed) => Err(changed(path)),
        Err(error) => Err(not_written(path, error)),
    }
}

/// Deletes the file at `path`, or the link there and not its target, while it
/// is still at `expected`. A link that cannot be read through goes too, at the
/// absent file's revision a list gives it.
pub(super) fn delete(path: &Path, expected: &ConfigRevision) -> Result<(), RpcError> {
    let unreadable_link = path.is_symlink() && fs::read(path).is_err();
    let read = if unreadable_link && revision(None) == *expected {
        None
    } else {
        current(path, expected)?
    };
    remove(path, read.as_deref())
}

/// Deletes the file at `path` if it still holds `read`, or the link there and
/// not its target. A file its user may not write is refused, and a link needs
/// no such leave.
pub(super) fn remove(path: &Path, read: Option<&[u8]>) -> Result<(), RpcError> {
    let removed = ensure_removable(path)
        .map_err(ReplaceError::from)
        .and_then(|()| remove_if_unchanged(path, read));
    match removed {
        Ok(Replacement::Done) => Ok(()),
        Ok(Replacement::Changed) => Err(changed(path)),
        Err(error) => Err(RpcError::new(
            ErrorCode::InternalError,
            format!("could not delete {}: {error}", path.display()),
        )),
    }
}

/// Fails when the entry at `path` is a file its user may not write.
pub(super) fn ensure_removable(path: &Path) -> io::Result<()> {
    if path.is_symlink() {
        return Ok(());
    }
    rho_atomic_file::ensure_writable(path)
}

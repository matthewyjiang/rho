//! What the daemon's methods that let a client read and replace one of the
//! user's text files share: a file's revision, the errors a client tells
//! apart by code, and writing a file that may be a link.
//!
//! A write checks the revision and replaces the file under a lock every
//! rho writer of the file takes; which lock that is, its owner says.

use std::{fs, io, path::Path};

use rho_protocol::{ConfigRevision, ErrorCode, RpcError};
use sha2::{Digest, Sha256};

use crate::config_writer;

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
        Err(error) => Err(RpcError::new(
            ErrorCode::InternalError,
            format!("could not read {}: {error}", path.display()),
        )),
    }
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

/// The file at `path` was not written, and is as it was.
pub(super) fn not_written(path: &Path, error: &io::Error) -> RpcError {
    RpcError::new(
        ErrorCode::InternalError,
        format!("could not write {}: {error}", path.display()),
    )
}

/// Replaces the file at `path` atomically, or the one it links to, keeping
/// the link and the file's mode. A file its user may not write is refused.
pub(super) fn replace(path: &Path, contents: &[u8]) -> io::Result<()> {
    let target = path.canonicalize()?;
    config_writer::ensure_writable(&target)?;
    config_writer::replace_regular_file_atomically(&target, contents)
}

/// Creates the file at `path`, where there is none, in the umask's mode. A
/// link whose target is missing gets it.
pub(super) fn create(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if path.is_symlink() {
        // Follows the link, which `create_new` does not.
        fs::File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
    } else {
        fs::File::create_new(path)?;
    }
    let target = path.canonicalize()?;
    replace(&target, contents).inspect_err(|_| {
        let _ = fs::remove_file(&target);
    })
}

/// Deletes the file at `path`, or the link there and not its target. A file
/// its user may not write is refused, and a link needs no such leave.
pub(super) fn remove(path: &Path) -> io::Result<()> {
    ensure_removable(path)?;
    fs::remove_file(path)
}

/// Fails when the entry at `path` is a file its user may not write.
pub(super) fn ensure_removable(path: &Path) -> io::Result<()> {
    if path.is_symlink() {
        return Ok(());
    }
    config_writer::ensure_writable(path)
}

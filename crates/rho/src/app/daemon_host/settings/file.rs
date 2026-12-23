//! What the settings store needs of a file: whether it changed since the
//! store last read it, its document, an edit no other writer can interleave
//! with, and the revision of what it holds.

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use rho_protocol::{ConfigRevision, ErrorCode, RpcError, SettingEntry, SettingKey};
use sha2::{Digest, Sha256};

use crate::{
    config::ConfigDocument,
    config_writer::edit_lock::{acquire_edit_lock, EditFileLock},
    daemon::FileIdentity,
    toml_text::TomlProblem,
};

/// A file's state as `stat` reports it. Comparing two tells whether the
/// file was written in between, including by an editor that saves by
/// renaming a new file over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stat {
    Missing,
    File(FileIdentity),
    /// `stat` failed for another reason; reading the file reports why.
    Unreadable,
}

impl Stat {
    pub(super) fn of(path: &Path) -> Self {
        match std::fs::metadata(path) {
            Ok(metadata) => Self::File(FileIdentity::of(&metadata)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::Missing,
            Err(_) => Self::Unreadable,
        }
    }
}

/// Why a settings file could not be read as a document.
#[derive(Debug)]
pub(super) enum ReadError {
    /// Someone else is still saving it, so what it holds is not settings.
    Saving,
    Io(io::Error),
    /// Not valid TOML, so no change can be merged into it.
    Parse(TomlProblem),
}

impl ReadError {
    pub(super) fn message(&self, path: &Path) -> String {
        match self {
            Self::Saving => still_saving(&path.display().to_string()),
            Self::Io(error) => format!("could not read {}: {error}", path.display()),
            Self::Parse(error) => format!("{} is not valid TOML: {error}", path.display()),
        }
    }
}

/// The document at `path`, once no save of it is under way
/// ([`crate::settled_file`]); a missing file is an empty one.
pub(super) fn read(path: &Path) -> Result<ConfigDocument, ReadError> {
    parsed(crate::settled_file::read(path))
}

/// [`read`], waiting out a save without blocking the thread.
pub(super) async fn read_async(path: &Path) -> Result<ConfigDocument, ReadError> {
    parsed(crate::settled_file::read_async(path).await)
}

fn parsed(text: io::Result<Option<String>>) -> Result<ConfigDocument, ReadError> {
    match text {
        Ok(Some(text)) => ConfigDocument::parse(&text).map_err(ReadError::Parse),
        Ok(None) => Ok(ConfigDocument::default()),
        Err(error) if error.kind() == io::ErrorKind::ResourceBusy => Err(ReadError::Saving),
        Err(error) => Err(ReadError::Io(error)),
    }
}

/// Why nothing can start on the settings file shown as `path`, for a person.
pub(super) fn still_saving(path: &str) -> String {
    format!("{path} is still being saved; try again")
}

/// The document at `path`, as a request reads it: a file that is not valid
/// TOML is `ConfigInvalid`, and one still being saved is a conflict the
/// client can retry.
pub(super) fn read_document(path: &Path) -> Result<ConfigDocument, RpcError> {
    read(path).map_err(|error| match error {
        ReadError::Saving => RpcError::new(ErrorCode::ConfigConflict, error.message(path)),
        ReadError::Parse(_) => RpcError::new(ErrorCode::ConfigInvalid, error.message(path)),
        ReadError::Io(_) => RpcError::new(ErrorCode::InternalError, error.message(path)),
    })
}

/// A settings file open for a change, under its edit lock, which every
/// writer of the file outside the daemon takes too: `rho login` recording a
/// login, choosing a credential store, an agent edit. Nothing else writes
/// the file between [`Edit::open`]'s read and the edit's drop.
pub(super) struct Edit {
    _lock: EditFileLock,
    path: PathBuf,
    original: String,
    /// The file as it is now; the change edits it in place.
    pub(super) doc: ConfigDocument,
}

impl Edit {
    /// Locks `path`, creating its directory, and reads it. A lock another
    /// writer holds is a conflict the client can retry after reading the
    /// settings again; any other failure is not.
    ///
    /// Waits out a save under way before it locks, so that no other writer
    /// is refused meanwhile; the read under the lock then finds the same
    /// text, which costs no wait.
    pub(super) fn open(path: &Path) -> Result<Self, RpcError> {
        read_document(path)?;
        let lock = acquire_edit_lock(path).map_err(|error| {
            if error.kind() == io::ErrorKind::WouldBlock {
                RpcError::new(
                    ErrorCode::ConfigConflict,
                    format!(
                        "{} is being edited; read the settings again",
                        path.display()
                    ),
                )
            } else {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("could not lock {}: {error}", path.display()),
                )
            }
        })?;
        let doc = read_document(path)?;
        Ok(Self {
            _lock: lock,
            path: path.to_owned(),
            original: doc.text(),
            doc,
        })
    }

    /// Writes the document if the change altered it, keeping the file
    /// locked. Returns the file's `stat` taken under the lock, so the
    /// store's next touch does not read its own write back.
    pub(super) fn write(&self) -> Result<Stat, RpcError> {
        if self.doc.text() != self.original {
            self.doc.write(&self.path).map_err(write_error)?;
        }
        Ok(Stat::of(&self.path))
    }

    /// Writes back the text the file held when it was opened, after
    /// [`Self::write`] changed it.
    pub(super) fn write_original(&self) -> Result<(), RpcError> {
        crate::settled_file::write(&self.path, &self.original)
            .map_err(|error| write_error(error.into()))
    }
}

fn write_error(error: anyhow::Error) -> RpcError {
    RpcError::new(ErrorCode::InternalError, format!("{error:#}"))
}

/// The revision of `values`: the SHA-256 of their JSON, so equal values
/// have one revision across daemon restarts, and a hand edit that changes
/// only comments keeps it.
pub(super) fn revision(values: &BTreeMap<SettingKey, SettingEntry>) -> ConfigRevision {
    let json = serde_json::to_vec(values).expect("setting values encode as JSON");
    ConfigRevision::new(hex::encode(Sha256::digest(json)))
}

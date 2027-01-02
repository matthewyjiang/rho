//! What the settings store needs of a file: whether it changed since the
//! store last read it, its document, an edit that keeps what anyone else
//! saves meanwhile, and the revision of what it holds.

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use rho_protocol::{ConfigRevision, ErrorCode, RpcError, SettingEntry, SettingKey};
use rho_providers::file_lock::FileLock;
use sha2::{Digest, Sha256};

use rho_sessions::{
    config::{ConfigDocument, SaveError, SavedChange},
    edit_lock::acquire_edit_lock,
    toml_text::TomlProblem,
};

/// What a file held when the store read it. Comparing two tells whether
/// the file changed in between, which its `stat` does not always: an edit
/// can leave the size, the inode and the modification time as they were.
/// No `Debug`: `config.toml` can hold secrets.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Contents {
    /// The file's text; empty for a missing file.
    Text(String),
    /// Someone else is still saving it, so what it holds is not settings.
    Saving,
    /// The file could not be read, for this reason.
    Unreadable(String),
}

impl Contents {
    /// What the file at `path` holds, once no save of it is under way
    /// ([`rho_sessions::settled_file`]).
    pub(super) fn read(path: &Path) -> Self {
        Self::settled(rho_sessions::settled_file::read(path))
    }

    /// [`Self::read`], of a client's settings rather than `config.toml`.
    pub(super) async fn read_client(path: &Path) -> Self {
        Self::settled(rho_sessions::settled_file::read_client_async(path).await)
    }

    /// [`Self::read`], if the file is as rho last read it; never waits.
    pub(super) fn read_unchanged(path: &Path) -> Option<Self> {
        rho_sessions::settled_file::read_unchanged(path).map(Self::settled)
    }

    /// [`Self::read`], waiting out a save without blocking the thread.
    pub(super) async fn read_async(path: &Path) -> Self {
        Self::settled(rho_sessions::settled_file::read_async(path).await)
    }

    fn settled(text: io::Result<Option<String>>) -> Self {
        match text {
            Ok(text) => Self::Text(text.unwrap_or_default()),
            Err(error) if error.kind() == io::ErrorKind::ResourceBusy => Self::Saving,
            Err(error) => Self::Unreadable(error.to_string()),
        }
    }

    /// What the file held as `doc` was read from it.
    pub(super) fn of(doc: &ConfigDocument) -> Self {
        Self::Text(doc.source().to_owned())
    }

    pub(super) fn document(&self) -> Result<ConfigDocument, ReadError> {
        match self {
            Self::Text(text) => ConfigDocument::parse(text).map_err(ReadError::Parse),
            Self::Saving => Err(ReadError::Saving),
            Self::Unreadable(reason) => Err(ReadError::Io(reason.clone())),
        }
    }
}

/// Why a settings file could not be read as a document.
#[derive(Debug)]
pub(super) enum ReadError {
    /// Someone else is still saving it, so what it holds is not settings.
    Saving,
    Io(String),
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

/// Why nothing can start on the settings file shown as `path`, for a person.
pub(super) fn still_saving(path: &str) -> String {
    format!("{path} is still being saved; try again")
}

impl Contents {
    pub(super) fn for_request(&self, path: &Path) -> Result<ConfigDocument, RpcError> {
        self.document().map_err(|error| {
            let code = match error {
                ReadError::Saving => ErrorCode::ConfigConflict,
                ReadError::Parse(_) => ErrorCode::ConfigInvalid,
                ReadError::Io(_) => ErrorCode::InternalError,
            };
            RpcError::new(code, error.message(path))
        })
    }
}

/// A settings file open for a change, under its edit lock, which every
/// writer of the file outside the daemon takes too: `rho login` recording a
/// login, choosing a credential store, an agent edit. An editor takes no
/// lock, so what it saves between [`Edit::open`]'s read and
/// [`Edit::write`] is kept, with the change made on top.
pub(super) struct Edit {
    _lock: FileLock,
    path: PathBuf,
    /// The file as it was read; the change edits it in place, and
    /// [`Edit::write`] makes it what the file then holds.
    pub(super) doc: ConfigDocument,
    /// What [`Edit::write`] changed in the file, or may have.
    saved: Option<SavedChange>,
}

pub(super) fn edit_lock(path: &Path) -> Result<FileLock, RpcError> {
    acquire_edit_lock(path).map_err(|error| {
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
    })
}

impl Edit {
    /// Locks `path`, creating its directory, and reads it. A lock another
    /// writer holds is a conflict the client can retry after reading the
    /// settings again; any other failure is not.
    ///
    /// The caller waited for this file before taking the edit lock. If a
    /// new save started meanwhile, return a conflict rather than wait under it.
    pub(super) fn open(path: &Path) -> Result<Self, RpcError> {
        let lock = edit_lock(path)?;
        let doc = Contents::read_unchanged(path)
            .unwrap_or(Contents::Saving)
            .for_request(path)?;
        Ok(Self {
            _lock: lock,
            path: path.to_owned(),
            doc,
            saved: None,
        })
    }

    /// Saves the change, if it altered the document, keeping the file
    /// locked. `check` accepts the document when someone else's edit landed
    /// meanwhile and the change was made on top of it.
    pub(super) fn write(
        &mut self,
        check: impl Fn(&ConfigDocument) -> Result<(), String>,
    ) -> Result<(), RpcError> {
        let (now, change) = self
            .doc
            .save(&self.path, check)
            .inspect_err(|error| {
                // What the file held at the swap is not known then, so an
                // entry someone had set the same way is taken back too.
                self.saved = error.may_have_saved().then(|| self.doc.planned_change());
            })
            .map_err(|error| write_error(&self.path, &error))?;
        self.doc = now;
        self.saved = Some(change);
        Ok(())
    }

    /// Whether the file may hold the change: after [`Self::write`] worked,
    /// and after it failed too late to leave the file as it was.
    pub(super) fn may_have_saved(&self) -> bool {
        self.saved.is_some()
    }

    /// Takes back the change after [`Self::write`] saved it, keeping what
    /// anyone else saved since the file was opened, also an entry that
    /// already said the same when this saved.
    pub(super) fn take_back(&self) -> Result<(), RpcError> {
        let Some(saved) = &self.saved else {
            return Ok(());
        };
        saved
            .take_back(&self.path)
            .map_err(|error| write_error(&self.path, &error))
    }
}

fn write_error(path: &Path, error: &SaveError) -> RpcError {
    let message = match error {
        // As for any other change the settings cannot take: a client names
        // the file itself.
        SaveError::Unusable(_) => error.to_string(),
        SaveError::Read(_) | SaveError::Saving | SaveError::Replace(_) | SaveError::Overlap(_) => {
            format!("could not write {}: {error}", path.display())
        }
    };
    RpcError::new(save_error_code(error), message)
}

/// How a client takes a change that was not saved. It can retry a conflict
/// after reading the settings again.
pub(in crate::app::daemon_host) fn save_error_code(error: &SaveError) -> ErrorCode {
    match error {
        SaveError::Read(_) | SaveError::Replace(_) => ErrorCode::InternalError,
        SaveError::Saving | SaveError::Overlap(_) => ErrorCode::ConfigConflict,
        SaveError::Unusable(_) => ErrorCode::ConfigInvalid,
    }
}

/// The revision of `values`: the SHA-256 of their JSON, so equal values
/// have one revision across daemon restarts, and a hand edit that changes
/// only comments keeps it.
pub(super) fn revision(values: &BTreeMap<SettingKey, SettingEntry>) -> ConfigRevision {
    let json = serde_json::to_vec(values).expect("setting values encode as JSON");
    ConfigRevision::new(hex::encode(Sha256::digest(json)))
}

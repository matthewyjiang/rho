//! A directory of per-session JSON files the daemon keeps: one file per
//! session, `<dir>/<session id>.json`, under the daemon's state dir. The
//! daemon lock guards the state dir, so one daemon writes these at a time.
//!
//! Each file is replaced atomically (a temp file in the same directory, then
//! a rename), as job records are (`daemon_host/jobs/store.rs`), so a reader
//! never sees a torn record. A file that does not parse as a record of the
//! directory's format version named for its own session is logged and
//! skipped: one bad file never hides the others or stops the daemon.
//!
//! Pull request records (`pull_requests/store.rs`) and the sessions' ended
//! background work (`daemon_host/sessions/background_history`) live here.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use rho_sdk::SessionId;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use rho_atomic_file::{write_bytes_atomically_with_durability, WriteDurability};

/// The suffix of a record file. The atomic writer's temp files end in
/// `.tmp`, so a crash mid-write leaves nothing the loader reads.
const RECORD_SUFFIX: &str = ".json";

/// One directory of per-session record files, all in one format version.
#[derive(Clone, Debug)]
pub struct SessionFiles {
    dir: PathBuf,
    /// The format of the files. A change to the record's shape that an
    /// older rho would misread bumps it; a file of another version is
    /// skipped rather than misread.
    version: u32,
    /// What the files hold, as the log names them: "pull request records".
    what: &'static str,
}

/// A record file as written.
#[derive(Serialize)]
struct RecordFileOut<'a, T> {
    version: u32,
    session: &'a SessionId,
    record: &'a T,
}

/// A record file as read, once its version is known to be the directory's.
#[derive(Deserialize)]
struct RecordFileIn<T> {
    session: SessionId,
    record: T,
}

/// Just the version of a record file, read first, so a file of another
/// version is told apart from a broken one.
#[derive(Deserialize)]
struct RecordVersion {
    version: u32,
}

impl SessionFiles {
    /// The files in `dir`, in format `version`, the directory created
    /// private: records name the user's sessions. `what` names them in the
    /// log.
    pub fn open(dir: PathBuf, version: u32, what: &'static str) -> io::Result<Self> {
        rho_atomic_file::create_private_dir(&dir)?;
        Ok(Self { dir, version, what })
    }

    /// Every session's record, in no particular order. An unreadable file
    /// is logged and skipped, and so is an unreadable directory: the
    /// daemon runs on without the records it cannot read.
    pub fn load_all<T: DeserializeOwned>(&self) -> Vec<(SessionId, T)> {
        let what = self.what;
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!(
                    target: "rho_coding_agent::app::session_files",
                    dir = %self.dir.display(), %error, what, "could not list records"
                );
                return Vec::new();
            }
        };
        let mut records = Vec::new();
        for entry in entries {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(error) => {
                    tracing::warn!(
                        target: "rho_coding_agent::app::session_files",
                        dir = %self.dir.display(), %error, what, "could not list records"
                    );
                    continue;
                }
            };
            let Some(stem) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(RECORD_SUFFIX))
            else {
                continue;
            };
            match self.read(&path, stem) {
                Ok(record) => records.push(record),
                Err(error) => {
                    tracing::warn!(
                        target: "rho_coding_agent::app::session_files",
                        path = %path.display(), %error, what, "skipping unreadable record"
                    );
                }
            }
        }
        records
    }

    /// `session`'s record; `None` when it has no file, or one that is
    /// logged and skipped as unreadable.
    pub fn load<T: DeserializeOwned>(&self, session: &SessionId) -> Option<T> {
        let path = self.path_of(session).ok()?;
        match self.read(&path, session.as_str()) {
            Ok((_, record)) => Some(record),
            Err(UnreadableRecord::Io(error)) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                let what = self.what;
                tracing::warn!(
                    target: "rho_coding_agent::app::session_files",
                    path = %path.display(), %error, what, "skipping unreadable record"
                );
                None
            }
        }
    }

    /// Replaces `session`'s file with `record`, written as `durability`
    /// says. A [`WriteDurability::Durable`] write also flushes the directory
    /// after the rename.
    ///
    /// # Errors
    ///
    /// When writing fails, or `InvalidInput` when `session` cannot name a
    /// file in the store (see [`name_of`]).
    pub fn save<T: Serialize>(
        &self,
        session: &SessionId,
        record: &T,
        durability: WriteDurability,
    ) -> io::Result<()> {
        let contents = self.contents(session, record)?;
        write_bytes_atomically_with_durability(&self.path_of(session)?, &contents, durability)?;
        match durability {
            WriteDurability::Durable => rho_atomic_file::sync_dir(&self.dir),
            WriteDurability::Replaceable => Ok(()),
        }
    }

    /// What `session`'s file holds for `record`.
    pub fn contents<T: Serialize>(&self, session: &SessionId, record: &T) -> io::Result<Vec<u8>> {
        let file = RecordFileOut {
            version: self.version,
            session,
            record,
        };
        let mut contents = serde_json::to_vec_pretty(&file)?;
        contents.push(b'\n');
        Ok(contents)
    }

    /// Deletes `session`'s file, if it has one, and flushes the directory,
    /// so a later daemon does not load it. Called when the session is
    /// deleted.
    pub fn forget(&self, session: &SessionId) -> io::Result<()> {
        match fs::remove_file(self.path_of(session)?) {
            Ok(()) => rho_atomic_file::sync_dir(&self.dir),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn path_of(&self, session: &SessionId) -> io::Result<PathBuf> {
        Ok(self.dir.join(name_of(session)?))
    }

    /// The record at `path`, whose file stem is `stem`. A record must be
    /// named for its own session, so the file a save rewrites is the one it
    /// was loaded from.
    fn read<T: DeserializeOwned>(
        &self,
        path: &Path,
        stem: &str,
    ) -> Result<(SessionId, T), UnreadableRecord> {
        if file_name(stem).is_none() {
            return Err(UnreadableRecord::Foreign);
        }
        let contents = fs::read(path)?;
        let RecordVersion { version } = serde_json::from_slice(&contents)?;
        if version != self.version {
            return Err(UnreadableRecord::Version { found: version });
        }
        let RecordFileIn { session, record } = serde_json::from_slice(&contents)?;
        if session.as_str() != stem {
            return Err(UnreadableRecord::Misnamed {
                name: stem.to_owned(),
                session,
            });
        }
        Ok((session, record))
    }
}

/// The file name of `session`'s record.
///
/// # Errors
///
/// `InvalidInput` for empty IDs or characters other than ASCII letters,
/// digits, `-` and `_`.
pub fn name_of(session: &SessionId) -> io::Result<String> {
    file_name(session.as_str()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("session id {session:?} cannot name a record file"),
        )
    })
}

/// The file name of `session`'s record, or `None` when the id holds
/// anything but ASCII letters, digits, `-` and `_`. Session ids are UUIDs;
/// the check keeps any other id from naming a path outside the store, a
/// hidden file, or a temp file.
fn file_name(session: &str) -> Option<String> {
    let plain = !session.is_empty()
        && session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    plain.then(|| format!("{session}{RECORD_SUFFIX}"))
}

/// Why a record file was skipped.
#[derive(Debug, thiserror::Error)]
enum UnreadableRecord {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("the file is in format version {found}, which this rho does not read")]
    Version { found: u32 },
    #[error("the file name is not a session id rho writes")]
    Foreign,
    #[error("the file is named for session {name}, but the record is session {session}")]
    Misnamed { name: String, session: SessionId },
}

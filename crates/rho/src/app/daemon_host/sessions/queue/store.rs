//! The queues on disk: one private JSON file per session with messages
//! waiting, `<daemon state dir>/queues/<session id>.json`, replaced whole
//! and flushed like a job record. A session with none has no file.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::SessionChange;
use rho_sdk::SessionId;
use serde::{Deserialize, Serialize};

use super::Message;
use crate::config_writer::{is_staged, write_bytes_atomically_with_durability, WriteDurability};

const SUFFIX: &str = ".json";
/// The extension of a file that did not read (see [`read_all`]).
const ASIDE: &str = "unreadable";

/// A queue as its file holds it.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Saved {
    /// Whether the next daemon runs the messages by itself: set only by a
    /// daemon that ends to be restarted or updated, and cleared by the next
    /// before it runs one, so a message that ends the daemon does not end
    /// each one after it.
    #[serde(default)]
    pub(super) run_on: bool,
    pub(super) messages: Vec<Arc<Message>>,
    /// The session's settings that wait to apply (see [`super::settings`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) settings: Vec<Arc<SessionChange>>,
}

/// One session's queue file.
pub(super) struct QueueFile(PathBuf);

impl QueueFile {
    pub(super) fn of(dir: &Path, session: &SessionId) -> Self {
        Self(dir.join(format!("{session}{SUFFIX}")))
    }

    /// Replaces the file with `saved`, or deletes it when nothing waits.
    pub(super) fn write(&self, saved: &Saved) -> io::Result<()> {
        let dir = self.dir();
        if saved.messages.is_empty() {
            return match fs::remove_file(&self.0) {
                Ok(()) => crate::daemon::sync_dir(dir),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            };
        }
        crate::daemon::create_private_dir(dir)?;
        let contents = serde_json::to_vec(saved)?;
        write_bytes_atomically_with_durability(&self.0, &contents, WriteDurability::Durable)?;
        crate::daemon::sync_dir(dir)
    }

    fn dir(&self) -> &Path {
        self.0.parent().expect("a queue file sits in a directory")
    }

    /// Deletes the file, and the one set aside for it.
    pub(super) fn delete(&self) -> io::Result<()> {
        let mut deleted = false;
        for path in [&self.0, &self.0.with_extension(ASIDE)] {
            match fs::remove_file(path) {
                Ok(()) => deleted = true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        match deleted {
            true => crate::daemon::sync_dir(self.dir()),
            false => Ok(()),
        }
    }
}

/// Every queue saved in `dir`. A file that does not read is logged and set
/// aside under another name, so the session's next queue does not replace it.
/// What a daemon killed as it wrote one left behind is deleted: it holds the
/// messages' text, and no session's delete would find it. Call before this
/// daemon, the only one that writes here, writes any.
pub(super) fn read_all(dir: &Path) -> Vec<(SessionId, Saved)> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::warn!(dir = %dir.display(), %error, "could not read the saved queues");
            return Vec::new();
        }
    };
    let mut queues = Vec::new();
    for path in entries.filter_map(|entry| Some(entry.ok()?.path())) {
        if is_staged(&path) {
            if let Err(error) = fs::remove_file(&path) {
                tracing::warn!(path = %path.display(), %error, "could not delete what a cut off write of a queue left");
            }
            continue;
        }
        let session = path
            .file_name()
            .and_then(|name| name.to_str()?.strip_suffix(SUFFIX))
            .and_then(|id| SessionId::from_string(id).ok());
        let Some(session) = session else {
            continue;
        };
        let saved = fs::read(&path).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?));
        match saved {
            Ok(saved) => queues.push((session, saved)),
            Err(error) => {
                let aside = path.with_extension(ASIDE);
                let kept = fs::rename(&path, &aside).is_ok();
                tracing::error!(path = %path.display(), aside = %aside.display(), kept, %error, "could not read a session's queue");
            }
        }
    }
    queues
}

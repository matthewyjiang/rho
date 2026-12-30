//! The queues on disk: one private JSON file per session with messages
//! waiting, `<daemon state dir>/queues/<session id>.json`, replaced whole
//! and flushed like a job record. A session with none has no file.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::SessionChange;
use rho_sdk::SessionId;
use serde::{Deserialize, Serialize};

use super::{aside, Message};
use rho_atomic_file::{is_staged, write_bytes_atomically_with_durability, WriteDurability};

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
pub(super) struct QueueFile {
    path: PathBuf,
    session: SessionId,
}

impl QueueFile {
    pub(super) fn of(dir: &Path, session: &SessionId) -> Self {
        Self {
            path: dir.join(format!("{session}.json")),
            session: session.clone(),
        }
    }

    /// Replaces the file with `saved`, or deletes it when nothing waits.
    pub(super) fn write(&self, saved: &Saved) -> io::Result<()> {
        let dir = self.dir();
        if saved.messages.is_empty() {
            return match fs::remove_file(&self.path) {
                Ok(()) => rho_atomic_file::sync_dir(dir),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            };
        }
        rho_atomic_file::create_private_dir(dir)?;
        let contents = serde_json::to_vec(saved)?;
        write_bytes_atomically_with_durability(&self.path, &contents, WriteDurability::Durable)?;
        rho_atomic_file::sync_dir(dir)
    }

    fn dir(&self) -> &Path {
        self.path
            .parent()
            .expect("a queue file sits in a directory")
    }

    /// Deletes the file, and every one set aside for it.
    pub(super) fn delete(&self) -> io::Result<()> {
        let entries = match fs::read_dir(self.dir()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut deleted = false;
        for entry in entries {
            let path = entry?.path();
            if parse(&path).is_some_and(|(session, _)| session == self.session) {
                fs::remove_file(path)?;
                deleted = true;
            }
        }
        match deleted {
            true => rho_atomic_file::sync_dir(self.dir()),
            false => Ok(()),
        }
    }
}

/// What a file of a session's queue is.
enum Kind {
    Queue,
    /// Set aside as it did not read (see [`aside`]).
    Aside,
    /// Says that the session told of the one set aside.
    Told,
}

/// The session whose file `path` is, by its name, and what it is.
fn parse(path: &Path) -> Option<(SessionId, Kind)> {
    let name = path.file_name()?.to_str()?;
    let (file, told) = match name.strip_suffix(aside::TOLD) {
        Some(file) => (file, true),
        None => (name, false),
    };
    // From the end: an id may hold a dot itself.
    let (session, extension) = file.rsplit_once('.')?;
    let kind = match (extension, told) {
        ("json", false) => Kind::Queue,
        (extension, _) if !extension.starts_with(aside::ASIDE) => return None,
        (_, true) => Kind::Told,
        (_, false) => Kind::Aside,
    };
    Some((SessionId::from_string(session).ok()?, kind))
}

/// What a starting daemon finds of the queues.
#[derive(Default)]
pub(super) struct Found {
    pub(super) queues: Vec<(SessionId, Saved)>,
    /// The files that did not read, which their sessions are yet to tell of
    /// (see [`aside`]).
    pub(super) untold: HashMap<SessionId, Vec<PathBuf>>,
}

/// Every queue saved in `dir`. A file that does not read is logged and set
/// aside, for its session to tell of. What a daemon killed as it wrote one
/// left behind is deleted: it holds the messages' text, and no session's
/// delete would find it. Call before this daemon, the only one that writes
/// here, writes any.
pub(super) fn read_all(dir: &Path) -> Found {
    let mut found = Found::default();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return found,
        Err(error) => {
            tracing::warn!(dir = %dir.display(), %error, "could not read the saved queues");
            return found;
        }
    };
    // All of them before any is renamed, which could list it twice.
    let mut paths: Vec<_> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    paths.sort();
    for path in paths {
        if is_staged(&path) {
            if let Err(error) = fs::remove_file(&path) {
                tracing::warn!(path = %path.display(), %error, "could not delete what a cut off write of a queue left");
            }
            continue;
        }
        let Some((session, kind)) = parse(&path) else {
            continue;
        };
        let untold = match kind {
            Kind::Queue => {
                match fs::read(&path).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?)) {
                    Ok(saved) => {
                        found.queues.push((session, saved));
                        continue;
                    }
                    Err(error) => {
                        tracing::error!(path = %path.display(), %error, "could not read a session's queue");
                        match aside::set_aside(&path) {
                            Ok(aside) => aside,
                            Err(error) => {
                                tracing::error!(path = %path.display(), %error, "could not set a session's queue aside");
                                continue;
                            }
                        }
                    }
                }
            }
            Kind::Aside if !aside::is_told(&path) => path,
            Kind::Aside | Kind::Told => continue,
        };
        found.untold.entry(session).or_default().push(untold);
    }
    found
}

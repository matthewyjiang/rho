//! The triggers on disk: one file, `<rho home>/daemon/triggers.json`,
//! replaced atomically, so a reader never sees a torn one. The daemon lock
//! guards the folder, so one daemon writes it at a time.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};

use super::book::Book;
use crate::config_writer::{write_bytes_atomically_with_durability, WriteDurability};

const ORIGINAL: u32 = 1;
const PROTECTED: u32 = 2;

/// A daemon must understand every requirement before it may rewrite the file.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Requirement {
    TriggerLimits,
    TriggerOnce,
    PerItem,
}

fn requirements(book: &Book) -> Vec<Requirement> {
    let needed = [
        (book.requires_trigger_limits(), Requirement::TriggerLimits),
        (book.has_once(), Requirement::TriggerOnce),
        (book.has_items(), Requirement::PerItem),
    ];
    let needed = needed.into_iter().filter(|(needed, _)| *needed);
    needed.map(|(_, requirement)| requirement).collect()
}

pub(super) struct Store {
    path: PathBuf,
}

#[derive(Serialize)]
struct FileOut<'a> {
    version: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    requires: Vec<Requirement>,
    /// Read by Rho 3.36 only, which refuses a protected file without it.
    #[serde(skip_serializing_if = "Option::is_none")]
    saved_at: Option<SystemTime>,
    #[serde(flatten)]
    book: &'a Book,
}

#[derive(Deserialize)]
struct FileIn {
    version: u32,
    #[serde(default)]
    requires: Vec<Requirement>,
    #[serde(flatten)]
    book: Book,
}

impl Store {
    pub(super) fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("triggers.json"),
        }
    }

    /// The triggers saved, none when none were.
    ///
    /// # Errors
    ///
    /// When the file is there and can't be read: a write would then lose
    /// what it holds.
    pub(super) fn load(&self) -> io::Result<Book> {
        let read = match fs::read(&self.path) {
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Book::default()),
            Err(error) => return Err(error),
        };
        let file: FileIn = serde_json::from_slice(&read)?;
        let valid = match file.version {
            ORIGINAL => file.requires.is_empty(),
            PROTECTED => !file.requires.is_empty(),
            _ => false,
        };
        if !valid
            || file.book.has_unknown_kind()
            || (file.book.has_once()
                && !file
                    .requires
                    .iter()
                    .any(|req| matches!(req, Requirement::TriggerOnce)))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unsupported trigger state (version {}); use a newer Rho",
                    file.version
                ),
            ));
        }
        // Upgrade before publishing any work, even if no trigger runs or changes.
        if file.version == ORIGINAL && !requirements(&file.book).is_empty() {
            self.save(&file.book)?;
        }
        Ok(file.book.after_restart())
    }

    /// Replaces the file. Flushed, as a run no session took yet must survive
    /// a crash.
    pub(super) fn save(&self, book: &Book) -> io::Result<()> {
        let requires = requirements(book);
        let protected = !requires.is_empty();
        let file = FileOut {
            version: if protected { PROTECTED } else { ORIGINAL },
            requires,
            saved_at: protected.then(SystemTime::now),
            book,
        };
        let bytes = serde_json::to_vec(&file)?;
        write_bytes_atomically_with_durability(&self.path, &bytes, WriteDurability::Durable)?;
        self.path.parent().map_or(Ok(()), crate::daemon::sync_dir)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

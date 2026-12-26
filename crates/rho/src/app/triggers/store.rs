//! The triggers on disk: one file, `<rho home>/daemon/triggers.json`,
//! replaced atomically, so a reader never sees a torn one. The daemon lock
//! guards the folder, so one daemon writes it at a time.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::book::Book;
use crate::config_writer::{write_bytes_atomically_with_durability, WriteDurability};

/// The format of the file. A change to its shape that an older rho would
/// misread bumps it.
const VERSION: u32 = 1;

pub(super) struct Store {
    path: PathBuf,
}

#[derive(Serialize)]
struct FileOut<'a> {
    version: u32,
    #[serde(flatten)]
    book: &'a Book,
}

#[derive(Deserialize)]
struct FileIn {
    version: u32,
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
        if file.version != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("it has version {}, not {VERSION}", file.version),
            ));
        }
        Ok(file.book.after_restart())
    }

    /// Replaces the file. Flushed, as a run no session took yet must survive
    /// a crash.
    pub(super) fn save(&self, book: &Book) -> io::Result<()> {
        let file = FileOut {
            version: VERSION,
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

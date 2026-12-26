//! What one agent last saw in each file, so its `write` does not replace a
//! file that changed since.

use std::{
    collections::HashMap,
    fs::OpenOptions,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use rho_sdk::tool::ToolFileChange;
use serde::{Deserialize, Serialize};

/// The contents one agent last saw in each file, by resolved path.
///
/// Reading or writing a file whole records its contents. An edit records its
/// result only if the agent had seen the text it edited. `write` refuses to
/// replace a file that holds anything else; a file with no record is written
/// as it is.
///
/// Clones share one memory: give an agent's tools clones of one, and each
/// agent its own. It lives in this process unless [`Self::keep_in`] names a
/// file for it.
#[derive(Clone, Debug, Default)]
pub struct SeenFiles(Arc<Mutex<Memory>>);

#[derive(Debug, Default)]
struct Memory {
    versions: HashMap<PathBuf, FileVersion>,
    log: Option<Log>,
}

impl Memory {
    /// Adds `versions` of files this memory has no record of.
    fn add(&mut self, versions: HashMap<PathBuf, FileVersion>) {
        for (path, version) in versions {
            self.versions.entry(path).or_insert(version);
        }
    }

    /// Adds one record to the log, if there is one.
    fn keep(&self, path: &Path, version: FileVersion) {
        if let Some(log) = &self.log {
            if let Err(error) = append(&log.path, path, version) {
                (log.on_error)(&log.path, error);
            }
        }
    }
}

/// Where a memory is kept, and what to do when it can't be.
#[derive(Debug)]
struct Log {
    path: PathBuf,
    on_error: fn(&Path, io::Error),
}

/// One line of the log. The last one for a path counts.
#[derive(Serialize, Deserialize)]
struct Record {
    path: PathBuf,
    #[serde(flatten)]
    version: FileVersion,
}

impl SeenFiles {
    /// Adds what the log at `path` holds of files this memory has no record
    /// of. A log that does not exist holds nothing.
    pub fn load(&self, path: &Path) -> io::Result<()> {
        let logged = read_log(path)?;
        self.lock().add(logged);
        Ok(())
    }

    /// Loads the log at `path`, then keeps the memory there: a later process
    /// that loads it knows what this one saw. A record that can't be added is
    /// passed to `on_error` with the log's path, and lives in this process
    /// only. Fails if the log can't be read, and then keeps nothing there.
    pub fn keep_in(&self, path: PathBuf, on_error: fn(&Path, io::Error)) -> io::Result<()> {
        let logged = read_log(&path)?;
        let mut memory = self.lock();
        memory.log = Some(Log { path, on_error });
        for (file, version) in &memory.versions {
            if logged.get(file) != Some(version) {
                memory.keep(file, *version);
            }
        }
        memory.add(logged);
        Ok(())
    }

    pub(crate) fn version(&self, path: &Path) -> Option<FileVersion> {
        self.lock().versions.get(path).copied()
    }

    /// Records that the agent saw all of `path` as `version`.
    pub(crate) fn saw(&self, path: &Path, version: FileVersion) {
        let mut memory = self.lock();
        if memory.versions.insert(path.to_path_buf(), version) == Some(version) {
            return;
        }
        memory.keep(path, version);
    }

    /// Records that the agent was told all of `path`, which holds `contents`,
    /// or nothing if it isn't there: it need not read it before a `write`.
    /// `path` is as [`std::fs::canonicalize`] writes it.
    pub fn told(&self, path: &Path, contents: &str) {
        self.saw(path, FileVersion::of(contents.as_bytes()));
    }

    /// Records the edits an edit tool made. An edit shows the agent only the
    /// text it matched, so a file that held something the agent had not seen
    /// still does afterwards, under its new name too.
    pub(crate) fn edited(&self, changes: &[ToolFileChange]) {
        for change in changes {
            // `write` makes a deleted file again, and if someone else made
            // it first, the old record refuses to replace theirs.
            if change.is_deleted() {
                continue;
            }
            let new = FileVersion::of(change.new_text().as_bytes());
            let source = change.moved_from().unwrap_or(change.path());
            let old_text = change.old_text().or_else(|| {
                changes
                    .iter()
                    .find(|other| other.is_deleted() && Some(other.path()) == change.moved_from())
                    .and_then(ToolFileChange::old_text)
            });
            let seen = self.version(source);
            let saw_all = match old_text {
                Some(old) => seen == Some(FileVersion::of(old.as_bytes())),
                // The agent made the file.
                None => change.moved_from().is_none(),
            };
            if saw_all {
                self.saw(change.path(), new);
            } else if let Some(seen) = seen {
                self.saw(change.path(), seen);
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Memory> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn read_log(path: &Path) -> io::Result<HashMap<PathBuf, FileVersion>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    Ok(bytes
        .split(|byte| *byte == b'\n')
        // Blank, or cut short by a crash.
        .filter_map(|line| serde_json::from_slice::<Record>(line).ok())
        .map(|record| (record.path, record.version))
        .collect())
}

fn append(log: &Path, path: &Path, version: FileVersion) -> io::Result<()> {
    let record = serde_json::to_string(&Record {
        path: path.to_path_buf(),
        version,
    })?;
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    // The newline comes first, so a line cut short never spoils the next.
    options
        .open(log)?
        .write_all(format!("\n{record}").as_bytes())
}

/// A file's exact contents, as a 64-bit FNV-1a hash and a length. Written out
/// rather than `std::hash::DefaultHasher`, whose output may change between
/// compilers: a later build of rho reads the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileVersion {
    hash: u64,
    len: u64,
}

impl FileVersion {
    /// Extend it with [`Self::push`] for contents that arrive in chunks.
    pub(crate) const EMPTY: Self = Self {
        hash: 0xcbf2_9ce4_8422_2325,
        len: 0,
    };

    pub(crate) fn of(contents: &[u8]) -> Self {
        let mut version = Self::EMPTY;
        version.push(contents);
        version
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) {
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        self.hash = chunk.iter().fold(self.hash, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(PRIME)
        });
        self.len += chunk.len() as u64;
    }
}

#[cfg(test)]
#[path = "seen_files_tests.rs"]
mod tests;

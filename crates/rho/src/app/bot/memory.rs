//! The bot's memory: one `MEMORY.md` for all of it, in the folder of its
//! private chat. Each turn there and in every channel is told it, and it edits
//! it from any of them with the ordinary file tools, which keep an edit from
//! undoing one made meanwhile (see [`SeenFiles`]).

use std::path::{Path, PathBuf};

use rho_tools::SeenFiles;
use serde_json::json;

use super::session::as_resolved;

/// The file's name.
pub(super) const FILE: &str = "MEMORY.md";

/// The file beside it with a line for each thing talked over or done, by which
/// the bot finds the conversation again. No turn is told what it says.
pub(super) const LOG: &str = "log.md";

/// The bytes one should have at most.
//
// 22 realistic entries were 1,191 bytes, so about 75 fit, in roughly 1,000
// tokens.
pub(super) const FULL: u64 = 4 * 1024;

/// Over this many bytes, in the file or quoted for the model, none of one is
/// told.
//
// 16 times what it should have is still a tenth of a small model's window.
const READABLE: u64 = 16 * FULL;

/// The memory, as a turn is told it.
pub(super) struct Memory {
    pub(super) path: PathBuf,
    /// Empty if there is none, or none that is read.
    pub(super) text: String,
    /// What is wrong with it, as sentences to add, each after a space.
    pub(super) note: String,
}

/// The memory in `folder`. What a turn is told of it, its agent has `seen`.
pub(super) fn read(folder: &Path, seen: &SeenFiles) -> Memory {
    let path = folder.join(FILE);
    let (text, note) = match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
        // A link could lead anywhere.
        Ok(file) if is_alone(&path) && as_resolved(&path).is_some() => told(&path, file.len()),
        _ => (String::new(), " It is a link or can't be read.".to_owned()),
    };
    // Of one that it isn't told it saw nothing, so it has to read it before a
    // `write`.
    if let Ok(folder) = std::fs::canonicalize(folder) {
        seen.told(&folder.join(FILE), &text);
    }
    Memory { path, text, note }
}

/// The text of the memory at `path`, of `size` bytes, and what is wrong with it.
fn told(path: &Path, size: u64) -> (String, String) {
    let long = |unread: &str| format!(" It is {size} bytes long{unread}. Shorten it to {FULL}.");
    if size > READABLE {
        return (String::new(), long(", too long to be shown here"));
    }
    match std::fs::read_to_string(path) {
        // Quoted for the model, a control character takes six bytes.
        Ok(text) if json!(text).to_string().len() as u64 > READABLE => {
            (String::new(), long(", too long to be shown here"))
        }
        Ok(text) if size > FULL => (text, long("")),
        Ok(text) => (text, String::new()),
        Err(error) => (String::new(), format!(" It could not be read: {error}.")),
    }
}

/// Whether what is at `path`, if anything, is a file with no other name: what
/// is written into one that has another changes that too.
pub(super) fn is_alone(path: &Path) -> bool {
    match path.symlink_metadata() {
        Ok(file) => file.is_file() && names(&file) == 1,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

#[cfg(unix)]
fn names(file: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::nlink(file)
}

#[cfg(not(unix))]
fn names(_file: &std::fs::Metadata) -> u64 {
    // Windows doesn't tell without opening it, and no tool of the session
    // can give a file another name.
    1
}

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;

//! Saved sessions the index does not name: whether one is still on disk, and
//! why it is not found. Callers forget what they keep for a session that is
//! gone, so one that only cannot be read must not look gone.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::Context;

use super::{index, layout::transcripts_in, persistence::read_session_cwd};

/// The transcripts under `root` of the sessions `ids`, by id. The index names
/// only sessions it could read, so one it misses may still be there. Fails
/// when that cannot be told, as when `root` no longer holds the index that
/// was just read: its folder went away, and at most an empty one is there.
pub(super) fn left_on_disk(
    root: &Path,
    ids: &HashSet<&str>,
) -> anyhow::Result<HashMap<String, PathBuf>> {
    let looked = || format!("could not look for saved sessions in {}", root.display());
    let index = root.join(index::INDEX_FILE_NAME);
    fs::metadata(index).with_context(looked)?;
    let mut found = HashMap::new();
    for entry in fs::read_dir(root).with_context(looked)? {
        let dir = entry.with_context(looked)?.path();
        match fs::metadata(&dir) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => continue,
            // Deleted meanwhile, or a link to nothing.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(looked),
        }
        let there = transcripts_in(&dir, |id| ids.contains(id));
        found.extend(there.with_context(looked)?);
    }
    Ok(found)
}

/// Why session `id`, whose transcript is on disk, is not found.
pub(super) fn unread(id: &str, transcript: &Path) -> anyhow::Error {
    let path = transcript.display();
    match read_session_cwd(transcript) {
        Ok(cwd) => anyhow::anyhow!(
            "session {id} is saved in {path}, which is not the place for its workspace {}",
            cwd.display()
        ),
        Err(error) => error.context(format!("could not read session {id} from {path}")),
    }
}

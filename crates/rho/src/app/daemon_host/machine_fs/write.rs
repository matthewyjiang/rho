//! What `rho/fs/write` does: puts a file's whole new text in place of what
//! the client says is there, and nothing in place of anything else.
//!
//! rho's own tools rewrite a file in place under a lock on the file itself
//! ([`rho_tools::lock_for_rewrite`]), so a save takes that lock before it
//! reads what is there, and holds it until its own file has the name. A tool
//! that waited for the lock then finds the path names another file, and
//! writes nothing. What takes no lock, such as a shell command, an agent on
//! another runtime, or a `write` to a file its agent never saw, is caught by
//! the file's stamp and identity, checked last before the rename.

use std::{
    fs::{self, File, Metadata},
    io,
    path::{Component, Path, PathBuf},
};

use rho_protocol::{
    methods::{FsWrite, FsWriteOver, FsWriteParams},
    ErrorCode, RpcError,
};
use rho_tools::{lock_for_rewrite, locked_path_identity_matches};
use sha2::{Digest as _, Sha256};

use super::{failed, modified_ns, not_a_folder};
use crate::{
    config_writer::{self, StagedAccess, StagedFile, WriteDurability},
    git::is_missing,
};

/// How often a write looks again at what is there after another writer
/// moved it meanwhile, before it answers [`FsWrite::Changed`].
//
// A try is lost only to a write or a delete that lands within it, and the
// next sees what that left: mostly other bytes or no file, which end it. Two
// saves of one text sent at once, the case that needs a second look, need
// just one.
const TRIES: usize = 3;

/// Writes `params.text`, as `write` answers.
pub(super) fn write(params: FsWriteParams) -> Result<FsWrite, RpcError> {
    let FsWriteParams {
        folder,
        path,
        text,
        over,
        ..
    } = params;
    let expected = match over {
        FsWriteOver::File { sha256 } => Some(sha256),
        FsWriteOver::Nothing => None,
        _ => {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "this daemon doesn't know what the write is over; update rho",
            ))
        }
    };
    let in_folder = Path::new(folder.as_str());
    if !in_folder.is_dir() {
        return Err(not_a_folder(&folder));
    }
    let write = Write {
        folder: in_folder,
        // An absolute path replaces the folder.
        path: in_folder.join(path.as_str()),
        text: text.as_bytes(),
        expected,
    };
    for _ in 0..TRIES {
        let tried = write
            .attempt()
            .map_err(|error| failed(format!("Couldn't write {}: {error}", write.path.display())))?;
        if let Tried::Answer(answer) = tried {
            return Ok(answer);
        }
    }
    Ok(FsWrite::Changed)
}

struct Write<'a> {
    folder: &'a Path,
    path: PathBuf,
    text: &'a [u8],
    /// The digest of the file the client read; `None` for no file.
    expected: Option<String>,
}

/// How one try went.
enum Tried {
    Answer(FsWrite),
    /// The file was replaced or deleted during the try, which wrote nothing.
    Moved,
}

impl Write<'_> {
    fn attempt(&self) -> io::Result<Tried> {
        let there = match fs::metadata(&self.path) {
            Ok(metadata) => Some(metadata),
            Err(error) if is_missing(&error) => None,
            Err(error) => return Err(error),
        };
        match (there, &self.expected) {
            (Some(metadata), _) if metadata.is_file() => self.replace_if_there(),
            (None, None) => self.create(),
            (_, Some(_)) => Ok(Tried::Answer(FsWrite::Gone)),
            (Some(_), None) => Ok(Tried::Answer(FsWrite::Changed)),
        }
    }

    /// [`Self::replace`] for a file that may be deleted meanwhile: a step
    /// that finds nothing there asks for another look.
    fn replace_if_there(&self) -> io::Result<Tried> {
        match self.replace() {
            Err(error) if is_missing(&error) => Ok(Tried::Moved),
            tried => tried,
        }
    }

    /// Replaces the file there if it holds what the client read.
    fn replace(&self) -> io::Result<Tried> {
        let target = self.path.canonicalize()?;
        config_writer::ensure_writable(&target)?;
        let file = lock_for_rewrite(&target, "the file", "")?;
        if !self.leads_to(&target, &file)? {
            return Ok(Tried::Moved);
        }
        let before = file.metadata()?;
        let held = digest(&file)?;
        if held == hex::encode(Sha256::digest(self.text)) {
            return Ok(Tried::Answer(written(&before)));
        }
        if self.expected.as_ref() != Some(&held) {
            return Ok(Tried::Answer(FsWrite::Changed));
        }
        let staged = StagedFile::beside(
            &target,
            self.text,
            StagedAccess::Like(&file),
            WriteDurability::Durable,
        )?;
        // Read before the rename: after it, the stamp may be a later write's.
        let answer = written(&staged.metadata()?);
        if written(&file.metadata()?) != written(&before) || !self.leads_to(&target, &file)? {
            return Ok(Tried::Moved);
        }
        staged.replace(&target)?;
        Ok(Tried::Answer(answer))
    }

    /// Whether the path still leads to `target`, and `target` still names
    /// the locked `file`.
    fn leads_to(&self, target: &Path, file: &File) -> io::Result<bool> {
        Ok(self.path.canonicalize()? == target
            && locked_path_identity_matches(file, target, "the file")?)
    }

    /// Makes the file where nothing is, never replacing one that appears
    /// meanwhile.
    fn create(&self) -> io::Result<Tried> {
        let folders = MissingFolders::make(self.folder, &self.path)?;
        let mut target = config_writer::link_destination(&self.path);
        // A canonical path may be longer than the 260 characters Windows
        // takes otherwise. It is also taken literally, so what Windows trims
        // from a name, such as a last dot, is trimmed first.
        if cfg!(windows) {
            target = std::path::absolute(target)?;
            if let (Some(parent), Some(name)) = (target.parent(), target.file_name()) {
                target = parent.canonicalize()?.join(name);
            }
        }
        let staged = StagedFile::beside(
            &target,
            self.text,
            StagedAccess::Umask,
            WriteDurability::Durable,
        )?;
        let answer = written(&staged.metadata()?);
        match staged.create(&target) {
            Ok(()) => {
                folders.keep();
                Ok(Tried::Answer(answer))
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(Tried::Moved),
            Err(error) => Err(error),
        }
    }
}

/// The answer for a file that holds the text, with its stamp.
fn written(metadata: &Metadata) -> FsWrite {
    FsWrite::Written {
        size: metadata.len(),
        modified_ns: modified_ns(metadata),
    }
}

/// The SHA-256 of all `file` holds, in lowercase hex, read a piece at a
/// time: the file may have grown to any size since the client read it.
fn digest(mut file: &File) -> io::Result<String> {
    let mut hasher = digest_io::IoWrapper(Sha256::new());
    io::copy(&mut file, &mut hasher)?;
    Ok(hex::encode(hasher.0.finalize()))
}

/// The folders made for a new file, removed again unless the file was made.
struct MissingFolders(Vec<PathBuf>);

impl MissingFolders {
    /// Makes the folders missing between `folder` and the file at `path`,
    /// never `folder` itself, and none for a path that leads out of it.
    fn make(folder: &Path, path: &Path) -> io::Result<Self> {
        let mut made = Self(Vec::new());
        let Some(parents) = path.strip_prefix(folder).ok().and_then(Path::parent) else {
            return Ok(made);
        };
        if !parents
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return Ok(made);
        }
        let mut at = folder.to_owned();
        for part in parents {
            at.push(part);
            if at.is_dir() {
                continue;
            }
            match fs::create_dir(&at) {
                Ok(()) => made.0.push(at.clone()),
                // Another writer made it since; if it is no folder, making
                // the file fails.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Ok(made)
    }

    fn keep(mut self) {
        self.0.clear();
    }
}

impl Drop for MissingFolders {
    fn drop(&mut self) {
        for folder in self.0.iter().rev() {
            // One something else was put in meanwhile stays.
            let _ = fs::remove_dir(folder);
        }
    }
}

#[cfg(test)]
#[path = "write_tests.rs"]
mod tests;

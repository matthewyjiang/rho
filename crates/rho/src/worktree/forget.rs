//! Having git forget the worktrees of a deleted folder, all or none.
//!
//! Git forgets one worktree at a time, each in a repository of its own, so
//! one can fail after another is forgotten, as where a repository became
//! read-only. What git keeps of each is therefore copied first, and put back
//! when a later one fails: the folder then goes back to its place whole.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use super::InFolder;

/// Why git didn't forget the worktrees of a folder.
#[derive(Debug)]
pub(crate) struct NotForgotten {
    pub(crate) error: String,
    /// Whether git has all of them again. If not, the folder can't go back:
    /// only forgetting the rest finishes what was begun.
    pub(crate) undone: bool,
}

/// Has git forget each of `worktrees` of the folder that was at `path`,
/// whose place is empty, calling `forgot` after each. Branches stay.
pub(crate) async fn forget_all(
    path: &Path,
    worktrees: &[InFolder],
    forgot: impl Fn(),
) -> Result<(), NotForgotten> {
    let mut spares = Vec::new();
    for worktree in worktrees {
        let forgotten = async {
            let spare = Spare::of(&worktree.linked.admin)
                .map_err(|error| format!("could not copy what git keeps of it: {error}"))?;
            spares.push(spare);
            let at = path.join(&worktree.place);
            let forgotten = worktree.linked.forget(&at).await;
            forgotten.map_err(|error| error.to_string())
        };
        if let Err(error) = forgotten.await {
            let mut undone = true;
            for spare in &spares {
                if let Err(error) = spare.put_back() {
                    let admin = spare.admin.display();
                    tracing::error!(%admin, %error, "could not put back what git kept of a worktree");
                    undone = false;
                }
            }
            return Err(NotForgotten {
                error: format!("{}: {error}", worktree.place.display()),
                undone,
            });
        }
        forgot();
    }
    Ok(())
}

/// A copy of what a repository keeps of one worktree.
struct Spare {
    admin: PathBuf,
    copy: tempfile::TempDir,
}

impl Spare {
    fn of(admin: &Path) -> io::Result<Self> {
        let copy = tempfile::tempdir()?;
        copy_missing(admin, copy.path())?;
        Ok(Self {
            admin: admin.to_owned(),
            copy,
        })
    }

    /// Puts back what is gone, unless git gave the directory to another
    /// worktree meanwhile.
    fn put_back(&self) -> io::Result<()> {
        let names = |dir: &Path| fs::read(dir.join("gitdir"));
        match names(&self.admin) {
            Ok(named) if named != names(self.copy.path())? => {
                return Err(io::Error::other("git gave its place to another worktree"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        copy_missing(self.copy.path(), &self.admin)
    }
}

/// Copies each file and folder of `from` that `to` lacks, with its times:
/// git trusts the index only by when it was written. Sockets, as a file
/// watcher's, are left out.
fn copy_missing(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_missing(&from, &to)?;
        } else if kind.is_file() && !to.exists() {
            let metadata = entry.metadata()?;
            let mut copy = fs::File::create(&to)?;
            io::copy(&mut fs::File::open(&from)?, &mut copy)?;
            copy.set_modified(metadata.modified()?)?;
            copy.set_permissions(metadata.permissions())?;
        }
    }
    Ok(())
}

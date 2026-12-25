//! What a daemon that ended midway through deleting a folder left of it, for
//! the next one to finish or undo.

use std::{collections::HashSet, path::Path};

use super::{
    folder::{Folder, InFolder, Linked, Unfit},
    present,
    scan::scan,
};

/// What is left of a folder deleted from its place.
#[derive(Debug)]
pub(crate) struct Left {
    /// The worktrees of it that git still has, or a leftover.
    pub(crate) folder: Folder,
    /// Whether a worktree of it is in its place again, so that what git and
    /// a job say is of that one.
    pub(crate) back: bool,
    /// Whether git no longer has all of its worktrees, so that it can't go
    /// back to its place, unless [`Self::away`] is all there is to it.
    pub(crate) begun: bool,
    /// Whether what a worktree's `.git` file names is gone: git forgot it, or
    /// its repository went away.
    pub(crate) away: bool,
}

/// What is left at `deleted` of the folder deleted from `path`.
pub(crate) async fn left_of(deleted: &Path, path: &Path) -> Result<Left, Unfit> {
    let (Some(root), Some(name)) = (path.parent(), path.file_name()) else {
        let named = path.display();
        return Err(Unfit::Unreadable(format!("{named} is no folder's place")));
    };
    let is_back = |place: &Path| path.join(place).join(".git").exists();
    let mut left = Left {
        folder: Folder::Leftover,
        back: is_back(Path::new("")),
        begun: false,
        away: false,
    };
    if present(&deleted.join(".git"))? {
        if !left.back {
            if let Some(linked) = Linked::left_at(deleted, root, Path::new(name))? {
                let head = linked.head().await?;
                left.folder = Folder::Worktree(linked, head);
            }
        }
        return Ok(left);
    }
    let found = scan(deleted, HashSet::new()).await;
    // As what git forgot of a worktree is, once put back only in part.
    left.begun = found.refused.is_some();
    let mut worktrees = Vec::new();
    for (place, _) in found.worktrees {
        if is_back(&place) {
            left.back = true;
            continue;
        }
        let below = Path::new(name).join(&place);
        // Else its name was given to another worktree since.
        match Linked::left_at(&deleted.join(&place), root, &below)? {
            Some(linked) => worktrees.push(InFolder::read(place, linked).await?),
            None => left.begun = true,
        }
    }
    for place in found.lost {
        match is_back(&place) {
            true => left.back = true,
            false => (left.begun, left.away) = (true, true),
        }
    }
    if !worktrees.is_empty() {
        left.folder = Folder::Worktrees(worktrees);
    }
    Ok(left)
}

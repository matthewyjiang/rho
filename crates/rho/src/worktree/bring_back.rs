//! Adding back one worktree of a folder that held several, so that doing it
//! again after it failed, or was cut short, goes on from there.
//!
//! What came back before stays as it is: someone may have worked in it. A
//! checkout cut short is taken away and made again, but only when it holds
//! nothing but files as the commit has them.

use std::path::{Path, PathBuf};

use rho_protocol::SessionWorktree;

use super::{
    folder::{admin_named_by, Linked},
    present, repository, restore, succeeded, Aside, Checkout, Unfit, WorktreeError,
};

/// A worktree to add back.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ToBringBack<'a> {
    /// The folder of the worktree directory it is in, and its place there.
    pub(crate) folder: &'a Path,
    pub(crate) place: &'a Path,
    /// The Git directory its repository's worktrees share.
    pub(crate) git_dir: &'a Path,
    /// The commit it had checked out.
    pub(crate) commit: &'a str,
    /// The branch it had checked out, `None` when it was on none.
    pub(crate) branch: Option<&'a str>,
}

impl ToBringBack<'_> {
    /// Adds it back, unless it is there already. Adds to `left` where the
    /// files of a checkout it took away are, which the caller deletes, also
    /// when this fails.
    pub(crate) async fn bring_back(self, left: &mut Vec<PathBuf>) -> Result<(), WorktreeError> {
        let at = self.folder.join(self.place);
        if !present(self.git_dir)? {
            return Err(self.failed("the repository is no longer there"));
        }
        repository::is_git_dir(self.git_dir).await?;
        if self.is_back(&at)? {
            return Ok(());
        }
        if present(&at)? && std::fs::remove_dir(&at).is_err() {
            if !self.is_cut_short(&at).await? {
                return Err(self.failed(&format!(
                    "{} holds files that aren't the commit's; move it away first",
                    at.display()
                )));
            }
            self.take_away(&at, left).await?;
        }
        // Moved away, or left by a delete git refused to finish.
        if repository::lists(self.git_dir, &at).await? {
            self.linked().forget(&at).await?;
        }
        let worktree = SessionWorktree {
            branch: self.branch.unwrap_or_default().to_owned(),
            path: at.clone(),
            origin: self.git_dir.to_owned(),
        };
        let checkout = match self.branch {
            Some(_) => Checkout::Branch,
            None => Checkout::Detached,
        };
        let restored = restore(&worktree, self.commit, &at, checkout).await;
        // Git keeps one whose hook failed, which would pass for finished the
        // next time. Nothing but the hook has been in it.
        if restored.is_err() && present(&at)? {
            if let Err(error) = self.take_away(&at, left).await {
                tracing::warn!(path = %at.display(), %error, "could not take away a worktree whose hook failed");
            }
        }
        restored
    }

    /// Whether the worktree is at `at` with its checkout finished: git
    /// writes the index last.
    fn is_back(&self, at: &Path) -> Result<bool, WorktreeError> {
        let (Some(root), Some(name)) = (self.folder.parent(), self.folder.file_name()) else {
            return Ok(false);
        };
        let below = Path::new(name).join(self.place);
        // One that can't be read is one cut short, or not ours.
        let linked = Linked::left_at(at, root, &below).ok().flatten();
        Ok(linked.is_some_and(|linked| {
            linked.common == self.git_dir && linked.admin.join("index").is_file()
        }))
    }

    /// Whether what is at `at` holds nothing but files the commit has, as it
    /// has them.
    async fn is_cut_short(&self, at: &Path) -> Result<bool, WorktreeError> {
        // A repository of its own.
        if matches!(admin_named_by(at), Err(Unfit::HoldsRepository(_))) {
            return Ok(false);
        }
        // What `restore` checks out: the branch may have moved since.
        let tip = match self.branch {
            Some(branch) => repository::tip_of(self.git_dir, branch).await?,
            None => None,
        };
        let commit = tip.as_deref().unwrap_or(self.commit);
        self.linked().lacks_only(at, commit).await
    }

    /// Takes the checkout at `at` from its place and has git forget it.
    async fn take_away(&self, at: &Path, left: &mut Vec<PathBuf>) -> Result<(), WorktreeError> {
        let (Some(root), Some(name)) = (
            self.folder.parent(),
            self.folder.file_name().and_then(|name| name.to_str()),
        ) else {
            return Err(self.failed("its folder has no name"));
        };
        // Git locks one until its checkout is finished. It fails for one git
        // no longer has, or that isn't locked.
        let args = ["worktree".as_ref(), "unlock".as_ref(), at.as_os_str()];
        let _ = succeeded(self.git_dir, "worktree unlock", args).await;
        let aside = Aside::deleted(root, name);
        std::fs::rename(at, &aside).map_err(|error| WorktreeError::Io {
            path: at.to_owned(),
            error,
        })?;
        left.push(aside);
        match repository::lists(self.git_dir, at).await? {
            true => self.linked().forget(at).await,
            false => Ok(()),
        }
    }

    /// The repository, for what needs no worktree of its own.
    fn linked(&self) -> Linked {
        Linked {
            admin: self.git_dir.to_owned(),
            common: self.git_dir.to_owned(),
        }
    }

    fn failed(&self, detail: &str) -> WorktreeError {
        WorktreeError::Git {
            action: "worktree add".to_owned(),
            repository: self.git_dir.to_owned(),
            detail: detail.to_owned(),
        }
    }
}

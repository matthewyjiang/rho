//! Adding back one worktree of a folder that held several, so that doing it
//! again after it failed, or was cut short, goes on from there.
//!
//! What came back before stays as it is: someone may have worked in it. Git
//! keeps a worktree locked, for a reason only rho gives ([`ADDING`]), from
//! before its first file until rho knows that git is done. One still locked
//! so is taken away and made again, but only when no process works there,
//! as a git that outlived its daemon does, and when it holds nothing but
//! files as the commit has them, and no commits of its own.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use super::{
    add_back, answered,
    aside::{is_folder, remove_empty_folders},
    folder::{admin_named_by, in_git_dir, lacks_only, Linked},
    present, succeeded, supervised,
    unowned::main_checkout,
    Aside, Checkout, Unfit, WorktreeError,
};

/// Why git keeps a worktree locked while rho adds it back.
const ADDING: &str = "rho is adding it";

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
        self.git("rev-parse", ["rev-parse", "--git-dir"]).await?;
        self.refuse_links()?;
        let kept = self.kept()?;
        if let Some(linked) = kept.as_ref().filter(|linked| !is_adding(linked)) {
            let named = admin_named_by(&at).ok().flatten();
            let there = named.as_ref() == Some(&linked.admin);
            if there && linked.admin.join("index").is_file() {
                return Ok(());
            }
            // The command deletes whatever is there.
            let first = match present(&at)? {
                true => "move away what is there, then run",
                false => "run",
            };
            return Err(self.failed(&format!(
                "git has a worktree at {at}, but it isn't there whole; if you moved it, move it back, else {first} `git worktree remove --force --force {at}` in the repository",
                at = at.display()
            )));
        }
        let checkout = match self.branch {
            Some(_) => Checkout::Branch,
            None => Checkout::Detached,
        };
        let branch = self.branch.unwrap_or_default();
        let add = add_back(
            self.git_dir,
            Some(self.git_dir),
            branch,
            self.commit,
            &at,
            checkout,
        )
        .await?;
        if kept.is_some() {
            self.refuse_worked_in().await?;
        }
        // Also when its folder is gone: git's record of it names them.
        if let Some(linked) = &kept {
            if let Some(own) = own_commit(linked, &add.commit).await? {
                return Err(self.failed(&format!(
                    "the checkout at {} {}",
                    at.display(),
                    on_no_branch(&own)
                )));
            }
        }
        // Empty folders are in nobody's way, such as those of a read cut
        // short.
        let in_the_way = present(&at)? && !remove_empty_folders(&at);
        match &kept {
            Some(linked)
                if in_the_way
                    && may_be(linked, &at)
                    && lacks_only(self.git_dir, &at, &add.commit).await? =>
            {
                self.take_away(linked, &at, left).await?;
            }
            _ if in_the_way => {
                return Err(self.failed(&format!(
                    "{} holds files that aren't as the commit has them; move it away first",
                    at.display()
                )));
            }
            Some(linked) => linked.forget_locked(&at).await?,
            None => {}
        }
        let added = self.add(&at, add.args).await;
        if added.is_err() {
            // Git keeps one whose hook failed. Nothing but the hook has been
            // in it.
            if let Some(linked) = self.kept()?.filter(is_adding) {
                if let Err(error) = self.take_away(&linked, &at, left).await {
                    tracing::warn!(path = %at.display(), %error, "could not take away a worktree git did not finish");
                }
            }
            // Made for git to run in.
            let _ = std::fs::remove_dir(self.folder);
        }
        added
    }

    /// Adds it at `at`, locked until git and its hook are done.
    async fn add(&self, at: &Path, args: Vec<OsString>) -> Result<(), WorktreeError> {
        std::fs::create_dir_all(self.folder).map_err(|error| WorktreeError::Io {
            path: self.folder.to_owned(),
            error,
        })?;
        let locked = ["worktree", "add", "--lock", "--reason", ADDING];
        let hooks = self.hooks().await?;
        let args = hooks
            .into_iter()
            .chain(locked.map(OsString::from))
            .chain(args);
        let args = in_git_dir(self.git_dir, args);
        // From the folder, where a later daemon sees it at work. Where rho
        // can't see that, on Windows, git and what its hook started end with
        // this daemon.
        match cfg!(windows) {
            true => supervised(self.folder, "worktree add", args).await?,
            false => succeeded(self.folder, "worktree add", args).await?,
        };
        let unlock = ["worktree".as_ref(), "unlock".as_ref(), at.as_os_str()];
        self.git("worktree unlock", unlock).await
    }

    /// The setting for git to find the repository's hooks from elsewhere: it
    /// takes a relative `core.hooksPath`, as husky sets, from where it runs.
    async fn hooks(&self) -> Result<Vec<OsString>, WorktreeError> {
        let get = ["config", "--type=path", "--get", "core.hooksPath"];
        let get = in_git_dir(self.git_dir, get);
        let Some(hooks) = answered(self.git_dir, "config", get).await? else {
            return Ok(Vec::new());
        };
        // An empty one means no hooks.
        if hooks.is_empty() || Path::new(&hooks).is_absolute() {
            return Ok(Vec::new());
        }
        let hooks = main_checkout(self.git_dir).await?.join(hooks);
        let mut setting = OsString::from("core.hooksPath=");
        setting.push(hooks);
        Ok(vec!["-c".into(), setting])
    }

    /// What git keeps of a worktree in this one's place, whether that is
    /// there or not.
    fn kept(&self) -> Result<Option<Linked>, WorktreeError> {
        let (root, name) = self.folder_in_root()?;
        let below = Path::new(name).join(self.place);
        Linked::kept_for(self.git_dir, root, &below)
    }

    /// Refuses a place that is not a folder, or is reached through something
    /// that isn't: what a link leads to is none of rho's.
    fn refuse_links(&self) -> Result<(), WorktreeError> {
        let mut at = self.folder.to_owned();
        let below = self.place.components().map(Some);
        for part in [None].into_iter().chain(below) {
            if let Some(part) = part {
                at.push(part);
            }
            if present(&at)? && !is_folder(&at) {
                return Err(self.failed(&format!(
                    "{} is a link or a file, not a folder; move it away first",
                    at.display()
                )));
            }
        }
        Ok(())
    }

    /// Refuses while a process works in the folder: the git of a daemon that
    /// was killed goes on, and on failing deletes what is at its place, by
    /// then another checkout.
    async fn refuse_worked_in(&self) -> Result<(), WorktreeError> {
        let folder = self.folder.display();
        match crate::process_cwds::scan().await {
            Some(cwds) if cwds.iter().any(|cwd| cwd.starts_with(self.folder)) => {
                Err(self.failed(&format!(
                    "a process still works in {folder}, perhaps an earlier `git worktree add`; try again once it ended"
                )))
            }
            Some(_) => Ok(()),
            None if cfg!(windows) => Ok(()),
            None => Err(self.failed(&format!(
                "rho can't see on this platform whether a git still works in {folder}"
            ))),
        }
    }

    /// Takes the checkout at `at`, which git has as `linked`, from its place
    /// and has git forget it.
    async fn take_away(
        &self,
        linked: &Linked,
        at: &Path,
        left: &mut Vec<PathBuf>,
    ) -> Result<(), WorktreeError> {
        if present(at)? {
            let (root, name) = self.folder_in_root()?;
            // The next try has git forget it, if this one doesn't get to.
            let aside = Aside::deleted(root, name);
            let aside = Aside::forgotten(&aside).unwrap_or(aside);
            std::fs::rename(at, &aside).map_err(|error| WorktreeError::Io {
                path: at.to_owned(),
                error,
            })?;
            left.push(aside);
        }
        linked.forget_locked(at).await
    }

    /// The worktree directory, and the folder's name there.
    fn folder_in_root(&self) -> Result<(&Path, &str), WorktreeError> {
        let name = self.folder.file_name().and_then(|name| name.to_str());
        self.folder
            .parent()
            .zip(name)
            .ok_or_else(|| self.failed("its folder has no name"))
    }

    async fn git(
        &self,
        action: &str,
        args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
    ) -> Result<(), WorktreeError> {
        let args = in_git_dir(self.git_dir, args);
        succeeded(self.git_dir, action, args).await.map(drop)
    }

    fn failed(&self, detail: &str) -> WorktreeError {
        WorktreeError::Git {
            action: "worktree add".to_owned(),
            repository: self.git_dir.to_owned(),
            detail: detail.to_owned(),
        }
    }
}

/// Whether git keeps `linked` as [`ToBringBack::add`] has it until it is done.
fn is_adding(linked: &Linked) -> bool {
    crate::git::read_small(&linked.admin.join("locked"))
        .is_some_and(|reason| reason.trim_end() == ADDING)
}

/// What a checkout has that keeps it in its place for `commit`, which no
/// branch has, and how a person gets past that.
pub(crate) fn on_no_branch(commit: &str) -> String {
    format!(
        "has commits that are on no branch; run `git branch <name> {commit}` in its repository first"
    )
}

/// The commit that `linked`, being added at `commit`, has checked out instead
/// when no branch or tag has it. A `HEAD` git can't read is most likely one it
/// had not written yet.
async fn own_commit(linked: &Linked, commit: &str) -> Result<Option<String>, WorktreeError> {
    match linked.head().await {
        Ok(head) if head.branch().is_none() && head.commit() != commit => {
            let commits = linked.commits(&head).await?;
            Ok((commits > 0).then(|| head.commit().to_owned()))
        }
        Ok(_) | Err(_) => Ok(None),
    }
}

/// Whether what is at `at` can be the unfinished checkout of `linked`: its
/// `.git` file says so, or git had not written that yet.
fn may_be(linked: &Linked, at: &Path) -> bool {
    match admin_named_by(at) {
        Ok(Some(admin)) => admin == linked.admin,
        Ok(None) => matches!(present(&at.join(".git")), Ok(false)),
        Err(Unfit::HoldsRepository(_) | Unfit::Unreadable(_) | Unfit::InWorktree(..)) => false,
    }
}

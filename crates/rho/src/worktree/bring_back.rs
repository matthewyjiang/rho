//! Adding back one worktree of a folder that held several, so that doing it
//! again after it failed, or was cut short, goes on from there.
//!
//! What came back before stays as it is: someone may have worked in it. Git
//! keeps a worktree locked, for a reason only rho gives ([`ADDING`]), from
//! before its first file until rho knows that git is done. One still locked
//! so is taken away and made again, but only when no process works there,
//! as a git that outlived its daemon does, and when it holds nothing but
//! files as the commit has them, and git's record of it no work of its own.
//! In doubt, or when git gives no answer, both stay. One git had finished may
//! also hold files git ignores ([`ToBringBack::finished`]).
//!
//! A worktree that is a folder by itself is added back by a plain `git
//! worktree add` ([`super::restore`]). [`ToBringBack::take_half_added`] takes
//! away what is left of a killed one, by the same rule.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use rho_sdk::CancellationToken;

use super::{
    adding::{Adding, ByHand},
    answered,
    aside::{is_folder, remove_empty_folders},
    folder::{admin_named_by, in_git_dir, lacks_only, survey, Folder, Linked},
    present,
    programs::{as_the_persons, Allowed},
    ran,
    restore::{add_back, AddBack},
    succeeded,
    unowned::main_checkout,
    Aside, Checkout, Head, Ran, Unfit, WorktreeError,
};

/// Why git keeps a worktree locked while rho adds it back.
const ADDING: &str = "rho is adding it";

/// Why git itself keeps one locked until it wrote the index, in English.
const INITIALIZING: &str = "initializing";

/// A worktree to add back.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ToBringBack<'a> {
    /// The folder of the worktree directory it is in, and its place there:
    /// empty when it is that folder itself.
    pub(crate) folder: &'a Path,
    pub(crate) place: &'a Path,
    /// The Git directory its repository's worktrees share.
    pub(crate) git_dir: &'a Path,
    /// The commit it had checked out.
    pub(crate) commit: &'a str,
    /// The branch it had checked out, `None` when it was on none.
    pub(crate) branch: Option<&'a str>,
    /// Who lets git start the programs its repository's own settings name.
    pub(crate) allowed: Allowed,
}

impl ToBringBack<'_> {
    /// Adds it back, unless it is there already. Adds to `left` where the
    /// files of a checkout it took away are, which the caller deletes, also
    /// when this fails. Once `stopping`, git ends, and what it had made of the
    /// checkout stays for the next try to take away.
    pub(crate) async fn bring_back(
        self,
        left: &mut Vec<PathBuf>,
        stopping: &CancellationToken,
    ) -> Result<(), WorktreeError> {
        let at = self.at();
        if !present(self.git_dir)? {
            return Err(self.failed("the repository is no longer there"));
        }
        self.git("rev-parse", ["rev-parse", "--git-dir"]).await?;
        self.refuse_links()?;
        let kept = self.kept()?;
        let whole = |linked: &Linked| {
            let named = admin_named_by(&at).ok().flatten();
            named.as_ref() == Some(&linked.admin) && linked.admin.join("index").is_file()
        };
        let adding = kept.as_ref().is_none_or(is_adding);
        if !adding && kept.as_ref().is_some_and(whole) {
            return Ok(());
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
            checkout,
        )
        .await?;
        match &kept {
            Some(linked) if adding => self.take_away(linked, &at, &add.commit, left).await?,
            Some(linked) => return Err(self.not_whole(linked, &at, &add.commit).await?),
            // Empty folders are in nobody's way, such as those of a read cut
            // short.
            None if present(&at)? && !remove_empty_folders(&at) => {
                return Err(self.failed(&format!("{}; move it away first", other_files(&at))));
            }
            None => {}
        }
        let Err(error) = self.add(&at, &add, stopping).await else {
            return Ok(());
        };
        if error.is_stop() {
            // The next reopen takes away what is left.
            return Err(error);
        }
        // Git keeps one whose hook failed. That may have run for long, with
        // someone at work in the checkout.
        let taken = match self.kept()?.filter(is_adding) {
            Some(linked) => self.take_away(&linked, &at, &add.commit, left).await,
            None => Ok(()),
        };
        // Made for git to run in.
        let _ = std::fs::remove_dir(self.folder);
        Err(match taken {
            Ok(()) => error,
            Err(stays) => self.failed(&format!("{}; {}", detail(error), detail(stays))),
        })
    }

    /// Takes away what a plain `git worktree add` left there when it was
    /// killed, as when the machine goes down: git's lock would keep it from
    /// ever being removed, or added again. Refuses when that may lose work, and
    /// while git is still at it: what writes the files works in the checkout. A
    /// file git had written half of can't be told from someone's, so it stays
    /// too.
    ///
    /// Git writes the index last, then unlocks it, then runs the hook. Its
    /// reason may be in the person's language, so without an index a person's
    /// own lock can't be told from git's, and with one git's is known in
    /// English only.
    pub(crate) async fn take_half_added(
        self,
        left: &mut Vec<PathBuf>,
    ) -> Result<(), WorktreeError> {
        let Some(linked) = self.kept()? else {
            // Git makes the folder before it notes whose it is.
            let at = self.at();
            if present(&at)? {
                self.refuse_links()?;
                self.refuse_worked_in().await?;
                remove_empty_folders(&at);
            }
            return Ok(());
        };
        let index = present(&linked.admin.join("index"))?;
        if !linked.locked() || (index && !is_locked_for(&linked, INITIALIZING)) {
            return Ok(());
        }
        self.refuse_links()?;
        // Its branch may have moved since it was removed.
        let head = linked.head().await.ok();
        let on_branch = head.as_ref().filter(|head| head.branch().is_some());
        let commit = on_branch.map_or(self.commit, Head::commit);
        self.take_away(&linked, &self.at(), commit, left).await
    }

    /// What git has of the worktree there when git had finished it and only its
    /// hook, or what rho does after, was cut short: rho's own lock is on it, and
    /// its files are in its place. `None` too when git's record of it may have
    /// work of its own.
    pub(crate) async fn finished(&self) -> Result<Option<Linked>, WorktreeError> {
        let Some(linked) = self.kept()?.filter(is_adding) else {
            return Ok(None);
        };
        self.refuse_links()?;
        let named = admin_named_by(&self.at()).ok().flatten();
        let finished = present(&linked.admin.join("index"))? && named == Some(linked.admin.clone());
        let whole = finished && own_work(&linked, self.commit).await.is_empty();
        Ok(whole.then_some(linked))
    }

    /// Takes away `finished`, checked to be `folder` and to lose only what
    /// stands behind `seen`, if it still does once it is out of its place, with
    /// no process in it. Until that is known it has a name no daemon deletes,
    /// from which [`Self::put_back`] brings it back.
    pub(crate) async fn take_finished(
        &self,
        finished: &Linked,
        folder: &mut Folder,
        seen: &str,
        left: &mut Vec<PathBuf>,
    ) -> Result<(), WorktreeError> {
        self.refuse_worked_in().await?;
        let at = self.at();
        let name = at.file_name().and_then(|name| name.to_str());
        let (within, name) = at
            .parent()
            .zip(name)
            .ok_or_else(|| self.failed("its folder has no name"))?;
        let checking = Aside::checking(within, name);
        std::fs::rename(&at, &checking).map_err(|error| WorktreeError::Io {
            path: at.clone(),
            error,
        })?;
        let again = survey(&checking, folder).await;
        let checked = match again.is_ok_and(|again| again.seen == seen) {
            true => self.refuse_worked_in().await,
            false => Err(self.failed(&format!("{} just changed", at.display()))),
        };
        if let Err(changed) = checked {
            self.put_back()?;
            return Err(changed);
        }
        left.push(self.set_aside(&checking)?);
        finished.forget_locked(&at).await
    }

    /// Puts back what [`Self::take_finished`] had out of its place when the
    /// daemon went down, or the open was dropped, before it was checked.
    pub(crate) fn put_back(&self) -> Result<(), WorktreeError> {
        let at = self.at();
        let Some(checking) = Aside::waiting_for(&at) else {
            return Ok(());
        };
        self.refuse_links()?;
        std::fs::rename(&checking, &at).map_err(|error| {
            self.failed(&format!(
                "the checkout set aside at {} could not be put back at {}: {error}; move one of the two away first",
                checking.display(),
                at.display()
            ))
        })
    }

    /// Moves what is at `at` from its place, to where its files wait to go.
    fn set_aside(&self, at: &Path) -> Result<PathBuf, WorktreeError> {
        let (root, name) = self.folder_in_root()?;
        // The next try has git forget it, if this one doesn't get to.
        let aside = Aside::deleted(root, name);
        let aside = Aside::forgotten(&aside).unwrap_or(aside);
        std::fs::rename(at, &aside).map_err(|error| WorktreeError::Io {
            path: at.to_owned(),
            error,
        })?;
        Ok(aside)
    }

    pub(crate) fn at(&self) -> PathBuf {
        // Joined, an empty place would end the path in a separator.
        match self.place.as_os_str().is_empty() {
            true => self.folder.to_owned(),
            false => self.folder.join(self.place),
        }
    }

    /// Adds it at `at`, locked until git and its hook are done.
    async fn add(
        &self,
        at: &Path,
        add: &AddBack,
        stopping: &CancellationToken,
    ) -> Result<(), WorktreeError> {
        std::fs::create_dir_all(self.folder).map_err(|error| WorktreeError::Io {
            path: self.folder.to_owned(),
            error,
        })?;
        // From the folder, where a later daemon sees it at work.
        let adding = Adding {
            dir: self.folder,
            git_dir: Some(self.git_dir),
            settings: self.hooks().await?,
            by_hand: ByHand::back(self.git_dir, at, &add.target),
            path: at,
            target: add.target.clone(),
            locked: Some(ADDING),
            stopping: Some(stopping),
        };
        adding.add(self.allowed.below_project()).await?;
        let unlock = ["worktree".as_ref(), "unlock".as_ref(), at.as_os_str()];
        self.git("worktree unlock", unlock).await
    }

    /// The setting for git to find the repository's hooks from elsewhere: it
    /// takes a relative `core.hooksPath`, as husky sets, from where it runs.
    async fn hooks(&self) -> Result<Vec<OsString>, WorktreeError> {
        let get = ["config", "--type=path", "--get", "core.hooksPath"];
        let mut command = as_the_persons(self.git_dir);
        command.args(in_git_dir(self.git_dir, get));
        let output = command.output().await.map_err(WorktreeError::NoGit)?;
        let hooks = match ran(&output) {
            Ran::Succeeded(hooks) => hooks,
            Ran::Failed { code: Some(1), .. } => return Ok(Vec::new()),
            Ran::Failed { stderr, .. } => {
                return Err(WorktreeError::Git {
                    action: "config".to_owned(),
                    repository: self.git_dir.to_owned(),
                    detail: stderr,
                })
            }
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
    /// and has git forget it, for `commit` to be checked out there again.
    /// Refuses when that may lose work.
    async fn take_away(
        &self,
        linked: &Linked,
        at: &Path,
        commit: &str,
        left: &mut Vec<PathBuf>,
    ) -> Result<(), WorktreeError> {
        self.refuse_worked_in().await?;
        let mut work = own_work(linked, commit).await;
        let there = present(at)? && !remove_empty_folders(at);
        let other = match there && may_be(linked, at) {
            true => match lacks_only(self.git_dir, at, commit).await {
                Ok(lacks_only) => !lacks_only,
                Err(error) => {
                    work.push(error.to_string());
                    false
                }
            },
            false => there,
        };
        if other || !work.is_empty() {
            let what = match (other, there) {
                (true, _) => other_files(at),
                (false, true) => format!("the checkout at {} is not finished", at.display()),
                (false, false) => {
                    format!("git still has the worktree that was at {}", at.display())
                }
            };
            let last = match work.is_empty() {
                true => "move it away first".to_owned(),
                false => last_step(at)?,
            };
            let why: Vec<_> = [what].into_iter().chain(work).chain([last]).collect();
            return Err(self.failed(&why.join("; ")));
        }
        if present(at)? {
            left.push(self.set_aside(at)?);
        }
        linked.forget_locked(at).await
    }

    /// Why the worktree git has at `at` as `linked`, which rho was not
    /// adding, keeps `commit` from being checked out there.
    async fn not_whole(
        &self,
        linked: &Linked,
        at: &Path,
        commit: &str,
    ) -> Result<WorktreeError, WorktreeError> {
        let what = format!(
            "git has a worktree at {}, but it isn't there whole",
            at.display()
        );
        let is_its = matches!(admin_named_by(at), Ok(Some(admin)) if admin == linked.admin);
        // First, as a checkout that is only elsewhere needs none of the rest.
        let back = match (is_its, present(at)?) {
            (true, _) => None,
            (false, true) => Some(
                "if you moved it, move away what is there, move it back and try again; else do this",
            ),
            (false, false) => Some("if you moved it, move it back and try again; else do this"),
        };
        let why: Vec<_> = [what]
            .into_iter()
            .chain(back.map(str::to_owned))
            .chain(own_work(linked, commit).await)
            .chain([last_step(at)?])
            .collect();
        Ok(self.failed(&why.join("; ")))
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
    is_locked_for(linked, ADDING)
}

fn is_locked_for(linked: &Linked, reason: &str) -> bool {
    crate::git::read_small(&linked.admin.join("locked"))
        .is_some_and(|locked| locked.trim_end() == reason)
}

/// What a checkout has that keeps it in its place for `commit`, which no
/// branch has, and how a person gets past that.
pub(crate) fn on_no_branch(commit: &str) -> String {
    format!(
        "has commits that are on no branch; run `git branch <name> {commit}` in its repository first"
    )
}

/// Everything git's record of `linked` has, or may have when git doesn't say,
/// that goes with it when `commit` is checked out there again, and what to do
/// about each.
async fn own_work(linked: &Linked, commit: &str) -> Vec<String> {
    let checked = match never_had_head(linked).await {
        Ok(true) => return Vec::new(),
        Ok(false) => {
            let unfinished = linked.refuse_unfinished().await;
            vec![
                refuse_staged(linked, /*may_unstage*/ unfinished.is_ok()).await,
                unfinished,
                refuse_own_commit(linked, commit).await,
                linked.refuse_submodules(),
                linked.refuse_own_refs().await,
            ]
        }
        Err(error) => vec![Err(error.into())],
    };
    let found = checked.into_iter().filter_map(Result::err);
    let words = found.map(|unfit| match unfit {
        Unfit::Unreadable(why) => why,
        // The folder, as there may be more of them.
        Unfit::HoldsRepository(_) | Unfit::InWorktree(..) => format!(
            "the submodules' repositories in {} may hold commits nothing else has; save what you need of them, then delete that folder",
            linked.admin.join("modules").display()
        ),
    });
    words.collect()
}

/// Refuses a worktree with a commit checked out that isn't `commit` and that
/// no branch or tag has.
async fn refuse_own_commit(linked: &Linked, commit: &str) -> Result<(), Unfit> {
    let head = linked.head().await?;
    let own = head.branch().is_none() && head.commit() != commit;
    if own && linked.commits(&head).await? > 0 {
        return Err(Unfit::Unreadable(format!(
            "it {}",
            on_no_branch(head.commit())
        )));
    }
    Ok(())
}

/// Refuses a worktree with anything else staged than it has checked out: the
/// files there may not have it. `may_unstage` is whether to say how to unstage
/// it: not in the middle of a merge, which that would end.
async fn refuse_staged(linked: &Linked, may_unstage: bool) -> Result<(), Unfit> {
    // Written last: without it git was still at work.
    if !present(&linked.admin.join("index"))? {
        return Ok(());
    }
    let staged = [
        "diff-index",
        "--cached",
        "--quiet",
        "--ignore-submodules=none",
        "HEAD",
    ];
    let staged = in_git_dir(&linked.admin, staged);
    match answered(&linked.admin, "diff-index", staged).await? {
        Some(_) => Ok(()),
        // Not to be committed unseen: that takes back what a branch that
        // moved got since. Told where git's record is, git needs no checkout.
        None => {
            let admin = linked.admin.display();
            let unstage = match may_unstage {
                true => format!(", then unstage it with `git --git-dir \"{admin}\" reset`"),
                false => String::new(),
            };
            Err(Unfit::Unreadable(format!(
                "what is staged in it isn't what it has checked out, because someone staged changes or its branch moved; look at it with `git --git-dir \"{admin}\" diff --cached --ignore-submodules=none`; save what you need of it{unstage}"
            )))
        }
    }
}

/// Whether git was stopped before it wrote the `HEAD` of `linked`, so nobody
/// can have worked there. It writes the index only after that. Until then
/// `HEAD` is missing or, by git's version and how it stores refs, names no
/// commit.
async fn never_had_head(linked: &Linked) -> Result<bool, WorktreeError> {
    let head = linked.admin.join("HEAD");
    if present(&linked.admin.join("index"))? {
        return Ok(false);
    }
    if !present(&head)? {
        return Ok(true);
    }
    let verify = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
    let verify = in_git_dir(&linked.admin, verify);
    let commit = answered(&linked.admin, "rev-parse", verify).await?;
    Ok(commit.is_none())
}

fn other_files(at: &Path) -> String {
    format!(
        "{} holds files that aren't as the commit has them",
        at.display()
    )
}

/// How a person gets past a worktree git has at `at`, whatever it holds.
fn last_step(at: &Path) -> Result<String, WorktreeError> {
    // The command deletes whatever is there.
    let away = match present(at)? {
        true => "move away what is there, then ",
        false => "",
    };
    Ok(format!(
        "once you have all you need of it, {away}run `git worktree remove --force --force \"{}\"` in the repository, which deletes all git has of it",
        at.display()
    ))
}

/// What went wrong, without which command it was and where.
fn detail(error: WorktreeError) -> String {
    match error {
        WorktreeError::Git { detail, .. } => detail,
        other => other.to_string(),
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

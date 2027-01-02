//! Deleting the worktrees a person picks, uncommitted work and all
//! (`rho/worktree/list` and `rho/worktree/delete`). Unlike cleanup (see
//! [`super::worktree`]) it deletes what nobody merged, so nothing goes that
//! the person was not shown: the list gives each folder a `seen`, and a
//! folder goes only while it still reads the same. Cleanup removes a worktree
//! by the same steps, with the `seen` of its own check, which found nothing
//! to lose.
//!
//! Both hold the session's reopen lock, or for a folder no session owns a
//! lock of its own, and then:
//!
//! 1. checks every refusal and `seen`;
//! 2. renames the folder aside ([`Aside::Checking`]), where nothing reaches
//!    it by its path, and checks again: whatever was written up to then is
//!    either what the person saw, or puts the folder back;
//! 3. renames it to where it is as good as deleted ([`Aside::Deleted`]);
//! 4. records the removal in the session's job, which then adds the
//!    worktree back when it reopens;
//! 5. has git forget the worktree, which keeps its branch, and renames the
//!    folder to say so ([`Aside::Forgotten`]);
//! 6. deletes the files.
//!
//! A folder of several worktrees takes each step once, whole: one rename, one
//! save that names them all. Only git forgets them one by one. When it can't
//! forget one, those before it are put back in their repositories, and the
//! folder in its place. Where even that fails the delete has begun for good:
//! the job says that all are removed, the folder waits where step 3 put it,
//! and the next daemon goes on with step 5.
//!
//! A daemon that finds a folder set aside as it starts
//! ([`Sessions::recover_worktree_deletes`]) puts back one from step 2 and
//! goes on with one from step 3, before any session can open. Of one from step
//! 5 it only deletes the files left.

use std::{
    ffi::OsStr,
    io,
    path::{Component, Path, PathBuf},
    sync::PoisonError,
};

use futures_util::future::join_all;
use rho_protocol::{
    ErrorCode, RpcError, WorktreeContents, WorktreeDeleteOutcome, WorktreeDeleteResult,
    WorktreeDeletion, WorktreeFolder, WorktreeInFolderRefusal, WorktreeRefusal, WorktreeToDelete,
    WorktreeVerdict,
};

use super::{
    errors::stopping,
    keyed_locks::KeyGuard,
    reopen::ReopenGuard,
    worktree::{wire_head, worktree_stale, Removable},
    worktree_folder::{described, removed_with, still_removed, verdicts},
    worktree_used::used_at,
    Sessions,
};
use crate::app::daemon_host::{
    jobs::{unix_now, JobRecord, JobSubject, Removed, RemovedWorktree},
    wire::session_to_wire,
};
use rho_sessions::worktree::{
    forget_all, identify, is_held_open, left_of, remove_tree, survey, Aside, Folder, Head,
    NotForgotten, Survey, Unfit, Unowned, WorktreeError,
};

/// A folder nothing else checks, deletes or opens a session of its own in
/// while this is held.
enum Held<'a> {
    /// By the reopen lock of the session it was added for, with its job.
    Session(Box<JobRecord>, #[allow(dead_code)] ReopenGuard<'a>),
    Unowned(#[allow(dead_code)] KeyGuard<'a, PathBuf>),
}

impl Held<'_> {
    fn job(&self) -> Option<&JobRecord> {
        match self {
            Self::Session(job, _) => Some(job),
            Self::Unowned(_) => None,
        }
    }
}

/// Where processes work, looked up by the first check that asks. A list's
/// checks share one: it reads every process, and a delete looks again.
type Cwds = tokio::sync::OnceCell<Option<Vec<PathBuf>>>;

/// What a check found a folder to be.
pub(super) struct Checked {
    /// `None` when rho couldn't tell.
    pub(super) folder: Option<Folder>,
    /// What cleanup reads of a worktree no session owns.
    unowned: Option<Unowned>,
    pub(super) deletion: Result<Survey, WorktreeRefusal>,
}

/// Why a folder was not taken from its place. It is there still, unless
/// [`Self::Failed`] says where it waits.
pub(super) enum NotTaken {
    Refused(WorktreeRefusal),
    /// It no longer reads as it was `seen`, but as this.
    Changed(Survey),
    Failed(String),
}

/// Where a delete is, for a test to change something or stop it there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// Known to be a worktree or a leftover, for a list too; not yet read
    /// for what it loses.
    Identified,
    /// Checked in its place.
    Checked,
    SetAside,
    /// Checked again, and as good as deleted.
    Deleted,
    Recorded,
    /// Forgotten by git: of a folder of worktrees, one more of them.
    Forgotten,
    /// One more worktree of such a folder is back, for its session.
    BroughtBack,
}

/// What becomes of a folder git doesn't forget.
enum Unforgotten {
    /// It goes back to its place, with the removal its job had recorded
    /// before.
    PutBack(Option<Removed>),
    /// It waits for the next daemon: git forgot some of it already.
    Waits,
}

/// What a test does at each [`Step`].
#[cfg(test)]
pub(super) type AtStep = std::sync::Mutex<Option<Box<dyn Fn(Step) + Send>>>;

impl Sessions {
    /// Every folder in the worktree directory, or only those of `names`, by
    /// name, with what deleting it loses, and, when asked to `measure`, its
    /// size. Refused once the
    /// daemon stops: the checks remove nothing, and those of hundreds of
    /// folders would hold up its stop.
    pub(in crate::app::daemon_host) async fn list_worktree_folders(
        &self,
        measure: bool,
        names: Option<&[String]>,
    ) -> Result<Vec<WorktreeFolder>, RpcError> {
        let wanted = |name: &OsStr| match names {
            Some(names) => names.iter().any(|asked| name == &**asked),
            None => true,
        };
        let failed = |error: io::Error| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("could not read the worktrees: {error}"),
            )
        };
        let mut found = Vec::new();
        for root in self.worktree_roots().map_err(failed)? {
            for entry in std::fs::read_dir(&root).map_err(failed)? {
                let entry = entry.map_err(failed)?;
                if wanted(&entry.file_name())
                    && entry.file_type().map_err(failed)?.is_dir()
                    && !Aside::is(&entry.path())
                {
                    found.push((entry.file_name(), entry.path()));
                }
            }
        }
        found.sort();
        let cwds = Cwds::new();
        let checks = join_all(found.into_iter().map(|(name, path)| {
            let cwds = &cwds;
            async move {
                let checking = self.worktrees.checks.acquire().await;
                let mut folder = match name.into_string() {
                    Ok(name) => {
                        let held = self.hold_folder(&path).await;
                        // Deleted since.
                        if !path.exists() {
                            return None;
                        }
                        let checked = self.check_folder_among(&path, held.job(), cwds).await;
                        self.describe_folder(name, &path, held.job(), checked)
                            .await?
                    }
                    Err(name) => WorktreeFolder::new(
                        name.to_string_lossy().into_owned(),
                        path.clone(),
                        WorktreeContents::Unknown,
                        WorktreeDeletion::Refused {
                            why: WorktreeRefusal::Unreadable {
                                error: "its name is not valid Unicode".to_owned(),
                            },
                        },
                    ),
                };
                if measure {
                    // Walked once a session may load in it again, and with
                    // no check or delete waiting for it: a build's output
                    // takes long.
                    drop(checking);
                    let _measuring = self.worktrees.sizes.acquire().await;
                    folder.bytes = Some(rho_sessions::worktree::size(&path).await);
                }
                Some(folder)
            }
        }));
        let Some(folders) = self.unless_stopping(checks).await else {
            return Err(stopping());
        };
        Ok(folders.into_iter().flatten().collect())
    }

    /// Deletes each of `asked` that is still as its `seen` says, and says
    /// how each went, in order.
    pub(in crate::app::daemon_host) async fn delete_worktree_folders(
        &self,
        asked: Vec<WorktreeToDelete>,
    ) -> Result<Vec<WorktreeDeleteResult>, RpcError> {
        self.refuse_when_stopping()?;
        let results = asked.into_iter().map(|asked| async move {
            let outcome = self.delete_folder(&asked).await;
            tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::worktree_delete", folder = %asked.name, ?outcome, "asked to delete a worktree");
            WorktreeDeleteResult::new(asked.name, outcome)
        });
        Ok(join_all(results).await)
    }

    async fn delete_folder(&self, asked: &WorktreeToDelete) -> WorktreeDeleteOutcome {
        let failed = |error: String| WorktreeDeleteOutcome::Failed { error };
        let refused = |why| WorktreeDeleteOutcome::Refused { why };
        if !is_plain(&asked.name) {
            return refused(WorktreeRefusal::NotOurs);
        }
        let root = match self.worktree_root_with(&asked.name) {
            Ok(Some(root)) => root,
            Ok(None) => return WorktreeDeleteOutcome::Gone,
            Err(error) => return failed(error.to_string()),
        };
        let path = root.join(&asked.name);
        let _permit = self.worktrees.checks.acquire().await;
        // The stop waits for this, until only files are left to delete.
        let unloading = self.unloading.read().await;
        let held = self.hold_folder(&path).await;
        match kind_of(&root, &asked.name) {
            Ok(Some(kind)) if kind.is_dir() => {}
            Ok(Some(_)) => return refused(WorktreeRefusal::NotOurs),
            Ok(None) => return WorktreeDeleteOutcome::Gone,
            Err(error) => return failed(error.to_string()),
        }
        let checked = self.check_folder(&path, held.job()).await;
        let changed = async |checked: Checked| match checked.deletion {
            Err(why) => refused(why),
            Ok(_) => {
                let name = asked.name.clone();
                match self.describe_folder(name, &path, held.job(), checked).await {
                    Some(now) => WorktreeDeleteOutcome::Changed { now: Box::new(now) },
                    None => WorktreeDeleteOutcome::Gone,
                }
            }
        };
        let found = match checked {
            Checked {
                folder: Some(found),
                deletion: Ok(survey),
                ..
            } if survey.seen == asked.seen => found,
            checked => return changed(checked).await,
        };
        let taken = self.take_folder(&path, &found, &asked.seen, held.job());
        let deleted = match taken.await {
            Ok(deleted) => deleted,
            Err(NotTaken::Refused(why)) => return refused(why),
            Err(NotTaken::Changed(_)) => {
                return changed(self.check_folder(&path, held.job()).await).await;
            }
            Err(NotTaken::Failed(error)) => return failed(error),
        };
        drop(held);
        drop(unloading);
        match self.delete_or_sweep_later(deleted).await {
            Ok(()) => WorktreeDeleteOutcome::Deleted,
            Err(left) => failed(format!("it is deleted, but {left}")),
        }
    }

    /// Steps 2 to 5: takes the folder at `path`, checked to be `found`, from
    /// its place if it still reads as `seen`, records that it is gone, and
    /// has git forget it. The caller holds it, and deletes the files where
    /// this says they are.
    pub(super) async fn take_folder(
        &self,
        path: &Path,
        found: &Folder,
        seen: &str,
        job: Option<&JobRecord>,
    ) -> Result<PathBuf, NotTaken> {
        self.reached(Step::Checked);
        let (root, name) = self.place_of(path).map_err(NotTaken::Failed)?;
        let not_renamed = |error: io::Error| match is_held_open(&error) {
            true => NotTaken::Refused(WorktreeRefusal::Occupied),
            false => NotTaken::Failed(format!("could not set it aside: {error}")),
        };
        let aside = Aside::checking(&root, name);
        std::fs::rename(path, &aside).map_err(not_renamed)?;
        self.reached(Step::SetAside);
        let mut again = found.clone();
        let checked = match self
            .check_contents(path, &aside, &mut again, &Cwds::new())
            .await
        {
            Ok(survey) if survey.seen == seen => Ok(()),
            Ok(survey) => Err(NotTaken::Changed(survey)),
            Err(why) => Err(NotTaken::Refused(why)),
        };
        let deleted = Aside::deleted(&root, name);
        let taken = checked.and_then(|()| std::fs::rename(&aside, &deleted).map_err(not_renamed));
        if let Err(not_taken) = taken {
            return Err(match put_back(&aside, path) {
                Ok(()) => not_taken,
                Err(error) => NotTaken::Failed(error.to_string()),
            });
        }
        self.reached(Step::Deleted);
        // It may have been a checkout for a read, recorded as removed.
        let before = job.and_then(JobRecord::removed_worktree);
        self.forget_folder(path, &deleted, found, job, Unforgotten::PutBack(before))
            .await
            .map_err(NotTaken::Failed)
    }

    /// Steps 4 and 5: records that the folder deleted from `path`, now at
    /// `deleted`, is gone, and has git forget it; then says where its files
    /// are. The job of a deleted session goes with its folder. When either
    /// step fails it says why, and does with the folder what
    /// `unforgotten` says, or leaves it waiting when what git forgot of it
    /// can't be put back.
    async fn forget_folder(
        &self,
        path: &Path,
        deleted: &Path,
        found: &Folder,
        job: Option<&JobRecord>,
        unforgotten: Unforgotten,
    ) -> Result<PathBuf, String> {
        let whole = |error: String| NotForgotten {
            error,
            undone: true,
        };
        let forgotten = async {
            if let Some(job) = job {
                if let Some(removed) = removed_as(found, job).await {
                    self.jobs
                        .set_worktree_removed(&job.id, Some(removed))
                        .map_err(|error| whole(format!("could not record its removal: {error}")))?;
                }
            }
            self.reached(Step::Recorded);
            let forgot = || self.reached(Step::Forgotten);
            match found {
                Folder::Worktree(linked, _) => {
                    let forgotten = linked.forget(path).await;
                    forgotten.map_err(|error| whole(error.to_string()))?;
                    forgot();
                }
                Folder::Worktrees(worktrees) => forget_all(path, worktrees, forgot).await?,
                Folder::Leftover => forgot(),
            }
            Ok(())
        };
        if let Err(NotForgotten { error, undone }) = forgotten.await {
            let before = match unforgotten {
                Unforgotten::PutBack(before) if undone => before,
                Unforgotten::PutBack(_) | Unforgotten::Waits => {
                    return Err(format!(
                        "{error}; the folder waits in {}, and the next daemon goes on with it",
                        deleted.display()
                    ));
                }
            };
            if let Some(job) = job {
                self.record_removed(&job.id, before);
            }
            // Kept under the name that says so, when something was made in
            // its place: the next daemon tries again to put it back.
            let kept = keep_undeleted(deleted, path);
            return Err(match kept {
                Ok(()) => error,
                Err(kept) => format!("{error}; {kept}"),
            });
        }
        if let Some(job) = job {
            self.jobs.forget_without_worktree(&job.id);
        }
        // Git may give the session's next worktree the name this file has,
        // and the folder must not read as that one.
        let worktrees = match found {
            Folder::Worktrees(worktrees) => worktrees.as_slice(),
            Folder::Worktree(..) | Folder::Leftover => &[],
        };
        let within = worktrees.iter().map(|one| deleted.join(&one.place));
        for worktree in within.chain([deleted.to_owned()]) {
            match std::fs::remove_file(worktree.join(".git")) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::worktree_delete", path = %worktree.display(), %error, "could not unlink a deleted worktree");
                }
                _ => {}
            }
        }
        let forgotten = Aside::forgotten(deleted).unwrap_or_else(|| deleted.to_owned());
        Ok(match std::fs::rename(deleted, &forgotten) {
            Ok(()) => forgotten,
            // As on Windows, while something reads in it. The next daemon
            // finds nothing left for git to forget.
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::worktree_delete", path = %deleted.display(), %error, "could not mark a deleted worktree as forgotten");
                deleted.to_owned()
            }
        })
    }

    async fn delete_files(&self, deleted: &Path) -> io::Result<()> {
        let deleted = deleted.to_owned();
        let stopping = self.stopping.clone();
        tokio::task::spawn_blocking(move || remove_tree(&deleted, &|| stopping.is_cancelled()))
            .await
            .map_err(io::Error::other)?
    }

    /// Finishes or undoes the deletes an earlier daemon left midway. Run it
    /// before a session can open: until then a session's job may name a
    /// worktree that is not in its place.
    pub(in crate::app::daemon_host) async fn recover_worktree_deletes(&self) {
        let roots = match self.worktree_roots() {
            Ok(roots) => roots,
            Err(error) => {
                tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::worktree_delete", %error, "could not look for worktrees left midway through a delete");
                return;
            }
        };
        let mut aside: Vec<_> = roots.iter().flat_map(|root| set_aside(root)).collect();
        // Those to put back first: files left of an earlier delete of the
        // same worktree must not pass for it.
        aside.sort_by_key(|(aside, _)| !matches!(aside, Aside::Checking { .. }));
        for (aside, at) in aside {
            let recovered = match &aside {
                Aside::Checking { name } => {
                    put_back(&at, &at.with_file_name(name)).map_err(|error| error.to_string())
                }
                Aside::Deleted { name } => {
                    self.recover_deleted(&at.with_file_name(name), &at).await
                }
                Aside::Forgotten => {
                    self.sweep_later(at.clone());
                    Ok(())
                }
            };
            match recovered {
                Ok(()) => {
                    tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::worktree_delete", path = %at.display(), ?aside, "recovered a worktree's delete");
                }
                Err(error) => {
                    tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::worktree_delete", path = %at.display(), %error, "could not recover a worktree's delete");
                }
            }
        }
    }

    /// Goes on with the delete of the folder from `path` left at `deleted`, or
    /// undoes one that had not begun and can't tell a session all it lost.
    async fn recover_deleted(&self, path: &Path, deleted: &Path) -> Result<(), String> {
        let recorded = self.job_of(path).and_then(|job| job.removed_worktree());
        // What an older daemon left of a single worktree once git forgot it,
        // which it didn't mark: worktrees still in there are none of the
        // session's, and must not be recorded in place of its own.
        let linked = rho_sessions::worktree::present(&deleted.join(".git"));
        let linked = linked.map_err(|error| error.to_string())?;
        if matches!(recorded, Some(Removed::Worktree(_))) && !linked {
            self.sweep_later(deleted.to_owned());
            return Ok(());
        }
        let left = left_of(deleted, path)
            .await
            .map_err(|unfit| format!("{unfit:?}"))?;
        // A session reopened since has its worktree there again, and what
        // its job says is of that one.
        let job = self.job_of(path).filter(|_| !left.back);
        let recorded = job.as_ref().and_then(JobRecord::removed_worktree);
        // Recorded before git forgets any, so none was forgotten: the
        // repository of one is away, and the session would never get it back.
        if left.away && job.is_some() && recorded.is_none() {
            if path.exists() {
                return Err(format!(
                    "a worktree's repository is away, and something else is at {}, so the folder waits",
                    path.display()
                ));
            }
            return keep_undeleted(deleted, path).map_err(|error| error.to_string());
        }
        let unforgotten = match left.begun || left.back {
            // What its job has recorded may be this delete's.
            false => Unforgotten::PutBack(still_removed(recorded, &left.folder)),
            true => Unforgotten::Waits,
        };
        let files = self
            .forget_folder(path, deleted, &left.folder, job.as_ref(), unforgotten)
            .await?;
        self.sweep_later(files);
        Ok(())
    }

    /// Leaves the files of the deleted folder at `deleted`, which nothing
    /// else deletes now, to [`Self::sweep_deleted_worktrees`].
    fn sweep_later(&self, deleted: PathBuf) {
        self.left_over().push(deleted);
    }

    fn left_over(&self) -> std::sync::MutexGuard<'_, Vec<PathBuf>> {
        // Only pushed to and taken whole.
        self.worktrees
            .left_over
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Deletes what is left of the folders deleted earlier: their files, as
    /// after a crash or when some could not be deleted then.
    pub(super) async fn sweep_deleted_worktrees(&self) {
        let left_over = std::mem::take(&mut *self.left_over());
        for at in left_over {
            // Logged there, and tried again the next time.
            let _ = self.delete_or_sweep_later(at).await;
        }
    }

    /// Deletes the files of the deleted folder at `at`. When some can't be,
    /// it leaves them for [`Self::sweep_deleted_worktrees`] and says where
    /// they are.
    pub(super) async fn delete_or_sweep_later(&self, at: PathBuf) -> Result<(), String> {
        match self.delete_files(&at).await {
            Ok(()) => {
                tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::worktree_delete", path = %at.display(), "deleted a deleted worktree's files");
                Ok(())
            }
            // The daemon that starts next goes on.
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(()),
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::worktree_delete", path = %at.display(), %error, "could not delete a deleted worktree's files");
                let left = format!("some of its files are left in {}: {error}", at.display());
                self.sweep_later(at);
                Err(left)
            }
        }
    }

    /// The worktree directories there are, canonical as the paths of the
    /// worktrees added there are.
    fn worktree_roots(&self) -> io::Result<Vec<PathBuf>> {
        let missing = |error: &io::Error| {
            use io::ErrorKind::{NotADirectory, NotFound};
            matches!(error.kind(), NotFound | NotADirectory)
        };
        [&self.worktrees.root, &self.worktrees.old_root]
            .into_iter()
            .map(|root| rho_other_agents::paths::canonicalize(root))
            .filter(|root| !root.as_ref().is_err_and(missing))
            .collect()
    }

    /// The worktree directory that holds an entry `name`.
    fn worktree_root_with(&self, name: &str) -> io::Result<Option<PathBuf>> {
        for root in self.worktree_roots()? {
            if kind_of(&root, name)?.is_some() {
                return Ok(Some(root));
            }
        }
        Ok(None)
    }

    /// The worktree directory and the name `path` has in it. A folder
    /// elsewhere can't be taken: only there does a later daemon look for one
    /// set aside.
    pub(super) fn place_of<'a>(&self, path: &'a Path) -> Result<(PathBuf, &'a str), String> {
        let roots = self.worktree_roots().map_err(|error| error.to_string())?;
        let root = roots.into_iter().find(|root| path.parent() == Some(root));
        root.zip(path.file_name().and_then(|name| name.to_str()))
            .ok_or_else(|| {
                let root = self.worktrees.root.display();
                format!("it is not a folder rho can name in {root}")
            })
    }

    /// The job of the session the worktree at `path` was added for.
    fn job_of(&self, path: &Path) -> Option<JobRecord> {
        self.jobs.list().into_iter().find(|job| {
            matches!(job.subject, JobSubject::Session { .. })
                && job
                    .worktree
                    .as_ref()
                    .is_some_and(|worktree| worktree.path == path)
        })
    }

    async fn hold_folder(&self, path: &Path) -> Held<'_> {
        loop {
            let session = self.job_of(path).and_then(|job| match job.subject {
                JobSubject::Session { session } => Some(session),
                _ => None,
            });
            let Some(session) = session else {
                let held = self.worktrees.unowned.lock(&path.to_owned()).await;
                match self.job_of(path) {
                    None => return Held::Unowned(held),
                    // Its session opened meanwhile.
                    Some(_) => continue,
                }
            };
            let guard = self.reopening.lock(&session).await;
            // Read under the lock, and gone when its session was deleted.
            if let Some(job) = self.job_of(path) {
                return Held::Session(Box::new(job), guard);
            }
        }
    }

    /// Checks the folder at `path`, which the caller holds and `job`'s
    /// session, if any, owns.
    pub(super) async fn check_folder(&self, path: &Path, job: Option<&JobRecord>) -> Checked {
        self.check_folder_among(path, job, &Cwds::new()).await
    }

    async fn check_folder_among(
        &self,
        path: &Path,
        job: Option<&JobRecord>,
        cwds: &Cwds,
    ) -> Checked {
        let unknown = |why| Checked {
            folder: None,
            unowned: None,
            deletion: Err(why),
        };
        let mut found = match identify(path).await {
            Ok(found) => found,
            Err(unfit) => return unknown(refusal(unfit)),
        };
        self.reached(Step::Identified);
        let mut unowned = None;
        if let (Folder::Worktree(..), None) = (&found, job) {
            unowned = match rho_sessions::worktree::read(path.to_owned()).await {
                Ok(read) => Some(read),
                Err(error) => return unknown(refusal(error.into())),
            };
        }
        if let Some(waiting) =
            Aside::waiting_for(path).filter(|_| matches!(found, Folder::Leftover))
        {
            return unknown(WorktreeRefusal::Unreadable {
                error: format!(
                    "the worktree that was here waits in {}, since it could not be put back; move this folder away and run `rho daemon restart`",
                    waiting.display()
                ),
            });
        }
        if let (Folder::Leftover, Some(job)) = (&found, job) {
            if let Err(why) = no_longer_registered(path, job).await {
                return unknown(why);
            }
        }
        let deletion = self.check_contents(path, path, &mut found, cwds).await;
        Checked {
            folder: Some(found),
            unowned,
            deletion,
        }
    }

    /// Whether anything keeps the folder of `path`, now at `at`, and what
    /// deleting it loses.
    async fn check_contents(
        &self,
        path: &Path,
        at: &Path,
        found: &mut Folder,
        cwds: &Cwds,
    ) -> Result<Survey, WorktreeRefusal> {
        if self.is_open_in(path) {
            return Err(WorktreeRefusal::InUse);
        }
        match &*found {
            Folder::Worktree(linked, _) if linked.locked() => {
                return Err(WorktreeRefusal::Locked);
            }
            Folder::Worktrees(worktrees) => {
                if let Some(locked) = worktrees.iter().find(|one| one.linked.locked()) {
                    return Err(WorktreeRefusal::InWorktree {
                        path: locked.place.clone(),
                        why: WorktreeInFolderRefusal::Locked,
                    });
                }
            }
            Folder::Worktree(..) | Folder::Leftover => {}
        }
        let works_here = |cwds: &Vec<PathBuf>| {
            cwds.iter()
                .any(|cwd| cwd.starts_with(path) || cwd.starts_with(at))
        };
        match cwds.get_or_init(rho_sessions::process_cwds::scan).await {
            Some(cwds) => {
                // A shared look may have met the git of this very check, which
                // is done by now.
                if works_here(cwds)
                    && rho_sessions::process_cwds::scan()
                        .await
                        .is_none_or(|cwds| works_here(&cwds))
                {
                    return Err(WorktreeRefusal::Occupied);
                }
            }
            // Windows refuses to rename the folder instead.
            None if cfg!(windows) => {}
            None => {
                return Err(WorktreeRefusal::Unreadable {
                    error: "rho can't see which processes work in it on this platform".to_owned(),
                });
            }
        }
        survey(at, found).await.map_err(refusal)
    }

    /// The folder as a client is shown it; `None` when it is gone since.
    async fn describe_folder(
        &self,
        name: String,
        path: &Path,
        job: Option<&JobRecord>,
        checked: Checked,
    ) -> Option<WorktreeFolder> {
        // Gone since.
        if !path.exists() {
            return None;
        }
        let moved_at = checked.folder.as_ref().and_then(Folder::moved_at);
        let worktree = match (job, &checked.unowned) {
            (Some(job), _) => job.worktree.as_ref(),
            (None, Some(unowned)) => Some(&unowned.worktree),
            (None, None) => None,
        };
        let stale = job.is_some_and(|job| {
            worktree_stale(job, &self.worktrees_in_use(&self.jobs.list()), unix_now())
        });
        let contents = match (&checked.folder, worktree) {
            (Some(Folder::Leftover), _) => WorktreeContents::Leftover,
            (Some(Folder::Worktree(_, head)), Some(worktree)) => WorktreeContents::Worktree {
                origin: worktree.origin.clone(),
                head: wire_head(head),
                verdict: match self.removable(worktree, job, &checked).await {
                    Ok(Removable { base, .. }) => WorktreeVerdict::Merged { base },
                    Err(kept) => kept,
                },
                stale,
            },
            (Some(Folder::Worktrees(worktrees)), _) => {
                let (verdict, each) = match self.keeps(path, job, &checked) {
                    Err(kept) => (kept, Vec::new()),
                    Ok((_, survey)) => verdicts(worktrees, &survey.loss).await,
                };
                WorktreeContents::Worktrees {
                    worktrees: described(worktrees, each),
                    verdict,
                    stale,
                }
            }
            (Some(Folder::Worktree(..)), None) | (None, _) => WorktreeContents::Unknown,
        };
        let deletion = match checked.deletion {
            Ok(Survey { loss, seen }) => WorktreeDeletion::Allowed { loss, seen },
            Err(why) => WorktreeDeletion::Refused { why },
        };
        let mut folder = WorktreeFolder::new(name, path.to_owned(), contents, deletion);
        let there = job.filter(|job| job.presence.is_there());
        folder.session = there.and_then(|job| match &job.subject {
            JobSubject::Session { session } => Some(session_to_wire(session.clone())),
            _ => None,
        });
        folder.used_at = used_at(&self.jobs.list(), path, moved_at);
        Some(folder)
    }

    /// Tells a test that a delete got to `step`.
    pub(super) fn reached(&self, step: Step) {
        #[cfg(test)]
        if let Some(at_step) = &*self
            .worktrees
            .at_delete_step
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            at_step(step);
        }
        #[cfg(not(test))]
        let _ = step;
    }
}

/// Whether `name` is one name a folder can have, not a path, and none rho
/// sets folders aside under.
fn is_plain(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(only)), None) if only == name
    ) && Aside::parse(name).is_none()
}

/// What the entry of `root` named exactly `name` is, a link not followed.
/// Looked up in the listing, since a filesystem may find a folder by
/// another spelling, which no lock or job knows.
fn kind_of(root: &Path, name: &str) -> io::Result<Option<std::fs::FileType>> {
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_name() == name {
            return entry.file_type().map(Some);
        }
    }
    Ok(None)
}

/// The folders of `root` set aside, and where each is.
fn set_aside(root: &Path) -> Vec<(Aside, PathBuf)> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::worktree_delete", root = %root.display(), %error, "could not look for deleted worktrees");
            return Vec::new();
        }
    };
    entries
        .flatten()
        .filter_map(|entry| Some((Aside::parse(entry.file_name().to_str()?)?, entry.path())))
        .collect()
}

/// [`put_back`] for a folder already renamed to `deleted`, which would
/// otherwise be deleted later.
fn keep_undeleted(deleted: &Path, path: &Path) -> io::Result<()> {
    let (Some(root), Some(name)) = (
        path.parent(),
        path.file_name().and_then(|name| name.to_str()),
    ) else {
        return put_back(deleted, path);
    };
    let checking = Aside::checking(root, name);
    std::fs::rename(deleted, &checking)?;
    put_back(&checking, path)
}

/// Puts the folder set aside at `from` back at `path`, unless something
/// was made there meanwhile.
fn put_back(from: &Path, path: &Path) -> io::Result<()> {
    std::fs::rename(from, path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "could not put it back at {}, so it is kept at {}: {error}",
                path.display(),
                from.display()
            ),
        )
    })
}

pub(super) fn refusal(unfit: Unfit) -> WorktreeRefusal {
    // A client can't be sent one that isn't Unicode, nor then the list.
    let shown = |path: PathBuf| PathBuf::from(path.to_string_lossy().into_owned());
    match unfit {
        Unfit::HoldsRepository(path) => WorktreeRefusal::HoldsRepository { path: shown(path) },
        Unfit::Unreadable(error) => WorktreeRefusal::Unreadable { error },
        Unfit::InWorktree(place, why) => WorktreeRefusal::InWorktree {
            path: shown(place),
            why: match *why {
                // The second never comes up: none is read inside another.
                Unfit::HoldsRepository(path) | Unfit::InWorktree(path, _) => {
                    WorktreeInFolderRefusal::HoldsRepository { path: shown(path) }
                }
                Unfit::Unreadable(error) => WorktreeInFolderRefusal::Unreadable { error },
            },
        },
    }
}

/// Refuses a folder at `path` that is no worktree itself while git still
/// keeps the worktree `job`'s session had there: git would not add it back,
/// and may hold commits for it that nobody would be told of.
async fn no_longer_registered(path: &Path, job: &JobRecord) -> Result<(), WorktreeRefusal> {
    let Some(worktree) = &job.worktree else {
        return Ok(());
    };
    // One whose `.git` file is still there names what git kept, and that is
    // gone.
    if path.join(".git").exists() {
        return Ok(());
    }
    let origin = &worktree.origin;
    // It was a folder of worktrees, of repositories below its origin: git
    // keeps none at the folder itself.
    let was_folder = matches!(job.removed_worktree(), Some(Removed::Folder(_)))
        || !rho_sessions::worktree::in_repository(origin).await
            && rho_sessions::worktree::holds_repositories(origin);
    if was_folder {
        return Ok(());
    }
    let error = match rho_sessions::worktree::lists(origin, path).await {
        Ok(false) => return Ok(()),
        Ok(true) => format!(
            "its `.git` file is lost, but git still keeps the worktree; run `git worktree repair` in {}",
            origin.display()
        ),
        Err(error) => format!(
            "its `.git` file is lost, and rho can't tell whether git still keeps the worktree: {error}"
        ),
    };
    Err(WorktreeRefusal::Unreadable { error })
}

/// How `job`'s session adds its worktree back once `found` is deleted.
/// `None` for a leftover whose branch or repository is gone, or already
/// recorded.
async fn removed_as(found: &Folder, job: &JobRecord) -> Option<Removed> {
    let removed = job.removed_worktree();
    match found {
        // Its commit alone, checked out to read the session, which the
        // daemon did not get to remove: its branch is recorded already.
        Folder::Worktree(_, Head::Detached { commit })
            if removed.as_ref().is_some_and(
                |removed| matches!(removed, Removed::Worktree(one) if one.commit == *commit),
            ) =>
        {
            None
        }
        Folder::Worktree(linked, head) => Some(Removed::Worktree(RemovedWorktree {
            commit: head.commit().to_owned(),
            branch: head.branch().map(str::to_owned),
            git_dir: Some(linked.common.clone()),
        })),
        Folder::Worktrees(worktrees) => Some(removed_with(removed, worktrees)),
        Folder::Leftover if removed.is_some() => None,
        Folder::Leftover => {
            let worktree = job.worktree.as_ref()?;
            let found = async {
                // Else it was a folder of worktrees, whose branches aren't
                // known any more: one of them alone would be another folder.
                let place = rho_sessions::worktree::place_in_repository(&worktree.origin).await?;
                if worktree.path.join(place) != job.workspace {
                    return Ok(None);
                }
                let tip =
                    rho_sessions::worktree::tip_of(&worktree.origin, &worktree.branch).await?;
                let git_dir = rho_sessions::worktree::git_dir_of(&worktree.origin).await?;
                Ok::<_, WorktreeError>(tip.map(|commit| (commit, git_dir)))
            };
            match found.await {
                Ok(found) => found.map(|(commit, git_dir)| {
                    Removed::Worktree(RemovedWorktree {
                        commit,
                        branch: None,
                        git_dir: Some(git_dir),
                    })
                }),
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::worktree_delete", path = %worktree.path.display(), %error, "a deleted worktree won't come back: could not read its branch");
                    None
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "worktree_delete_tests.rs"]
mod tests;

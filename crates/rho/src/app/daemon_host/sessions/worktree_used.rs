//! What keeps a folder from every removal nobody asked for
//! ([`Sessions::keeps_unasked`]): commits that nothing else names, and a
//! session that worked in it lately, as the files git ignores go with it, and
//! a session other than its owner can't open there again.
//!
//! When sessions worked in it is asked of the jobs, and of what is saved,
//! which alone has a session run outside the daemon. Sessions open in a folder
//! and processes in it keep it by the check of [`Sessions::take_folder`],
//! which every removal makes.
//!
//! Also makes room for a session's worktree that is added back
//! ([`Sessions::take_half_added`], [`Sessions::remove_checkout`]).

use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use rho_protocol::{
    ErrorCode, RpcError, SessionWorktree, WorktreeInFolderLoss, WorktreeInFolderVerdict,
    WorktreeLoss, WorktreeVerdict,
};

use super::{
    store::store_blocking,
    worktree::{failed, kept_by, kept_by_failing, QUIET_BEFORE_DAILY},
    worktree_delete::refusal,
    worktree_folder::kept_by_changes,
    Sessions,
};
use crate::{
    app::daemon_host::jobs::{unix_now, JobRecord, JobSubject, Presence, Removed},
    session::Session as StoredSession,
    worktree::{
        git_dir_of, identify, is_opening_in, on_no_branch, survey, Allowed, Folder, Head, Made,
        ToBringBack, Unfit, WorktreeError,
    },
};

/// From when on work in a folder keeps it, in Unix seconds.
pub(super) fn quiet_since() -> u64 {
    unix_now().saturating_sub(QUIET_BEFORE_DAILY.as_secs())
}

impl Sessions {
    /// The verdict that keeps the folder at `path`, checked to be `folder` and
    /// to lose `loss`, from a removal nobody asked for, whichever that is:
    /// commits on no branch would go with it ([`kept_by_commits`]); or a
    /// session worked in it or below it at `since` or later, in Unix seconds,
    /// or that can't be told. A deleted session doesn't count, nor does
    /// `but`'s, for which the folder is about to go.
    pub(super) async fn keeps_unasked(
        &self,
        path: &Path,
        (folder, loss): (&Folder, &WorktreeLoss),
        since: u64,
        but: Option<&JobRecord>,
    ) -> Option<WorktreeVerdict> {
        let recorded = but.and_then(JobRecord::removed_worktree);
        if let Some(kept) = kept_by_commits(folder, loss, recorded.as_ref()) {
            return Some(kept);
        }
        let worked = self.jobs.list().iter().any(|record| {
            record.updated_at >= since
                && record.presence != Presence::Deleted
                && but.is_none_or(|but| but.id != record.id)
                && record.workspace.starts_with(path)
        });
        if worked {
            return Some(WorktreeVerdict::Recent);
        }
        let but = but.and_then(|but| match &but.subject {
            JobSubject::Session { session } => Some(session.as_str().to_owned()),
            JobSubject::Subagent { .. } | JobSubject::Workflow { .. } => None,
        });
        let (rho_home, folder) = (self.rho_home.clone(), path.to_owned());
        let saved = store_blocking("tell when sessions last worked in a worktree", move || {
            let folder = crate::paths::canonicalize(&folder)?;
            let changed = StoredSession::changed_since(&rho_home, since)?;
            Ok(changed
                .into_iter()
                .filter(|(id, _)| Some(id) != but.as_ref())
                .any(|(_, workspace)| {
                    // As saved too: what it worked in may be gone since.
                    workspace.starts_with(&folder)
                        || crate::paths::canonicalize(&workspace)
                            .is_ok_and(|workspace| workspace.starts_with(&folder))
                }))
        });
        match saved.await {
            Ok(true) => Some(WorktreeVerdict::Recent),
            Ok(false) => None,
            Err(error) => {
                tracing::warn!(path = %path.display(), error = %error.message, "kept a worktree");
                Some(failed(error.message))
            }
        }
    }

    /// The verdict that keeps what was `made` for a session that was refused
    /// once it had opened and is deleted again: another is open there, or
    /// there are changes or commits, which the undo would delete with its
    /// branches. Processes don't keep it: the session's own may still be
    /// ending.
    pub(super) async fn keeps_opened(&self, made: &Made) -> Option<WorktreeVerdict> {
        let path = &made.worktree.path;
        if self.is_open_in(path) {
            return Some(WorktreeVerdict::InUse);
        }
        let surveyed = async {
            let mut folder = identify(path).await?;
            let loss = survey(path, &mut folder).await?.loss;
            Ok::<_, Unfit>((folder, loss, made.has_commits().await?))
        };
        let (folder, loss, committed) = match surveyed.await {
            Ok(surveyed) => surveyed,
            Err(unfit) => return Some(kept_by(&refusal(unfit))),
        };
        kept_by_changes(&loss)
            .or_else(|| kept_by_commits(&folder, &loss, /*recorded*/ None))
            .or_else(|| committed.then(|| failed("its branch has commits")))
    }

    /// Removes the checkout a read of `record`'s session had added
    /// ([`Restored::ForReading`]) once the read is done, so a later reopen
    /// adds the worktree back on its branch or fails, never running turns
    /// on the bare commit. It stays as [`Self::remove_checkout`] says. The
    /// caller still holds the reopen lock.
    pub(super) async fn end_read_checkout(&self, record: &JobRecord) {
        let Some(worktree) = &record.worktree else {
            return;
        };
        if let Some(Removed::Folder(_)) = record.removed_worktree() {
            Self::end_folder_read(&record.workspace, &worktree.path);
            return;
        }
        // Only the directory was made when its files need programs that
        // nobody allowed.
        Self::end_directory_read(&record.workspace, &worktree.path);
        if !worktree.path.exists() {
            return;
        }
        if let Err(kept) = self.remove_checkout(record, worktree).await {
            tracing::warn!(
                path = %worktree.path.display(),
                ?kept,
                "kept the checkout a read of a session added"
            );
        }
    }

    /// Whether a session is open, or opens, in the folder at `path`.
    pub(super) fn is_open_in(&self, path: &Path) -> bool {
        // In this order: a session is loaded before it stops opening.
        is_opening_in(path) || self.worktrees_in_use(&self.jobs.list()).holds(path)
    }

    /// Takes away what is left at `worktree`, removed at `commit`, of adding it
    /// back when that was killed ([`ToBringBack::take_half_added`]).
    pub(super) async fn take_half_added(
        &self,
        worktree: &SessionWorktree,
        commit: &str,
        git_dir: Option<&Path>,
        allowed: Allowed,
    ) -> Result<(), WorktreeError> {
        if self.is_open_in(&worktree.path) {
            // `Self::remove_checkout` says so of a folder that is there.
            return Ok(());
        }
        let git_dir = match git_dir {
            Some(git_dir) => git_dir.to_owned(),
            None => git_dir_of(&worktree.origin).await?,
        };
        let half = ToBringBack {
            folder: &worktree.path,
            place: Path::new(""),
            git_dir: &git_dir,
            commit,
            branch: Some(&worktree.branch),
            allowed,
        };
        let mut left = Vec::new();
        let taken = half.take_half_added(&mut left).await;
        for left in left {
            // Logged there, and tried again later.
            let _ = self.delete_or_sweep_later(left).await;
        }
        taken
    }

    /// Whether the checkout at `at`, checked to be `folder` and to lose
    /// `loss`, may go for `record`'s session to get it anew: it has no changes,
    /// though perhaps files git ignores, and no other session worked in or
    /// below `path` since it was added, or within the last day when that is
    /// shorter.
    async fn may_go(
        &self,
        record: &JobRecord,
        path: &Path,
        at: &Path,
        (folder, loss): (&Folder, &WorktreeLoss),
    ) -> Result<(), WorktreeVerdict> {
        if let Some(kept) = kept_by_changes(loss) {
            return Err(kept);
        }
        // What was in this place before is gone, with the work in it.
        let since = added_at(at).unwrap_or(0).max(quiet_since());
        let kept = self.keeps_unasked(path, (folder, loss), since, Some(record));
        kept.await.map_or(Ok(()), Err)
    }

    /// Takes away `half`, one worktree of the folder of `record`'s session,
    /// when a stop cut it short while its hook ran and nothing but files git
    /// ignores would go with it, by the rule of [`Self::remove_checkout`]. It
    /// refuses while another session has to do with the folder. Any other
    /// worktree it leaves to [`ToBringBack::bring_back`], which deletes no file
    /// the commit doesn't have, and says how a person gets past those. The
    /// caller deletes `left`, and holds the session's reopen lock.
    pub(super) async fn take_with_hook_cut_short(
        &self,
        record: &JobRecord,
        half: ToBringBack<'_>,
        left: &mut Vec<PathBuf>,
    ) -> Result<(), WorktreeError> {
        half.put_back()?;
        let Some(finished) = half.finished().await? else {
            return Ok(());
        };
        let others = |kept| Err(WorktreeError::Left(why_kept(kept)));
        if self.is_open_in(half.folder) {
            return others(WorktreeVerdict::InUse);
        }
        let at = half.at();
        let surveyed = async {
            let mut folder = identify(&at).await?;
            let survey = survey(&at, &mut folder).await?;
            Ok::<_, Unfit>((folder, survey))
        };
        let Ok((mut folder, survey)) = surveyed.await else {
            return Ok(());
        };
        let may_go = self.may_go(record, half.folder, &at, (&folder, &survey.loss));
        match may_go.await {
            Ok(()) => {
                half.take_finished(&finished, &mut folder, &survey.seen, left)
                    .await
            }
            Err(kept @ WorktreeVerdict::Recent) => others(kept),
            Err(_) => Ok(()),
        }
    }

    /// Removes the checkout in the place of `record`'s worktree, which the
    /// job has as removed already, by a delete's steps. It stays when it has
    /// changes, when something uses it, or when [`Self::keeps_unasked`] says
    /// so. The caller holds the session's reopen lock.
    pub(super) async fn remove_checkout(
        &self,
        record: &JobRecord,
        worktree: &SessionWorktree,
    ) -> Result<(), WorktreeVerdict> {
        let path = &worktree.path;
        // Without the job, which keeps what it says of the worktree.
        let checked = self.check_folder(path, /*job*/ None).await;
        let survey = checked.deletion.map_err(|why| kept_by(&why))?;
        let Some(folder @ Folder::Worktree(..)) = &checked.folder else {
            return Err(failed(NOT_A_WORKTREE));
        };
        self.may_go(record, path, path, (folder, &survey.loss))
            .await?;
        let taken = self.take_folder(path, folder, &survey.seen, /*job*/ None);
        let files = taken
            .await
            .map_err(|not_taken| kept_by_failing(path, not_taken))?;
        // Logged there, and tried again later.
        let _ = self.delete_or_sweep_later(files).await;
        Ok(())
    }
}

/// The verdict that keeps `folder` for commits no branch or tag has, as `loss`
/// counts them, made in a worktree that is on no branch: nothing names them
/// once it is gone. Not for the commit `recorded` of the worktree that was
/// there before: that one's removal decided on it, and the checkout only shows
/// it again.
fn kept_by_commits(
    folder: &Folder,
    loss: &WorktreeLoss,
    recorded: Option<&Removed>,
) -> Option<WorktreeVerdict> {
    let why = |commit: &str| format!("the checkout there {}", on_no_branch(commit));
    match (folder, loss) {
        (
            Folder::Worktree(_, Head::Detached { commit }),
            WorktreeLoss::Worktree { commits, .. },
        ) => {
            let is_recorded = match recorded {
                Some(Removed::Worktree(removed)) => removed.commit == *commit,
                Some(Removed::Folder(all)) => all.iter().any(|one| one.commit == *commit),
                None => false,
            };
            (*commits > 0 && !is_recorded).then(|| failed(why(commit)))
        }
        (Folder::Worktrees(all), WorktreeLoss::Worktrees { worktrees, .. }) => {
            worktrees.iter().find_map(|lost| {
                let WorktreeInFolderLoss::Worktree { commits: 1.., .. } = lost.loss else {
                    return None;
                };
                let one = all.iter().find(|one| one.place == lost.path)?;
                let Head::Detached { commit } = &one.head else {
                    return None;
                };
                Some(WorktreeVerdict::InWorktree {
                    path: lost.path.clone(),
                    why: WorktreeInFolderVerdict::Failed { error: why(commit) },
                })
            })
        }
        _ => None,
    }
}

/// When the folder at `path`, whose checkout moved at `moved_at`, was last
/// used, in Unix seconds, as far as rho can tell: when that was, or when one
/// of `records`' jobs in it last changed.
pub(super) fn used_at(
    records: &[JobRecord],
    path: &Path,
    moved_at: Option<SystemTime>,
) -> Option<u64> {
    let moved_at = moved_at
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map(|since| since.as_secs());
    records
        .iter()
        .filter(|record| record.workspace.starts_with(path))
        .map(|record| record.updated_at)
        .chain(moved_at)
        .max()
}

/// When git added the worktree at `path`, in Unix seconds: it writes the
/// `.git` file there then, and later only for a `git worktree repair`.
fn added_at(path: &Path) -> Option<u64> {
    let written = std::fs::metadata(path.join(".git"))
        .and_then(|file| file.modified())
        .ok()?;
    let since = written.duration_since(UNIX_EPOCH).ok()?;
    Some(since.as_secs())
}

/// What is said of a folder in a worktree's place that is none, as one git was
/// killed deleting. Moved away, nothing of it is in the way.
const NOT_A_WORKTREE: &str =
    "what is there is not a git worktree; move that folder away, then open the session again";

/// Why a session's `worktree` can't be added back while the checkout in its
/// place is `kept`.
pub(super) fn in_the_way(worktree: &SessionWorktree, kept: WorktreeVerdict) -> RpcError {
    let path = worktree.path.display();
    // Git still has it once its folder is gone.
    let way_past = match kept {
        WorktreeVerdict::Dirty => format!(
            "; move that folder away, run `git worktree remove --force \"{path}\"` in {}, then open the session again",
            worktree.origin.display()
        ),
        _ => String::new(),
    };
    RpcError::new(
        ErrorCode::SessionOpenFailed,
        format!(
            "could not add back the session's worktree at {path}: {}{way_past}",
            why_kept(kept)
        ),
    )
}

/// What keeps the checkout in a session's place, for its refusal.
pub(super) fn why_kept(kept: WorktreeVerdict) -> String {
    match kept {
        WorktreeVerdict::Failed { error } => error,
        WorktreeVerdict::InWorktree { path, why } => {
            format!("{}: {}", path.display(), why_kept(why.into()))
        }
        WorktreeVerdict::LooseFiles { .. } => {
            "there are files outside the worktrees there".to_owned()
        }
        WorktreeVerdict::Recent => {
            "another session worked there within the last day; open that one, or try again later"
                .to_owned()
        }
        WorktreeVerdict::InUse => "another session is open there".to_owned(),
        WorktreeVerdict::Occupied => "a process works there".to_owned(),
        WorktreeVerdict::Locked => "`git worktree lock` locked the checkout there".to_owned(),
        WorktreeVerdict::Dirty => "the checkout there has changes".to_owned(),
        _ => "rho can't tell what removing the checkout there would lose".to_owned(),
    }
}

#[cfg(test)]
#[path = "worktree_used_tests.rs"]
mod tests;

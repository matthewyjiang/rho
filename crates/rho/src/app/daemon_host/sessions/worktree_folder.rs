//! What cleanup and a reopen do with a folder of git worktrees, of one
//! repository or several. The folder is one thing: it goes when every
//! worktree in it may go and nothing lies beside them, by the one path every
//! folder takes ([`super::worktree_delete`]), and a session gets back all of
//! them or doesn't open.
//!
//! They are added back one after another, and the job keeps saying that they
//! are removed until the last is there. When one can't be, those before it
//! stay, and the next try goes on from there (see
//! [`crate::worktree::ToBringBack`]). Until then nothing forks the session,
//! reopens a fork of it, or opens a new session there
//! ([`Sessions::refuse_half_back`]).
//!
//! Reading a session adds none of them back: it only needs its directory,
//! which is made empty for the read and removed after.

use std::path::{Path, PathBuf};

use rho_protocol::{
    ErrorCode, RpcError, WorktreeInFolder, WorktreeInFolderLoss, WorktreeInFolderVerdict,
    WorktreeLoss, WorktreeVerdict,
};

use super::{
    errors::stopping,
    worktree::{failed, merge_verdict, wire_head, Restore, Restored},
    worktree_delete::Step,
    Sessions,
};
use crate::{
    app::daemon_host::jobs::{JobRecord, Presence, Removed, RemovedInFolder},
    worktree::{Allowed, Folder, InFolder, ToBringBack},
};

/// What cleanup finds the folder of `worktrees` to be, which loses `loss`,
/// and each of them on its own.
pub(super) async fn verdicts(
    worktrees: &[InFolder],
    loss: &WorktreeLoss,
) -> (WorktreeVerdict, Vec<WorktreeInFolderVerdict>) {
    let WorktreeLoss::Worktrees {
        worktrees: losses, ..
    } = loss
    else {
        return (failed("it no longer holds git worktrees"), Vec::new());
    };
    let mut verdicts = Vec::with_capacity(worktrees.len());
    for (worktree, lost) in worktrees.iter().zip(losses) {
        verdicts.push(match kept_within(&lost.loss) {
            Some(kept) => kept,
            None => {
                merge_verdict(crate::worktree::merge_of(
                    &worktree.origin,
                    worktree.head.commit(),
                ))
                .await
            }
        });
    }
    (verdict_of(worktrees, &verdicts, loss), verdicts)
}

/// What a folder of `worktrees`, whose own `verdicts` are these, is when it
/// loses `loss`: merged only when all are.
fn verdict_of(
    worktrees: &[InFolder],
    verdicts: &[WorktreeInFolderVerdict],
    loss: &WorktreeLoss,
) -> WorktreeVerdict {
    let mut bases: Vec<&str> = Vec::new();
    for (worktree, verdict) in worktrees.iter().zip(verdicts) {
        match verdict {
            WorktreeInFolderVerdict::Merged { base } => bases.push(base),
            kept => {
                return WorktreeVerdict::InWorktree {
                    path: worktree.place.clone(),
                    why: kept.clone(),
                };
            }
        }
    }
    // What is beside them, or left of others.
    if let Some(kept) = kept_by_changes(loss) {
        return kept;
    }
    bases.sort_unstable();
    bases.dedup();
    WorktreeVerdict::Merged {
        base: bases.join(", "),
    }
}

/// The verdict that keeps a folder for what no commit has of it.
pub(super) fn kept_by_changes(loss: &WorktreeLoss) -> Option<WorktreeVerdict> {
    match loss {
        WorktreeLoss::Worktree {
            changed: 0,
            untracked: 0,
            ..
        } => None,
        WorktreeLoss::Worktrees {
            worktrees,
            loose_files,
        } => {
            let within = worktrees.iter().find_map(|worktree| {
                Some(WorktreeVerdict::InWorktree {
                    path: worktree.path.clone(),
                    why: kept_within(&worktree.loss)?,
                })
            });
            let loose = (*loose_files > 0).then_some(WorktreeVerdict::LooseFiles {
                files: *loose_files,
            });
            within.or(loose)
        }
        _ => Some(WorktreeVerdict::Dirty),
    }
}

/// [`kept_by_changes`] for one worktree in a folder.
fn kept_within(loss: &WorktreeInFolderLoss) -> Option<WorktreeInFolderVerdict> {
    match loss {
        WorktreeInFolderLoss::Worktree {
            changed: 0,
            untracked: 0,
            ..
        } => None,
        WorktreeInFolderLoss::Leftover { .. } => Some(WorktreeInFolderVerdict::Failed {
            error: "it is no longer a git worktree, or its repository is away".to_owned(),
        }),
        _ => Some(WorktreeInFolderVerdict::Dirty),
    }
}

/// `worktrees` as a client is shown them, with the `verdicts` on each, none
/// when they weren't checked one by one.
pub(super) fn described(
    worktrees: &[InFolder],
    verdicts: Vec<WorktreeInFolderVerdict>,
) -> Vec<WorktreeInFolder> {
    let verdicts = verdicts.into_iter().map(Some);
    worktrees
        .iter()
        .zip(verdicts.chain(std::iter::repeat(None)))
        .map(|(worktree, verdict)| {
            WorktreeInFolder::new(
                worktree.place.clone(),
                worktree.origin.clone(),
                wire_head(&worktree.head),
                verdict,
            )
        })
        .collect()
}

/// How a session gets the folder of `worktrees` back, once deleted, when its
/// job already `recorded` a removal: that names those not back yet, which a
/// folder on disk then lacks.
pub(super) fn removed_with(recorded: Option<Removed>, worktrees: &[InFolder]) -> Removed {
    let mut all = match recorded {
        Some(Removed::Folder(all)) => all,
        Some(Removed::Worktree(_)) | None => Vec::new(),
    };
    for worktree in worktrees {
        all.retain(|removed| removed.place != worktree.place);
        all.push(RemovedInFolder {
            place: worktree.place.clone(),
            git_dir: worktree.linked.common.clone(),
            commit: worktree.head.commit().to_owned(),
            branch: worktree.head.branch().map(str::to_owned),
        });
    }
    all.sort_by(|a, b| a.place.cmp(&b.place));
    Removed::Folder(all)
}

/// What stays `recorded` as removed once `folder` goes back to its place: all
/// of it when the folder lacks some of them, as one that was only half back.
pub(super) fn still_removed(recorded: Option<Removed>, folder: &Folder) -> Option<Removed> {
    let Folder::Worktrees(there) = folder else {
        return None;
    };
    recorded.filter(|recorded| match recorded {
        Removed::Folder(all) => all
            .iter()
            .any(|removed| !there.iter().any(|one| one.place == removed.place)),
        Removed::Worktree(_) => false,
    })
}

/// `one` of the worktrees the session's `folder` held.
fn to_bring_back<'a>(
    folder: &'a Path,
    one: &'a RemovedInFolder,
    allowed: Allowed,
) -> ToBringBack<'a> {
    ToBringBack {
        folder,
        place: &one.place,
        git_dir: &one.git_dir,
        commit: &one.commit,
        branch: one.branch.as_deref(),
        allowed,
    }
}

impl Sessions {
    /// Adds back `removed`, every worktree the folder of `record`'s session
    /// held, for `purpose`. The caller holds the session's reopen lock.
    pub(super) async fn restore_folder(
        &self,
        record: &mut JobRecord,
        folder: &Path,
        removed: &[RemovedInFolder],
        purpose: Restore,
        allowed: Allowed,
    ) -> Result<Restored, RpcError> {
        let failed = |why: String| {
            RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!(
                    "could not add back the session's worktrees in {}: {why}",
                    folder.display()
                ),
            )
        };
        let make_workspace = || {
            std::fs::create_dir_all(&record.workspace).map_err(|error| {
                failed(format!(
                    "could not make {}: {error}",
                    record.workspace.display()
                ))
            })
        };
        match purpose {
            Restore::Turns => {}
            Restore::Reading => {
                make_workspace()?;
                return Ok(Restored::ForReading);
            }
        }
        let mut back: Vec<String> = Vec::new();
        for one in removed {
            let (folder, one_of) = (folder.to_owned(), one.clone());
            let mut left = Vec::new();
            let half = to_bring_back(&folder, &one_of, allowed);
            let cleared = self.take_with_hook_cut_short(record, half, &mut left).await;
            let (brought, left) = match cleared {
                Ok(()) => {
                    let stopping = self.stopping.clone();
                    let adding = async move {
                        let half = to_bring_back(&folder, &one_of, allowed);
                        let brought = half.bring_back(&mut left, &stopping).await;
                        (brought, left)
                    };
                    self.worktrees.adds.run(adding).await
                }
                Err(kept) => (Err(kept), left),
            };
            for left in left {
                // Logged there, and tried again later.
                let _ = self.delete_or_sweep_later(left).await;
            }
            if let Err(error) = brought {
                if error.is_stop() {
                    return Err(stopping());
                }
                let stays = match back.is_empty() {
                    true => String::new(),
                    false => format!("; back already: {}", back.join(", ")),
                };
                return Err(failed(format!(
                    "{} of {}: {error}{stays}. Open the session again once that is fixed",
                    one.place.display(),
                    repository_of(&one.git_dir).display(),
                )));
            }
            back.push(one.place.display().to_string());
            self.reached(Step::BroughtBack);
        }
        make_workspace()?;
        tracing::info!(folder = %folder.display(), ?back, "restored a session's worktrees");
        record.set_removed_worktree(None);
        self.record_removed(&record.id, None);
        Ok(Restored::OnBranch)
    }

    /// [`Self::end_folder_read`] for a single worktree at `path`. A checkout
    /// there is no such directory, and may hold `workspace`, empty.
    pub(super) fn end_directory_read(workspace: &Path, path: &Path) {
        if !path.join(".git").exists() {
            Self::end_folder_read(workspace, path);
        }
    }

    /// Removes the empty directories made for a read of `workspace` in
    /// `folder`.
    pub(super) fn end_folder_read(workspace: &Path, folder: &Path) {
        for made in workspace
            .ancestors()
            .take_while(|at| at.starts_with(folder))
        {
            // It holds something, so nothing above it is empty either.
            if std::fs::remove_dir(made).is_err() {
                break;
            }
        }
    }

    /// Refuses to open a session in `cwd` while it is in a folder whose
    /// worktrees aren't all back, for a session other than the one that gets
    /// them back: a fork of that one, or a new one, which would work on half of
    /// them. Once that one is deleted nothing brings the rest back, so what is
    /// there is all there is.
    pub(super) fn refuse_half_back(&self, cwd: &Path) -> Result<(), RpcError> {
        let half_back = self.jobs.list().into_iter().find(|job| {
            job.presence != Presence::Deleted
                && matches!(job.removed_worktree(), Some(Removed::Folder(_)))
                && job
                    .worktree
                    .as_ref()
                    .is_some_and(|worktree| cwd.starts_with(&worktree.path))
        });
        match half_back {
            None => Ok(()),
            Some(_) => Err(RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!(
                    "the worktrees in {} were removed; reopen the session they were added for first, which adds them back",
                    cwd.display()
                ),
            )),
        }
    }
}

/// What a person knows the repository with the Git directory `git_dir` by.
fn repository_of(git_dir: &Path) -> PathBuf {
    match (git_dir.file_name(), git_dir.parent()) {
        (Some(name), Some(checkout)) if name == ".git" => checkout.to_owned(),
        _ => git_dir.to_owned(),
    }
}

#[cfg(test)]
#[path = "worktree_folder_tests.rs"]
mod tests;

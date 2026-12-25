//! A session's git worktree (#1673): the daemon adds it before the session
//! opens (see `crate::worktree`), and names it in the error of a session
//! that then fails to open, since it stays.
//!
//! Cleanup removes a worktree only when nothing could lose by it: the check a
//! delete makes ([`super::worktree_delete`]) finds nothing using it, nothing
//! rho can't account for, and no uncommitted or untracked change, and what it
//! has checked out is merged into its origin's `HEAD` or the remote's default
//! branch. It goes by a delete's steps, which check it again where nothing
//! reaches it by its path. If the origin disappeared, the verified main
//! checkout stands in for it. Cleanup records the Git directory, commit and
//! branch it removed. A session reopened later gets its worktree back on that
//! branch, made again at that commit when someone deleted it since. Reading the session does the same, or,
//! when the branch is checked out elsewhere, checks the commit out alone
//! for the read and removes it again after, so a read never fails on the
//! branch and turns never run off it. A worktree a person removed without the
//! daemon has no commit recorded, and the daemon never adds it back.
//!
//! The daemon's own pass runs a minute after its start and once a day, and skips
//! worktrees whose session changed within [`QUIET_BEFORE_DAILY`], so a
//! session a client reconnects to after a restart keeps its worktree and
//! the files git ignores there. `rho/worktree/prune` checks every worktree
//! at once. An unsaved session's worktree is checked as the session is
//! discarded. A deleted session's stays its own, by the job the daemon keeps
//! until it is gone (`jobs/registry_gone.rs`), and the passes check it as any
//! other's. Every check and removal of a session's worktree holds its
//! session's reopen lock, so the session cannot load meanwhile.
//!
//! A worktree that stays on disk unused for [`STALE_AFTER`] is stale:
//! clients flag it, and only a person deletes it (see
//! [`super::worktree_delete`]).
//!
//! The pass also checks the worktrees in the directory no job names, such
//! as a foreground `rho run --worktree`'s or one an agent added with `git
//! worktree add`, by the same rules. With no lock to hold, it keeps one
//! whose checkout moved within [`QUIET_BEFORE_DAILY`], every pass alike:
//! a session's worktree has no job naming it until the session opens, and
//! an agent works in its own between commands. Nothing gives one of those
//! back once removed.
//!
//! A folder in the directory that holds worktrees of several repositories is
//! checked, removed and added back as one (see [`super::worktree_folder`]).

use std::{
    future::Future,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_util::future::join_all;
use rho_protocol::{
    ErrorCode, RpcError, SessionWorktree, WorktreeHead, WorktreeInFolderRefusal,
    WorktreeInFolderVerdict, WorktreeRefusal, WorktreeReport, WorktreeVerdict,
};
use rho_sdk::CancellationToken;

use super::{
    super::machine_git::Found,
    keyed_locks::KeyedLocks,
    open::Workspace,
    worktree_delete::{Checked, NotTaken},
    worktree_folder::{kept_by_changes, verdicts},
    Sessions,
};
use crate::{
    app::daemon_host::jobs::{unix_now, JobId, JobRecord, JobSubject, Removed},
    worktree::{
        Checkout, Folder, Head, Merge, Opening, Start, Started, Survey, Unowned, WorktreeError,
    },
};

/// How long a worktree sits on disk unused before it is stale: no change
/// to its session's job, nothing loaded or under way in it.
//
// Policy, not a measurement: the cleanup proposal Matt approved in #1917.
const STALE_AFTER: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// How long a session's job must be unchanged before the daemon's own pass
/// removes its worktree.
//
// Policy: as long as the pass's period, so a worktree goes within two days
// of its last use. It only has to outlast a client reconnecting after a
// restart or upgrade, which takes seconds; the daily pass makes anything
// shorter than a day remove nothing sooner.
const QUIET_BEFORE_DAILY: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the daemon prunes session worktrees, after the pass it runs
/// at start.
//
// Policy: once a day, as the cleanup proposal Matt approved in #1917 says.
// A pass runs git on each kept worktree, so it does not run per listing.
const WORKTREE_PRUNE_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// How long after the daemon starts its first worktree pass runs.
//
// Tripwire, not measured to the millisecond: a client that starts the
// daemon, as `rho worktrees prune` can, sends its request well under a
// second after the daemon answers (each e2e prune test runs in about 1 s
// whole), so its own pass removes, and reports, what the daemon's would
// have. The daemon's pass skips sessions used within the last day, so
// waiting a minute delays nothing it would remove.
const WORKTREE_PRUNE_AFTER_START: Duration = Duration::from_secs(60);

/// What a cleanup pass does with the worktrees it may remove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum Prune {
    /// The daemon's own pass: removes those unused for
    /// [`QUIET_BEFORE_DAILY`], and skips the rest unreported.
    Daily,
    /// A person's request: removes them all now.
    Now,
    /// Only reports what [`Self::Now`] would remove.
    DryRun,
}

impl Prune {
    /// Whether this pass checks the worktree of a job last changed at
    /// `updated_at`, Unix seconds, at `now`.
    fn checks(self, updated_at: u64, now: u64) -> bool {
        match self {
            Self::Daily => now.saturating_sub(updated_at) >= QUIET_BEFORE_DAILY.as_secs(),
            Self::Now | Self::DryRun => true,
        }
    }
}

/// The folder under the rho home that holds the worktrees, and what its
/// checks and deletes take in turn.
pub(super) struct Folders {
    pub(super) root: PathBuf,
    /// How many worktrees may be checked at once, over every pass, list and
    /// delete running: a person can ask again while one still runs. Take a
    /// permit before a session's reopen lock or one of `unowned`.
    pub(super) checks: tokio::sync::Semaphore,
    /// How many worktrees may be measured at once, apart from `checks`,
    /// so that a delete never waits for sizes.
    pub(super) sizes: tokio::sync::Semaphore,
    /// Held to check, prune or delete a folder no session owns; one a
    /// session owns takes the session's reopen lock.
    pub(super) unowned: KeyedLocks<PathBuf>,
    /// Where the files of deleted folders are left that no delete under way
    /// deletes.
    pub(super) left_over: std::sync::Mutex<Vec<PathBuf>>,
    /// What a test does as a delete gets to each step.
    #[cfg(test)]
    pub(super) at_delete_step: super::worktree_delete::AtStep,
}

impl Folders {
    pub(super) fn new(rho_home: &Path) -> Self {
        Self {
            root: crate::worktree::root(rho_home),
            checks: tokio::sync::Semaphore::new(crate::worktree::checks_at_once()),
            sizes: tokio::sync::Semaphore::new(crate::worktree::checks_at_once()),
            unowned: KeyedLocks::default(),
            left_over: Default::default(),
            #[cfg(test)]
            at_delete_step: Default::default(),
        }
    }
}

/// The workspaces the daemon's jobs use now: those of loaded sessions and
/// of jobs under way. A worktree holding one is in use.
pub(in crate::app::daemon_host) struct InUse(Vec<PathBuf>);

impl InUse {
    pub(super) fn holds(&self, worktree: &Path) -> bool {
        self.0
            .iter()
            .any(|workspace| workspace.starts_with(worktree))
    }
}

/// A worktree added for a session, and the workspace in it the session
/// opens in.
pub(super) struct ForSession {
    pub(super) workspace: Workspace,
    pub(super) worktree: SessionWorktree,
    /// Keeps it from being deleted until the session's job names it.
    pub(super) opening: Opening,
}

/// Adds a worktree under `root` for a session asked to open in
/// `workspace`, from where `start` says: of the repository `workspace` is
/// in, or, for a workspace in none, as `found` found it, of the one
/// repository it holds or of those `named` names (see
/// [`crate::worktree::add_repos`], which takes `stopping`).
pub(super) async fn add_for_session(
    root: &Path,
    workspace: &Workspace,
    found: &Found,
    named: &[String],
    start: Start,
    stopping: &CancellationToken,
) -> Result<ForSession, RpcError> {
    let open_failed = |error: WorktreeError| {
        RpcError::new(
            ErrorCode::SessionOpenFailed,
            format!("could not open session in a worktree: {error}"),
        )
    };
    let held = super::worktree_repos::held(workspace.path(), found);
    let repos = match (&held, named) {
        (Some((held, cut_short)), named)
            if !held.is_empty() || (*cut_short && !named.is_empty()) =>
        {
            super::worktree_repos::chosen(workspace.path(), held, *cut_short, named)?
        }
        (_, []) => Vec::new(),
        (_, _) => {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "`worktree_repos` names repositories of a folder in no repository, \
                     but {} is in one or holds none",
                    workspace.path().display()
                ),
            ));
        }
    };
    if repos.is_empty() {
        let added = match crate::worktree::add(root, workspace.path(), start).await {
            // A search cut short that found none can't say whether the
            // folder is in a repository or holds some. Git said it is in none.
            Err(WorktreeError::NotARepository(_)) if matches!(held, Some((_, true))) => {
                return Err(super::worktree_repos::cut_short_unnamed(workspace.path()));
            }
            added => added.map_err(open_failed)?,
        };
        let (branch, path) = (&added.worktree.branch, added.worktree.path.display());
        log_started(branch, &path.to_string(), &added.started);
        let workspace = Workspace::parse("cwd", &added.cwd)
            .map_err(|error| kept(error, Some(&added.worktree)))?;
        return Ok(ForSession {
            workspace,
            worktree: added.worktree,
            opening: added.opening,
        });
    }
    let shared = crate::worktree::same_repository(workspace.path(), &repos)
        .await
        .map_err(open_failed)?;
    if let Some((one, other)) = shared {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!(
                "`{}` and `{}` in {} are checkouts of one repository, and a worktree of \
                 each would make the same branch in it: name only one of them in \
                 `worktree_repos`",
                one.display(),
                other.display(),
                workspace.path().display()
            ),
        ));
    }
    let added = crate::worktree::add_repos(root, workspace.path(), &repos, start, stopping)
        .await
        .map_err(open_failed)?;
    for repo in &added.repos {
        let path = added.worktree.path.join(&repo.folder);
        log_started(
            &added.worktree.branch,
            &path.display().to_string(),
            &repo.started,
        );
    }
    let workspace = Workspace::parse("cwd", &added.worktree.path)
        .map_err(|error| kept(error, Some(&added.worktree)))?;
    Ok(ForSession {
        workspace,
        worktree: added.worktree,
        opening: added.opening,
    })
}

fn log_started(branch: &str, path: &str, started: &Started) {
    match started {
        Started::FellBack(_) => {
            tracing::warn!(%branch, %path, from = %started, "added a session worktree");
        }
        Started::Head | Started::Remote(_) => {
            tracing::info!(%branch, %path, from = %started, "added a session worktree");
        }
    }
}

/// `error`, of a session that failed to open, naming the worktree added for
/// it, which stays.
pub(super) fn kept(mut error: RpcError, worktree: Option<&SessionWorktree>) -> RpcError {
    if let Some(worktree) = worktree {
        error.message = format!(
            "{}; the worktree added for it stays at {} on branch {}",
            error.message,
            worktree.path.display(),
            worktree.branch
        );
    }
    error
}

/// Whether `record`'s worktree is stale at `now`, Unix seconds: still on
/// disk, not `in_use`, and its job unchanged for [`STALE_AFTER`]. The one
/// rule `rho/job/list` and `rho/worktree/prune` both report.
pub(in crate::app::daemon_host) fn worktree_stale(
    record: &JobRecord,
    in_use: &InUse,
    now: u64,
) -> bool {
    record.worktree.as_ref().is_some_and(|worktree| {
        now.saturating_sub(record.updated_at) >= STALE_AFTER.as_secs()
            && !in_use.holds(&worktree.path)
            && worktree.path.exists()
    })
}

/// What a session whose worktree cleanup removed is about to be opened for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Restore {
    /// Turns, which work on its branch.
    Turns,
    /// Reading its transcript, which only needs the directory.
    Reading,
}

/// What [`Sessions::restore_worktree`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub(super) enum Restored {
    /// Nothing: the daemon did not remove the worktree, or added it back.
    Nothing,
    /// Added it back on its branch, for good.
    OnBranch,
    /// Checked its commit out alone for a read, or for a folder of worktrees
    /// made only the directory, which the read removes again after
    /// ([`Sessions::end_read_checkout`]); it still counts as removed.
    ForReading,
}

impl Sessions {
    /// Adds back the worktree of `record`, the job of a session about to be
    /// opened for `purpose`, if the daemon's cleanup removed it, at the
    /// commit it removed, so the session works where it did. The caller
    /// holds the session's reopen lock.
    pub(super) async fn restore_worktree(
        &self,
        record: &mut JobRecord,
        purpose: Restore,
    ) -> Result<Restored, RpcError> {
        let (Some(own), Some(removed)) = (&record.worktree, record.removed_worktree()) else {
            return Ok(Restored::Nothing);
        };
        let removed = match removed {
            Removed::Worktree(removed) => removed,
            Removed::Folder(worktrees) => {
                let folder = own.path.clone();
                return self
                    .restore_folder(record, &folder, &worktrees, purpose)
                    .await;
            }
        };
        // The session may have switched from the branch made for it.
        let worktree = SessionWorktree {
            branch: removed.branch.unwrap_or_else(|| own.branch.clone()),
            ..own.clone()
        };
        let commit = removed.commit.as_str();
        let failed = |error: crate::worktree::WorktreeError| {
            RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!(
                    "could not add back the session's worktree at {} on branch {}: {error}",
                    worktree.path.display(),
                    worktree.branch
                ),
            )
        };
        // A checkout a daemon added back and died before it recorded so, or
        // before a read removed it again. Removed first, refused if dirty.
        let resolved = crate::worktree::for_restore(&worktree, removed.git_dir.as_deref())
            .await
            .map_err(failed)?;
        let worktree = &resolved;
        if crate::worktree::present(&worktree.path).map_err(failed)? {
            crate::worktree::remove(worktree).await.map_err(failed)?;
        }
        let restore =
            |checkout| crate::worktree::restore(worktree, commit, &record.workspace, checkout);
        let restored = match (restore(Checkout::Branch).await, purpose) {
            (Ok(()), _) => Ok(Checkout::Branch),
            (Err(error), Restore::Reading) => {
                tracing::warn!(
                    branch = %worktree.branch,
                    %error,
                    "could not add back a session worktree on its branch; checking its commit out alone to read it"
                );
                restore(Checkout::Detached)
                    .await
                    .map(|()| Checkout::Detached)
            }
            (Err(error), Restore::Turns) => Err(error),
        };
        let checkout = restored.map_err(failed)?;
        tracing::info!(
            branch = %worktree.branch,
            path = %worktree.path.display(),
            %commit,
            ?checkout,
            "restored a session worktree"
        );
        match checkout {
            Checkout::Branch => {
                record.set_removed_worktree(None);
                self.record_removed(&record.id, None);
                Ok(Restored::OnBranch)
            }
            Checkout::Detached => Ok(Restored::ForReading),
        }
    }

    /// Removes the checkout a read of `record`'s session had added
    /// ([`Restored::ForReading`]) once the read is done, so a later reopen
    /// adds the worktree back on its branch or fails, never running turns
    /// on the bare commit. The caller still holds the reopen lock.
    pub(super) async fn end_read_checkout(record: &JobRecord) {
        let Some(worktree) = &record.worktree else {
            return;
        };
        let git_dir = match record.removed_worktree() {
            Some(Removed::Folder(_)) => {
                Self::end_folder_read(&record.workspace, &worktree.path);
                return;
            }
            Some(Removed::Worktree(removed)) => removed.git_dir,
            None => None,
        };
        let cleanup = async {
            let resolved = crate::worktree::for_restore(worktree, git_dir.as_deref()).await?;
            crate::worktree::remove(&resolved).await
        };
        if let Err(error) = cleanup.await {
            tracing::warn!(
                path = %worktree.path.display(),
                %error,
                "could not remove the checkout a read of a session added"
            );
        }
    }

    /// The workspaces `records`, every job, use now (see [`InUse`]).
    pub(in crate::app::daemon_host) fn worktrees_in_use(&self, records: &[JobRecord]) -> InUse {
        let loaded = self.loaded();
        InUse(
            records
                .iter()
                .filter(|record| {
                    record.state.in_progress()
                        || matches!(&record.subject, JobSubject::Session { session } if loaded.contains_key(session))
                })
                .map(|record| record.workspace.clone())
                .collect(),
        )
    }

    /// Runs the daemon's own pass [`WORKTREE_PRUNE_AFTER_START`] after this is
    /// called and every [`WORKTREE_PRUNE_INTERVAL`] after that, until the
    /// daemon starts stopping.
    pub(in crate::app::daemon_host) async fn prune_worktrees_daily(&self) {
        let mut wait = WORKTREE_PRUNE_AFTER_START;
        // What the last daemon left of the worktrees it removed.
        self.sweep_deleted_worktrees().await;
        loop {
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.stopping.cancelled() => return,
            }
            let pass = Pass {
                prune: Prune::Daily,
                measure: false,
            };
            if self.prune_worktrees(pass).await.is_err() {
                return;
            }
            self.sweep_deleted_worktrees().await;
            wait = WORKTREE_PRUNE_INTERVAL;
        }
    }

    /// Runs one cleanup pass over every session worktree the daemon knows,
    /// then the others in its worktree directory, and reports each that
    /// was on disk.
    ///
    /// It surveys them all first, as many at once as [`Self`] has
    /// `worktrees.checks`, removing nothing. Those the survey would remove it
    /// then takes one at a time, each checked again from the start and
    /// removed right after: what the survey found never removes one. A daemon
    /// that stops during the survey removes none, and refuses the request.
    pub(in crate::app::daemon_host) async fn prune_worktrees(
        &self,
        pass: Pass,
    ) -> Result<Vec<WorktreeReport>, RpcError> {
        let surveyed = join_all(self.worktree_targets().await.into_iter().map(
            |target| async move {
                let checking = self.worktrees.checks.acquire().await;
                let mut report = self.check_target(&target, pass.prune, Act::Report).await?;
                // Walked once the session may load again, and with no check or
                // delete waiting for it: a build's output takes long.
                drop(checking);
                let _measuring = match pass.measure {
                    true => Some(self.worktrees.sizes.acquire().await),
                    false => None,
                };
                report.bytes = pass.measure(&report.worktree).await;
                Some((target, report))
            },
        ))
        .await;
        // It may lack some.
        self.refuse_when_stopping()?;
        let mut reports = Vec::with_capacity(surveyed.len());
        let mut removed: Vec<PathBuf> = Vec::new();
        for (target, surveyed) in surveyed.into_iter().flatten() {
            // One added from inside a worktree this pass removed was
            // surveyed against that one's `HEAD`; the main checkout stands
            // in for it now.
            let origin_removed = removed
                .iter()
                .any(|path| surveyed.worktree.origin.starts_with(path));
            let again = match pass.prune {
                Prune::Daily | Prune::Now => surveyed.verdict.removes() || origin_removed,
                Prune::DryRun => false,
            };
            let report = match again {
                true => {
                    // The stop waits for it, as for a delete.
                    let _unloading = self.unloading.read().await;
                    let checked = self.check_target(&target, pass.prune, Act::Remove).await;
                    match self.stopping.is_cancelled() {
                        true => checked.or(Some(WorktreeReport {
                            verdict: failed(STOPPING),
                            ..surveyed
                        })),
                        false => checked,
                    }
                }
                false => Some(surveyed),
            };
            let Some(report) = report else { continue };
            if again && report.verdict.removes() {
                removed.push(report.worktree.path.clone());
            }
            reports.push(report);
        }
        let removes = reports
            .iter()
            .filter(|report| report.verdict.removes())
            .count();
        tracing::info!(
            ?pass,
            removed = removes,
            kept = reports.len() - removes,
            "pruned worktrees"
        );
        Ok(reports)
    }

    /// Every worktree a pass checks: the sessions', in the order of their
    /// jobs, then those in the worktree directory no session owns (see
    /// [`crate::worktree::unowned`]).
    async fn worktree_targets(&self) -> Vec<Target> {
        let records = self.jobs.list();
        let owned: Vec<&Path> = records
            .iter()
            .filter_map(|record| Some(record.worktree.as_ref()?.path.as_path()))
            .collect();
        let unowned =
            crate::worktree::unowned(&self.worktrees.root, &owned, &self.worktrees.checks).await;
        // Only a new session's job gets a worktree, and a reopen reuses
        // that job, so one record holds each.
        records
            .iter()
            .filter_map(|record| match (&record.worktree, &record.subject) {
                (Some(_), JobSubject::Session { session }) => Some(Target::Session {
                    job: record.id.clone(),
                    session: session.clone(),
                }),
                _ => None,
            })
            .chain(unowned.into_iter().map(Target::Unowned))
            .collect()
    }

    /// Checks `target` as it is now, and removes it when `act` says so and
    /// it may; `None` when it is not on disk, `prune` skips it, or the
    /// daemon stops first.
    async fn check_target(
        &self,
        target: &Target,
        prune: Prune,
        act: Act,
    ) -> Option<WorktreeReport> {
        match target {
            Target::Session { job, session } => {
                let reopening = self.reopening.lock(session);
                let _reopening = self.unless_stopping(reopening).await?;
                // Read under the lock: the session may have run since.
                let record = self.jobs.get(job)?;
                if !prune.checks(record.updated_at, unix_now()) {
                    return None;
                }
                let report = self.prune_worktree(&record, act).await;
                self.jobs.forget_without_worktree(job);
                report
            }
            Target::Unowned(unowned) => {
                let checking = self.worktrees.unowned.lock(&unowned.worktree.path);
                let _checking = self.unless_stopping(checking).await?;
                let report = self.prune_unowned(unowned, act).await?;
                // The daemon's own pass skips what was used lately unreported.
                match (&report.verdict, prune) {
                    (WorktreeVerdict::Recent, Prune::Daily) => None,
                    _ => Some(report),
                }
            }
        }
    }

    /// Checks `record`'s worktree, and removes it when `act` says so and it
    /// may; `None` when it is not on disk. The caller holds the session's
    /// reopen lock, so the session cannot load meanwhile.
    pub(super) async fn prune_worktree(
        &self,
        record: &JobRecord,
        act: Act,
    ) -> Option<WorktreeReport> {
        let worktree = record.worktree.as_ref()?;
        // Read under the lock: an earlier pass may have removed it.
        let present = crate::worktree::present(&worktree.path);
        if matches!(present, Ok(false)) {
            return None;
        }
        let in_use = self.worktrees_in_use(&self.jobs.list());
        let verdict = match present {
            Err(error) => failed(error),
            Ok(_) if in_use.holds(&worktree.path) => WorktreeVerdict::InUse,
            Ok(_) => self.prune_folder(worktree, Some(record), act).await,
        };
        // A removed worktree is no longer on disk, so it is not stale.
        let stale = worktree_stale(record, &in_use, unix_now());
        Some(WorktreeReport {
            // As clients know it: a job they are not shown owns nothing.
            job: record.presence.is_there().then(|| (&record.id).into()),
            worktree: worktree.clone(),
            detached: false,
            verdict,
            stale,
            bytes: None,
        })
    }

    /// [`JobRegistry::set_worktree_removed`](crate::app::daemon_host::jobs::JobRegistry::set_worktree_removed)
    /// for a worktree already removed, or added back: nothing undoes that
    /// when the record can't be saved, so it is logged.
    pub(super) fn record_removed(&self, job: &JobId, removed: Option<Removed>) {
        if let Err(error) = self.jobs.set_worktree_removed(job, removed) {
            tracing::error!(%job, %error, "could not save what became of a session's worktree");
        }
    }

    /// Checks a worktree no session owns, and removes it when `act` says so
    /// and it may; `None` when it is not on disk. The caller holds the lock
    /// for it.
    async fn prune_unowned(&self, unowned: &Unowned, act: Act) -> Option<WorktreeReport> {
        let worktree = &unowned.worktree;
        // Gone since the pass listed it.
        if matches!(crate::worktree::present(&worktree.path), Ok(false)) {
            return None;
        }
        let verdict = self.prune_folder(worktree, /*job*/ None, act).await;
        Some(WorktreeReport {
            job: None,
            worktree: worktree.clone(),
            detached: unowned.detached,
            verdict,
            stale: false,
            bytes: None,
        })
    }

    /// Checks `worktree`, which the caller holds and `job`'s session, if any,
    /// owns, and removes it when `act` says so and it may.
    async fn prune_folder(
        &self,
        worktree: &SessionWorktree,
        job: Option<&JobRecord>,
        act: Act,
    ) -> WorktreeVerdict {
        let path = &worktree.path;
        let Some(checked) = self.unless_stopping(self.check_folder(path, job)).await else {
            return failed(STOPPING);
        };
        let removable = self.unless_stopping(self.removable(worktree, job, &checked));
        let Removable { base, folder, seen } =
            match removable.await.unwrap_or_else(|| Err(failed(STOPPING))) {
                Ok(removable) => removable,
                Err(kept) => return kept,
            };
        match act {
            Act::Report => return WorktreeVerdict::Merged { base },
            Act::Remove => {}
        }
        // The check can take seconds.
        if let Some(kept) = self.keeps_unowned(path, job, folder) {
            return kept;
        }
        let deleted = match self.take_folder(path, folder, seen, job).await {
            Ok(deleted) => deleted,
            Err(NotTaken::Refused(why)) => return kept_by(&why),
            Err(NotTaken::Changed(survey)) => {
                return kept_by_changes(&survey.loss)
                    .unwrap_or_else(|| failed("it changed while rho was removing it"));
            }
            Err(NotTaken::Failed(error)) => {
                // It may wait where it was set aside, and nobody reads what
                // the daemon's own pass reports.
                tracing::warn!(path = %path.display(), %error, "could not remove a merged worktree");
                return failed(error);
            }
        };
        tracing::info!(
            branch = %worktree.branch,
            path = %path.display(),
            %base,
            commits = ?commits_of(folder),
            "removed a merged worktree"
        );
        // Removed even when some of its files are left, which is logged: every
        // other verdict says that the worktree is kept.
        let _ = self.delete_or_sweep_later(deleted).await;
        WorktreeVerdict::Merged { base }
    }

    /// What `check` finds, `None` once the daemon stops. The stop waits for a
    /// prune, which has changed nothing while it checks, and for each request
    /// under way.
    pub(super) async fn unless_stopping<T>(&self, check: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            () = self.stopping.cancelled() => None,
            found = check => Some(found),
        }
    }

    /// Whether cleanup may remove `worktree`, which `job`'s session, if any,
    /// owns, as `checked`, or the verdict that keeps it.
    pub(super) async fn removable<'a>(
        &self,
        worktree: &SessionWorktree,
        job: Option<&JobRecord>,
        checked: &'a Checked,
    ) -> Result<Removable<'a>, WorktreeVerdict> {
        let (folder, survey) = self.keeps(&worktree.path, job, checked)?;
        let verdict = match folder {
            Folder::Worktree(linked, head) => {
                if let Some(kept) = kept_by_changes(&survey.loss) {
                    return Err(kept);
                }
                merge_verdict(async {
                    let origin = match job {
                        Some(_) => crate::worktree::merge_origin(worktree, linked).await?,
                        None => worktree.origin.clone(),
                    };
                    crate::worktree::merge_of(&origin, head.commit()).await
                })
                .await
                .into()
            }
            Folder::Worktrees(worktrees) => verdicts(worktrees, &survey.loss).await.0,
            Folder::Leftover => failed("it is no longer a git worktree"),
        };
        match verdict {
            WorktreeVerdict::Merged { base } => Ok(Removable {
                base,
                folder,
                seen: &survey.seen,
            }),
            kept => Err(kept),
        }
    }

    /// What the folder at `path`, which `job`'s session, if any, owns, was
    /// `checked` to be and to lose, or the verdict that keeps it before
    /// cleanup looks at what is merged.
    pub(super) fn keeps<'a>(
        &self,
        path: &Path,
        job: Option<&JobRecord>,
        checked: &'a Checked,
    ) -> Result<(&'a Folder, &'a Survey), WorktreeVerdict> {
        let folder = checked.folder.as_ref();
        if let Some(kept) = folder.and_then(|folder| self.keeps_unowned(path, job, folder)) {
            return Err(kept);
        }
        let survey = checked.deletion.as_ref().map_err(kept_by)?;
        let folder = folder.ok_or_else(|| failed("it is no longer a git worktree"))?;
        self.place_of(path).map_err(failed)?;
        Ok((folder, survey))
    }

    /// The verdict that keeps the worktree at `path`, found to be `folder`,
    /// when no session, and so no `job`, owns it: a job uses it; its checkout
    /// or a job in it changed within [`QUIET_BEFORE_DAILY`], as they have for
    /// a session still opening in it, before its job names it; or rho can't
    /// see whether a process works in it.
    fn keeps_unowned(
        &self,
        path: &Path,
        job: Option<&JobRecord>,
        folder: &Folder,
    ) -> Option<WorktreeVerdict> {
        match (job, folder) {
            (None, Folder::Worktree(..) | Folder::Worktrees(_)) => {}
            (Some(_), _) | (None, Folder::Leftover) => return None,
        }
        let records = self.jobs.list();
        if self.worktrees_in_use(&records).holds(path) {
            return Some(WorktreeVerdict::InUse);
        }
        let used_at = used_at(&records, path, folder.moved_at());
        if used_at.is_some_and(|at| unix_now().saturating_sub(at) < QUIET_BEFORE_DAILY.as_secs()) {
            return Some(WorktreeVerdict::Recent);
        }
        // Elsewhere the check of the folder refuses one it can't see that of.
        cfg!(windows).then(|| {
            failed(
                "rho cannot see which processes work in it on this platform, \
                 so it keeps worktrees no session owns",
            )
        })
    }
}

/// A worktree cleanup may remove.
pub(super) struct Removable<'a> {
    /// What has its changes.
    pub(super) base: String,
    folder: &'a Folder,
    /// Stands for what the check found in it, as [`super::worktree_delete`]
    /// says.
    seen: &'a str,
}

/// Why a prune keeps the worktrees it did not get to.
const STOPPING: &str = "the daemon is stopping";

/// What `merge` finds of a worktree without changes.
pub(super) async fn merge_verdict(
    merge: impl Future<Output = Result<Merge, WorktreeError>>,
) -> WorktreeInFolderVerdict {
    match merge.await {
        Ok(Merge::Merged { base }) => WorktreeInFolderVerdict::Merged { base },
        Ok(Merge::Unmerged { base }) => WorktreeInFolderVerdict::Unmerged { base },
        Err(error) => WorktreeInFolderVerdict::Failed {
            error: error.to_string(),
        },
    }
}

/// `head` as a client is told it.
pub(super) fn wire_head(head: &Head) -> WorktreeHead {
    match head.clone() {
        Head::Branch { name, .. } => WorktreeHead::Branch { name },
        Head::Detached { commit } => WorktreeHead::Detached { commit },
    }
}

/// The commits the worktrees of `folder` have checked out.
fn commits_of(folder: &Folder) -> Vec<&str> {
    match folder {
        Folder::Worktree(_, head) => vec![head.commit()],
        Folder::Worktrees(worktrees) => worktrees
            .iter()
            .map(|worktree| worktree.head.commit())
            .collect(),
        Folder::Leftover => Vec::new(),
    }
}

pub(super) fn failed(error: impl ToString) -> WorktreeVerdict {
    WorktreeVerdict::Failed {
        error: error.to_string(),
    }
}

/// The verdict of a worktree a delete would refuse.
fn kept_by(why: &WorktreeRefusal) -> WorktreeVerdict {
    match why {
        WorktreeRefusal::InUse => WorktreeVerdict::InUse,
        WorktreeRefusal::Occupied => WorktreeVerdict::Occupied,
        WorktreeRefusal::Locked => WorktreeVerdict::Locked,
        WorktreeRefusal::HoldsRepository { path } => failed(holds_repository(path)),
        WorktreeRefusal::Unreadable { error } => failed(error),
        WorktreeRefusal::InWorktree { path, why } => WorktreeVerdict::InWorktree {
            path: path.clone(),
            why: match why {
                WorktreeInFolderRefusal::Locked => WorktreeInFolderVerdict::Locked,
                WorktreeInFolderRefusal::HoldsRepository { path } => {
                    WorktreeInFolderVerdict::Failed {
                        error: holds_repository(path),
                    }
                }
                WorktreeInFolderRefusal::Unreadable { error } => WorktreeInFolderVerdict::Failed {
                    error: error.clone(),
                },
                // As below.
                _ => WorktreeInFolderVerdict::Failed {
                    error: "rho can't tell what removing it would lose".to_owned(),
                },
            },
        },
        // `WorktreeRefusal` is non-exhaustive; no check of a folder gives
        // the others.
        _ => failed("rho can't tell what removing it would lose"),
    }
}

fn holds_repository(path: &Path) -> String {
    let path = path.display();
    format!("it holds another git repository, or a submodule's, at {path}")
}

/// A worktree one cleanup pass checks.
enum Target {
    /// The worktree of `session`, which `job` names.
    Session {
        job: JobId,
        session: rho_sdk::SessionId,
    },
    Unowned(Unowned),
}

/// What a check does with a worktree it finds may be removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    /// Only reports it.
    Report,
    /// Removes it.
    Remove,
}

/// One cleanup pass: what it does with the worktrees it may remove, and
/// whether it measures them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) struct Pass {
    pub(in crate::app::daemon_host) prune: Prune,
    /// Whether to report the bytes each worktree it keeps, or a dry run
    /// would remove, takes.
    pub(in crate::app::daemon_host) measure: bool,
}

impl Pass {
    /// The bytes `worktree` takes, when this pass measures and it is still
    /// on disk.
    async fn measure(self, worktree: &SessionWorktree) -> Option<u64> {
        match self.measure && worktree.path.exists() {
            true => Some(crate::worktree::size(&worktree.path).await),
            false => None,
        }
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

#[cfg(test)]
#[path = "worktree_tests.rs"]
mod tests;

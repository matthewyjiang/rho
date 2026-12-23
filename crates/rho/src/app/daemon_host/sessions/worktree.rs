//! A session's git worktree (#1673): the daemon adds it before the session
//! opens (see `crate::worktree`), and names it in the error of a session
//! that then fails to open, since it stays.
//!
//! Cleanup removes a worktree only when nothing could lose by it: no session
//! loaded in it and no job in it under way, no uncommitted or untracked
//! change, and what it has checked out merged into its origin's `HEAD` or
//! the remote's default branch. If the origin disappeared, the verified
//! main checkout stands in for it. Cleanup records the Git directory, commit
//! and branch it removed. A session reopened later gets its worktree back on that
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
//! discarded, since nothing would remember it after. Every check and
//! removal of a session's worktree holds its session's reopen lock, so the
//! session cannot load meanwhile.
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
//! an agent works in its own between commands. It also keeps one a process
//! works in, checked again just before removing it. Nothing gives one of
//! those back once removed.

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_util::future::join_all;
use rho_protocol::{ErrorCode, RpcError, SessionWorktree, WorktreeReport, WorktreeVerdict};

use super::{keyed_locks::KeyedLocks, open::Workspace, Sessions};
use crate::{
    app::daemon_host::jobs::{unix_now, JobId, JobRecord, JobSubject, RemovedWorktree},
    worktree::{Checkout, Holds, Opening, Start, Started, Unowned},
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

/// Adds a worktree under `root` for a session asked to open in
/// `workspace`, from where `start` says: the workspace in it the session
/// opens in, the worktree, and what keeps it from being deleted until the
/// session's job names it.
pub(super) async fn add_for_session(
    root: &Path,
    workspace: &Workspace,
    start: Start,
) -> Result<(Workspace, SessionWorktree, Opening), RpcError> {
    let added = crate::worktree::add(root, workspace.path(), start)
        .await
        .map_err(|error| {
            RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!("could not open session in a worktree: {error}"),
            )
        })?;
    let (branch, path) = (&added.worktree.branch, added.worktree.path.display());
    match &added.started {
        Started::FellBack(_) => {
            tracing::warn!(%branch, %path, from = %added.started, "added a session worktree");
        }
        Started::Head | Started::Remote(_) => {
            tracing::info!(%branch, %path, from = %added.started, "added a session worktree");
        }
    }
    let workspace =
        Workspace::parse("cwd", &added.cwd).map_err(|error| kept(error, Some(&added.worktree)))?;
    Ok((workspace, added.worktree, added.opening))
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
    /// Checked its commit out alone for a read, which removes it again
    /// after ([`Sessions::end_read_checkout`]); it still counts as removed.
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
        let git_dir = record
            .removed_worktree()
            .and_then(|removed| removed.git_dir);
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
        // What the last daemon left of the worktrees a person deleted.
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
            self.prune_worktrees(pass).await;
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
    /// removed right after: what the survey found never removes one.
    pub(in crate::app::daemon_host) async fn prune_worktrees(
        &self,
        pass: Pass,
    ) -> Vec<WorktreeReport> {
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
                true => self.check_target(&target, pass.prune, Act::Remove).await,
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
        reports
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
    /// it may; `None` when it is not on disk, or `prune` skips it.
    async fn check_target(
        &self,
        target: &Target,
        prune: Prune,
        act: Act,
    ) -> Option<WorktreeReport> {
        match target {
            Target::Session { job, session } => {
                let _reopening = self.reopening.lock(session).await;
                // Read under the lock: the session may have run since.
                let record = self.jobs.get(job)?;
                if !prune.checks(record.updated_at, unix_now()) {
                    return None;
                }
                self.prune_worktree(&record, act).await
            }
            Target::Unowned(unowned) => {
                let _checking = self.worktrees.unowned.lock(&unowned.worktree.path).await;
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
            Err(error) => WorktreeVerdict::Failed {
                error: error.to_string(),
            },
            Ok(_) if in_use.holds(&worktree.path) => WorktreeVerdict::InUse,
            Ok(_) => match crate::worktree::for_prune(worktree).await {
                Err(error) => WorktreeVerdict::Failed {
                    error: error.to_string(),
                },
                Ok((resolved, git_dir)) => {
                    let checked = check_and_remove(&resolved, act, Guard::None).await;
                    if let Some(Removed { commit, branch }) = checked.removed {
                        let removed = RemovedWorktree {
                            commit,
                            branch,
                            git_dir: Some(git_dir),
                        };
                        self.record_removed(&record.id, Some(removed));
                    }
                    checked.verdict
                }
            },
        };
        // A removed worktree is no longer on disk, so it is not stale.
        let stale = worktree_stale(record, &in_use, unix_now());
        Some(WorktreeReport {
            job: Some((&record.id).into()),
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
    pub(super) fn record_removed(&self, job: &JobId, removed: Option<RemovedWorktree>) {
        if let Err(error) = self.jobs.set_worktree_removed(job, removed) {
            tracing::error!(%job, %error, "could not save what became of a session's worktree");
        }
    }

    /// Checks a worktree no session owns, and removes it when `act` says so
    /// and it may; `None` when it is not on disk. With no session's reopen
    /// lock to hold, it keeps one [`Guard::Unowned`] keeps, checked again
    /// just before removing it.
    pub(super) async fn prune_unowned(
        &self,
        unowned: &Unowned,
        act: Act,
    ) -> Option<WorktreeReport> {
        let worktree = &unowned.worktree;
        // Gone since the pass listed it.
        if matches!(crate::worktree::present(&worktree.path), Ok(false)) {
            return None;
        }
        let guard = Guard::Unowned {
            sessions: self,
            path: &worktree.path,
        };
        let verdict = match guard.verdict().await {
            Some(verdict) => verdict,
            None => check_and_remove(worktree, act, guard).await.verdict,
        };
        Some(WorktreeReport {
            job: None,
            worktree: worktree.clone(),
            detached: unowned.detached,
            verdict,
            stale: false,
            bytes: None,
        })
    }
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

/// What must still hold right before a worktree is removed.
#[derive(Clone, Copy)]
enum Guard<'a> {
    /// Nothing more: the caller holds the session's reopen lock.
    None,
    /// For one no session owns: no job uses it; neither its checkout nor a
    /// job in it changed within [`QUIET_BEFORE_DAILY`], as they have for a
    /// session still opening in it, before its job names it; and no process
    /// works in it.
    Unowned {
        sessions: &'a Sessions,
        path: &'a Path,
    },
}

impl Guard<'_> {
    /// The verdict that keeps the worktree now, if one does.
    async fn verdict(self) -> Option<WorktreeVerdict> {
        let Self::Unowned { sessions, path } = self else {
            return None;
        };
        let records = sessions.jobs.list();
        if sessions.worktrees_in_use(&records).holds(path) {
            return Some(WorktreeVerdict::InUse);
        }
        let admin = match crate::worktree::admin(path).await {
            Ok(admin) => admin,
            Err(error) => {
                let error = error.to_string();
                return Some(WorktreeVerdict::Failed { error });
            }
        };
        let used_at = used_at(&records, path, admin.moved_at);
        if used_at.is_some_and(|at| unix_now().saturating_sub(at) < QUIET_BEFORE_DAILY.as_secs()) {
            return Some(WorktreeVerdict::Recent);
        }
        match crate::process_cwds::scan().await {
            Some(cwds) if cwds.iter().any(|cwd| cwd.starts_with(path)) => {
                Some(WorktreeVerdict::Occupied)
            }
            Some(_) => None,
            None => Some(WorktreeVerdict::Failed {
                error: "rho cannot see which processes work in it on this platform, \
                        so it keeps worktrees no session owns"
                    .to_owned(),
            }),
        }
    }
}

/// What [`check_and_remove`] found and did.
struct Checked {
    verdict: WorktreeVerdict,
    /// What it removed the worktree at, when it did.
    removed: Option<Removed>,
}

/// What a removed worktree had checked out.
struct Removed {
    commit: String,
    branch: Option<String>,
}

/// Inspects `worktree`, which nothing uses, and removes it when `act` says
/// so, it holds nothing unmerged and `guard` still lets it; the
/// inspection can take seconds, so the guard is checked again after.
async fn check_and_remove(worktree: &SessionWorktree, act: Act, guard: Guard<'_>) -> Checked {
    let kept = |verdict| Checked {
        verdict,
        removed: None,
    };
    let failed = |error: crate::worktree::WorktreeError| {
        kept(WorktreeVerdict::Failed {
            error: error.to_string(),
        })
    };
    let (base, commit) = match crate::worktree::inspect(worktree).await {
        Ok(Holds::Changes) => return kept(WorktreeVerdict::Dirty),
        Ok(Holds::Unmerged { base }) => return kept(WorktreeVerdict::Unmerged { base }),
        Ok(Holds::Merged { base, commit }) => (base, commit),
        Err(error) => return failed(error),
    };
    // `git worktree remove` would refuse it, so a dry run says so too.
    match crate::worktree::admin(&worktree.path).await {
        Ok(admin) if admin.locked => return kept(WorktreeVerdict::Locked),
        Ok(_) => {}
        Err(error) => return failed(error),
    }
    match act {
        Act::Report => return kept(WorktreeVerdict::Merged { base }),
        Act::Remove => {}
    }
    if let Some(verdict) = guard.verdict().await {
        return kept(verdict);
    }
    let branch = match crate::worktree::branch_of(worktree).await {
        Ok(branch) => branch,
        Err(error) => return failed(error),
    };
    if let Err(error) = crate::worktree::remove(worktree).await {
        return failed(error);
    }
    tracing::info!(
        branch = %worktree.branch,
        path = %worktree.path.display(),
        %base,
        %commit,
        "removed a merged worktree"
    );
    Checked {
        verdict: WorktreeVerdict::Merged { base },
        removed: Some(Removed { commit, branch }),
    }
}

#[cfg(test)]
#[path = "worktree_tests.rs"]
mod tests;

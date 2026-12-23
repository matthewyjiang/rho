use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::SessionWorktree;
use tempfile::TempDir;

use super::*;
use crate::{
    app::{
        daemon_host::jobs::{JobRegistry, JobStore},
        pull_requests::ScriptedForge,
    },
    git::test_git::git,
};

// Covers: a kept worktree turns stale once its session's job has not
// changed for 14 days, and never while a job uses it or once it is gone
// from disk, which is what `rho/job/list` flags for `/jobs` and `rho daemon
// status`.
// Owner: daemon worktree cleanup (stale rule).
#[test]
fn a_kept_worktree_turns_stale_after_fourteen_unused_days() {
    let home = TempDir::new().unwrap();
    let path = home.path().join("repo-1234abcd");
    std::fs::create_dir(&path).unwrap();
    let worktree = SessionWorktree {
        branch: "rho/repo-1234abcd".to_owned(),
        path: path.clone(),
        origin: home.path().join("repo"),
    };
    let now = 2_000_000_000;
    let fourteen_days = STALE_AFTER.as_secs();
    let record = |worktree: Option<&SessionWorktree>, idle: u64| JobRecord {
        updated_at: now - idle,
        worktree: worktree.cloned(),
        ..JobRecord::new_session(
            JobId::generate(),
            path.join("src"),
            rho_sdk::SessionId::new(),
        )
    };
    let unused = InUse(Vec::new());
    let used = InUse(vec![path.join("src")]);
    let gone = SessionWorktree {
        path: home.path().join("removed"),
        ..worktree.clone()
    };
    let cases = [
        (
            "a second short",
            record(Some(&worktree), fourteen_days - 1),
            &unused,
            false,
        ),
        (
            "fourteen days",
            record(Some(&worktree), fourteen_days),
            &unused,
            true,
        ),
        (
            "in use",
            record(Some(&worktree), fourteen_days),
            &used,
            false,
        ),
        (
            "removed",
            record(Some(&gone), fourteen_days),
            &unused,
            false,
        ),
        ("no worktree", record(None, fourteen_days), &unused, false),
    ];

    let stale: Vec<_> = cases
        .iter()
        .map(|(case, record, in_use, _)| (*case, worktree_stale(record, in_use, now)))
        .collect();

    assert_eq!(
        stale,
        cases
            .iter()
            .map(|(case, _, _, stale)| (*case, *stale))
            .collect::<Vec<_>>()
    );
}

// Covers: the daemon's own pass leaves the worktree of a session used
// within the last day alone, so a client reconnecting after a restart or
// upgrade keeps its worktree and the files git ignores there, while a
// person's prune, and its dry run, check every worktree.
// Owner: daemon worktree cleanup (which passes check a worktree).
#[test]
fn only_the_daemons_own_pass_waits_for_a_quiet_day() {
    let now = 2_000_000_000;
    let day = QUIET_BEFORE_DAILY.as_secs();
    let cases = [
        (Prune::Daily, day - 1, false),
        (Prune::Daily, day, true),
        (Prune::Now, 0, true),
        (Prune::DryRun, 0, true),
    ];

    let checks: Vec<_> = cases
        .iter()
        .map(|(prune, idle, _)| (*prune, *idle, prune.checks(now - idle, now)))
        .collect();

    assert_eq!(
        checks,
        cases
            .iter()
            .map(|(prune, idle, checks)| (*prune, *idle, *checks))
            .collect::<Vec<_>>()
    );
}

/// A repository with one commit on `main` in `home`, and a daemon's
/// sessions whose rho home is `home`.
fn repository_and_sessions(home: &TempDir) -> (PathBuf, Arc<Sessions>) {
    let repository = home.path().join("repo");
    std::fs::create_dir(&repository).unwrap();
    let repository = crate::paths::canonicalize(&repository).unwrap();
    git(&repository, &["init", "--quiet", "--initial-branch=main"]);
    git(
        &repository,
        &["commit", "--quiet", "--allow-empty", "-m", "base"],
    );
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    (repository, sessions)
}

/// The path of a worktree added for a session opened in `workspace`, not
/// loaded, whose job was created at `created_at`, which orders the reports.
async fn session_worktree(sessions: &Sessions, workspace: &Path, created_at: u64) -> PathBuf {
    let added = crate::worktree::add(&sessions.worktrees.root, workspace, Start::Head)
        .await
        .unwrap();
    let path = added.worktree.path.clone();
    sessions
        .jobs
        .register(JobRecord {
            worktree: Some(added.worktree),
            created_at,
            ..JobRecord::new_session(JobId::generate(), added.cwd, rho_sdk::SessionId::new())
        })
        .unwrap();
    path
}

/// The verdict of a worktree whose changes `main` has.
fn merged() -> WorktreeVerdict {
    WorktreeVerdict::Merged {
        base: "main".to_owned(),
    }
}

/// Each report's worktree, its verdict, and whether it is still on disk.
fn outcomes(reports: Vec<WorktreeReport>) -> Vec<(PathBuf, WorktreeVerdict, bool)> {
    reports
        .into_iter()
        .map(|report| {
            let path = report.worktree.path;
            (path.clone(), report.verdict, path.exists())
        })
        .collect()
}

// Covers: a check that only reports, as a prune's survey, removes nothing;
// and the check that removes looks again from the start: a worktree that
// got new work after the survey found it clean and merged is kept, while
// the one still so is removed.
// Owner: daemon worktree cleanup (the check right before a removal).
#[tokio::test]
async fn work_done_after_the_survey_keeps_a_worktree() {
    let home = TempDir::new().unwrap();
    let (repository, sessions) = repository_and_sessions(&home);
    let worked_in = session_worktree(&sessions, &repository, 1).await;
    let untouched = session_worktree(&sessions, &repository, 2).await;
    let targets = sessions.worktree_targets().await;
    let check = async |act| {
        let mut reports = Vec::new();
        for target in &targets {
            reports.extend(sessions.check_target(target, Prune::Now, act).await);
        }
        outcomes(reports)
    };

    let surveyed = check(Act::Report).await;
    std::fs::write(worked_in.join("notes.txt"), "work").unwrap();
    let pruned = check(Act::Remove).await;

    assert_eq!(
        (surveyed, pruned),
        (
            vec![
                (worked_in.clone(), merged(), true),
                (untouched.clone(), merged(), true),
            ],
            vec![
                (worked_in, WorktreeVerdict::Dirty, true),
                (untouched, merged(), false),
            ],
        )
    );
}

// Covers: one prune removes a merged worktree and the merged one a session
// added from inside it, whose changes only the main checkout has: once the
// outer one is gone, the main checkout stands in for it. It keeps one with
// new work, and reports them all in the order of their jobs.
// Owner: daemon worktree cleanup (one pass over several worktrees).
#[tokio::test]
async fn a_prune_removes_a_worktree_and_the_merged_one_added_from_it() {
    let home = TempDir::new().unwrap();
    let (repository, sessions) = repository_and_sessions(&home);
    let dirty = session_worktree(&sessions, &repository, 1).await;
    std::fs::write(dirty.join("notes.txt"), "work").unwrap();
    let outer = session_worktree(&sessions, &repository, 2).await;
    let inner = session_worktree(&sessions, &outer, 3).await;
    std::fs::write(inner.join("inner.txt"), "work").unwrap();
    git(&inner, &["add", "."]);
    git(&inner, &["commit", "--quiet", "-m", "inner"]);
    let commit = git(&inner, &["rev-parse", "HEAD"]);
    git(
        &repository,
        &["merge", "--quiet", "--ff-only", commit.as_str()],
    );

    let reports = sessions
        .prune_worktrees(Pass {
            prune: Prune::Now,
            measure: false,
        })
        .await;

    assert_eq!(
        outcomes(reports),
        vec![
            (dirty, WorktreeVerdict::Dirty, true),
            (outer, merged(), false),
            (inner, merged(), false),
        ]
    );
}

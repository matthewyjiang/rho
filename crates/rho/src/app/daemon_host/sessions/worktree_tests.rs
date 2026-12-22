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

// Covers: a prune's survey, which checks many worktrees at once, removes
// none, though a person asked for a prune; and what it found is never what
// removes one: a worktree that got new work after the survey found it
// clean and merged is kept, while the one still so is removed.
// Owner: daemon worktree cleanup (the check right before a removal).
#[tokio::test]
async fn work_done_after_the_survey_keeps_a_worktree() {
    let home = TempDir::new().unwrap();
    let repository = home.path().join("repo");
    std::fs::create_dir(&repository).unwrap();
    let repository = crate::paths::canonicalize(&repository).unwrap();
    git(&repository, &["init", "--quiet", "--initial-branch=main"]);
    git(
        &repository,
        &["commit", "--quiet", "--allow-empty", "-m", "base"],
    );
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(Arc::clone(&jobs), home.path(), ScriptedForge::new());
    let mut paths = Vec::new();
    for _ in 0..2 {
        let added = crate::worktree::add(&sessions.worktrees, &repository, Start::Head)
            .await
            .unwrap();
        paths.push(added.worktree.path.clone());
        jobs.register(JobRecord {
            worktree: Some(added.worktree),
            ..JobRecord::new_session(JobId::generate(), added.cwd, rho_sdk::SessionId::new())
        })
        .unwrap();
    }
    let targets = sessions.worktree_targets().await;
    let check = async |stage| {
        let mut found = Vec::new();
        for target in &targets {
            let report = sessions
                .check_target(target, Prune::Now, stage)
                .await
                .unwrap();
            let path = report.worktree.path;
            found.push((path.clone(), report.verdict, path.exists()));
        }
        found.sort_by_key(|(path, ..)| paths.iter().position(|known| known == path));
        found
    };
    let merged = || WorktreeVerdict::Merged {
        base: "main".to_owned(),
    };

    let surveyed = check(Stage::Survey).await;
    std::fs::write(paths[0].join("notes.txt"), "work").unwrap();
    let pruned = check(Stage::Remove).await;

    assert_eq!(
        (surveyed, pruned),
        (
            vec![
                (paths[0].clone(), merged(), true),
                (paths[1].clone(), merged(), true),
            ],
            vec![
                (paths[0].clone(), WorktreeVerdict::Dirty, true),
                (paths[1].clone(), merged(), false),
            ],
        )
    );
}

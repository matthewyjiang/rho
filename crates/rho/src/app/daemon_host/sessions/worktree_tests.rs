use std::{
    sync::{Arc, Mutex},
    time::SystemTime,
};

use pretty_assertions::assert_eq;
use rho_protocol::SessionWorktree;
use tempfile::TempDir;

use super::*;
use crate::{
    app::daemon_host::{
        jobs::{JobRegistry, JobStore, Presence},
        sessions::{test_sessions::files, worktree_delete::Step},
    },
    git::test_git::{git, hide_edit_git_records_as_none},
};
use rho_pull_requests::ScriptedForge;
use rho_sessions::worktree::Aside;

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
        (Prune::Unasked, day - 1, false),
        (Prune::Unasked, day, true),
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
    let repository = rho_other_agents::paths::canonicalize(&repository).unwrap();
    git(&repository, &["init", "--quiet", "--initial-branch=main"]);
    git(
        &repository,
        &["commit", "--quiet", "--allow-empty", "-m", "base"],
    );
    // Else the daemon can't tell what is saved, and keeps every worktree.
    std::fs::create_dir_all(home.path().join("sessions/elsewhere")).unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    (repository, sessions)
}

/// The path of a worktree added for a session opened in `workspace`, not
/// loaded, whose job was created, and last changed, at `created_at`, which
/// orders the reports.
async fn session_worktree(sessions: &Sessions, workspace: &Path, created_at: u64) -> PathBuf {
    let added = rho_sessions::worktree::add(
        &sessions.worktrees.root,
        workspace,
        rho_sessions::worktree::Start::Head,
        rho_sessions::worktree::Allowed::Nothing,
    )
    .await
    .unwrap();
    let path = added.worktree.path.clone();
    sessions
        .jobs
        .register(JobRecord {
            worktree: Some(added.worktree),
            created_at,
            updated_at: created_at,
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
        .await
        .unwrap();

    assert_eq!(
        outcomes(reports),
        vec![
            (dirty, WorktreeVerdict::Dirty, true),
            (outer, merged(), false),
            (inner, merged(), false),
        ]
    );
}

// Covers: a deleted session's worktree still counts as the session's, so the
// daemon's own pass removes it once merged and clean, on Windows too, where
// it keeps every worktree no session owns; the delete itself runs no git.
// Owner: daemon worktree cleanup, what the daemon keeps of a session.
#[tokio::test]
async fn a_deleted_sessions_worktree_is_pruned_as_its_own() {
    let home = TempDir::new().unwrap();
    let (repository, sessions) = repository_and_sessions(&home);
    let path = session_worktree(&sessions, &repository, 1).await;
    let job = sessions.jobs.list().remove(0);

    sessions.forget_session(job.subject.session().unwrap());
    let deleted = (path.exists(), sessions.jobs.get(&job.id).unwrap().presence);
    let reports = sessions
        .prune_worktrees(Pass {
            prune: Prune::Unasked,
            measure: false,
        })
        .await
        .unwrap();

    assert_eq!(deleted, (true, Presence::Deleted));
    assert_eq!(outcomes(reports), vec![(path, merged(), false)]);
    assert_eq!(sessions.jobs.get(&job.id), None);
}

/// The `kind` of each report's verdict.
fn kinds(reports: &[WorktreeReport]) -> Vec<String> {
    reports
        .iter()
        .map(|report| {
            let verdict = serde_json::to_value(&report.verdict).unwrap();
            verdict["kind"].as_str().unwrap().to_owned()
        })
        .collect()
}

/// Commits files and a submodule's place on `main`, for worktrees to have.
fn commit_files_and_submodule(repository: &Path) {
    std::fs::create_dir(repository.join("folder")).unwrap();
    for name in ["tracked.txt", "folder/tracked.txt"] {
        std::fs::write(repository.join(name), "tracked").unwrap();
    }
    git(repository, &["config", "core.autocrlf", "false"]);
    git(repository, &["add", "."]);
    let head = git(repository, &["rev-parse", "HEAD"]);
    let link = format!("160000,{head},vendor/lib");
    git(
        repository,
        &["update-index", "--add", "--cacheinfo", link.as_str()],
    );
    git(repository, &["commit", "--quiet", "-m", "files"]);
}

/// The path of a worktree no session owns, unused for days.
fn unowned_worktree(sessions: &Sessions, repository: &Path, name: &str) -> PathBuf {
    let root = rho_other_agents::paths::canonicalize(&sessions.worktrees.root).unwrap();
    let path = root.join(name);
    let at = path.to_str().unwrap();
    git(repository, &["worktree", "add", "--quiet", "-b", name, at]);
    unused_for_days(&path);
    path
}

fn unused_for_days(worktree: &Path) {
    let admin = PathBuf::from(git(worktree, &["rev-parse", "--absolute-git-dir"]));
    for file in ["HEAD", "logs/HEAD"] {
        std::fs::File::options()
            .write(true)
            .open(admin.join(file))
            .and_then(|file| file.set_modified(SystemTime::now() - 2 * QUIET_BEFORE_DAILY))
            .unwrap();
    }
}

// Covers: work `git status` says nothing of keeps a merged worktree, a
// session's or one no session owns, whole, in every pass: edits marked
// `assume-unchanged` or `skip-worktree`, files where a submodule is not
// checked out, a repository there or in a tracked folder, a bisect, and
// untracked files the repository's config hides. The same worktree without
// any of it goes.
// Owner: daemon worktree cleanup (what a removal would lose).
#[tokio::test]
async fn a_prune_keeps_work_git_status_hides() {
    fn hide(path: &Path, mark: &str) {
        hide_edit_git_records_as_none(path, "tracked.txt", mark);
    }
    fn repository_at(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
        git(path, &["init", "--quiet"]);
        git(path, &["commit", "--quiet", "--allow-empty", "-m", "work"]);
    }
    // What hides work in a worktree, and the verdict that then keeps it.
    type Hide = fn(&Path);
    let cases: [(&str, Hide, &str); 8] = [
        ("nothing", |_| {}, "merged"),
        ("assumed", |path| hide(path, "--assume-unchanged"), "dirty"),
        ("skipped", |path| hide(path, "--skip-worktree"), "dirty"),
        (
            "untracked, hidden by config",
            |path| {
                git(path, &["config", "status.showUntrackedFiles", "no"]);
                std::fs::write(path.join("draft.txt"), "draft").unwrap();
            },
            "dirty",
        ),
        (
            "submodule-file",
            |path| std::fs::write(path.join("vendor/lib/draft.txt"), "draft").unwrap(),
            "dirty",
        ),
        (
            "submodule-repository",
            |path| repository_at(&path.join("vendor/lib/deeper")),
            "failed",
        ),
        (
            "tracked-repository",
            |path| repository_at(&path.join("folder")),
            "failed",
        ),
        (
            "bisect",
            |path| {
                git(path, &["bisect", "start"]);
            },
            "failed",
        ),
    ];
    let mut found = Vec::new();
    let mut wanted = Vec::new();
    for (case, hide, expected) in cases {
        let home = TempDir::new().unwrap();
        let (repository, sessions) = repository_and_sessions(&home);
        commit_files_and_submodule(&repository);
        let owned = session_worktree(&sessions, &repository, 1).await;
        let unowned = unowned_worktree(&sessions, &repository, "unowned");
        for path in [&owned, &unowned] {
            hide(path);
            assert_eq!(git(path, &["status", "--porcelain"]), "", "{case}");
        }
        let before = [&owned, &unowned].map(|path| files(path));
        // Rho removes none of those on Windows, whatever they hold.
        let expected_unowned = match cfg!(windows) {
            true => "failed",
            false => expected,
        };

        for prune in [Prune::DryRun, Prune::Unasked] {
            let pass = Pass {
                prune,
                measure: false,
            };
            let reports = sessions.prune_worktrees(pass).await.unwrap();
            let after = [&owned, &unowned].map(|path| match path.exists() {
                true if files(path) == before[usize::from(path == &unowned)] => "whole",
                true => "changed",
                false => "gone",
            });
            found.push((case, prune, kinds(&reports), after));
            let expected = [expected, expected_unowned];
            let after = expected.map(|kind| match (kind, prune) {
                ("merged", Prune::Unasked) => "gone",
                _ => "whole",
            });
            wanted.push((case, prune, expected.map(str::to_owned).to_vec(), after));
        }
    }
    assert_eq!(found, wanted);
}

// Covers: what changes once a prune checked a worktree keeps it as it then
// is, whether before or after it is set aside: an edit git hides, a file, and
// another branch at the same commit, which the prune would have recorded as
// the branch it had before. Its session's job says it is there.
// Owner: daemon worktree cleanup (the check right before a removal).
#[tokio::test]
async fn work_done_once_a_prune_checked_a_worktree_keeps_it() {
    type Edit = fn(&Path);
    let hide: Edit = |at| {
        // Set aside, git finds it only by being told where its files are.
        let pointer = std::fs::read_to_string(at.join(".git")).unwrap();
        let admin = pointer.trim_end().strip_prefix("gitdir: ").unwrap();
        let at_str = at.to_str().unwrap();
        let mark = ["update-index", "--assume-unchanged", "tracked.txt"];
        let there = ["--git-dir", admin, "--work-tree", at_str];
        git(at, &[&there[..], &mark[..]].concat());
        std::fs::write(at.join("tracked.txt"), "an edit").unwrap();
    };
    let write: Edit = |at| std::fs::write(at.join("notes.txt"), "work").unwrap();
    let switch: Edit = |at| {
        git(at, &["checkout", "--quiet", "-b", "switched"]);
    };
    let mut found = Vec::new();
    let mut wanted = Vec::new();
    for (case, changes_at, edit, kind) in [
        ("hidden", Step::Checked, hide, "dirty"),
        ("hidden", Step::SetAside, hide, "dirty"),
        ("untracked", Step::Checked, write, "dirty"),
        ("untracked", Step::SetAside, write, "dirty"),
        ("switched", Step::Checked, switch, "failed"),
    ] {
        let home = TempDir::new().unwrap();
        let (repository, sessions) = repository_and_sessions(&home);
        commit_files_and_submodule(&repository);
        let path = session_worktree(&sessions, &repository, 1).await;
        let aside = Aside::checking(
            path.parent().unwrap(),
            path.file_name().unwrap().to_str().unwrap(),
        );
        let edited = Arc::new(Mutex::new(None));
        let (now, at) = (Arc::clone(&edited), path.clone());
        *sessions.worktrees.at_delete_step.lock().unwrap() = Some(Box::new(move |step| {
            if step == changes_at {
                let at = match step == Step::SetAside {
                    true => &aside,
                    false => &at,
                };
                edit(at);
                *now.lock().unwrap() = Some(files(at));
            }
        }));

        let pass = Pass {
            prune: Prune::Now,
            measure: false,
        };
        let reports = sessions.prune_worktrees(pass).await.unwrap();

        let edited = edited.lock().unwrap().take();
        found.push((
            case,
            changes_at,
            kinds(&reports),
            path.exists() && Some(files(&path)) == edited,
            sessions.jobs.list()[0].removed_worktree(),
        ));
        wanted.push((case, changes_at, vec![kind.to_owned()], true, None));
    }
    assert_eq!(found, wanted);
}

// Covers: a daemon asked to stop while a prune checks a worktree it is about
// to remove keeps it and those after it, each still reported, rather than
// having the stop wait for the checks.
// Owner: daemon worktree cleanup (stopping).
#[tokio::test]
async fn a_stop_during_a_prune_keeps_the_worktrees_left() {
    let home = TempDir::new().unwrap();
    let (repository, sessions) = repository_and_sessions(&home);
    let paths = [
        session_worktree(&sessions, &repository, 1).await,
        session_worktree(&sessions, &repository, 2).await,
    ];
    let stopping = sessions.stopping.clone();
    // The survey checks each once first.
    let checks = Mutex::new(0);
    *sessions.worktrees.at_delete_step.lock().unwrap() = Some(Box::new(move |step| {
        if step == Step::Identified {
            let mut checks = checks.lock().unwrap();
            *checks += 1;
            if *checks == 3 {
                stopping.cancel();
            }
        }
    }));

    let pass = Pass {
        prune: Prune::Now,
        measure: false,
    };
    let reports = sessions.prune_worktrees(pass).await.unwrap();

    assert_eq!(kinds(&reports), ["failed", "failed"]);
    assert!(paths.iter().all(|path| path.exists()));
}

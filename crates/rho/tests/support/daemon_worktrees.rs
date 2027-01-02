//! Cleaning up session worktrees through the real binary (#1673):
//! `rho worktrees prune` removes a worktree that is clean and merged,
//! keeping the branch, keeps every other one, and never touches one a
//! session uses. A session reopened or read after gets its worktree back
//! at the commit it was removed at, on the kept branch or the branch made
//! again; one a person removed stays removed. When the daemon's own pass
//! runs is unit-tested beside it. A subagent run in a worktree of its own
//! is listed under the repository it came from.

use std::{
    path::Path,
    process::{Output, Stdio},
};
#[cfg(unix)]
use std::{path::PathBuf, process::Command};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionList, SessionObserve, WorktreeDelete, WorktreeList, WorktreePrune},
    Client, ClientError, ErrorCode, JobKind, JobListParams, SessionId, SessionObserveParams,
    SessionWorktree, WorktreeDeleteParams, WorktreeListParams, WorktreePruneParams,
    WorktreeToDelete, WorktreeVerdict,
};

use super::{
    detach::{attach, detach, session_of},
    git_repo::{git, init_repo},
    sessions::{settled, settled_job, Sandbox, UNLOAD_SOON},
};

/// `rho worktrees prune` with `args` against the fixture in `mode`.
fn prune(sandbox: &Sandbox, mode: &str, args: &[&str]) -> Output {
    sandbox
        .rho(mode)
        .args(["worktrees", "prune"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

/// A finished `rho run --detach --worktree` session, once the daemon
/// unloaded it, and its worktree.
async fn finished_worktree_session(
    sandbox: &Sandbox,
    client: &Client,
) -> (SessionId, SessionWorktree) {
    let session = session_of(&detach(sandbox, "fixed", &["--worktree", "hello"]));
    let job = settled_job(sandbox, client, &session).await;
    sandbox.wait_unloaded(&session, 1).await;
    (session, job.worktree.expect("the job names its worktree"))
}

/// Commits a file `name` in `worktree`. Two worktrees committing the same
/// file within a second would make the same commit.
fn commit(worktree: &Path, name: &str) {
    std::fs::write(worktree.join(name), "work").unwrap();
    git(worktree, &["add", name]);
    git(worktree, &["commit", "--quiet", "-m", name]);
}

/// The line `rho worktrees prune` prints for `worktree`.
fn line(action: &str, worktree: &SessionWorktree, reason: &str) -> String {
    format!(
        "{action:<12} {} {}: {reason}",
        worktree.branch,
        worktree.path.display()
    )
}

/// `output`'s stdout lines, sorted: the daemon reports worktrees in its
/// job order, which jobs created in the same second break by id.
fn sorted_lines(output: &Output) -> Vec<String> {
    let mut lines: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines
}

// Covers: `rho worktrees prune --dry-run` lists which worktrees would go
// and why, changing nothing; `rho worktrees prune` then removes the
// worktree that is clean and whose commit is squash-merged into the
// repository's HEAD, its branch kept, and keeps the one with an untracked
// file and the one with an unmerged commit.
// Owner: daemon worktree cleanup through `rho worktrees prune`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prune_removes_only_clean_merged_worktrees_and_keeps_their_branches() {
    let sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let (_, merged) = finished_worktree_session(&sandbox, &client).await;
    let (_, dirty) = finished_worktree_session(&sandbox, &client).await;
    let (_, unmerged) = finished_worktree_session(&sandbox, &client).await;
    commit(&merged.path, "merged.txt");
    // Squashed, as a forge merges a pull request: the branch is no
    // ancestor of HEAD.
    git(
        &sandbox.workspace,
        &["merge", "--quiet", "--squash", merged.branch.as_str()],
    );
    git(&sandbox.workspace, &["commit", "--quiet", "-m", "squash"]);
    git(&dirty.path, &["checkout", "--quiet", "-b", "switched"]);
    std::fs::write(dirty.path.join("notes.txt"), "draft").unwrap();
    commit(&unmerged.path, "unmerged.txt");
    let on_disk = || [&merged, &dirty, &unmerged].map(|worktree| worktree.path.exists());

    let dry_run = prune(&sandbox, "fixed", &["--dry-run"]);
    let after_dry_run = on_disk();
    let pruned = prune(&sandbox, "fixed", &[]);

    let report = |merged_action: &str| {
        let mut lines = vec![
            line(
                merged_action,
                &merged,
                "clean and merged into main; the branch stays",
            ),
            line("kept", &dirty, "uncommitted or untracked changes"),
            line("kept", &unmerged, "not merged into main"),
        ];
        lines.sort();
        lines
    };
    assert_eq!(
        (
            (dry_run.status.code(), sorted_lines(&dry_run), after_dry_run),
            (pruned.status.code(), sorted_lines(&pruned), on_disk()),
            git(
                &sandbox.workspace,
                &["branch", "--list", merged.branch.as_str()]
            ),
        ),
        (
            (Some(0), report("would remove"), [true, true, true]),
            (Some(0), report("removed"), [false, true, true]),
            merged.branch.clone(),
        ),
        "stderr: {}{}\nlog:\n{}",
        String::from_utf8_lossy(&dry_run.stderr),
        String::from_utf8_lossy(&pruned.stderr),
        sandbox.isolated.daemon_log()
    );
}

/// `rho worktrees status` against the fixture in `mode`, by the command's
/// other name, `rho worktree`.
fn status(sandbox: &Sandbox, mode: &str) -> Output {
    sandbox
        .rho(mode)
        .args(["worktree", "status"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

/// Sets when `worktree`'s checkout last moved, as cleanup reads it, to two
/// days ago.
fn unused_for_two_days(worktree: &Path) {
    let admin = git(worktree, &["rev-parse", "--absolute-git-dir"]);
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 24 * 60 * 60);
    for file in ["HEAD", "logs/HEAD"] {
        std::fs::File::options()
            .write(true)
            .open(Path::new(&admin).join(file))
            .and_then(|file| file.set_modified(then))
            .unwrap();
    }
}

// Covers: worktrees under the rho home that no session owns, as `git
// worktree add` there and a foreground `rho run --worktree` make, are
// cleaned up as a session's are: `rho worktrees status` lists each with
// its size and whether a prune removes it, then the count, and `rho
// worktrees prune` removes the clean one whose branch was squash-merged
// and then edited again, so it no longer merges cleanly, keeping its
// branch; it keeps the one a process works in, the one `git worktree lock`
// locked, which the dry run already says, and the one added just now, as a
// session's still opening is before its job names it.
// Owner: daemon worktree cleanup through `rho worktrees status` and
// `rho worktrees prune`.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worktrees_no_session_owns_are_listed_and_pruned() {
    let sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    let _client = sandbox.start_daemon("fixed").await;
    let root = sandbox.isolated.rho_home().join("work/worktrees");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let add = |name: &str| {
        let path = root.join(name);
        let at = path.to_string_lossy().into_owned();
        git(
            &sandbox.workspace,
            &["worktree", "add", "--quiet", "-b", name, at.as_str()],
        );
        SessionWorktree {
            branch: name.to_owned(),
            path,
            origin: sandbox.workspace.clone(),
        }
    };
    let merged = add("merged");
    let occupied = add("occupied");
    let fresh = add("fresh");
    let locked = add("locked");
    git(
        &sandbox.workspace,
        &["worktree", "lock", locked.path.to_str().unwrap()],
    );
    // Two commits, squashed into one, then edited again: the branch is no
    // ancestor, matches no single commit's patch, and conflicts.
    commit(&merged.path, "merged.txt");
    commit(&merged.path, "more.txt");
    git(
        &sandbox.workspace,
        &["merge", "--quiet", "--squash", merged.branch.as_str()],
    );
    git(&sandbox.workspace, &["commit", "--quiet", "-m", "squash"]);
    std::fs::write(sandbox.workspace.join("merged.txt"), "edited since").unwrap();
    git(&sandbox.workspace, &["commit", "--quiet", "-am", "edit"]);
    unused_for_two_days(&merged.path);
    unused_for_two_days(&occupied.path);
    unused_for_two_days(&locked.path);
    // Waits on its stdin, so it works there until the checks are done.
    let mut occupant = std::process::Command::new("cat")
        .current_dir(&occupied.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();

    let listed = status(&sandbox, "fixed");
    let pruned = prune(&sandbox, "fixed", &[]);
    drop(occupant.stdin.take());
    occupant.wait().unwrap();

    // Each row without its size, which the paths in `.git` files vary,
    // and whether it had one; then the count line, up to the sizes.
    let stdout = String::from_utf8_lossy(&listed.stdout);
    let (rows, summary) = stdout.split_once("\n\n").unwrap_or((&stdout, ""));
    let mut rows: Vec<(bool, String)> = rows
        .lines()
        .map(|row| {
            let (size, rest) = row.split_at(10);
            (size.trim() != "?", rest.trim_start().to_owned())
        })
        .collect();
    rows.sort();
    let unowned = "; no session owns it";
    let merged_reason = format!("clean and merged into main; the branch stays{unowned}");
    let occupied_reason = format!("a process works in it{unowned}");
    let fresh_reason =
        format!("its checkout moved or a job in it changed within the last day{unowned}");
    let locked_reason = format!("locked with `git worktree lock`{unowned}");
    let row = |action: &str, worktree: &SessionWorktree, reason: &str| {
        let (branch, path) = (&worktree.branch, worktree.path.display());
        (true, format!("{action:<9} {branch} {path}: {reason}"))
    };
    let mut expected_rows = vec![
        row("kept", &fresh, &fresh_reason),
        row("kept", &locked, &locked_reason),
        row("kept", &occupied, &occupied_reason),
        row("removable", &merged, &merged_reason),
    ];
    expected_rows.sort();
    let mut expected_pruned = vec![
        line("kept", &fresh, &fresh_reason),
        line("kept", &locked, &locked_reason),
        line("kept", &occupied, &occupied_reason),
        line("removed", &merged, &merged_reason),
    ];
    expected_pruned.sort();
    assert_eq!(
        (
            listed.status.code(),
            rows,
            summary.split(", ").next(),
            summary
                .split("; ")
                .nth(1)
                .and_then(|part| part.split(", ").next()),
            pruned.status.code(),
            sorted_lines(&pruned),
            [&merged.path, &occupied.path, &fresh.path, &locked.path].map(|path| path.exists()),
            git(&sandbox.workspace, &["branch", "--list", "merged"]),
        ),
        (
            Some(0),
            expected_rows,
            Some("4 worktrees"),
            Some("1 removable"),
            Some(0),
            expected_pruned,
            [false, true, true, true],
            "merged".to_owned(),
        ),
        "stderr: {}{}\nlog:\n{}",
        String::from_utf8_lossy(&listed.stderr),
        String::from_utf8_lossy(&pruned.stderr),
        sandbox.isolated.daemon_log()
    );
}

// Covers: `rho worktrees prune` keeps the worktree of a session whose turn
// is running, though it is clean and merged, and says why.
// Owner: daemon worktree cleanup through `rho worktrees prune`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prune_leaves_a_running_sessions_worktree_alone() {
    let sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    // The fixture's turns run 30 s, past this test.
    let client = sandbox.start_daemon("delay").await;
    let session = session_of(&detach(&sandbox, "delay", &["--worktree", "hello"]));
    let worktree = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap()
        .jobs
        .into_iter()
        .find(|job| job.session.as_ref() == Some(&session))
        .and_then(|job| job.worktree)
        .expect("the daemon lists the session's worktree");

    let pruned = prune(&sandbox, "delay", &[]);

    assert_eq!(
        (
            pruned.status.code(),
            sorted_lines(&pruned),
            worktree.path.exists(),
        ),
        (
            Some(0),
            vec![line("kept", &worktree, "its session is loaded or running")],
            true,
        ),
        "stderr: {}\nlog:\n{}",
        String::from_utf8_lossy(&pruned.stderr),
        sandbox.isolated.daemon_log()
    );
}

// Covers: `rho worktrees prune` removes a finished session's clean, merged
// worktree after its creating checkout disappeared. The child cannot prove
// its own merge. Listing keeps the session without restoring the branch;
// reopening restores it.
// Owner: daemon worktree cleanup through `rho worktrees prune` and the
// daemon's reopen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_session_gets_its_removed_worktree_back() {
    let mut sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    let main = sandbox.workspace.clone();
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    sandbox.workspace = main.with_file_name("parent");
    let parent = sandbox.workspace.to_str().unwrap().to_owned();
    git(&main, &["worktree", "add", "-b", "parent", &parent]);
    let (session, worktree) = finished_worktree_session(&sandbox, &client).await;
    assert_eq!(worktree.origin, sandbox.workspace);
    sandbox.workspace = main;
    let check = async || {
        let response = client
            .request::<WorktreePrune>(&WorktreePruneParams {
                dry_run: true,
                measure: false,
            })
            .await
            .unwrap();
        let [report] = response.worktrees.as_slice() else {
            panic!("{response:?}")
        };
        assert_eq!(report.worktree, worktree);
        report.verdict.clone()
    };
    assert_eq!(
        check().await,
        WorktreeVerdict::Merged {
            base: "parent".into()
        }
    );
    git(&sandbox.workspace, &["worktree", "remove", &parent]);
    std::fs::create_dir(&parent).unwrap();
    assert!(matches!(check().await, WorktreeVerdict::Failed { .. }));
    std::fs::remove_dir(&parent).unwrap();
    commit(&worktree.path, "child.txt");
    assert_eq!(
        check().await,
        WorktreeVerdict::Unmerged {
            base: "main".into()
        }
    );
    git(
        &sandbox.workspace,
        &["merge", "--ff-only", &worktree.branch],
    );
    let check = prune(&sandbox, "fixed", &["--dry-run"]);
    assert_eq!(
        sorted_lines(&check),
        vec![line(
            "would remove",
            &worktree,
            "clean and merged into main; the branch stays"
        )],
        "{worktree:?}"
    );

    let pruned = prune(&sandbox, "fixed", &[]);
    // Its folder alone lists none: a path that is gone never does.
    for (cwd, expected) in [
        (None, vec![&session]),
        (Some(worktree.path.clone()), Vec::new()),
    ] {
        let listed = client
            .request::<SessionList>(&rho_protocol::SessionListParams {
                cwd,
                ..Default::default()
            })
            .await
            .unwrap();
        let ids: Vec<_> = listed.sessions.iter().map(|row| &row.session).collect();
        assert_eq!(ids, expected);
    }
    let removed = !worktree.path.exists();
    let attached = attach(&sandbox, "fixed", &session);

    assert_eq!(
        (
            pruned.status.code(),
            sorted_lines(&pruned),
            removed,
            attached.status.code(),
            git(&worktree.path, &["branch", "--show-current"]),
        ),
        (
            Some(0),
            vec![line(
                "removed",
                &worktree,
                "clean and merged into main; the branch stays"
            )],
            true,
            Some(0),
            worktree.branch.clone(),
        ),
        "stderr: {}\n{}\nlog:\n{}",
        String::from_utf8_lossy(&pruned.stderr),
        String::from_utf8_lossy(&attached.stderr),
        sandbox.isolated.daemon_log()
    );
}

// Covers: reading a session whose worktree was pruned and whose merged
// branch someone then deleted, as `rho mcp serve`'s `read` does, adds the
// worktree back on that branch, made again at the commit it was removed at.
// Owner: daemon worktree cleanup through `rho/session/observe`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reading_a_session_brings_back_its_worktree_after_its_branch_was_deleted() {
    let sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let (session, worktree) = finished_worktree_session(&sandbox, &client).await;
    let pruned = prune(&sandbox, "fixed", &[]);
    git(
        &sandbox.workspace,
        &["branch", "--quiet", "-d", worktree.branch.as_str()],
    );

    let observed = client
        .request::<SessionObserve>(&SessionObserveParams {
            session,
            after: None,
        })
        .await;

    assert_eq!(
        (
            pruned.status.code(),
            observed.map(drop).map_err(|error| error.to_string()),
            git(&worktree.path, &["branch", "--show-current"]),
            git(&worktree.path, &["rev-parse", "HEAD"]),
        ),
        (
            Some(0),
            Ok(()),
            worktree.branch.clone(),
            git(&sandbox.workspace, &["rev-parse", "HEAD"]),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session started in the worktree of another stays in the session
// list once a prune removed it, and reading it or reopening it adds the
// worktree back; as it is recorded back, the session it was added for opens
// too. One a person put there again meanwhile stays as it is.
// Owner: daemon worktree cleanup through `rho/session/list`,
// `rho/session/observe` and `rho attach`'s reopen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_in_anothers_worktree_gets_it_back() {
    let mut sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    let main = sandbox.workspace.clone();
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let (owner, worktree) = finished_worktree_session(&sandbox, &client).await;
    sandbox.workspace = worktree.path.clone();
    let guest = session_of(&detach(&sandbox, "fixed", &["hello"]));
    settled_job(&sandbox, &client, &guest).await;
    sandbox.wait_unloaded(&guest, 1).await;
    sandbox.workspace = main;

    for reads in [true, false] {
        prune(&sandbox, "fixed", &[]);
        let removed = !worktree.path.exists();
        let listed = client
            .request::<SessionList>(&rho_protocol::SessionListParams::default())
            .await
            .unwrap();
        let is_listed = listed.sessions.iter().any(|row| row.session == guest);
        let opened = match reads {
            true => client
                .request::<SessionObserve>(&SessionObserveParams {
                    session: guest.clone(),
                    after: None,
                })
                .await
                .map(drop)
                .map_err(|error| error.to_string()),
            false => {
                let attached = attach(&sandbox, "fixed", &guest);
                match attached.status.success() {
                    true => Ok(()),
                    false => Err(String::from_utf8_lossy(&attached.stderr).into_owned()),
                }
            }
        };
        assert_eq!(
            (removed, is_listed, opened, worktree.path.exists()),
            (true, true, Ok(()), true),
            "reads: {reads}\nlog:\n{}",
            sandbox.isolated.daemon_log()
        );
        assert_eq!(
            git(&worktree.path, &["branch", "--show-current"]),
            worktree.branch
        );
    }
    assert!(attach(&sandbox, "fixed", &owner).status.success());

    sandbox.wait_unloaded(&guest, 2).await;
    sandbox.wait_unloaded(&owner, 2).await;
    prune(&sandbox, "fixed", &[]);
    let path = worktree.path.to_str().unwrap();
    git(
        &sandbox.workspace,
        &["worktree", "add", "--quiet", "--detach", path],
    );
    let draft = worktree.path.join("draft.txt");
    std::fs::write(&draft, "draft").unwrap();
    let attached = attach(&sandbox, "fixed", &guest);
    assert_eq!(
        (attached.status.code(), draft.exists()),
        (Some(0), true),
        "{}",
        String::from_utf8_lossy(&attached.stderr)
    );
}

// Covers: the daemon never adds back a worktree a person removed, nor makes
// again the branch they deleted: reading the session then fails, as it did
// before cleanup existed, instead of resuming it on unrelated code.
// Owner: daemon worktree cleanup through `rho/session/observe`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worktree_a_person_removed_stays_removed() {
    let sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let (session, worktree) = finished_worktree_session(&sandbox, &client).await;
    let path = worktree.path.to_string_lossy().into_owned();
    git(&sandbox.workspace, &["worktree", "remove", path.as_str()]);
    git(
        &sandbox.workspace,
        &["branch", "--quiet", "-D", worktree.branch.as_str()],
    );

    let observed = client
        .request::<SessionObserve>(&SessionObserveParams {
            session,
            after: None,
        })
        .await;

    assert_eq!(
        (
            observed.is_err(),
            worktree.path.exists(),
            git(
                &sandbox.workspace,
                &["branch", "--list", worktree.branch.as_str()]
            ),
        ),
        (true, false, String::new()),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: once cleanup removed a worktree and its branch is checked out in
// the repository's own checkout, reading the session still works, on a
// checkout of its commit removed again after the read, while reopening it
// for turns fails instead of running them off the branch.
// Owner: daemon worktree cleanup through `rho/session/observe` and
// `rho attach`'s reopen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_branch_checked_out_elsewhere_lets_a_read_but_not_turns_restore() {
    let sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let (session, worktree) = finished_worktree_session(&sandbox, &client).await;
    let pruned = prune(&sandbox, "fixed", &[]);
    git(
        &sandbox.workspace,
        &["checkout", "--quiet", worktree.branch.as_str()],
    );

    let observed = client
        .request::<SessionObserve>(&SessionObserveParams {
            session: session.clone(),
            after: None,
        })
        .await;
    let after_read = worktree.path.exists();
    let attached = attach(&sandbox, "fixed", &session);

    assert_eq!(
        (
            pruned.status.code(),
            observed.map(drop).map_err(|error| error.to_string()),
            after_read,
            attached.status.success(),
            worktree.path.exists(),
        ),
        (Some(0), Ok(()), false, false, false),
        "{}\nlog:\n{}",
        String::from_utf8_lossy(&attached.stderr),
        sandbox.isolated.daemon_log()
    );
}

// Covers: a checkout the daemon added back and never recorded, as one that
// died mid-read leaves, does not block the session: a read removes that
// clean leftover and adds the worktree back as usual.
// Owner: daemon worktree cleanup through `rho/session/observe`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_checkout_left_by_a_crash_does_not_block_reading() {
    let sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let (session, worktree) = finished_worktree_session(&sandbox, &client).await;
    let pruned = prune(&sandbox, "fixed", &[]);
    let path = worktree.path.to_string_lossy().into_owned();
    git(
        &sandbox.workspace,
        &["worktree", "add", "--quiet", "--detach", path.as_str()],
    );

    let observed = client
        .request::<SessionObserve>(&SessionObserveParams {
            session,
            after: None,
        })
        .await;

    assert_eq!(
        (
            pruned.status.code(),
            observed.map(drop).map_err(|error| error.to_string()),
            git(&worktree.path, &["branch", "--show-current"]),
        ),
        (Some(0), Ok(()), worktree.branch.clone()),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: `rho worktrees delete` deletes nothing without a terminal and
// without `--yes`, nor while one of the worktrees named can't go; with
// `--yes` it deletes a worktree with uncommitted work, and reopening its
// session adds it back on the branch it had switched to, with its commit.
// Owner: deleting worktrees through `rho worktrees delete` and the daemon's
// reopen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_worktrees_session_reopens_on_the_branch_it_switched_to() {
    let sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let (session, worktree) = finished_worktree_session(&sandbox, &client).await;
    let (_, locked) = finished_worktree_session(&sandbox, &client).await;
    git(
        &sandbox.workspace,
        &["worktree", "lock", locked.path.to_str().unwrap()],
    );
    git(&worktree.path, &["checkout", "--quiet", "-b", "switched"]);
    commit(&worktree.path, "committed.txt");
    let head = git(&worktree.path, &["rev-parse", "HEAD"]);
    let draft = worktree.path.join("draft.txt");
    std::fs::write(&draft, "draft").unwrap();
    let delete = |args: &[&Path]| {
        sandbox
            .rho("fixed")
            .args(["worktrees", "delete"])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    };
    let yes = Path::new("--yes");
    let name = Path::new(worktree.path.file_name().unwrap());

    let unasked = delete(&[name]);
    let after_unasked = draft.exists();
    let with_locked = delete(&[name, &locked.path, yes]);
    let after_locked = draft.exists();
    let deleted = delete(&[name, yes]);
    let after_deleted = worktree.path.exists();
    let attached = attach(&sandbox, "fixed", &session);

    assert_eq!(
        (
            (unasked.status.success(), after_unasked),
            (with_locked.status.success(), after_locked),
            (deleted.status.code(), after_deleted),
            attached.status.code(),
            git(&worktree.path, &["branch", "--show-current"]),
            git(&worktree.path, &["rev-parse", "HEAD"]),
            draft.exists(),
        ),
        (
            (false, true),
            (false, true),
            (Some(0), false),
            Some(0),
            "switched".to_owned(),
            head,
            false,
        ),
        "stderr: {}\n{}\nlog:\n{}",
        String::from_utf8_lossy(&deleted.stderr),
        String::from_utf8_lossy(&attached.stderr),
        sandbox.isolated.daemon_log()
    );
}

/// Adds a worktree of each name that no session owns, where a Rho before 4.0
/// added them, and returns that folder.
#[cfg(unix)]
fn add_worktrees(sandbox: &Sandbox, names: &[String]) -> PathBuf {
    init_repo(&sandbox.workspace);
    let worktrees = sandbox.isolated.rho_home().join("worktrees");
    for name in names {
        let path = worktrees.join(name);
        let add = ["worktree", "add", "--quiet", path.to_str().unwrap()];
        git(&sandbox.workspace, &add);
    }
    worktrees
}

/// A daemon whose git notes where and with what it runs, in the file
/// returned, and hangs on a worktree named `stuck-`.
#[cfg(unix)]
fn with_noting_git(sandbox: &Sandbox) -> (Command, PathBuf) {
    let bin = sandbox.workspace.parent().unwrap().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let (noted, path) = (bin.join("noted"), std::env::var("PATH").unwrap());
    let noting = format!(
        "#!/bin/sh\necho \"$PWD $*\" >> '{}'\nPATH='{path}'\nexport PATH\n\
         case \"$PWD $*\" in */worktrees/stuck-*) exec sleep 60;; esac\nexec git \"$@\"\n",
        noted.display()
    );
    rho_tui_pty::write_program(&bin.join("git"), &noting);
    let mut daemon = sandbox.rho("fixed");
    daemon.env("PATH", format!("{}:{path}", bin.display()));
    (daemon, noted)
}

// Covers: `rho worktrees delete` has git look at the worktree named and at no
// other, however many there are.
// Owner: deleting worktrees through `rho worktrees delete`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_worktree_checks_no_other() {
    let sandbox = Sandbox::new();
    let worktrees = add_worktrees(&sandbox, &["named".to_owned(), "other".to_owned()]);
    let (daemon, noted) = with_noting_git(&sandbox);
    let _daemon = sandbox.spawn_daemon(daemon, &[]).await;

    let deleted = sandbox
        .rho("fixed")
        .args(["worktrees", "delete", "named", "--yes"])
        .output()
        .unwrap();

    let noted = std::fs::read_to_string(noted).unwrap();
    let looked_at = |name: &str| noted.contains(&format!("/worktrees/{name}"));
    assert_eq!(
        (
            deleted.status.code(),
            worktrees.join("named").exists(),
            looked_at("named"),
            looked_at("other"),
        ),
        (Some(0), false, true, false),
        "stderr: {}\ngit:\n{noted}",
        String::from_utf8_lossy(&deleted.stderr)
    );
}

// Covers: the worktree list of a client that was killed ends, so a delete
// asked for next doesn't wait until all its folders were looked at.
// Owner: deleting worktrees through `rho worktrees delete`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_does_not_wait_for_a_killed_clients_list() {
    // More than twice what the daemon looks at together, so that some are
    // still to come when the client is killed.
    let stuck: Vec<String> = (10..36).map(|n| format!("stuck-{n}")).collect();
    let sandbox = Sandbox::new();
    let names = [stuck.clone(), vec!["wanted".to_owned()]].concat();
    let worktrees = add_worktrees(&sandbox, &names);
    let (daemon, noted) = with_noting_git(&sandbox);
    let _daemon = sandbox.spawn_daemon(daemon, &[]).await;
    let looked_at = |name: &String| {
        let noted = std::fs::read_to_string(&noted).unwrap_or_default();
        noted.contains(&format!("/worktrees/{name}"))
    };
    let mut status = sandbox
        .rho("fixed")
        .args(["worktrees", "status"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    sandbox
        .poll_until("the list to look at a worktree", async || {
            stuck.iter().any(looked_at).then_some(())
        })
        .await;
    status.kill().unwrap();
    status.wait().unwrap();

    let deleted = sandbox
        .rho("fixed")
        .args(["worktrees", "delete", "wanted", "--yes"])
        .output()
        .unwrap();

    assert_eq!(
        (
            deleted.status.code(),
            worktrees.join("wanted").exists(),
            stuck.iter().all(looked_at),
        ),
        (Some(0), false, false),
        "stderr: {}",
        String::from_utf8_lossy(&deleted.stderr)
    );
}

// Covers: an agent's connection, as `rho mcp serve` opens, neither lists
// the worktrees nor deletes one, even with what a person's list gave.
// Owner: daemon capabilities (`rho/worktree/list`, `rho/worktree/delete`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_can_neither_list_nor_delete_worktrees() {
    let sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    let client = sandbox.start_daemon_with("fixed", &UNLOAD_SOON).await;
    let (_, worktree) = finished_worktree_session(&sandbox, &client).await;
    let list = WorktreeListParams::new(/*measure*/ false);
    let listed = client.request::<WorktreeList>(&list).await.unwrap();
    let [folder] = listed.folders.as_slice() else {
        panic!("{listed:?}")
    };
    let rho_protocol::WorktreeDeletion::Allowed { seen, .. } = &folder.deletion else {
        panic!("{folder:?}")
    };
    let asked = WorktreeDeleteParams::new(vec![WorktreeToDelete::new(
        folder.name.clone(),
        seen.clone(),
    )]);
    let agent = sandbox.connect_as_agent().await;

    let refused = |error: ClientError| error.error_code();
    assert_eq!(
        (
            agent.request::<WorktreeList>(&list).await.map_err(refused),
            agent
                .request::<WorktreeDelete>(&asked)
                .await
                .map_err(refused),
            worktree.path.exists(),
        ),
        (
            Err(Some(ErrorCode::CapabilityRequired)),
            Err(Some(ErrorCode::CapabilityRequired)),
            true
        )
    );
}

// Covers: a subagent run started in a worktree of its own lists that
// worktree on its job, so the job counts as working for the repository the
// worktree was added from (`JobSummary::project`), as a session in a
// worktree does.
// Owner: daemon subagent jobs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subagent_in_a_worktree_works_for_its_repository() {
    let sandbox = Sandbox::new();
    init_repo(&sandbox.workspace);
    // The fixture makes the call the prompt spells out as JSON.
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let call = serde_json::json!({
        "id": "delegate",
        "name": "agent",
        "arguments": {"agent_id": "explorer", "prompt": "Look around.", "worktree": true},
    });
    sandbox.prompt_tool_call(&client, &session, &call).await;
    let parent = settled_job(&sandbox, &client, &session).await;
    let child = settled(&sandbox, &client, |job| {
        job.parent.as_ref() == Some(&parent.id)
    })
    .await;

    // Canonical as the daemon records it: on Windows, without `\\?\`.
    let repository = sandbox.workspace.clone();
    let worktree = child
        .worktree
        .clone()
        .expect("the run's job names its worktree");
    assert_eq!(
        (
            child.kind,
            child.workspace.starts_with(&worktree.path),
            child.project().to_path_buf(),
        ),
        (JobKind::Subagent, true, repository),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

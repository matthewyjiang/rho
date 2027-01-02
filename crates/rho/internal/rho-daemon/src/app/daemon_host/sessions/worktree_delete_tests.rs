use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
    io::{BufRead as _, BufReader},
    process::{Child, Command, Stdio},
    sync::Arc,
};

use pretty_assertions::assert_eq;
use rho_protocol::{DetachReason, WorktreeHead, WorktreeLoss};
use tempfile::TempDir;

use super::*;
use crate::app::daemon_host::{
    jobs::{JobId, JobRegistry, JobStore, TurnRecord},
    sessions::{
        test_sessions::{files, load_in, Load, TEST_BUDGET},
        worktree::{Pass, Prune, Restore, Restored},
    },
};
use rho_git::git::test_git::git;
use rho_pull_requests::ScriptedForge;
use rho_sessions::{caller_context::CallerContext, workspace::ProjectTrust, worktree::Start};

/// A repository on `main` and a daemon's sessions, their rho home beside it.
struct Fixture {
    home: TempDir,
    repository: PathBuf,
    sessions: Arc<Sessions>,
}

impl Fixture {
    fn new() -> Self {
        let home = TempDir::new().unwrap();
        let repository = rho_other_agents::paths::canonicalize(home.path())
            .unwrap()
            .join("repo");
        std::fs::create_dir(&repository).unwrap();
        git(&repository, &["init", "--quiet", "--initial-branch=main"]);
        // Files compare byte for byte.
        git(&repository, &["config", "core.autocrlf", "false"]);
        for name in [
            "assumed.txt",
            "deleted.txt",
            "edited.txt",
            "renamed.txt",
            "skipped.txt",
            "staged.txt",
            "untouched.txt",
        ] {
            std::fs::write(repository.join(name), format!("the text of {name}\n")).unwrap();
        }
        std::fs::write(repository.join(".gitignore"), "ignored/\n*.log\n").unwrap();
        git(&repository, &["add", "."]);
        git(&repository, &["commit", "--quiet", "-m", "base"]);
        let sessions = daemon(&home);
        Self {
            home,
            repository,
            sessions,
        }
    }

    /// The daemon that starts after this one ended.
    async fn restarted(&self) -> Arc<Sessions> {
        let sessions = daemon(&self.home);
        sessions.recover_worktree_deletes().await;
        sessions.sweep_deleted_worktrees().await;
        sessions
    }

    /// The name and path of a worktree added for a session, not loaded.
    async fn worktree(&self) -> (String, PathBuf) {
        self.worktree_in(&self.sessions.worktrees.root).await
    }

    async fn worktree_in(&self, root: &Path) -> (String, PathBuf) {
        let added = rho_sessions::worktree::add(
            root,
            &self.repository,
            Start::Head,
            rho_sessions::worktree::Allowed::Nothing,
        )
        .await
        .unwrap();
        let path = added.worktree.path.clone();
        self.sessions
            .jobs
            .register(JobRecord {
                worktree: Some(added.worktree),
                ..JobRecord::new_session(JobId::generate(), added.cwd, rho_sdk::SessionId::new())
            })
            .unwrap();
        (name_of(&path), path)
    }

    /// A folder with one file and no `.git` in the worktree directory.
    async fn leftover(&self, name: &str) -> PathBuf {
        // Made with the first worktree.
        std::fs::create_dir_all(&self.sessions.worktrees.root).unwrap();
        let root = rho_other_agents::paths::canonicalize(&self.sessions.worktrees.root).unwrap();
        let path = root.join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("notes.txt"), "notes").unwrap();
        path
    }

    async fn delete(&self, name: &str, seen: &str) -> WorktreeDeleteOutcome {
        let asked = vec![WorktreeToDelete::new(name.to_owned(), seen.to_owned())];
        let mut results = self.sessions.delete_worktree_folders(asked).await.unwrap();
        assert_eq!(results.len(), 1);
        results.remove(0).outcome
    }

    fn commits(&self) -> BTreeSet<String> {
        lines(&git(&self.repository, &["rev-list", "--all"]))
    }

    fn branches(&self) -> BTreeSet<String> {
        let format = "--format=%(refname) %(objectname)";
        lines(&git(&self.repository, &["for-each-ref", format]))
    }

    /// How many worktrees git knows beside the repository itself.
    fn known_to_git(&self) -> usize {
        let listed = git(&self.repository, &["worktree", "list", "--porcelain"]);
        listed
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count()
            - 1
    }
}

fn daemon(home: &TempDir) -> Arc<Sessions> {
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    Sessions::new(jobs, home.path(), ScriptedForge::new())
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap().to_str().unwrap().to_owned()
}

fn lines(text: &str) -> BTreeSet<String> {
    text.lines().map(str::to_owned).collect()
}

async fn listed(sessions: &Sessions, name: &str) -> WorktreeFolder {
    let folders = sessions
        .list_worktree_folders(/*measure*/ false, /*names*/ None)
        .await
        .unwrap();
    folders
        .into_iter()
        .find(|folder| folder.name == name)
        .unwrap_or_else(|| panic!("{name} is not listed"))
}

/// What the list says deleting `name` loses, and the `seen` it gives.
async fn allowed(sessions: &Sessions, name: &str) -> (WorktreeLoss, String) {
    match listed(sessions, name).await.deletion {
        WorktreeDeletion::Allowed { loss, seen } => (loss, seen),
        other => panic!("{name}: {other:?}"),
    }
}

fn loss(changed: u64, untracked: u64, commits: u64) -> WorktreeLoss {
    WorktreeLoss::Worktree {
        changed,
        untracked,
        commits,
    }
}

/// The files of `worktree` whose content its commit does not have, or that
/// it has and the disk does not: found by comparing the two, not by asking
/// git for a status.
fn uncommitted(worktree: &Path) -> BTreeSet<PathBuf> {
    let mut on_disk = files(worktree);
    let ignored = |path: &Path| path.starts_with("ignored") || path == Path::new("build.log");
    on_disk.retain(|path, _| path != Path::new(".git") && !ignored(path));
    let committed: BTreeMap<PathBuf, Vec<u8>> =
        git(worktree, &["ls-tree", "-r", "--name-only", "HEAD"])
            .lines()
            .map(|path| {
                // The helper trims what git prints.
                let text = git(worktree, &["show", &format!("HEAD:{path}")]) + "\n";
                (PathBuf::from(path), text.into_bytes())
            })
            .collect();
    on_disk
        .keys()
        .chain(committed.keys())
        .filter(|path| on_disk.get(*path) != committed.get(*path))
        .cloned()
        .collect()
}

fn commit(worktree: &Path, name: &str) -> String {
    std::fs::write(worktree.join(name), format!("{name}\n")).unwrap();
    git(worktree, &["add", name]);
    git(worktree, &["commit", "--quiet", "-m", name]);
    git(worktree, &["rev-parse", "HEAD"])
}

// Covers: what the list counts is exactly what a delete takes: every kind of
// uncommitted change, edits hidden from `git status` among them, and the
// commits of a detached head; every branch, and each commit on one, stays.
// Owner: deleting a worktree (`rho/worktree/list`, `rho/worktree/delete`).
#[tokio::test]
async fn what_is_listed_as_lost_is_exactly_what_goes() {
    let fixture = Fixture::new();
    let (dirty, dirty_at) = fixture.worktree().await;
    let (detached, detached_at) = fixture.worktree().await;
    let (clean, clean_at) = fixture.worktree().await;
    let on_branch = commit(&dirty_at, "committed.txt");
    let write = |name: &str| std::fs::write(dirty_at.join(name), format!("new {name}")).unwrap();
    for name in ["edited.txt", "staged.txt", "assumed.txt", "skipped.txt"] {
        write(name);
    }
    git(&dirty_at, &["add", "staged.txt"]);
    git(
        &dirty_at,
        &["update-index", "--assume-unchanged", "assumed.txt"],
    );
    git(
        &dirty_at,
        &["update-index", "--skip-worktree", "skipped.txt"],
    );
    std::fs::remove_file(dirty_at.join("deleted.txt")).unwrap();
    git(&dirty_at, &["mv", "renamed.txt", "moved.txt"]);
    write("untracked.txt");
    std::fs::create_dir(dirty_at.join("folder")).unwrap();
    write("folder/untracked.txt");
    std::fs::create_dir(dirty_at.join("ignored")).unwrap();
    write("ignored/output.txt");
    write("build.log");
    git(&detached_at, &["checkout", "--quiet", "--detach"]);
    let on_no_branch = [
        commit(&detached_at, "one.txt"),
        commit(&detached_at, "two.txt"),
    ];
    let commits = fixture.commits();
    let branches = fixture.branches();

    let mut losses = Vec::new();
    let mut asked = Vec::new();
    for name in [&dirty, &detached, &clean] {
        let (loss, seen) = allowed(&fixture.sessions, name).await;
        losses.push(loss);
        asked.push(WorktreeToDelete::new(name.clone(), seen));
    }
    let differing = [&dirty_at, &detached_at, &clean_at].map(|at| uncommitted(at));
    let results = fixture
        .sessions
        .delete_worktree_folders(asked)
        .await
        .unwrap();

    // The rename is one change of two files.
    let files = [
        "assumed.txt",
        "deleted.txt",
        "edited.txt",
        "folder/untracked.txt",
        "moved.txt",
        "renamed.txt",
        "skipped.txt",
        "staged.txt",
        "untracked.txt",
    ];
    assert_eq!(
        (losses, differing),
        (
            vec![loss(6, 2, 1), loss(0, 0, 2), loss(0, 0, 0)],
            [
                files.iter().map(PathBuf::from).collect(),
                BTreeSet::new(),
                BTreeSet::new()
            ],
        )
    );
    let deleted =
        |name: &String| WorktreeDeleteResult::new(name.clone(), WorktreeDeleteOutcome::Deleted);
    assert_eq!(results, [&dirty, &detached, &clean].map(deleted));
    let gone: BTreeSet<String> = commits.difference(&fixture.commits()).cloned().collect();
    assert_eq!(
        (
            gone,
            fixture.commits().contains(&on_branch),
            fixture.branches(),
            fixture.known_to_git(),
            // Not even a folder set aside.
            std::fs::read_dir(dirty_at.parent().unwrap())
                .unwrap()
                .count(),
        ),
        (BTreeSet::from(on_no_branch), true, branches, 0, 0)
    );
}

// Covers: a worktree that changed after the person saw it stays, all it
// holds with it, and the answer says what it would lose now: whether it
// changed before the delete, or between its check and the rename, or once
// renamed by a process that had a file open; also when only a file already
// counted changed again.
// Owner: deleting a worktree (`seen`).
#[tokio::test]
async fn a_worktree_that_changed_since_it_was_listed_stays() {
    type Edit = fn(&Path);
    let edit_again: Edit = |at| std::fs::write(at.join("edited.txt"), "second edit").unwrap();
    let add_file: Edit = |at| std::fs::write(at.join("new.txt"), "new").unwrap();
    let make_commit: Edit = |at| {
        commit(at, "committed.txt");
    };
    let switch: Edit = |at| {
        git(at, &["checkout", "--quiet", "-b", "switched"]);
    };
    let cases: [(&str, Option<Step>, Edit, WorktreeLoss); 7] = [
        ("second edit", None, edit_again, loss(1, 0, 0)),
        ("new file", None, add_file, loss(1, 1, 0)),
        ("commit", None, make_commit, loss(1, 0, 1)),
        ("switched branch", None, switch, loss(1, 0, 0)),
        (
            "second edit after the check",
            Some(Step::Checked),
            edit_again,
            loss(1, 0, 0),
        ),
        (
            "commit after the check",
            Some(Step::Checked),
            make_commit,
            loss(1, 0, 1),
        ),
        (
            "new file once set aside",
            Some(Step::SetAside),
            add_file,
            loss(1, 1, 0),
        ),
    ];
    for (case, at_step, edit, now_loses) in cases {
        let fixture = Fixture::new();
        let (name, path) = fixture.worktree().await;
        std::fs::write(path.join("edited.txt"), "first").unwrap();
        let (_, seen) = allowed(&fixture.sessions, &name).await;
        match at_step {
            None => edit(&path),
            Some(edit_at) => {
                let path = match edit_at {
                    Step::SetAside => Aside::checking(path.parent().unwrap(), &name),
                    _ => path.clone(),
                };
                *fixture.sessions.worktrees.at_delete_step.lock().unwrap() =
                    Some(Box::new(move |step| {
                        if step == edit_at {
                            edit(&path);
                        }
                    }));
            }
        }

        let outcome = fixture.delete(&name, &seen).await;

        let now = listed(&fixture.sessions, &name).await;
        let WorktreeDeletion::Allowed { loss, seen: fresh } = now.deletion.clone() else {
            panic!("{case}: {now:?}")
        };
        assert_eq!(
            (outcome, loss, fresh == seen),
            (
                WorktreeDeleteOutcome::Changed { now: Box::new(now) },
                now_loses,
                false
            ),
            "{case}"
        );
        // Seen again, it goes.
        *fixture.sessions.worktrees.at_delete_step.lock().unwrap() = None;
        assert_eq!(
            fixture.delete(&name, &fresh).await,
            WorktreeDeleteOutcome::Deleted,
            "{case}"
        );
    }
}

// Covers: a worktree that leaves its branch while it is being listed is
// listed as on none, as its count and `seen` are of: listed as on the branch,
// its commits would read as kept, and the delete would lose them.
// Owner: deleting a worktree (`rho/worktree/list`).
#[tokio::test]
async fn a_worktree_detached_while_listed_is_listed_as_detached() {
    let fixture = Fixture::new();
    let (name, path) = fixture.worktree().await;
    *fixture.sessions.worktrees.at_delete_step.lock().unwrap() = Some(Box::new(move |step| {
        if step == Step::Identified {
            git(&path, &["checkout", "--quiet", "--detach"]);
            commit(&path, "committed.txt");
        }
    }));

    let folder = listed(&fixture.sessions, &name).await;

    let WorktreeContents::Worktree { head, .. } = &folder.contents else {
        panic!("{folder:?}")
    };
    let WorktreeDeletion::Allowed { loss: loses, .. } = &folder.deletion else {
        panic!("{folder:?}")
    };
    assert!(matches!(head, WorktreeHead::Detached { .. }), "{head:?}");
    assert_eq!(*loses, loss(0, 0, 1));
}

// Covers: a delete goes through while a list still measures, with every
// measurement stuck and room for one check at a time.
// Owner: deleting a worktree (what it waits for).
#[tokio::test]
async fn a_delete_does_not_wait_for_sizes() {
    let fixture = Fixture::new();
    let (name, _) = fixture.worktree().await;
    let (_, seen) = allowed(&fixture.sessions, &name).await;
    let folders = &fixture.sessions.worktrees;
    folders
        .checks
        .forget_permits(folders.checks.available_permits() - 1);
    let sizes = folders.sizes.available_permits() as u32;
    let stuck = folders.sizes.acquire_many(sizes).await.unwrap();
    let mut listing = std::pin::pin!(fixture
        .sessions
        .list_worktree_folders(/*measure*/ true, /*names*/ None));

    let outcome = tokio::time::timeout(TEST_BUDGET, async {
        tokio::select! {
            // The list first, so it holds the one permit.
            biased;
            listed = &mut listing => panic!("measured while stuck: {listed:?}"),
            outcome = fixture.delete(&name, &seen) => outcome,
        }
    })
    .await
    .expect("the delete waits for the sizes");
    drop(stuck);

    assert_eq!(outcome, WorktreeDeleteOutcome::Deleted);
    assert_eq!(listing.await.unwrap().len(), 1);
}

// Covers: a list or a prune of worktrees whose checks still wait when the
// daemon stops is refused at once, so it doesn't hold up the stop until each
// was checked.
// Owner: daemon worktree list and prune (what they wait for).
#[tokio::test]
async fn a_stop_ends_a_worktree_list_or_prune_under_way() {
    let fixture = Fixture::new();
    fixture.leftover("left").await;
    let checks = &fixture.sessions.worktrees.checks;
    let permits = checks.available_permits() as u32;
    let _stuck = checks.acquire_many(permits).await.unwrap();

    let pass = Pass {
        prune: Prune::Now,
        measure: true,
    };
    let (listed, pruned, ()) = tokio::time::timeout(TEST_BUDGET, async {
        tokio::join!(
            // First, so they wait for their checks as the stop begins.
            fixture
                .sessions
                .list_worktree_folders(/*measure*/ true, /*names*/ None),
            fixture.sessions.prune_worktrees(pass),
            async { fixture.sessions.begin_stop(DetachReason::Restarting) },
        )
    })
    .await
    .expect("the list or the prune waits for its checks");

    assert_eq!(
        [listed.unwrap_err(), pruned.unwrap_err()].map(|error| error.error_code()),
        [Some(ErrorCode::DaemonStopping); 2]
    );
}

// Covers: a worktree a session is loaded, running or opening in, one git
// locked, and any folder that holds another repository, checked out, bare,
// without a commit, or only kept by git for a submodule since removed, is
// listed with why it can't go and stays as it was when asked to go anyway.
// Owner: deleting a worktree (refusals).
#[tokio::test]
async fn a_worktree_in_use_or_holding_a_repository_stays_as_it_was() {
    let fixture = Fixture::new();
    let sessions = &fixture.sessions;
    let holds = |path: &str| WorktreeRefusal::HoldsRepository { path: path.into() };
    let add_submodule = |path: &Path| {
        let from = fixture.repository.to_str().unwrap();
        let allow = ["-c", "protocol.file.allow=always"];
        let add = ["submodule", "--quiet", "add", from, "module"];
        git(path, &[&allow[..], &add[..]].concat());
    };
    let mut cases: Vec<(&str, PathBuf, WorktreeRefusal)> = Vec::new();
    // What keeps each in use, until the end.
    let mut kept: Vec<Box<dyn Any>> = Vec::new();

    let (_, loaded) = fixture.worktree().await;
    let (_, running) = fixture.worktree().await;
    let (_, opening) = fixture.worktree().await;
    let (_, locked) = fixture.worktree().await;
    let (_, submodule) = fixture.worktree().await;
    let (_, removed_submodule) = fixture.worktree().await;
    let (_, nested) = fixture.worktree().await;
    let (_, unborn) = fixture.worktree().await;
    let (_, bare) = fixture.worktree().await;
    let leftover = fixture.leftover("leftover").await;
    let all = [
        &loaded,
        &running,
        &opening,
        &locked,
        &submodule,
        &removed_submodule,
        &nested,
        &unborn,
        &bare,
        &leftover,
    ];
    let folders = sessions
        .list_worktree_folders(/*measure*/ false, /*names*/ None)
        .await
        .unwrap();
    let seen = all.map(|path| {
        let name = name_of(path);
        let listed = folders.iter().find(|folder| folder.name == name).unwrap();
        match &listed.deletion {
            WorktreeDeletion::Allowed { seen, .. } => seen.clone(),
            other => panic!("{name}: {other:?}"),
        }
    });

    kept.push(Box::new(
        load_in(sessions, &fixture.home, Load::Saved, loaded.clone()).await,
    ));
    cases.push(("loaded", loaded, WorktreeRefusal::InUse));

    let job = JobRecord::new_session(
        JobId::generate(),
        running.join("folder"),
        rho_sdk::SessionId::new(),
    );
    let id = job.id.clone();
    sessions.jobs.register(job).unwrap();
    sessions
        .jobs
        .start_turn(&id, TurnRecord::starting(/*key*/ None), CallerContext::ROOT)
        .unwrap();
    cases.push(("running", running, WorktreeRefusal::InUse));

    kept.push(Box::new(rho_sessions::worktree::opening(&opening)));
    cases.push(("opening", opening, WorktreeRefusal::InUse));

    let at = locked.to_str().unwrap();
    git(&fixture.repository, &["worktree", "lock", at]);
    cases.push(("locked", locked, WorktreeRefusal::Locked));

    add_submodule(&submodule);
    cases.push(("submodule", submodule, holds("module")));

    add_submodule(&removed_submodule);
    git(&removed_submodule, &["rm", "--quiet", "-f", "module"]);
    cases.push(("removed submodule", removed_submodule, holds("module")));

    let inner = nested.join("folder/inner");
    std::fs::create_dir_all(&inner).unwrap();
    git(&inner, &["init", "--quiet"]);
    commit(&inner, "work.txt");
    let inside = Path::new("folder").join("inner");
    cases.push(("nested", nested, holds(inside.to_str().unwrap())));

    git(&unborn, &["init", "--quiet", "inner"]);
    cases.push(("unborn", unborn, holds("inner")));

    git(&bare, &["init", "--quiet", "--bare", "inner"]);
    cases.push(("bare", bare, holds("inner")));

    git(&leftover, &["init", "--quiet", "inner"]);
    cases.push(("leftover", leftover, holds("inner")));

    let folders = sessions
        .list_worktree_folders(/*measure*/ false, /*names*/ None)
        .await
        .unwrap();
    for ((case, path, why), seen) in cases.into_iter().zip(seen) {
        let name = name_of(&path);
        let before = files(&path);
        let refused = WorktreeDeletion::Refused { why: why.clone() };
        let listed = folders.iter().find(|folder| folder.name == name);
        assert_eq!(listed.unwrap().deletion, refused, "{case}");
        assert_eq!(
            fixture.delete(&name, &seen).await,
            WorktreeDeleteOutcome::Refused { why },
            "{case}"
        );
        assert_eq!(files(&path), before, "{case}");
    }
    assert_eq!(fixture.known_to_git(), 9);
}

// Covers: only the name of a folder directly in the worktree directory names
// one: not a path there or anywhere else, a symlink, a file, or a folder
// rho set aside.
// Owner: deleting a worktree (names).
#[tokio::test]
async fn a_name_that_is_no_folder_of_the_worktree_directory_is_refused() {
    let fixture = Fixture::new();
    let (name, path) = fixture.worktree().await;
    let (_, seen) = allowed(&fixture.sessions, &name).await;
    let root = path.parent().unwrap();
    std::fs::create_dir(path.join("folder")).unwrap();
    std::fs::write(root.join("file"), "a file").unwrap();
    std::fs::create_dir(Aside::checking(root, "aside")).unwrap();
    let mut names = vec![
        String::new(),
        ".".to_owned(),
        "..".to_owned(),
        "../repo".to_owned(),
        format!("./{name}"),
        format!("{name}/"),
        format!("{name}/folder"),
        path.to_str().unwrap().to_owned(),
        fixture.repository.to_str().unwrap().to_owned(),
        "file".to_owned(),
        name_of(&Aside::checking(root, "aside")),
    ];
    if cfg!(windows) {
        names.push(format!("{name}\\folder"));
        names.push("..\\repo".to_owned());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&path, root.join("link")).unwrap();
        names.push("link".to_owned());
    }
    let before = (files(root), files(&fixture.repository));

    let mut outcomes = Vec::new();
    for name in &names {
        outcomes.push((name, fixture.delete(name, &seen).await));
    }

    let not_ours = || WorktreeDeleteOutcome::Refused {
        why: WorktreeRefusal::NotOurs,
    };
    assert_eq!(
        outcomes,
        names
            .iter()
            .map(|name| (name, not_ours()))
            .collect::<Vec<_>>()
    );
    assert_eq!((files(root), files(&fixture.repository)), before);
    assert_eq!(
        fixture.delete("gone-already", &seen).await,
        WorktreeDeleteOutcome::Gone
    );
}

// Covers: when git can't forget the worktree, as something was made in its
// place meanwhile, neither this daemon nor the next deletes it: it is kept,
// and goes back once its place is free, its session's job saying it is there.
// Owner: deleting a worktree (undoing it).
#[tokio::test]
async fn a_delete_git_refuses_keeps_the_worktree_until_its_place_is_free() {
    let fixture = Fixture::new();
    let (name, path) = fixture.worktree().await;
    std::fs::write(path.join("edited.txt"), "an edit").unwrap();
    let (_, seen) = allowed(&fixture.sessions, &name).await;
    let before = files(&path);
    let stray = path.join("build");
    let made = stray.clone();
    *fixture.sessions.worktrees.at_delete_step.lock().unwrap() = Some(Box::new(move |step| {
        if step == Step::Deleted {
            std::fs::create_dir_all(&made).unwrap();
            std::fs::write(made.join("output"), "output").unwrap();
        }
    }));

    let outcome = fixture.delete(&name, &seen).await;
    let after_restart = fixture.restarted().await;
    let stray_stays = stray.exists();
    let in_its_place = listed(&after_restart, &name).await.deletion;
    let aside = Aside::checking(path.parent().unwrap(), &name);
    let kept = files(&aside);
    std::fs::remove_dir_all(&path).unwrap();
    let freed = fixture.restarted().await;

    assert!(
        matches!(outcome, WorktreeDeleteOutcome::Failed { .. }),
        "{outcome:?}"
    );
    // It says where the worktree waits, which no other refusal does.
    assert!(
        matches!(
            &in_its_place,
            WorktreeDeletion::Refused {
                why: WorktreeRefusal::Unreadable { error }
            } if error.contains(".rho-checking-")
        ),
        "{in_its_place:?}"
    );
    assert_eq!(
        (stray_stays, &kept, files(&path)),
        (true, &before, before.clone())
    );
    assert_eq!(
        [&after_restart, &freed].map(|daemon| daemon.job_of(&path).unwrap().removed_worktree()),
        [None, None]
    );
    assert_eq!(allowed(&freed, &name).await.1, seen);
}

// Covers: files an older daemon left of a worktree git forgot are only
// deleted, though another worktree is among the ignored ones: the session
// still gets its own back, not that one.
// Owner: deleting a worktree (recovery at the daemon's start).
#[tokio::test]
async fn what_an_older_daemon_left_of_a_worktree_is_not_taken_for_a_folder_of_them() {
    let fixture = Fixture::new();
    let (name, path) = fixture.worktree().await;
    let nested = path.join("ignored/nested");
    let add = ["worktree", "add", "--quiet", "--detach"];
    let at = nested.to_str().unwrap();
    git(&fixture.repository, &[&add[..], &[at]].concat());
    let removed = Some(Removed::Worktree(RemovedWorktree {
        commit: git(&path, &["rev-parse", "HEAD"]),
        branch: Some(git(&path, &["branch", "--show-current"])),
        git_dir: Some(fixture.repository.join(".git")),
    }));
    let job = fixture.sessions.job_of(&path).unwrap();
    let recorded = fixture
        .sessions
        .jobs
        .set_worktree_removed(&job.id, removed.clone());
    recorded.unwrap();
    let deleted = Aside::deleted(path.parent().unwrap(), &name);
    std::fs::rename(&path, &deleted).unwrap();
    let forget = ["worktree", "remove", "--force", path.to_str().unwrap()];
    git(&fixture.repository, &forget);
    std::fs::remove_file(deleted.join(".git")).unwrap();

    let restarted = fixture.restarted().await;

    let job = restarted.job_of(&path).unwrap();
    assert_eq!((job.removed_worktree(), deleted.exists()), (removed, false));
}

/// A process that works in `dir` until its stdin closes, once it does.
fn working_in(dir: &Path) -> Child {
    let (shell, flag, wait) = match cfg!(windows) {
        true => ("cmd", "/C", "echo ready& findstr x"),
        false => ("sh", "-c", "echo ready; cat"),
    };
    let mut child = Command::new(shell)
        .args([flag, wait])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(child.stdout.as_mut().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready.trim(), "ready");
    child
}

// Covers: a process working in a worktree, at its top or deeper, keeps it as
// it was, and its session's too; once the process ends, the same delete goes
// through. Where rho can list processes the list says so; on Windows it is
// the rename that the process makes fail, which this proves.
// Owner: deleting a worktree (processes).
#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
))]
#[tokio::test]
async fn a_worktree_a_process_works_in_stays_until_it_ends() {
    for inside in ["", "folder/deeper"] {
        let fixture = Fixture::new();
        let (name, path) = fixture.worktree().await;
        let cwd = path.join(inside);
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::write(path.join("edited.txt"), "an edit").unwrap();
        let (_, seen) = allowed(&fixture.sessions, &name).await;
        let before = files(&path);
        let mut process = working_in(&cwd);

        let listed = listed(&fixture.sessions, &name).await.deletion;
        let refused = fixture.delete(&name, &seen).await;
        let after = files(&path);
        drop(process.stdin.take());
        process.wait().unwrap();
        let ended = fixture.delete(&name, &seen).await;

        let why = WorktreeRefusal::Occupied;
        assert_eq!(
            matches!(listed, WorktreeDeletion::Refused { ref why } if *why == WorktreeRefusal::Occupied),
            cfg!(not(windows)),
            "{inside:?}: {listed:?}"
        );
        assert_eq!(
            (refused, after, ended),
            (
                WorktreeDeleteOutcome::Refused { why },
                before,
                WorktreeDeleteOutcome::Deleted
            ),
            "{inside:?}"
        );
    }
}

/// Lists the folders `first` and `second`, checked in that order, with `act`
/// run between the look at the processes for `first` and the one for `second`,
/// and says what the list says of `second`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn second_listed(fixture: &Fixture, act: impl FnOnce() + Send + 'static) -> WorktreeDeletion {
    let folders = &fixture.sessions.worktrees;
    let permits = folders.checks.available_permits() as u32;
    let _others = folders.checks.acquire_many(permits - 1).await.unwrap();
    let (mut identified, mut act) = (0, Some(act));
    let act = std::sync::Mutex::new(move || {
        identified += 1;
        if identified == 2 {
            act.take().unwrap()();
        }
    });
    *folders.at_delete_step.lock().unwrap() = Some(Box::new(move |step| {
        if step == Step::Identified {
            act.lock().unwrap()();
        }
    }));
    listed(&fixture.sessions, "second").await.deletion
}

// Covers: a list looks at the processes once for all its folders, not once for
// each: a process that starts between the checks of two isn't seen. The
// delete looks again.
// Owner: daemon worktree list (what its checks share).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_list_looks_at_the_processes_once() {
    let fixture = Fixture::new();
    fixture.leftover("first").await;
    let second = fixture.leftover("second").await;
    let (send, started) = std::sync::mpsc::channel();

    let act = move || send.send(working_in(&second)).unwrap();
    let WorktreeDeletion::Allowed { seen, .. } = second_listed(&fixture, act).await else {
        panic!("the list looked at the processes for the second folder too");
    };
    let refused = fixture.delete("second", &seen).await;

    let mut process = started.recv().unwrap();
    drop(process.stdin.take());
    process.wait().unwrap();
    let why = WorktreeRefusal::Occupied;
    assert_eq!(refused, WorktreeDeleteOutcome::Refused { why });
}

// Covers: a process that was in a folder at the look a list's checks share and
// is gone by that folder's own check, as the git of that check is, keeps the
// folder from no delete.
// Owner: daemon worktree list (what its checks share).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_process_gone_since_the_shared_look_does_not_occupy_a_folder() {
    let fixture = Fixture::new();
    fixture.leftover("first").await;
    let second = fixture.leftover("second").await;
    let mut process = working_in(&second);

    let deletion = second_listed(&fixture, move || {
        drop(process.stdin.take());
        process.wait().unwrap();
    })
    .await;

    assert!(
        matches!(deletion, WorktreeDeletion::Allowed { .. }),
        "{deletion:?}"
    );
}

// Covers: whatever step a delete dies at, the next daemon either has the
// worktree back as it was, or has deleted all of it with its session's job
// saying so, and the session then gets a worktree on its branch at its
// commit. One where a Rho before 4.0 added them is no different.
// Owner: deleting a worktree (recovery at the daemon's start).
#[tokio::test]
async fn a_delete_cut_short_at_any_step_recovers() {
    let steps = [
        (Step::Checked, true),
        (Step::SetAside, true),
        (Step::Deleted, false),
        (Step::Recorded, false),
        (Step::Forgotten, false),
    ];
    let cases =
        steps.map(|(dies_at, put_back)| [(dies_at, put_back, false), (dies_at, put_back, true)]);
    for (dies_at, put_back, old) in cases.into_iter().flatten() {
        let fixture = Fixture::new();
        let folders = &fixture.sessions.worktrees;
        let root = if old {
            &folders.old_root
        } else {
            &folders.root
        };
        let (name, path) = fixture.worktree_in(root).await;
        let head = commit(&path, "committed.txt");
        std::fs::write(path.join("edited.txt"), "an edit").unwrap();
        let (_, seen) = allowed(&fixture.sessions, &name).await;
        let before = files(&path);
        let branches = fixture.branches();
        *fixture.sessions.worktrees.at_delete_step.lock().unwrap() = Some(Box::new(move |step| {
            assert!(step != dies_at, "the daemon dies here");
        }));
        let (sessions, asked) = (
            Arc::clone(&fixture.sessions),
            WorktreeToDelete::new(name.clone(), seen.clone()),
        );
        let died =
            tokio::spawn(async move { sessions.delete_worktree_folders(vec![asked]).await }).await;
        assert!(died.is_err(), "{dies_at:?}: {died:?}");

        let restarted = fixture.restarted().await;

        let root = path.parent().unwrap();
        let mut folders: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| name_of(&entry.unwrap().path()))
            .collect();
        folders.sort();
        let mut job = restarted.job_of(&path).unwrap();
        assert_eq!(fixture.branches(), branches, "{dies_at:?}");
        if put_back {
            let (_, still) = allowed(&restarted, &name).await;
            assert_eq!(
                (folders, files(&path), still, job.removed_worktree()),
                (vec![name], before, seen, None),
                "{dies_at:?}"
            );
            continue;
        }
        assert_eq!(
            (
                folders,
                fixture.known_to_git(),
                match job.removed_worktree() {
                    Some(Removed::Worktree(removed)) => Some(removed.commit),
                    _ => None,
                }
            ),
            (Vec::<String>::new(), 0, Some(head.clone())),
            "{dies_at:?}"
        );
        let restored = restarted
            .restore_worktree(&mut job, Restore::Turns, ProjectTrust::Untrusted)
            .await
            .unwrap();
        assert_eq!(
            (
                restored,
                git(&path, &["rev-parse", "HEAD"]),
                git(&path, &["status", "--porcelain"]),
            ),
            (Restored::OnBranch, head, String::new()),
            "{dies_at:?}"
        );
    }
}

// Covers: a session whose worktree was deleted gets one back on the branch
// it had checked out, its own or one it switched to, and on its own branch
// when it had a commit on none.
// Owner: deleting a worktree (adding it back).
#[tokio::test]
async fn a_deleted_worktree_comes_back_on_the_branch_it_had() {
    for switched in [None, Some("switched"), Some("--detach")] {
        let fixture = Fixture::new();
        let (name, path) = fixture.worktree().await;
        let own = git(&path, &["branch", "--show-current"]);
        let base = git(&path, &["rev-parse", "HEAD"]);
        let (branch, head) = match switched {
            None => (own, base),
            Some("--detach") => {
                git(&path, &["checkout", "--quiet", "--detach"]);
                commit(&path, "committed.txt");
                (own, base)
            }
            Some(branch) => {
                git(&path, &["checkout", "--quiet", "-b", branch]);
                (branch.to_owned(), commit(&path, "committed.txt"))
            }
        };
        let (_, seen) = allowed(&fixture.sessions, &name).await;
        assert_eq!(
            fixture.delete(&name, &seen).await,
            WorktreeDeleteOutcome::Deleted
        );

        let restarted = fixture.restarted().await;
        let mut job = restarted.job_of(&path).unwrap();
        let restored = restarted
            .restore_worktree(&mut job, Restore::Turns, ProjectTrust::Untrusted)
            .await
            .unwrap();

        assert_eq!(
            (
                restored,
                git(&path, &["branch", "--show-current"]),
                git(&path, &["rev-parse", "HEAD"]),
            ),
            (Restored::OnBranch, branch, head),
            "{switched:?}"
        );
    }
}

// Covers: a folder without its `.git` file that git still keeps as a
// session's worktree, or whose repository can't be asked, stays: git may
// hold commits for it no count shows.
// Owner: deleting a worktree (leftovers).
#[tokio::test]
async fn a_folder_git_may_still_keep_as_a_worktree_stays() {
    let fixture = Fixture::new();
    let (name, path) = fixture.worktree().await;
    std::fs::remove_file(path.join(".git")).unwrap();
    let moved = fixture.repository.with_file_name("moved");

    let kept = listed(&fixture.sessions, &name).await.deletion;
    std::fs::rename(&fixture.repository, &moved).unwrap();
    let unknown = listed(&fixture.sessions, &name).await.deletion;
    std::fs::rename(&moved, &fixture.repository).unwrap();
    git(&fixture.repository, &["worktree", "prune"]);
    let pruned = listed(&fixture.sessions, &name).await.deletion;

    let unreadable = |deletion: &WorktreeDeletion| {
        matches!(
            deletion,
            WorktreeDeletion::Refused {
                why: WorktreeRefusal::Unreadable { .. }
            }
        )
    };
    assert_eq!(
        [&kept, &unknown, &pruned].map(unreadable),
        [true, true, false],
        "{kept:?} {unknown:?} {pruned:?}"
    );
}

// Covers: a folder git no longer knows is listed as left over with its files
// counted, is refused once a file in it changed, and then goes; when it was
// a session's, the session gets a worktree on its branch back.
// Owner: deleting a worktree (leftovers).
#[tokio::test]
async fn a_leftover_folder_goes_once_seen_as_it_is() {
    let fixture = Fixture::new();
    let (name, path) = fixture.worktree().await;
    let unowned = fixture.leftover("unowned").await;
    let head = commit(&path, "committed.txt");
    // As when the repository's worktrees were pruned while this was moved.
    let admin = git(&path, &["rev-parse", "--absolute-git-dir"]);
    std::fs::remove_dir_all(admin).unwrap();
    let count = files(&path).len() as u64;
    // As when its repository is away: rho can't tell what git keeps then.
    let pointer = std::fs::read(path.join(".git")).unwrap();
    std::fs::remove_file(path.join(".git")).unwrap();
    let repository = fixture.repository.join(".git");
    let away = fixture.repository.join("away");
    std::fs::rename(&repository, &away).unwrap();
    let untold = listed(&fixture.sessions, &name).await.deletion;
    assert!(
        matches!(untold, WorktreeDeletion::Refused { .. }),
        "{untold:?}"
    );
    std::fs::rename(&away, &repository).unwrap();
    std::fs::write(path.join(".git"), pointer).unwrap();

    let folder = listed(&fixture.sessions, &name).await;
    let (loses, seen) = allowed(&fixture.sessions, &name).await;
    let (unowned_loses, unowned_seen) = allowed(&fixture.sessions, "unowned").await;
    std::fs::write(unowned.join("notes.txt"), "more notes").unwrap();
    let changed = fixture.delete("unowned", &unowned_seen).await;
    let (_, unowned_seen) = allowed(&fixture.sessions, "unowned").await;

    assert_eq!(
        (folder.contents, loses, unowned_loses),
        (
            WorktreeContents::Leftover,
            WorktreeLoss::Leftover { files: count },
            WorktreeLoss::Leftover { files: 1 },
        )
    );
    assert!(
        matches!(changed, WorktreeDeleteOutcome::Changed { .. }),
        "{changed:?}"
    );
    assert_eq!(
        (
            fixture.delete("unowned", &unowned_seen).await,
            fixture.delete(&name, &seen).await,
            unowned.exists(),
            path.exists(),
        ),
        (
            WorktreeDeleteOutcome::Deleted,
            WorktreeDeleteOutcome::Deleted,
            false,
            false
        )
    );
    let mut job = fixture.sessions.job_of(&path).unwrap();
    let restored = fixture
        .sessions
        .restore_worktree(&mut job, Restore::Turns, ProjectTrust::Untrusted)
        .await
        .unwrap();
    assert_eq!(
        (restored, git(&path, &["rev-parse", "HEAD"])),
        (Restored::OnBranch, head)
    );
}

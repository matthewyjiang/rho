use std::path::Path;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{
    add, merge_of, restore, Added, Allowed, Checkout, Merge, Start, Started, WorktreeError,
};
use crate::git::test_git::git;

// Covers: a worktree that gets more than the folder a person was asked about:
// all of the repository around it, or another one a `.git` there leads to.
// Owner: session worktrees.
#[tokio::test]
async fn only_a_checkout_that_needs_nothing_outside_is_a_whole_project() {
    let home = TempDir::new().unwrap();
    let home = rho_other_agents::paths::canonicalize(home.path()).unwrap();
    let top = home.join("top");
    for folder in ["top/docs/.git", "top/notes", "top/file", "real"] {
        std::fs::create_dir_all(home.join(folder)).unwrap();
    }
    for repository in [&top, &home.join("real")] {
        git(repository, &["init", "--quiet"]);
        let base = ["commit", "--quiet", "--allow-empty", "-m", "base"];
        git(repository, &base);
    }
    git(&top, &["worktree", "add", "--quiet", "../linked"]);
    let elsewhere = format!("gitdir: {}", home.join("real/.git").display());
    std::fs::write(top.join("file/.git"), elsewhere).unwrap();

    let mut whole = Vec::new();
    for folder in ["top", "real", "top/docs", "top/notes", "top/file", "linked"] {
        if rho_git::checkout::is_whole_project(
            &home.join(folder),
            rho_other_agents::paths::canonicalize,
        )
        .await
        {
            whole.push(folder);
        }
    }
    assert_eq!(whole, ["top", "real"]);
}

// Covers: a session asked to work in a repository's subdirectory gets a
// worktree under the root, on a new branch from HEAD that the worktree has
// checked out, and works at the same subdirectory in it; the repository's
// own checkout keeps its branch and stays clean.
// Owner: session worktrees.
#[tokio::test]
async fn a_worktree_branches_from_head_and_keeps_the_workspace_place() {
    let home = TempDir::new().unwrap();
    let repository = home.path().join("my repo");
    std::fs::create_dir_all(repository.join("src")).unwrap();
    git(&repository, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repository.join("src/lib.txt"), "base").unwrap();
    git(&repository, &["add", "."]);
    git(&repository, &["commit", "--quiet", "-m", "base"]);
    let workspace = rho_other_agents::paths::canonicalize(&repository.join("src")).unwrap();
    let root = home.path().join("rho-home/worktrees");

    let added = add(&root, &workspace, Start::Head, Allowed::Nothing)
        .await
        .unwrap();

    let path = &added.worktree.path;
    assert_eq!(
        (
            added.worktree.branch.starts_with("rho/my-repo-"),
            path.parent()
                == Some(
                    rho_other_agents::paths::canonicalize(&root)
                        .unwrap()
                        .as_path()
                ),
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            added.cwd.clone(),
            added.worktree.origin.clone(),
            git(path, &["branch", "--show-current"]),
            std::fs::read_to_string(added.cwd.join("lib.txt")).unwrap(),
            git(&repository, &["branch", "--show-current"]),
            git(&repository, &["status", "--porcelain"]),
        ),
        (
            true,
            true,
            added
                .worktree
                .branch
                .strip_prefix("rho/")
                .map(str::to_owned),
            path.join("src"),
            workspace,
            added.worktree.branch.clone(),
            "base".to_owned(),
            "main".to_owned(),
            String::new(),
        )
    );
}

// Covers: a workspace in no git repository gets no worktree, and the error
// says why.
// Owner: session worktrees.
#[tokio::test]
async fn a_workspace_outside_git_is_refused() {
    let home = TempDir::new().unwrap();
    let workspace = rho_other_agents::paths::canonicalize(home.path()).unwrap();

    let refused = add(
        &home.path().join("worktrees"),
        &workspace,
        Start::Head,
        Allowed::Nothing,
    )
    .await;

    assert!(
        matches!(&refused, Err(WorktreeError::NotARepository(path)) if path == &workspace),
        "{refused:?}"
    );
}

// Covers: a worktree whose `post-checkout` hook fails, which git leaves, is
// gone again with its branch once adding it failed. Otherwise each try leaves
// a checkout that nothing names.
// Owner: session worktrees.
#[cfg(unix)]
#[tokio::test]
async fn a_worktree_that_could_not_be_added_is_not_left() {
    let home = TempDir::new().unwrap();
    let origin = rho_other_agents::paths::canonicalize(&repository(home.path())).unwrap();
    let root = home.path().join("worktrees");
    let hook = origin.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    rho_tui_pty::write_program(&hook, "#!/bin/sh\nexit 1\n");

    let refused = add(&root, &origin, Start::Head, Allowed::All).await;

    assert!(matches!(refused, Err(WorktreeError::Git { .. })));
    assert_eq!(
        (
            std::fs::read_dir(&root).unwrap().count(),
            git(&origin, &["branch", "--format=%(refname:short)"]),
        ),
        (0, "main".to_owned())
    );
}

/// Removes `worktree`, and keeps its branch.
fn remove(worktree: &rho_protocol::SessionWorktree) {
    let path = worktree.path.to_str().unwrap();
    git(&worktree.origin, &["worktree", "remove", path]);
}

/// A repository in `home` whose one commit on `main` has `shared.txt`.
fn repository(home: &Path) -> std::path::PathBuf {
    let repository = home.join("repo");
    std::fs::create_dir_all(&repository).unwrap();
    git(&repository, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repository.join("shared.txt"), "base").unwrap();
    git(&repository, &["add", "."]);
    git(&repository, &["commit", "--quiet", "-m", "base"]);
    rho_other_agents::paths::canonicalize(&repository).unwrap()
}

/// Whether what `added` has checked out is merged.
async fn merge(added: &Added) -> Merge {
    let head = git(&added.worktree.path, &["rev-parse", "HEAD"]);
    merge_of(&added.worktree.origin, &head).await.unwrap()
}

fn merged(base: &str) -> Merge {
    Merge::Merged {
        base: base.to_owned(),
    }
}

fn unmerged(base: &str) -> Merge {
    Merge::Unmerged {
        base: base.to_owned(),
    }
}

// Covers: cleanup reads a worktree whose commit its origin's HEAD lacks as
// unmerged, and one with nothing new, or whose commit was undone or merged,
// as merged, naming the origin's branch, or the origin's commit when
// detached.
// Owner: session worktrees (git plumbing under the daemon's cleanup).
#[tokio::test]
async fn a_worktree_is_merged_once_its_origin_has_its_changes() {
    let home = TempDir::new().unwrap();
    let origin = repository(home.path());
    let root = home.path().join("worktrees");
    let commit = |path: &Path| {
        std::fs::write(path.join("new.txt"), "work").unwrap();
        git(path, &["add", "."]);
        git(path, &["commit", "--quiet", "-m", "work"]);
    };
    let mut found = Vec::new();
    let mut expected = Vec::new();
    // What a case does in its new worktree before the check.
    type Arrange<'a> = &'a dyn Fn(&Path);
    let cases: [(&str, Arrange, Merge); 4] = [
        ("nothing new", &|_| {}, merged("main")),
        ("unmerged commit", &commit, unmerged("main")),
        // The origin has no commit the worktree lacks, but every change.
        (
            "undone commit",
            &|path| {
                commit(path);
                git(path, &["revert", "--no-edit", "HEAD"]);
            },
            merged("main"),
        ),
        (
            "merged commit",
            &|path| {
                commit(path);
                let branch = git(path, &["branch", "--show-current"]);
                git(&origin, &["merge", "--quiet", "--ff-only", branch.as_str()]);
            },
            merged("main"),
        ),
    ];
    for (case, arrange, reads) in cases {
        let added = add(&root, &origin, Start::Head, Allowed::Nothing)
            .await
            .unwrap();
        arrange(&added.worktree.path);
        found.push((case, merge(&added).await));
        expected.push((case, reads));
    }
    git(&origin, &["checkout", "--quiet", "--detach"]);
    let detached = add(&root, &origin, Start::Head, Allowed::Nothing)
        .await
        .unwrap();
    found.push(("detached origin", merge(&detached).await));
    let short = git(&origin, &["rev-parse", "--short", "HEAD"]);
    expected.push(("detached origin", merged(&short)));

    assert_eq!(found, expected);
}

// Covers: cleanup reads a branch whose changes the origin's HEAD has as
// merged however they got there: a merge commit, a squash merge, or a
// rebase merge (cherry-picks), each after HEAD changed a line next to the
// branch's, as a base moving on under a branch does, and a rebase or
// squash merge whose lines HEAD edited again since, the squash made after
// HEAD changed a line next to them; it reads one HEAD has
// only some of, none of, or conflicting changes for, as unmerged, also
// when HEAD squashed only part of it, and one whose merge commit adds
// changes of its own, though HEAD has each of its other commits' patches.
// Owner: session worktrees (git plumbing under the daemon's cleanup).
#[tokio::test]
async fn squash_and_rebase_merges_read_as_merged() {
    // The branch edits lines 10 and 12. Line 8 is in the context of its
    // diff, so the origin editing it first gives a merge different patches;
    // line 3 is not.
    const NEXT_TO: usize = 8;
    // What a case does once the branch is ahead and the origin edited a
    // line; given the origin, the worktree, and the branch's two commits,
    // oldest first.
    type Merge = fn(&Path, &Path, &[String; 2]);
    let cases: [(&str, usize, Merge, bool); 10] = [
        (
            "merge commit",
            NEXT_TO,
            |origin, _, [_, last]| {
                git(
                    origin,
                    &["merge", "--quiet", "--no-ff", "--no-edit", last.as_str()],
                );
            },
            true,
        ),
        (
            "squash merge",
            NEXT_TO,
            |origin, _, [_, last]| {
                git(origin, &["merge", "--quiet", "--squash", last.as_str()]);
                git(origin, &["commit", "--quiet", "-m", "squash"]);
            },
            true,
        ),
        (
            "rebase merge",
            NEXT_TO,
            |origin, _, [first, last]| {
                git(origin, &["cherry-pick", first.as_str(), last.as_str()]);
            },
            true,
        ),
        (
            "rebase merge, its lines edited since",
            3,
            |origin, _, [first, last]| {
                git(origin, &["cherry-pick", first.as_str(), last.as_str()]);
                edit_line(origin, 10, "ten, edited again");
            },
            true,
        ),
        (
            "squash merge after an edit next to it, its lines edited since",
            NEXT_TO,
            |origin, _, [_, last]| {
                git(origin, &["merge", "--quiet", "--squash", last.as_str()]);
                git(origin, &["commit", "--quiet", "-m", "squash"]);
                edit_line(origin, 10, "ten, edited again");
            },
            true,
        ),
        (
            "half squashed, its lines edited since",
            3,
            |origin, _, [first, _]| {
                git(origin, &["merge", "--quiet", "--squash", first.as_str()]);
                git(origin, &["commit", "--quiet", "-m", "squash"]);
                edit_line(origin, 10, "ten, edited again");
            },
            false,
        ),
        (
            "conflicts with HEAD",
            NEXT_TO,
            |origin, _, _| edit_line(origin, 10, "ten, another way"),
            false,
        ),
        (
            "half rebased",
            NEXT_TO,
            |origin, _, [first, _]| {
                git(origin, &["cherry-pick", first.as_str()]);
            },
            false,
        ),
        (
            "a merge commit adding changes, then rebased",
            3,
            |origin, worktree, [first, last]| {
                git(worktree, &["merge", "--quiet", "--no-commit", "main"]);
                std::fs::write(worktree.join("resolved.txt"), "new").unwrap();
                git(worktree, &["add", "resolved.txt"]);
                git(worktree, &["commit", "--quiet", "--no-edit"]);
                git(origin, &["cherry-pick", first.as_str(), last.as_str()]);
            },
            false,
        ),
        ("not merged", NEXT_TO, |_, _, _| {}, false),
    ];
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for (case, origin_edits, land, lands) in cases {
        let home = TempDir::new().unwrap();
        let origin = repository(home.path());
        edit_line(&origin, 1, "1");
        let added = add(
            &home.path().join("worktrees"),
            &origin,
            Start::Head,
            Allowed::Nothing,
        )
        .await
        .unwrap();
        let path = &added.worktree.path;
        let commits = [(10, "ten"), (12, "twelve")].map(|(line, text)| {
            edit_line(path, line, text);
            git(path, &["rev-parse", "HEAD"])
        });
        edit_line(&origin, origin_edits, "moved on");
        land(&origin, path, &commits);

        found.push((case, merge(&added).await));
        expected.push((
            case,
            match lands {
                true => merged("main"),
                false => unmerged("main"),
            },
        ));
    }

    assert_eq!(found, expected);
}

// Covers: a squash merge the base edited again since still reads as merged
// when the branch's files have names git quotes or trims, as one with a tab
// or a leading space: the squash check limits its search to those files by
// their exact names.
// Owner: session worktrees (git plumbing under the daemon's cleanup).
#[cfg(unix)]
#[tokio::test]
async fn a_squash_of_oddly_named_files_reads_as_merged() {
    let home = TempDir::new().unwrap();
    let origin = repository(home.path());
    let added = add(
        &home.path().join("worktrees"),
        &origin,
        Start::Head,
        Allowed::Nothing,
    )
    .await
    .unwrap();
    let path = &added.worktree.path;
    for (name, text) in [(" leading.txt", "one"), ("a\tb.txt", "two")] {
        std::fs::write(path.join(name), text).unwrap();
        git(path, &["add", "--", name]);
        git(path, &["commit", "--quiet", "-m", name]);
    }
    let branch = git(path, &["branch", "--show-current"]);
    git(&origin, &["merge", "--quiet", "--squash", branch.as_str()]);
    git(&origin, &["commit", "--quiet", "-m", "squash"]);
    std::fs::write(origin.join("a\tb.txt"), "edited since").unwrap();
    git(&origin, &["commit", "--quiet", "-am", "edit"]);

    assert_eq!(merge(&added).await, merged("main"));
}

// Covers: a squash merge that left out a submodule's new commit, its lines
// edited since, reads as unmerged also where the config shows submodules as
// a log, which no patch ID covers, or leaves them out: otherwise cleanup
// removes a worktree whose work never landed.
// Owner: session worktrees (git plumbing under the daemon's cleanup).
#[tokio::test]
async fn a_squash_without_the_branchs_submodule_commit_is_no_merge() {
    let home = TempDir::new().unwrap();
    let origin = repository(home.path());
    edit_line(&origin, 1, "1");
    let link = |dir: &Path, commit: &str| {
        let entry = format!("160000,{commit},sub");
        git(dir, &["update-index", "--add", "--cacheinfo", &entry]);
        git(dir, &["commit", "--quiet", "-m", "link sub"]);
    };
    link(&origin, &"1".repeat(40));
    let added = add(
        &home.path().join("worktrees"),
        &origin,
        Start::Head,
        Allowed::Nothing,
    )
    .await
    .unwrap();
    let path = &added.worktree.path;
    edit_line(path, 10, "ten");
    let without = git(path, &["rev-parse", "HEAD"]);
    link(path, &"2".repeat(40));
    git(&origin, &["merge", "--quiet", "--squash", without.as_str()]);
    git(&origin, &["commit", "--quiet", "-m", "squash"]);
    edit_line(&origin, 10, "ten, edited again");

    for (key, value) in [("diff.submodule", "log"), ("diff.ignoreSubmodules", "all")] {
        git(&origin, &["config", key, value]);
        assert_eq!(merge(&added).await, unmerged("main"), "{key}");
        git(&origin, &["config", "--unset", key]);
    }
}

/// Commits, in the checkout at `dir`, `lines.txt` with line `number` of 20
/// set to `text`; the first commit writes the lines `1` to `20`.
fn edit_line(dir: &Path, number: usize, text: &str) {
    let file = dir.join("lines.txt");
    let mut lines: Vec<String> = match std::fs::read_to_string(&file) {
        Ok(content) => content.lines().map(str::to_owned).collect(),
        Err(_) => (1..=20).map(|line| line.to_string()).collect(),
    };
    lines[number - 1] = text.to_owned();
    std::fs::write(&file, lines.join("\n") + "\n").unwrap();
    git(dir, &["add", "lines.txt"]);
    git(dir, &["commit", "--quiet", "-m", text]);
}

// Covers: removing a worktree keeps its branch, and restoring it at the
// commit it was removed at checks the branch out at the same path again,
// makes the branch again at that commit, not the origin's HEAD, when
// someone deleted it, and checks the commit out alone when asked to, as a
// read does when the branch is checked out elsewhere. The session's
// directory in it is made even when git tracks nothing there.
// Owner: session worktrees (git plumbing under the daemon's cleanup).
#[tokio::test]
async fn a_removed_worktree_comes_back_at_the_commit_it_was_removed_at() {
    let home = TempDir::new().unwrap();
    let origin = repository(home.path());
    let root = home.path().join("worktrees");
    let removed_at = git(&origin, &["rev-parse", "HEAD"]);
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for (case, delete_branch, checkout) in [
        ("branch kept", false, Checkout::Branch),
        ("branch deleted", true, Checkout::Branch),
        ("detached", false, Checkout::Detached),
    ] {
        let added = add(&root, &origin, Start::Head, Allowed::Nothing)
            .await
            .unwrap();
        let worktree = &added.worktree;
        remove(worktree);
        let branch_kept = !git(&origin, &["branch", "--list", worktree.branch.as_str()]).is_empty();
        if delete_branch {
            git(
                &origin,
                &["branch", "--quiet", "-D", worktree.branch.as_str()],
            );
        }
        // The origin moves on, so a branch made from its HEAD would differ.
        std::fs::write(origin.join(format!("{case}.txt")), case).unwrap();
        git(&origin, &["add", "."]);
        git(&origin, &["commit", "--quiet", "-m", case]);
        let cwd = worktree.path.join("untracked/dir");

        restore(worktree, &removed_at, &cwd, checkout, Allowed::Nothing)
            .await
            .unwrap();

        found.push((
            case,
            branch_kept,
            git(&worktree.path, &["branch", "--show-current"]),
            git(&worktree.path, &["rev-parse", "HEAD"]),
            cwd.is_dir(),
        ));
        let branch = match checkout {
            Checkout::Branch => worktree.branch.clone(),
            Checkout::Detached => String::new(),
        };
        expected.push((case, true, branch, removed_at.clone(), true));
    }

    assert_eq!(found, expected);
}

// Covers: a worktree removed once squash-merged comes back at the origin's
// HEAD, on its branch made again or detached, when someone deleted the
// branch and git collected the commit it was removed at, which nothing
// else held.
// Owner: session worktrees (git plumbing under the daemon's cleanup).
#[tokio::test]
async fn a_removed_worktree_whose_commit_git_collected_comes_back_at_head() {
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for checkout in [Checkout::Branch, Checkout::Detached] {
        let home = TempDir::new().unwrap();
        let origin = repository(home.path());
        let added = add(
            &home.path().join("worktrees"),
            &origin,
            Start::Head,
            Allowed::Nothing,
        )
        .await
        .unwrap();
        let worktree = &added.worktree;
        edit_line(&worktree.path, 10, "ten");
        let removed_at = git(&worktree.path, &["rev-parse", "HEAD"]);
        git(
            &origin,
            &["merge", "--quiet", "--squash", worktree.branch.as_str()],
        );
        git(&origin, &["commit", "--quiet", "-m", "squash"]);
        remove(worktree);
        git(
            &origin,
            &["branch", "--quiet", "-D", worktree.branch.as_str()],
        );
        git(&origin, &["reflog", "expire", "--expire=now", "--all"]);
        git(&origin, &["gc", "--quiet", "--prune=now"]);
        let objects = ["cat-file", "--batch-check", "--batch-all-objects"];
        let collected = !git(&origin, &objects).contains(removed_at.as_str());

        restore(
            worktree,
            &removed_at,
            &worktree.path,
            checkout,
            Allowed::Nothing,
        )
        .await
        .unwrap();

        found.push((
            checkout,
            collected,
            git(&worktree.path, &["branch", "--show-current"]),
            git(&worktree.path, &["rev-parse", "HEAD"]),
        ));
        let branch = match checkout {
            Checkout::Branch => worktree.branch.clone(),
            Checkout::Detached => String::new(),
        };
        expected.push((checkout, true, branch, git(&origin, &["rev-parse", "HEAD"])));
    }

    assert_eq!(found, expected);
}

/// A clone `repo` in `home` of a bare `remote.git` whose `main` then gained
/// a commit the clone has not fetched, and that commit.
fn behind_its_remote(home: &Path) -> (std::path::PathBuf, String) {
    let seed = repository(home);
    let remote = home.join("remote.git");
    git(
        home,
        &["clone", "--quiet", "--bare", path(&seed), path(&remote)],
    );
    let repo = home.join("clone");
    git(home, &["clone", "--quiet", path(&remote), path(&repo)]);
    std::fs::write(seed.join("shared.txt"), "newer").unwrap();
    git(&seed, &["commit", "--quiet", "-am", "newer"]);
    git(&seed, &["push", "--quiet", path(&remote), "main"]);
    let newer = git(&seed, &["rev-parse", "HEAD"]);
    (rho_other_agents::paths::canonicalize(&repo).unwrap(), newer)
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

// Covers: a worktree started from the remote starts at the branch the
// remote names its default now, fetched: whether the clone recorded it, a
// remote added by hand was never fetched, the recorded one is gone from the
// remote, the remote's default moved while the old one stays, or, as when
// several sessions start at once, another fetch holds the refs' locks or
// another worktree is half added; its branch tracks nothing, and the
// checkout's own branch does not move.
// Owner: session worktrees.
#[tokio::test]
async fn a_worktree_from_the_remote_starts_at_its_default_branch() {
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for case in [
        "recorded",
        "unrecorded",
        "unfetched",
        "gone",
        "moved",
        "locked",
        "half added",
    ] {
        let home = TempDir::new().unwrap();
        let (mut repo, newer) = behind_its_remote(home.path());
        let remote = home.path().join("remote.git");
        let (mut label, mut commit) = ("origin/main", newer);
        match case {
            "unrecorded" => {
                git(&repo, &["remote", "set-head", "origin", "--delete"]);
            }
            "unfetched" => {
                repo = home.path().join("by-hand");
                std::fs::create_dir_all(&repo).unwrap();
                git(&repo, &["init", "--quiet", "--initial-branch=main"]);
                git(&repo, &["commit", "--quiet", "--allow-empty", "-m", "own"]);
                git(&repo, &["remote", "add", "origin", path(&remote)]);
                repo = rho_other_agents::paths::canonicalize(&repo).unwrap();
            }
            "gone" => {
                let head = "refs/remotes/origin/HEAD";
                git(&repo, &["symbolic-ref", head, "refs/remotes/origin/master"]);
            }
            "moved" => {
                commit = git(&repo, &["rev-parse", "HEAD"]);
                git(&remote, &["branch", "trunk", commit.as_str()]);
                git(&remote, &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
                label = "origin/trunk";
            }
            "locked" => {
                for name in ["main.lock", "HEAD.lock"] {
                    std::fs::write(repo.join(".git/refs/remotes/origin").join(name), "").unwrap();
                }
            }
            "half added" => {
                let admin = repo.join(".git/worktrees/other");
                std::fs::create_dir_all(&admin).unwrap();
                let checkout = home.path().join("other/.git");
                for (name, text) in [
                    ("HEAD", "1".repeat(40)),
                    ("commondir", "../..".to_owned()),
                    ("gitdir", path(&checkout).to_owned()),
                    ("locked", "initializing".to_owned()),
                ] {
                    std::fs::write(admin.join(name), text + "\n").unwrap();
                }
            }
            _ => {}
        }
        let before = git(&repo, &["rev-parse", "HEAD"]);

        let added = add(
            &home.path().join("worktrees"),
            &repo,
            Start::Remote,
            Allowed::Nothing,
        )
        .await
        .unwrap();

        let tracking = format!("branch.{}.remote", added.worktree.branch);
        found.push((
            case,
            added.started,
            git(&added.worktree.path, &["rev-parse", "HEAD"]),
            git(
                &repo,
                &["config", "--default", "", "--get", tracking.as_str()],
            ),
            git(&repo, &["rev-parse", "HEAD"]),
        ));
        expected.push((
            case,
            Started::Remote(label.to_owned()),
            commit,
            String::new(),
            before,
        ));
    }

    assert_eq!(found, expected);
}

// Covers: a worktree asked to start from the remote starts from HEAD when
// the repository has no `origin`, and says it fell back when `origin`
// cannot be fetched, or names a commit it can't send
// whole, though the repository has a part of it.
// Owner: session worktrees.
#[tokio::test]
async fn a_worktree_from_the_remote_falls_back_to_head() {
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for case in ["no origin", "unreachable", "broken"] {
        let home = TempDir::new().unwrap();
        let repo = match case {
            "no origin" => repository(home.path()),
            "unreachable" => {
                let repo = repository(home.path());
                git(
                    &repo,
                    &["remote", "add", "origin", "/nonexistent/remote.git"],
                );
                repo
            }
            _ => {
                let (repo, newer) = behind_its_remote(home.path());
                let remote = home.path().join("remote.git");
                let tree = git(&remote, &["rev-parse", &format!("{newer}^{{tree}}")]);
                let object = |id: &str| Path::new("objects").join(&id[..2]).join(&id[2..]);
                // The commit alone, as a fetch cut off may leave it.
                let commit = repo.join(".git").join(object(&newer));
                std::fs::create_dir_all(commit.parent().unwrap()).unwrap();
                std::fs::copy(remote.join(object(&newer)), commit).unwrap();
                // Git's objects are read-only, which Windows may not delete.
                std::fs::rename(remote.join(object(&tree)), remote.join("gone")).unwrap();
                repo
            }
        };

        let added = add(
            &home.path().join("worktrees"),
            &repo,
            Start::Remote,
            Allowed::Nothing,
        )
        .await
        .unwrap();

        let fell_back = matches!(added.started, Started::FellBack(_));
        let at = git(&added.worktree.path, &["rev-parse", "HEAD"]);
        found.push((case, fell_back, at));
        let head = git(&repo, &["rev-parse", "HEAD"]);
        expected.push((case, case != "no origin", head));
    }

    assert_eq!(found, expected);
}

// Covers: cleanup reads a worktree started from the remote, with nothing
// new, as merged into the remote's default branch while the checkout's
// HEAD is still behind, so the daemon removes it rather than keeping it as
// unmerged forever; one with a commit neither has stays unmerged.
// Owner: session worktrees (git plumbing under the daemon's cleanup).
#[tokio::test]
async fn a_worktree_the_remote_has_reads_as_merged() {
    let home = TempDir::new().unwrap();
    let (repo, _) = behind_its_remote(home.path());
    let root = home.path().join("worktrees");
    let clean = add(&root, &repo, Start::Remote, Allowed::Nothing)
        .await
        .unwrap();
    let ahead = add(&root, &repo, Start::Remote, Allowed::Nothing)
        .await
        .unwrap();
    edit_line(&ahead.worktree.path, 3, "three");

    assert_eq!(
        (merge(&clean).await, merge(&ahead).await),
        (merged("origin/main"), unmerged("main"))
    );
}

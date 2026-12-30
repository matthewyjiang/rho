use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::git::test_git::{git, hide_edit_git_records_as_none};

/// A repository with `tracked.txt` and `other.txt` committed on `main`, and
/// the canonical path a worktree of it is added at.
fn repository_with_worktree(home: &TempDir) -> (PathBuf, PathBuf) {
    let home = rho_other_agents::paths::canonicalize(home.path()).unwrap();
    let repository = home.join("repo");
    std::fs::create_dir(&repository).unwrap();
    git(&repository, &["init", "--quiet", "--initial-branch=main"]);
    git(&repository, &["config", "core.autocrlf", "false"]);
    std::fs::write(repository.join("tracked.txt"), "tracked").unwrap();
    std::fs::write(repository.join("other.txt"), "other").unwrap();
    git(&repository, &["add", "."]);
    git(&repository, &["commit", "--quiet", "-m", "base"]);
    let worktree = home.join("worktree");
    let at = worktree.to_str().unwrap();
    git(
        &repository,
        &["worktree", "add", "--quiet", "-b", "work", at],
    );
    (repository, worktree)
}

/// What the folder at `dir` is and what deleting it loses.
async fn loss(dir: &Path) -> Result<WorktreeLoss, Unfit> {
    Ok(survey(dir, &mut identify(dir).await?).await?.loss)
}

// Covers: git removes a worktree only once no other of its repository is
// being removed, and doesn't wait for one of another repository.
// Owner: deleting a worktree (having git forget it).
#[tokio::test]
async fn worktrees_of_one_repository_are_removed_in_turn() {
    let (home, other_home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (_, worktree) = repository_with_worktree(&home);
    let (_, elsewhere) = repository_with_worktree(&other_home);
    let linked = async |path: &Path| match identify(path).await.unwrap() {
        Folder::Worktree(linked, _) => linked,
        folder => panic!("{folder:?} is no worktree"),
    };
    let (of_worktree, of_elsewhere) = (linked(&worktree).await, linked(&elsewhere).await);
    for path in [&worktree, &elsewhere] {
        std::fs::remove_dir_all(path).unwrap();
    }

    let another = REMOVING.lock(&of_worktree.common).await;
    of_elsewhere.forget(&elsewhere).await.unwrap();
    let mut removing = std::pin::pin!(of_worktree.forget(&worktree));
    let queued = async {
        while !REMOVING.is_waited_for(&of_worktree.common) {
            tokio::task::yield_now().await;
        }
    };
    tokio::select! {
        biased;
        _ = &mut removing => panic!("removed it while another was being removed"),
        () = queued => {}
    }
    let kept = || [&of_worktree, &of_elsewhere].map(|linked| linked.admin.exists());
    let meanwhile = kept();
    drop(another);
    removing.await.unwrap();

    assert_eq!((meanwhile, kept()), ([true, false], [false, false]));
}

// Covers: files a sparse checkout left out, which are marked as hidden
// edits are, are not counted as lost, and one put on disk anyway is.
// Owner: deleting a worktree (hidden edits).
#[tokio::test]
async fn a_sparse_checkout_loses_only_what_is_on_disk() {
    let home = TempDir::new().unwrap();
    let (_, worktree) = repository_with_worktree(&home);
    let patterns = ["sparse-checkout", "set", "--no-cone", "/tracked.txt"];
    git(&worktree, &patterns);
    let left_out = worktree.join("other.txt");
    let sparse = !left_out.exists();

    let without = loss(&worktree).await.unwrap();
    std::fs::write(&left_out, "written though left out").unwrap();
    let with = loss(&worktree).await.unwrap();

    let changed = |changed| WorktreeLoss::Worktree {
        changed,
        untracked: 0,
        commits: 0,
    };
    assert_eq!((sparse, without, with), (true, changed(0), changed(1)));
}

// Covers: an edit hidden either way, both, or in a sparse checkout, where git
// drops the mark of a file on disk by itself, is counted though the file's
// size and times are those the index records, as after an edit within the
// second git last read the file.
// Owner: deleting a worktree (hidden edits).
#[tokio::test]
async fn a_hidden_edit_the_index_has_no_sign_of_is_counted() {
    let mut counted = Vec::new();
    let mut hidden = Vec::new();
    for (marks, sparse) in [
        (&["--assume-unchanged"][..], "false"),
        (&["--skip-worktree"], "false"),
        (&["--assume-unchanged", "--skip-worktree"], "false"),
        (&["--skip-worktree"], "true"),
    ] {
        let home = TempDir::new().unwrap();
        let (_, worktree) = repository_with_worktree(&home);
        hide_edit_git_records_as_none(&worktree, "tracked.txt", marks[0]);
        for mark in &marks[1..] {
            git(&worktree, &["update-index", mark, "tracked.txt"]);
        }
        git(&worktree, &["config", "core.sparseCheckout", sparse]);
        // Without writing the index, which could drop the mark for good.
        let status = ["--no-optional-locks", "status", "--porcelain"];
        hidden.push(git(&worktree, &status));
        counted.push(loss(&worktree).await.unwrap());
    }

    let edited = WorktreeLoss::Worktree {
        changed: 1,
        untracked: 0,
        commits: 0,
    };
    assert_eq!(hidden, [""; 4]);
    assert_eq!(counted, [(); 4].map(|()| edited.clone()));
}

// Covers: files where git tracks a submodule that is not checked out, which
// `git status` never shows, are counted, and a change to one is seen.
// Owner: deleting a worktree (files git keeps out of sight).
#[tokio::test]
async fn files_in_a_submodules_empty_folder_are_counted() {
    let home = TempDir::new().unwrap();
    let (repository, worktree) = repository_with_worktree(&home);
    let head = git(&repository, &["rev-parse", "HEAD"]);
    let link = format!("160000,{head},vendor/lib");
    git(&worktree, &["update-index", "--add", "--cacheinfo", &link]);
    git(&worktree, &["commit", "--quiet", "-m", "link a submodule"]);
    let inside = worktree.join("vendor/lib/deeper");
    std::fs::create_dir_all(&inside).unwrap();
    let survey = async || {
        let mut folder = identify(&worktree).await.unwrap();
        survey(&worktree, &mut folder).await.unwrap()
    };

    let empty = survey().await;
    std::fs::write(inside.join("draft.txt"), "draft").unwrap();
    let drafted = survey().await;
    std::fs::write(inside.join("draft.txt"), "second draft").unwrap();
    let edited = survey().await;

    let untracked = |untracked| WorktreeLoss::Worktree {
        changed: 0,
        untracked,
        commits: 1,
    };
    assert_eq!(
        [&empty, &drafted, &edited].map(|survey| survey.loss.clone()),
        [untracked(0), untracked(1), untracked(1)]
    );
    assert_ne!(drafted.seen, edited.seen);
}

// Covers: only a folder without a `.git` file, or with one naming a place
// that is gone, is a leftover; a clone, a copied worktree, and a pointer
// rho can't read, whose files a count would misstate, are not deletable.
// Owner: deleting a worktree (what a folder is).
#[tokio::test]
async fn only_a_folder_git_lost_is_a_leftover() {
    let home = TempDir::new().unwrap();
    let (repository, worktree) = repository_with_worktree(&home);
    let root = worktree.parent().unwrap().to_owned();
    let folder = |name: &str, pointer: Option<&str>| {
        let dir = root.join(name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "notes").unwrap();
        if let Some(pointer) = pointer {
            std::fs::write(dir.join(".git"), pointer).unwrap();
        }
        dir
    };
    let gone = format!("gitdir: {}\n", root.join("gone").display());
    let copied = std::fs::read_to_string(worktree.join(".git")).unwrap();
    let bare = folder("bare", None);
    let dangling = folder("dangling", Some(&gone));
    let copy = folder("copy", Some(&copied));
    let garbled = folder("garbled", Some("not a pointer"));
    let clone = root.join("clone");
    let from = repository.to_str().unwrap();
    git(&root, &["clone", "--quiet", from, clone.to_str().unwrap()]);

    let mut read = Vec::new();
    for dir in [&bare, &dangling, &copy, &garbled, &clone] {
        read.push(match loss(dir).await {
            Ok(WorktreeLoss::Leftover { files }) => format!("leftover of {files}"),
            Ok(other) => format!("{other:?}"),
            Err(Unfit::HoldsRepository(path)) => format!("repository at {}", path.display()),
            Err(Unfit::Unreadable(_)) => "unreadable".to_owned(),
            Err(other) => format!("{other:?}"),
        });
    }

    assert_eq!(
        read,
        [
            "leftover of 1",
            // Its `.git` file too.
            "leftover of 2",
            "unreadable",
            "unreadable",
            "repository at .",
        ]
    );
}

// Covers: a rebase, bisect, cherry-pick or merge under way keeps a worktree,
// since it may hold stashed changes, or commits that are not the checked out
// commit's, and so in no count: those yet to be replayed or picked, or the
// one a bisect started from. Once it is over, the worktree is deletable again.
// Owner: deleting a worktree (work git keeps out of sight).
#[tokio::test]
async fn an_unfinished_operation_keeps_a_worktree() {
    let home = TempDir::new().unwrap();
    let (_, worktree) = repository_with_worktree(&home);
    let run = |args: &[&str]| git(&worktree, args);
    let base = run(&["rev-parse", "HEAD"]);
    run(&["checkout", "--quiet", "--detach"]);
    let commits = [1, 2, 3].map(|number| {
        let message = number.to_string();
        run(&["commit", "--quiet", "--allow-empty", "-m", &message]);
        run(&["rev-parse", "HEAD"])
    });
    let [first, second, last] = commits.each_ref().map(String::as_str);
    let todo = home.path().join("todo");
    let steps = format!("edit {first}\npick {second}\npick {last}\n");
    std::fs::write(&todo, steps).unwrap();
    // Git runs it with the file it is to edit after.
    let editor = format!("sequence.editor=cp '{}'", todo.display());
    let keeps = async || matches!(loss(&worktree).await, Err(Unfit::Unreadable(_)));

    let before = keeps().await;
    let config = ["-c", editor.as_str()];
    let rebase = ["rebase", "--quiet", "-i", "--keep-empty", &base];
    run(&[&config[..], &rebase[..]].concat());
    let rebasing = keeps().await;
    run(&["rebase", "--abort"]);
    // Only git's note of where it started names the last commit.
    run(&["bisect", "start", second, &base]);
    let bisecting = keeps().await;
    run(&["bisect", "reset"]);
    run(&["checkout", "--quiet", &base]);
    run(&["merge", "--quiet", "--no-ff", "--no-commit", last]);
    let merging = keeps().await;
    run(&["merge", "--abort"]);
    // As a cherry-pick stopped on a conflict leaves it.
    run(&["update-ref", "CHERRY_PICK_HEAD", last]);
    let picking = keeps().await;
    run(&["update-ref", "-d", "CHERRY_PICK_HEAD"]);
    // As `merge --squash --autostash` stopped on a conflict leaves it, with
    // no other sign of the merge.
    run(&["update-ref", "MERGE_AUTOSTASH", last]);
    let squashing = keeps().await;
    run(&["update-ref", "-d", "MERGE_AUTOSTASH"]);
    let after = keeps().await;

    assert_eq!(
        [before, rebasing, bisecting, merging, picking, squashing, after],
        [false, true, true, true, true, true, false]
    );
}

// Covers: refs only the worktree has, which its own git files hold, keep it,
// as no count shows them.
// Owner: deleting a worktree (work git keeps out of sight).
#[tokio::test]
async fn a_ref_only_the_worktree_has_keeps_it() {
    let home = TempDir::new().unwrap();
    let (_, worktree) = repository_with_worktree(&home);
    git(&worktree, &["update-ref", "refs/worktree/kept", "HEAD"]);

    let own_ref = loss(&worktree).await;

    assert!(matches!(own_ref, Err(Unfit::Unreadable(_))), "{own_ref:?}");
}

// Covers: a worktree's branch is read, so it can be deleted, in a repository
// that also has a branch and a tag called `HEAD`.
// Owner: deleting a worktree (what is checked out).
#[tokio::test]
async fn a_ref_called_head_hides_no_branch() {
    let home = TempDir::new().unwrap();
    let (repository, worktree) = repository_with_worktree(&home);
    for name in ["refs/heads/HEAD", "refs/tags/HEAD"] {
        git(&repository, &["update-ref", name, "main"]);
    }

    let folder = identify(&worktree).await.unwrap();

    let Folder::Worktree(_, head) = folder else {
        panic!("{folder:?}")
    };
    assert_eq!(head.branch(), Some("work"));
}

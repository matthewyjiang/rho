use pretty_assertions::assert_eq;
use rho_protocol::WorktreeVerdict;
use tempfile::TempDir;

use super::*;

fn worktree(head: WorktreeHead) -> WorktreeContents {
    WorktreeContents::Worktree {
        origin: "/repo".into(),
        head,
        verdict: WorktreeVerdict::Dirty,
        stale: false,
    }
}

// Covers: the person is told that commits on a branch stay and those on no
// branch are lost, though the daemon counts both the same way.
// Owner: `rho worktrees delete` (what it says a delete loses).
#[test]
fn commits_are_lost_only_from_a_detached_head() {
    let loss = |changed, untracked, commits| WorktreeLoss::Worktree {
        changed,
        untracked,
        commits,
    };
    let branch = worktree(WorktreeHead::Branch {
        name: "work".to_owned(),
    });
    let detached = worktree(WorktreeHead::Detached {
        commit: "abc".to_owned(),
    });
    let text = |loses: &str, keeps: Option<&str>| (loses.to_owned(), keeps.map(str::to_owned));

    assert_eq!(
        [
            effects(&branch, &loss(2, 1, 3)),
            effects(&detached, &loss(0, 0, 1)),
            effects(&detached, &loss(1, 0, 0)),
            effects(
                &WorktreeContents::Leftover,
                &WorktreeLoss::Leftover { files: 4 }
            ),
        ],
        [
            text(
                "loses 2 changed and 1 untracked file",
                Some("keeps branch work, with 3 commits found nowhere else")
            ),
            text("loses 1 commit that is on no branch", None),
            text("loses 1 changed file", None),
            text("loses 4 files; it is no longer a git worktree", None),
        ]
    );
}

// Covers: a loss only a newer daemon knows keeps the folder, also with
// `--yes`, since the person can't be told what goes.
// Owner: `rho worktrees delete` (what it may delete).
#[test]
fn a_loss_this_rho_does_not_know_keeps_the_folder() {
    let kept = |loss| {
        let seen = "seen".to_owned();
        kept_by(&WorktreeDeletion::Allowed { loss, seen }).is_some()
    };

    assert_eq!(
        [
            kept(WorktreeLoss::Leftover { files: 1 }),
            kept(WorktreeLoss::Unknown)
        ],
        [false, true]
    );
}

// Covers: a worktree is found by name, by absolute path, and by a path from
// the current directory, and nothing inside or outside the listed folders,
// nor a symlink to one, stands for it.
// Owner: `rho worktrees delete` (which folder an argument names).
#[test]
fn an_argument_names_only_a_folder_itself() {
    let home = TempDir::new().unwrap();
    let root = crate::paths::canonicalize(home.path()).unwrap();
    let path = root.join("kept");
    std::fs::create_dir(&path).unwrap();
    let folders = [WorktreeFolder::new(
        "kept".to_owned(),
        path.clone(),
        WorktreeContents::Leftover,
        WorktreeDeletion::Refused {
            why: WorktreeRefusal::InUse,
        },
    )];
    let elsewhere = TempDir::new().unwrap();
    let named = |asked: &str, cwd: &Path| find(asked, Some(cwd), &folders).is_some();
    let inside = path.join("src");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&path, elsewhere.path().join("link")).unwrap();

    assert_eq!(
        [
            named("kept", elsewhere.path()),
            named(path.to_str().unwrap(), elsewhere.path()),
            named("./kept", &root),
            named("./kept", elsewhere.path()),
            named("./link", elsewhere.path()),
            named(inside.to_str().unwrap(), &root),
            named(root.to_str().unwrap(), &root),
            named("..", &root),
        ],
        [true, true, true, false, false, false, false, false]
    );
}

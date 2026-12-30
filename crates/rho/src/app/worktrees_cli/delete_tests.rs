use pretty_assertions::assert_eq;
use rho_protocol::{WorktreeInFolder, WorktreeInFolderLoss, WorktreeLossInFolder, WorktreeVerdict};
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
// branch are lost, though the daemon counts both the same way, also by each
// worktree of a folder that holds several, with the files beside them.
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
    let within = |path: &str, name: &str| {
        let head = WorktreeHead::Branch {
            name: name.to_owned(),
        };
        WorktreeInFolder::new(path.into(), "/repo".into(), head, None)
    };
    let mut detached_within = within("web", "");
    detached_within.head = WorktreeHead::Detached {
        commit: "abc".to_owned(),
    };
    let several = WorktreeContents::Worktrees {
        worktrees: vec![within("api", "work"), detached_within],
        verdict: WorktreeVerdict::Dirty,
        stale: false,
    };
    let within_loss = |changed, untracked, commits| WorktreeInFolderLoss::Worktree {
        changed,
        untracked,
        commits,
    };
    let lost = |path: &str, loss| WorktreeLossInFolder::new(path.into(), loss);

    assert_eq!(
        [
            effects(&branch, &loss(2, 1, 3)),
            effects(&detached, &loss(0, 0, 1)),
            effects(&detached, &loss(1, 0, 0)),
            effects(
                &WorktreeContents::Leftover,
                &WorktreeLoss::Leftover { files: 4 }
            ),
            effects(
                &several,
                &WorktreeLoss::Worktrees {
                    worktrees: vec![
                        lost("api", within_loss(1, 0, 2)),
                        lost("web", within_loss(0, 0, 1)),
                        lost("away", WorktreeInFolderLoss::Leftover { files: 2 }),
                    ],
                    loose_files: 3,
                }
            ),
        ],
        [
            vec![
                "loses 2 changed and 1 untracked file",
                "keeps branch work, with 3 commits found nowhere else",
            ],
            vec!["loses 1 commit that is on no branch"],
            vec!["loses 1 changed file"],
            vec!["loses 4 files; it is no longer a git worktree"],
            vec![
                "api: loses 1 changed file; keeps branch work, with 2 commits found nowhere else",
                "web: loses 1 commit that is on no branch",
                "away: loses 2 files; its repository is gone or away, so it can't be brought back",
                "loses 3 files outside its worktrees",
            ],
        ]
        .map(|lines| lines.into_iter().map(str::to_owned).collect::<Vec<_>>())
    );
}

// Covers: a loss only a newer daemon knows, of the folder or of a worktree
// in it, keeps the folder, also with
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
            kept(WorktreeLoss::Unknown),
            kept(WorktreeLoss::Worktrees {
                worktrees: vec![WorktreeLossInFolder::new(
                    "api".into(),
                    WorktreeInFolderLoss::Unknown
                )],
                loose_files: 0,
            }),
        ],
        [false, true, true]
    );
}

// Covers: a worktree is found by name, by absolute path, and by a path from
// the current directory, and nothing inside or outside the listed folders,
// nor a symlink to one, stands for it. Another folder listed first, as an
// older daemon lists all, is never taken for it.
// Owner: `rho worktrees delete` (which folder an argument names).
#[test]
fn an_argument_names_only_a_folder_itself() {
    let home = TempDir::new().unwrap();
    let root = rho_other_agents::paths::canonicalize(home.path()).unwrap();
    let path = root.join("kept");
    std::fs::create_dir(&path).unwrap();
    let folders = ["another", "kept"].map(|name| {
        WorktreeFolder::new(
            name.to_owned(),
            root.join(name),
            WorktreeContents::Leftover,
            WorktreeDeletion::Refused {
                why: WorktreeRefusal::InUse,
            },
        )
    });
    let elsewhere = TempDir::new().unwrap();
    let named = |asked: &str, cwd: &Path| {
        find(asked, Some(cwd), &folders).is_some_and(|folder| folder.name == "kept")
    };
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

use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::{
    git::test_git::git,
    worktree::{
        add_until,
        test_held::{
            assert_nothing_left, fifo, folder_of_repositories, locks, post_checkout, Held,
            HOOK_COMMITS, TRIPWIRE,
        },
        Allowed, Start,
    },
};

/// A repository in `home` whose files a [`Held::at_files`] holds.
fn repository(home: &Path) -> PathBuf {
    let repository = folder_of_repositories(home, &["repo"], &[]).join("repo");
    std::fs::write(repository.join(".gitattributes"), "*.txt filter=held\n").unwrap();
    git(&repository, &["add", "."]);
    git(&repository, &["commit", "--quiet", "-m", "filter"]);
    repository
}

// Covers: a stop ends git wherever it is as it adds a new session's worktree,
// though it would never go on: asking the remote, writing a ref, checking
// files out, or in the repository's hook. Nothing of the worktree stays, and
// no lock of git's, which would fail the person's next git command.
// Owner: session worktrees (what a stop cuts short).
#[tokio::test]
async fn a_stop_ends_a_new_worktree_and_leaves_no_lock() {
    type Hold = fn(&Held, &Path, &Path);
    // Where git is held, where the worktree starts, and which locks git has
    // there.
    let cases: [(&str, Hold, Start, &[&str]); 5] = [
        (
            "asking the remote",
            |held, home, repo| held.origin(repo, home),
            Start::Remote,
            &[],
        ),
        (
            "writing the fetched ref",
            |held, home, repo| {
                let origin = folder_of_repositories(&home.join("remotes"), &["origin"], &[]);
                let origin = origin.join("origin");
                git(repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
                held.at_ref(repo, "refs/remotes/origin/main");
            },
            Start::Remote,
            &["main.lock"],
        ),
        (
            "making the branch",
            |held, _, repo| held.at_ref(repo, "refs/heads/rho/"),
            Start::Head,
            &["branch"],
        ),
        (
            "checking files out",
            |held, _, repo| held.at_files(repo),
            Start::Head,
            &["index.lock"],
        ),
        (
            "in the hook",
            |held, _, repo| {
                post_checkout(repo, &format!("echo x > left; {}", held.script()));
            },
            Start::Head,
            &[],
        ),
    ];

    for (case, hold, start, expected) in cases {
        let home = TempDir::new().unwrap();
        let repository = repository(home.path());
        let mut held = Held::new(home.path());
        hold(&held, home.path(), &repository);
        let root = home.path().join("worktrees");
        let stopping = CancellationToken::new();

        let (ended, locked) = tokio::join!(
            tokio::time::timeout(
                TRIPWIRE,
                add_until(&root, &repository, start, Allowed::All, &stopping)
            ),
            async {
                held.arrived(1).await;
                let locked = locks(&repository);
                stopping.cancel();
                locked
            }
        );

        let ended = ended.expect("it waited for git");
        assert!(
            matches!(ended, Err(WorktreeError::Stopping)),
            "{case}: {ended:?}"
        );
        // The new branch's lock has its random name.
        let locked: Vec<_> = locked
            .iter()
            .map(|name| match name.starts_with("repo-") {
                true => "branch",
                false => name,
            })
            .collect();
        assert_eq!(locked, expected, "{case}");
        assert_nothing_left(&root, &repository, case);
    }
}

// Covers: the same where rho adds a worktree twice, first without files, since
// nobody allowed the repository's programs: a stop amid the files, which git's
// attributes hold here, leaves neither the worktree nor its branch.
// Owner: session worktrees (what a stop cuts short).
#[tokio::test]
async fn a_stop_ends_a_new_worktree_whose_programs_are_not_allowed() {
    let home = TempDir::new().unwrap();
    let repository = folder_of_repositories(home.path(), &["repo"], &[]).join("repo");
    let attributes = repository.join(".git/info/attributes");
    std::fs::create_dir_all(attributes.parent().unwrap()).unwrap();
    fifo(&attributes);
    let root = home.path().join("worktrees");
    let stopping = CancellationToken::new();
    let adding = add_until(&root, &repository, Start::Head, Allowed::Nothing, &stopping);

    let (ended, _held) = tokio::join!(tokio::time::timeout(TRIPWIRE, adding), async {
        // Opens once git reads there, which goes on while this stays open.
        let held = tokio::task::spawn_blocking({
            let attributes = attributes.clone();
            move || std::fs::OpenOptions::new().write(true).open(attributes)
        });
        let held = held.await.unwrap().unwrap();
        stopping.cancel();
        held
    });

    let ended = ended.expect("it waited for git");
    assert!(matches!(ended, Err(WorktreeError::Stopping)), "{ended:?}");
    assert_nothing_left(&root, &repository, "not allowed");
}

// Covers: a branch a hook committed to before the stop stays, and the error
// names it, while the worktree goes.
// Owner: session worktrees (what a stop cuts short).
#[tokio::test]
async fn a_stop_keeps_the_commits_a_hook_made() {
    let home = TempDir::new().unwrap();
    let repository = repository(home.path());
    let mut held = Held::new(home.path());
    post_checkout(&repository, &format!("{HOOK_COMMITS}; {}", held.script()));
    let root = home.path().join("worktrees");
    let stopping = CancellationToken::new();

    let (ended, ()) = tokio::join!(
        add_until(&root, &repository, Start::Head, Allowed::All, &stopping),
        async {
            held.arrived(1).await;
            stopping.cancel();
        }
    );

    let error = ended.unwrap_err();
    let branch = git(
        &repository,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads/rho",
        ],
    );
    assert!(error.is_stop(), "{error}");
    assert!(
        !branch.is_empty() && error.to_string().contains(&branch),
        "{error}"
    );
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
}

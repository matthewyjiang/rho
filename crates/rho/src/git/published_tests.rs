use std::path::Path;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{read, repository, Checkout, Published, Unpublished};
use crate::git::test_git::git;

// Covers: a checkout reads as published only while its tree is clean and
// its commit is on a remote branch another machine can fetch: its own
// upstream or, for a branch just made from one, any. Untracked files, a
// commit not pushed (and a branch that also lacks its upstream's), a
// branch with no upstream, one that tracks a local branch (even ahead of
// it), and a detached HEAD each say why not, and a folder no repository
// holds says so rather than fail.
// Owner: git published reads.
#[tokio::test]
async fn a_checkout_is_published_only_when_clean_and_pushed() {
    let home = TempDir::new().unwrap();
    let work = home.path().join("work");
    let elsewhere = home.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    git(
        home.path(),
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            "remote.git",
        ],
    );
    git(home.path(), &["clone", "--quiet", "remote.git", "work"]);
    // Fetched from a forge, pushed to the bare repository beside it.
    let pushed_to = home.path().join("remote.git");
    let origin = "https://user:token@Example.com/owner/name.git";
    git(&work, &["remote", "set-url", "origin", origin]);
    git(
        &work,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            &pushed_to.display().to_string(),
        ],
    );
    std::fs::write(work.join("a.txt"), "a").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "--quiet", "-m", "a"]);
    git(&work, &["push", "--quiet", "-u", "origin", "main"]);
    let environment: rho_protocol::ClientEnvironment =
        rho_protocol::ClientEnvironment::of_this_process()
            .into_iter()
            .chain([
                ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
                ("GIT_CONFIG_SYSTEM".to_owned(), "/dev/null".to_owned()),
            ])
            .collect();
    let read = |dir: &Path| {
        let dir = dir.to_path_buf();
        let environment = environment.clone();
        async move { read(&dir, &environment).await.unwrap() }
    };
    let ahead = |behind| {
        Checkout::Unpublished(Unpublished::Ahead {
            branch: "main".into(),
            upstream: "origin/main".into(),
            commits: 1,
            behind,
        })
    };

    let mut seen = vec![read(&elsewhere).await, read(&work).await];
    let pushed = git(&work, &["rev-parse", "HEAD"]);
    let published = |branch: &str| {
        Checkout::Published(Published {
            branch: branch.into(),
            remote_branch: "origin/main".into(),
            commit: pushed.clone(),
            repository: "example.com/owner/name".into(),
        })
    };
    // A branch just made from a pushed commit, as a session's worktree is.
    git(&work, &["switch", "--quiet", "-c", "fresh"]);
    seen.push(read(&work).await);
    git(&work, &["switch", "--quiet", "main"]);
    std::fs::write(work.join("new.txt"), "new").unwrap();
    seen.push(read(&work).await);
    std::fs::remove_file(work.join("new.txt")).unwrap();
    std::fs::write(work.join("a.txt"), "b").unwrap();
    git(&work, &["commit", "--quiet", "-am", "b"]);
    seen.push(read(&work).await);
    // The upstream moves on with a commit of its own.
    let theirs = git(
        &work,
        &["commit-tree", "HEAD~1^{tree}", "-p", "HEAD~1", "-m", "c"],
    );
    git(&work, &["update-ref", "refs/remotes/origin/main", &theirs]);
    seen.push(read(&work).await);
    git(&work, &["switch", "--quiet", "-c", "topic"]);
    seen.push(read(&work).await);
    git(
        &work,
        &["switch", "--quiet", "--track", "-c", "feature", "main"],
    );
    // Ahead of the local branch it tracks, which pushing would not help.
    git(&work, &["commit", "--quiet", "--allow-empty", "-m", "d"]);
    seen.push(read(&work).await);
    git(&work, &["switch", "--quiet", "--detach"]);
    seen.push(read(&work).await);

    assert_eq!(
        seen,
        vec![
            Checkout::NotARepository,
            published("main"),
            published("fresh"),
            Checkout::Unpublished(Unpublished::Changes {
                branch: "main".into()
            }),
            ahead(0),
            ahead(1),
            Checkout::Unpublished(Unpublished::NoUpstream {
                branch: "topic".into()
            }),
            Checkout::Unpublished(Unpublished::Unreachable {
                branch: "feature".into(),
                upstream: "main".into(),
            }),
            Checkout::Unpublished(Unpublished::Detached),
        ]
    );
}

// Covers: a remote's URL names where its repository is without the
// scheme, port, user, password, query or fragment it may carry, and a
// local path, a Windows one included, or a local branch's `.`, names none.
// Owner: git published reads.
#[test]
fn a_remote_names_its_repository_without_credentials() {
    for (url, expected) in [
        (
            "https://user:token@github.com/owner/name.git",
            Some("github.com/owner/name"),
        ),
        (
            "ssh://git@github.com:22/owner/name.git",
            Some("github.com/owner/name"),
        ),
        (
            "git@github.com:owner/name.git",
            Some("github.com/owner/name"),
        ),
        (
            "https://gitlab.example.com/group/sub/name",
            Some("gitlab.example.com/group/sub/name"),
        ),
        ("/home/me/remote.git", None),
        (".", None),
        ("C:\\repo", None),
        ("C:/Users/me/repo.git", None),
        ("g:owner/name", Some("g/owner/name")),
        (
            "https://github.com/owner/name.git?token=abc#frag",
            Some("github.com/owner/name"),
        ),
        ("file:///home/me/remote.git", None),
    ] {
        assert_eq!(repository(url).as_deref(), expected, "{url}");
    }
}

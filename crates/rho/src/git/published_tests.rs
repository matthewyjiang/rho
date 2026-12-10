use std::{path::Path, process::Command};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{read, repository, Checkout, Published, Unpublished};

/// Runs `git args` in `dir`, isolated from the caller's repository, and
/// returns its trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for name in crate::git::LOCATION_ENV {
        command.env_remove(name);
    }
    let output = command
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=rho",
            "-c",
            "user.email=rho@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

// Covers: a checkout reads as published only while its tree is clean and
// its branch's commits are all on the upstream it tracks; untracked files,
// a commit not pushed, a branch with no upstream, and a detached HEAD each
// say why not, and a folder no repository holds says so rather than fail.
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
    std::fs::write(work.join("a.txt"), "a").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "--quiet", "-m", "a"]);
    git(&work, &["push", "--quiet", "-u", "origin", "main"]);
    let environment = rho_protocol::ClientEnvironment::of_this_process();
    let read = |dir: &Path| {
        let dir = dir.to_path_buf();
        let environment = environment.clone();
        async move { read(&dir, &environment).await.unwrap() }
    };
    let published = |commit: String| {
        Checkout::Published(Published {
            branch: "main".into(),
            upstream: "origin/main".into(),
            commit,
            repository: None,
        })
    };

    let mut seen = vec![read(&elsewhere).await, read(&work).await];
    let pushed = git(&work, &["rev-parse", "HEAD"]);
    std::fs::write(work.join("new.txt"), "new").unwrap();
    seen.push(read(&work).await);
    std::fs::remove_file(work.join("new.txt")).unwrap();
    std::fs::write(work.join("a.txt"), "b").unwrap();
    git(&work, &["commit", "--quiet", "-am", "b"]);
    seen.push(read(&work).await);
    git(&work, &["switch", "--quiet", "-c", "topic"]);
    seen.push(read(&work).await);
    git(&work, &["switch", "--quiet", "--detach"]);
    seen.push(read(&work).await);

    assert_eq!(
        seen,
        vec![
            Checkout::NotARepository,
            published(pushed),
            Checkout::Unpublished(Unpublished::Changes {
                branch: "main".into()
            }),
            Checkout::Unpublished(Unpublished::Ahead {
                branch: "main".into(),
                upstream: "origin/main".into(),
                commits: 1,
            }),
            Checkout::Unpublished(Unpublished::NoUpstream {
                branch: "topic".into()
            }),
            Checkout::Unpublished(Unpublished::Detached),
        ]
    );
}

// Covers: a remote's URL names where its repository is without the
// scheme, port, user or password it may carry, and a local path names
// none.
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
        ("file:///home/me/remote.git", None),
    ] {
        assert_eq!(repository(url).as_deref(), expected, "{url}");
    }
}

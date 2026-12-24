use std::{path::Path, sync::Arc};

use pretty_assertions::assert_eq;
use rho_protocol::ClientEnvironment;
use tempfile::TempDir;

use super::{resolve, Checkout, Worktree};
use crate::app::pull_requests::{
    model::{BranchId, Head, RepoId},
    registry::ForgeRegistry,
    test_forge::ScriptedForge,
};
use crate::{
    app::user_login::UserLogin, config::ForgesConfig, executable::write_program, git::test_git::git,
};

/// How a test's workspace is made.
enum Given {
    /// A plain directory.
    Plain,
    /// A repository on branch `feature`, with `origin` at this URL if any.
    OnFeature { origin: Option<&'static str> },
    /// A repository with its head detached at its one commit.
    Detached,
}

/// Makes `workspace` as `given` says; returns the commit a detached head
/// is at, as `git rev-parse` abbreviates it.
fn make(workspace: &Path, given: &Given) -> Option<String> {
    match given {
        Given::Plain => None,
        Given::OnFeature { origin } => {
            git(workspace, &["init", "--quiet", "--initial-branch=feature"]);
            if let Some(url) = *origin {
                git(workspace, &["remote", "add", "origin", url]);
            }
            None
        }
        Given::Detached => {
            git(workspace, &["init", "--quiet", "--initial-branch=main"]);
            git(
                workspace,
                &["commit", "--quiet", "--allow-empty", "-m", "base"],
            );
            git(workspace, &["checkout", "--quiet", "--detach"]);
            Some(git(workspace, &["rev-parse", "--short", "HEAD"]))
        }
    }
}

// Covers: a workspace names its checkout: no repository, a branch of a
// repository on a served host, a detached head, and a branch whose origin
// is missing, on a host the registry does not serve, or on none. A detached
// head is not "no repository", and a branch is looked up only on a served
// host, so no other host is sent a sign-in.
// Owner: OS/process (git)
#[tokio::test]
async fn a_workspace_names_its_checkout() {
    let feature = || "feature".to_owned();
    let cases = [
        ("not a repository", Given::Plain, Checkout::NotGit),
        (
            "a branch with a forge origin",
            Given::OnFeature {
                origin: Some("git@github.com:acme/widgets.git"),
            },
            Checkout::Branch {
                branch: BranchId {
                    repo: RepoId {
                        host: "github.com".to_owned(),
                        owner: "acme".to_owned(),
                        name: "widgets".to_owned(),
                    },
                    head: Head::Branch(feature()),
                },
                worktree: Worktree::Shared,
            },
        ),
        (
            "a detached head",
            Given::Detached,
            // At the commit `make` made, filled in below.
            Checkout::Detached {
                commit: String::new(),
                lookup: None,
            },
        ),
        (
            "no origin",
            Given::OnFeature { origin: None },
            Checkout::NoForge { branch: feature() },
        ),
        (
            "an origin on another forge than github.com",
            Given::OnFeature {
                origin: Some("https://gitlab.com/acme/widgets.git"),
            },
            Checkout::NoForge { branch: feature() },
        ),
        (
            "an origin that is a local path",
            Given::OnFeature {
                origin: Some("/srv/git/widgets.git"),
            },
            Checkout::NoForge { branch: feature() },
        ),
    ];
    let forges = ForgeRegistry::from(ScriptedForge::new());
    for (name, given, mut expected) in cases {
        let dir = TempDir::new().unwrap();
        let head = make(dir.path(), &given);
        if let (Checkout::Detached { commit, .. }, Some(head)) = (&mut expected, head) {
            *commit = head;
        }

        assert_eq!(
            resolve(&forges, dir.path(), Worktree::Shared).await,
            expected,
            "{name}"
        );
    }
}

// Covers: on a host with an adapter, the owner is all of the path before the
// repository's name, and the branch the clone keeps as `origin`'s default is
// said to be it rather than looked up, as the adapter can't say so; another
// branch is looked up.
// Owner: OS/process (git)
#[tokio::test]
async fn an_adapters_checkout_has_a_nested_owner_and_gits_default_branch() {
    let config: ForgesConfig =
        toml_edit::de::from_str(r#""git.example.com".command = ["gitea"]"#).unwrap();
    let forges = ForgeRegistry::from(ScriptedForge::new()).following(Box::new(move || {
        Box::pin(std::future::ready(config.clone()))
    }));
    let dir = TempDir::new().unwrap();
    let workspace = dir.path();
    let origin = Some("git@git.example.com:group/sub/app.git");
    make(workspace, &Given::OnFeature { origin });
    let head = ["symbolic-ref", "refs/remotes/origin/HEAD"];

    git(
        workspace,
        &[&head[..], &["refs/remotes/origin/main"]].concat(),
    );
    assert_eq!(
        resolve(&forges, workspace, Worktree::Shared).await,
        Checkout::Branch {
            branch: BranchId {
                repo: RepoId {
                    host: "git.example.com".to_owned(),
                    owner: "group/sub".to_owned(),
                    name: "app".to_owned(),
                },
                head: Head::Branch("feature".to_owned()),
            },
            worktree: Worktree::Shared,
        }
    );

    git(
        workspace,
        &[&head[..], &["refs/remotes/origin/feature"]].concat(),
    );
    assert_eq!(
        resolve(&forges, workspace, Worktree::Shared).await,
        Checkout::DefaultBranch {
            branch: "feature".to_owned(),
            lookup: None,
        }
    );
}

// Covers: on an adapter's host, a checkout with no branch of its own to look
// up is looked up by the commit it is at, whole: a detached head, and the
// default branch while it has a commit `origin`'s doesn't. One at `origin`'s
// default is not, and nothing is once the adapter's `describe` leaves
// `commit` out, so an adapter without it is never asked.
// Owner: OS/process (git)
#[tokio::test]
async fn a_checkout_on_no_branch_of_its_own_is_looked_up_by_commit() {
    let dir = TempDir::new().unwrap();
    let adapter = dir.path().join("adapter");
    let config: ForgesConfig = toml_edit::de::from_str(&format!(
        r#""git.example.com".command = ["{}"]"#,
        adapter.display()
    ))
    .unwrap();
    let home = dir.path().to_str().unwrap();
    let login: ClientEnvironment = [("HOME", home), ("PATH", "/usr/bin:/bin")]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let repo = RepoId {
        host: "git.example.com".to_owned(),
        owner: "group/sub".to_owned(),
        name: "app".to_owned(),
    };
    // Whether the head ends detached, and whether it is looked up.
    let cases: [(&str, &str, &[&str], bool, bool); 4] = [
        (
            "a detached head",
            r#"["commit"]"#,
            &["checkout", "--quiet", "--detach"],
            true,
            true,
        ),
        (
            "the default branch at its own commit",
            r#"["commit"]"#,
            &[],
            false,
            true,
        ),
        (
            "the default branch at origin's",
            r#"["commit"]"#,
            &["reset", "--quiet", "--hard", "origin/main"],
            false,
            false,
        ),
        (
            "an adapter without commit",
            r#"["detail"]"#,
            &["checkout", "--quiet", "--detach"],
            true,
            false,
        ),
    ];
    for (name, verbs, then, detached, looked_up) in cases {
        write_program(
            &adapter,
            &format!("#!/bin/sh\necho '{{\"protocol\":1,\"name\":\"Fake\",\"verbs\":{verbs}}}'\n"),
        );
        let config = config.clone();
        let forges = ForgeRegistry::for_daemon(Arc::new(UserLogin::given(login.clone())))
            .following(Box::new(move || {
                Box::pin(std::future::ready(config.clone()))
            }));
        let look = forges
            .adapter("git.example.com")
            .await
            .unwrap()
            .look()
            .await;
        assert!(look.offers.is_some(), "{name}: it describes");
        let workspace = TempDir::new().unwrap();
        let workspace = workspace.path();
        git(workspace, &["init", "--quiet", "--initial-branch=main"]);
        let origin = "git@git.example.com:group/sub/app.git";
        git(workspace, &["remote", "add", "origin", origin]);
        git(
            workspace,
            &["commit", "--quiet", "--allow-empty", "-m", "base"],
        );
        git(
            workspace,
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        );
        let head = [
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ];
        git(workspace, &head);
        git(
            workspace,
            &["commit", "--quiet", "--allow-empty", "-m", "own"],
        );
        if !then.is_empty() {
            git(workspace, then);
        }

        let lookup = looked_up.then(|| BranchId {
            repo: repo.clone(),
            head: Head::Commit {
                oid: git(workspace, &["rev-parse", "HEAD"]),
                branch: (!detached).then(|| "main".to_owned()),
            },
        });
        let expected = if detached {
            let commit = git(workspace, &["rev-parse", "--short", "HEAD"]);
            Checkout::Detached { commit, lookup }
        } else {
            let branch = "main".to_owned();
            Checkout::DefaultBranch { branch, lookup }
        };
        assert_eq!(
            resolve(&forges, workspace, Worktree::Shared).await,
            expected,
            "{name}"
        );
    }
}

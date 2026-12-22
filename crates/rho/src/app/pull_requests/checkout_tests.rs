use std::path::Path;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{resolve, Checkout, Worktree};
use crate::app::pull_requests::{
    model::{BranchId, RepoId},
    registry::ForgeRegistry,
    test_forge::ScriptedForge,
};
use crate::{config::ForgesConfig, git::test_git::git};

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
                    branch: feature(),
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
        if let (Checkout::Detached { commit }, Some(head)) = (&mut expected, head) {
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
                branch: "feature".to_owned(),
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
            branch: "feature".to_owned()
        }
    );
}

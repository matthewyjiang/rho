use std::path::Path;
#[cfg(unix)]
use std::sync::Arc;

use pretty_assertions::assert_eq;
#[cfg(unix)]
use rho_protocol::ClientEnvironment;
use tempfile::TempDir;

use super::{resolve, ByCommit, Checkout, Worktree};
use crate::app::pull_requests::{
    model::{BranchId, Head, RepoId},
    registry::ForgeRegistry,
    test_forge::ScriptedForge,
};
#[cfg(unix)]
use crate::{app::user_login::UserLogin, executable::write_program};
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
                    head: Head::Branch(feature()),
                },
                worktree: Worktree::Shared,
                builds_on: Vec::new(),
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
            builds_on: Vec::new(),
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

// Covers: on the host of an adapter that goes by commit, a checkout is looked
// up with the commit it is at, whole, and the local commits below it: a
// branch the forge doesn't know, a detached head, and the default branch
// while it has a commit `origin`'s doesn't. One at `origin`'s default is not
// looked up, and an adapter that goes by branch gets the branch alone, as
// before, and nothing for a detached head.
// Owner: OS/process (git)
// Unix only: the adapter is a shell script.
#[cfg(unix)]
#[tokio::test]
async fn a_checkout_is_looked_up_by_commit_when_the_adapter_goes_by_commit() {
    /// What the checkout ends on.
    enum On {
        Detached,
        Default,
        Branch,
    }
    /// A checkout made by running `then` after `own`, for an adapter whose
    /// `describe` adds `described`: what it ends `on`, whether it is
    /// `looked_up` by commit, and how many commits it builds on `below` it.
    struct Case<'a> {
        name: &'a str,
        described: &'a str,
        then: Vec<&'a [&'a str]>,
        on: On,
        looked_up: bool,
        below: usize,
    }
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
    let by_commit = r#","lookup":"commit""#;
    let by_branch = r#","verbs":["detail"]"#;
    let more: &[&str] = &["commit", "--quiet", "--allow-empty", "-m", "more"];
    let detach: &[&str] = &["checkout", "--quiet", "--detach"];
    let local: &[&str] = &["checkout", "--quiet", "-b", "local"];
    let cases = [
        Case {
            name: "a detached head",
            described: by_commit,
            then: vec![more, detach],
            on: On::Detached,
            looked_up: true,
            below: 1,
        },
        Case {
            name: "the default branch at its own commit",
            described: by_commit,
            then: Vec::new(),
            on: On::Default,
            looked_up: true,
            below: 0,
        },
        Case {
            name: "the default branch at origin's",
            described: by_commit,
            then: vec![&["reset", "--quiet", "--hard", "origin/main"]],
            on: On::Default,
            looked_up: false,
            below: 0,
        },
        Case {
            name: "a branch the forge doesn't know",
            described: by_commit,
            then: vec![local, more],
            on: On::Branch,
            looked_up: true,
            below: 1,
        },
        Case {
            name: "a detached head, by branch",
            described: by_branch,
            then: vec![detach],
            on: On::Detached,
            looked_up: false,
            below: 0,
        },
        Case {
            name: "a branch, by branch",
            described: by_branch,
            then: vec![local],
            on: On::Branch,
            looked_up: false,
            below: 0,
        },
    ];
    for Case {
        name,
        described,
        then,
        on,
        looked_up,
        below,
    } in cases
    {
        write_program(
            &adapter,
            &format!("#!/bin/sh\necho '{{\"protocol\":1,\"name\":\"Fake\"{described}}}'\n"),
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
        for args in then {
            git(workspace, args);
        }

        let branch = match on {
            On::Detached => None,
            On::Default => Some("main".to_owned()),
            On::Branch => Some("local".to_owned()),
        };
        let oid = git(workspace, &["rev-parse", "HEAD"]);
        let builds_on: Vec<String> = (1..=below)
            .map(|at| git(workspace, &["rev-parse", &format!("HEAD~{at}")]))
            .collect();
        let lookup = looked_up.then(|| ByCommit {
            branch: BranchId {
                repo: repo.clone(),
                head: Head::Commit {
                    oid,
                    branch: branch.clone(),
                },
            },
            builds_on,
        });
        let expected = match (on, lookup) {
            (On::Detached, lookup) => {
                let commit = git(workspace, &["rev-parse", "--short", "HEAD"]);
                Checkout::Detached { commit, lookup }
            }
            (On::Default, lookup) => Checkout::DefaultBranch {
                branch: "main".to_owned(),
                lookup,
            },
            (On::Branch, Some(ByCommit { branch, builds_on })) => Checkout::Branch {
                branch,
                worktree: Worktree::Shared,
                builds_on,
            },
            (On::Branch, None) => Checkout::Branch {
                branch: BranchId {
                    repo: repo.clone(),
                    head: Head::Branch("local".to_owned()),
                },
                worktree: Worktree::Shared,
                builds_on: Vec::new(),
            },
        };
        assert_eq!(
            resolve(&forges, workspace, Worktree::Shared).await,
            expected,
            "{name}"
        );
    }
}

// Covers: the first lookup after the daemon starts, before anything asked
// the adapter `describe`. A branch is looked up with its commit when the
// adapter, asked `describe` then, goes by commit, so a review known only by
// its commit is found at once; one that goes by branch gets the branch
// alone, as before.
// Owner: OS/process (git)
// Unix only: the adapter is a shell script.
#[cfg(unix)]
#[tokio::test]
async fn the_first_lookup_of_a_branch_asks_describe_first() {
    let dir = TempDir::new().unwrap();
    let adapter = dir.path().join("adapter");
    let asked = dir.path().join("asked");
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
    let workspace = TempDir::new().unwrap();
    let workspace = workspace.path();
    git(workspace, &["init", "--quiet", "--initial-branch=local"]);
    let origin = "git@git.example.com:group/sub/app.git";
    git(workspace, &["remote", "add", "origin", origin]);
    git(
        workspace,
        &["commit", "--quiet", "--allow-empty", "-m", "own"],
    );
    let oid = git(workspace, &["rev-parse", "HEAD"]);
    for (described, by_commit) in [(r#","lookup":"commit""#, true), ("", false)] {
        let _ = std::fs::remove_file(&asked);
        write_program(
            &adapter,
            &format!(
                "#!/bin/sh\necho \"$1\" >> '{}'\necho '{{\"protocol\":1,\"name\":\"Fake\"{described}}}'\n",
                asked.display()
            ),
        );
        let config = config.clone();
        let forges = ForgeRegistry::for_daemon(Arc::new(UserLogin::given(login.clone())))
            .following(Box::new(move || {
                Box::pin(std::future::ready(config.clone()))
            }));
        let head = if by_commit {
            Head::Commit {
                oid: oid.clone(),
                branch: Some("local".to_owned()),
            }
        } else {
            Head::Branch("local".to_owned())
        };
        let expected = Checkout::Branch {
            branch: BranchId {
                repo: repo.clone(),
                head,
            },
            worktree: Worktree::Shared,
            builds_on: Vec::new(),
        };

        assert_eq!(
            resolve(&forges, workspace, Worktree::Shared).await,
            expected,
            "by commit: {by_commit}"
        );
        let asked = std::fs::read_to_string(&asked).unwrap();
        assert_eq!(asked, "describe\n", "by commit: {by_commit}");
    }
}

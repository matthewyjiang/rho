use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use serde_json::{json, Value};
use tempfile::TempDir;

use super::{
    resolve, ByCommit, Checkout, CutShort, HeldRepo, Looked, Unanswered, Worktree, MAX_REPOS,
};
use crate::{
    model::{BranchId, Head, RepoId},
    registry::ForgeRegistry,
    test_forge::ScriptedForge,
    test_script::{self, asking},
};
use rho_git::git::test_git::git;
use rho_host_process::user_login::UserLogin;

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
            "an origin on an unserved host",
            Given::OnFeature {
                origin: Some("https://git.example.com/acme/widgets.git"),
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
            resolve(&forges, dir.path(), Worktree::Shared)
                .await
                .unwrap(),
            expected,
            "{name}"
        );
    }
}

// Covers: qualified shorthand must not switch a GitCafe checkout to GitHub.
// Owner: PR target resolution
#[tokio::test]
async fn gitcafe_shorthand_stays_on_the_origin_host() {
    let dir = TempDir::new().unwrap();
    make(
        dir.path(),
        &Given::OnFeature {
            origin: Some("git@git.cafe:team/app.git"),
        },
    );
    let forges =
        ForgeRegistry::for_daemon(std::sync::Arc::new(UserLogin::given(Default::default())))
            .with_scripts(Box::new(|| {
                Box::pin(std::future::ready(crate::script::host::built_in()))
            }));
    let named = super::super::target::resolve(&forges, "other/lib#12", dir.path(), &[])
        .await
        .unwrap();
    assert_eq!(named.url, "https://git.cafe/other/lib/pull/12");
}

// Covers: checkout and explicit links agree on a nested GitLab project,
// including before the first read gives us the merge request's URL.
// Owner: PR service / git
#[tokio::test]
async fn gitlab_checkout_and_links_keep_the_subgroup() {
    use super::super::target::{self, Named};
    let dir = TempDir::new().unwrap();
    make(
        dir.path(),
        &Given::OnFeature {
            origin: Some("git@gitlab.com:team/sub/app.git"),
        },
    );
    let forges =
        ForgeRegistry::for_daemon(std::sync::Arc::new(UserLogin::given(Default::default())))
            .with_scripts(Box::new(|| {
                Box::pin(std::future::ready(crate::script::host::built_in()))
            }));
    let checkout = resolve(&forges, dir.path(), Worktree::Shared)
        .await
        .unwrap();
    let repo = RepoId {
        host: "gitlab.com".into(),
        owner: "team/sub".into(),
        name: "app".into(),
    };
    assert_eq!(checkout.branch().map(|branch| &branch.repo), Some(&repo));
    let expected = Named {
        pr: super::super::model::PrId { repo, number: 7 },
        url: "https://gitlab.com/team/sub/app/-/merge_requests/7".into(),
    };
    for text in [
        "!7",
        "#7",
        "team/sub/app!7",
        "team/sub/app#7",
        "https://user@gitlab.com/team/sub/app/-/merge_requests/7/diffs?token=x#note",
    ] {
        assert_eq!(
            target::resolve(&forges, text, dir.path(), &[])
                .await
                .unwrap(),
            expected,
            "{text}"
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
    let file = asking(&["gitea"], "git.example.com", &json!({}));
    let forges =
        ForgeRegistry::from(ScriptedForge::new()).with_scripts(test_script::on(vec![file]));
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
        resolve(&forges, workspace, Worktree::Shared).await.unwrap(),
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
        resolve(&forges, workspace, Worktree::Shared).await.unwrap(),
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
#[tokio::test]
async fn a_checkout_is_looked_up_by_commit_when_the_adapter_goes_by_commit() {
    /// What the checkout ends on.
    enum On {
        Detached,
        Default,
        Branch,
    }
    /// A checkout made by running `then` after `own`, for a script that
    /// declares `described`: what it ends `on`, whether it is
    /// `looked_up` by commit, and how many commits it builds on `below` it.
    struct Case<'a> {
        name: &'a str,
        described: &'a Value,
        then: Vec<&'a [&'a str]>,
        on: On,
        looked_up: bool,
        below: usize,
    }
    let repo = RepoId {
        host: "git.example.com".to_owned(),
        owner: "group/sub".to_owned(),
        name: "app".to_owned(),
    };
    let by_commit = &json!({"lookup": "commit"});
    let by_branch = &json!({"verbs": ["detail"]});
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
        let file = asking(&["adapter"], "git.example.com", described);
        let forges =
            ForgeRegistry::from(ScriptedForge::new()).with_scripts(test_script::on(vec![file]));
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
            resolve(&forges, workspace, Worktree::Shared).await.unwrap(),
            expected,
            "{name}"
        );
    }
}

// Covers: git that fails in a repository, as one whose config or `HEAD`
// can't be read, says nothing of what it has checked out; a folder with no
// repository, or that is gone, as a worktree its session removed, or whose
// repository is, is in none. Otherwise a repository reads as none, and its branch's pull request
// is forgotten or never linked.
// Owner: OS/process (git)
#[tokio::test]
async fn git_that_fails_in_a_repository_is_no_answer() {
    let forges = ForgeRegistry::from(ScriptedForge::new());
    let dir = TempDir::new().unwrap();
    let [repo, plain, orphan] = ["repo", "plain", "orphan"].map(|name| dir.path().join(name));
    for folder in [&repo, &plain, &orphan] {
        std::fs::create_dir(folder).unwrap();
    }
    std::fs::write(orphan.join(".git"), "gitdir: ../gone/.git/worktrees/a\n").unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=feature"]);
    std::fs::write(repo.join(".git/config"), "[not a config\n").unwrap();

    let cases = [
        ("a repository", repo, Err(Unanswered)),
        ("no repository", plain, Ok(Checkout::NotGit)),
        ("its repository gone", orphan, Ok(Checkout::NotGit)),
        ("gone", dir.path().join("gone"), Ok(Checkout::NotGit)),
    ];
    for (name, folder, expected) in cases {
        let resolved = resolve(&forges, &folder, Worktree::Shared).await;
        assert_eq!(resolved, expected, "{name}");
    }
}

// Covers: a folder whose search was cut short has what it found, then each
// repository it may still hold as it was before, once and at most
// `MAX_REPOS`, with the rest counted. One that git alone kept from ending
// says which those are: a repository that is gone, or back on its default
// branch, goes, and so does the one the workspace was in. Otherwise a
// repository shows twice, or for as long as another one's git hangs.
// Owner: PR service
#[test]
fn a_search_cut_short_leaves_what_it_did_not_reach_as_it_was() {
    let on = |name: &str| Checkout::Branch {
        branch: BranchId {
            repo: RepoId {
                host: "github.com".into(),
                owner: "acme".into(),
                name: "app".into(),
            },
            head: Head::Branch(name.into()),
        },
        worktree: Worktree::Shared,
        builds_on: Vec::new(),
    };
    let folder = |ix: usize| PathBuf::from(format!("/work/r{ix}"));
    let held = |ix, branch| HeldRepo {
        folder: folder(ix),
        checkout: on(branch),
    };
    let repos = |repos, left_out| Checkout::Repos { repos, left_out };
    let old = |count| (0..count).map(|ix| held(ix, "old")).collect::<Vec<_>>();
    let new = || held(MAX_REPOS, "new");
    let reading = |unread: &[usize]| CutShort::Reading {
        unread: unread.iter().copied().map(folder).collect(),
    };
    // What was known before, what the search found, how far it got, and what
    // is known then.
    let cases = [
        (
            "one switched, one not reached",
            repos(old(2), 0),
            repos(vec![held(1, "new")], 0),
            CutShort::Walking,
            repos(vec![held(1, "new"), held(0, "old")], 0),
        ),
        (
            "past the most",
            repos(old(MAX_REPOS), 0),
            repos(vec![new()], 0),
            CutShort::Walking,
            repos([vec![new()], old(MAX_REPOS - 1)].concat(), 1),
        ),
        (
            "one not read, the others gone",
            repos(old(3), 5),
            Checkout::NotGit,
            reading(&[1]),
            repos(vec![held(1, "old")], 1),
        ),
        (
            "all gone",
            repos(old(2), 0),
            Checkout::NotGit,
            reading(&[2]),
            Checkout::NotGit,
        ),
        (
            "no repository any more",
            on("old"),
            Checkout::NotGit,
            reading(&[0]),
            Checkout::NotGit,
        ),
        (
            "in a repository git says nothing of",
            on("old"),
            Checkout::NotGit,
            CutShort::Walking,
            on("old"),
        ),
    ];
    for (case, before, checkout, cut_short, known) in cases {
        let looked = Looked {
            checkout,
            cut_short: Some(cut_short),
        };
        assert_eq!(looked.or_before(&before), known, "{case}");
    }
}

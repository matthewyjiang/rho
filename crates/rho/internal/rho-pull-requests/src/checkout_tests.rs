use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
#[cfg(unix)]
use rho_protocol::ClientEnvironment;
#[cfg(unix)]
use rho_sdk::SessionId;
use tempfile::TempDir;

use super::{
    resolve, ByCommit, Checkout, CutShort, HeldRepo, Looked, Unanswered, Worktree, MAX_REPOS,
};
use crate::forges::ForgesConfig;
#[cfg(unix)]
use crate::service::{PullRequests, ShowRead, ShowTarget};
use crate::{
    model::{BranchId, Head, RepoId},
    registry::ForgeRegistry,
    test_forge::ScriptedForge,
};
use rho_git::git::test_git::git;
use rho_host_process::user_login::UserLogin;
#[cfg(unix)]
use rho_tui_pty::write_program;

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
        ForgeRegistry::for_daemon(std::sync::Arc::new(UserLogin::given(Default::default())));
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
        let user = Arc::new(UserLogin::given(login.clone()));
        let forges = ForgeRegistry::for_daemon(Arc::clone(&user)).following(Box::new(move || {
            Box::pin(std::future::ready(config.clone()))
        }));
        let (environment, origin) = user.environment_and_origin().await;
        let listing = crate::forge::ForgeListing {
            environment: &environment,
            origin,
            deadline: tokio::time::Instant::now() + crate::script::call::CALL_DEADLINE,
        };
        let forge = forges.script("git.example.com").await.unwrap();
        let look = forge.look(&listing).await;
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
            resolve(&forges, workspace, Worktree::Shared).await.unwrap(),
            expected,
            "{name}"
        );
    }
}

// Covers: the first lookups after the daemon starts, before anything asked
// the adapter `describe`. Resolving a checkout never runs the adapter, so
// one that hangs holds up no list. The read then asks `describe` once and
// looks a checkout up as it says: with its commit from the first request on
// when the adapter goes by commit; by name alone when it goes by branch, not
// the same branch again when a list resolved before `describe` answered is
// kept after, when the next resolve finds it so, after a local commit, or
// when the entry is edited, and the default branch never. An adapter that fails `describe` is
// asked nothing more in that read. A client's list and its show do the same.
// Owner: OS/process (git)
// Unix only: the adapter is a shell script.
#[cfg(unix)]
#[tokio::test]
async fn the_first_lookup_goes_as_describe_says_without_holding_up_resolve() {
    /// How a client looks at a session.
    #[derive(Clone, Copy, Debug)]
    enum Look {
        List,
        /// Lists it, then shows it while the tick the list woke waits for
        /// the host.
        Show,
    }
    const NOW: u64 = 1_800_000_000_000;
    let dir = TempDir::new().unwrap();
    let adapter = dir.path().join("adapter");
    let asked = dir.path().join("asked");
    let config = |argument: &str| -> ForgesConfig {
        let adapter = adapter.display();
        let entry = format!(r#""git.example.com".command = ["{adapter}", "{argument}"]"#);
        toml_edit::de::from_str(&entry).unwrap()
    };
    let home = dir.path().to_str().unwrap();
    let login: ClientEnvironment = [("HOME", home), ("PATH", "/usr/bin:/bin")]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let commit = |workspace: &Path| {
        let args = ["commit", "--quiet", "--allow-empty", "-m", "own"];
        git(workspace, &args);
        git(workspace, &["rev-parse", "HEAD"])
    };
    // Each request the adapter got since the last call: its verb, and for
    // `branch` the branch and the commit it named.
    let requests = || {
        let ran = std::fs::read_to_string(&asked).unwrap_or_default();
        let _ = std::fs::remove_file(&asked);
        let mut ran: Vec<String> = ran
            .lines()
            .map(|line| {
                let (verb, request) = line.split_once(' ').unwrap();
                let request: serde_json::Value = serde_json::from_str(request).unwrap();
                let named = ["branch", "head_oid"].map(|field| request[field].as_str());
                let named = named.into_iter().flatten().map(|named| format!(" {named}"));
                format!("{verb}{}", named.collect::<String>())
            })
            .collect();
        ran.sort();
        ran
    };
    let answering = |describes: &str| {
        format!(
            "#!/bin/sh\nprintf '%s %s\\n' \"$2\" \"$(cat)\" >> '{}'\nif [ \"$2\" = describe ]; then {describes}; else echo null; fi\n",
            asked.display()
        )
    };
    let by_commit = r#"echo '{"protocol":1,"name":"Fake","lookup":"commit"}'"#;
    let by_branch = r#"echo '{"protocol":1,"name":"Fake"}'"#;

    for (describes, look) in [
        (by_commit, Look::List),
        (by_commit, Look::Show),
        (by_branch, Look::List),
        (by_branch, Look::Show),
        ("exit 1", Look::List),
        ("exit 1", Look::Show),
    ] {
        let case = format!("{describes}, {look:?}");
        write_program(&adapter, "#!/bin/sh\nexec sleep 600\n");
        let entry = Arc::new(Mutex::new(config("first")));
        let reads = Arc::clone(&entry);
        let forges = ForgeRegistry::for_daemon(Arc::new(UserLogin::given(login.clone())))
            .following(Box::new(move || {
                Box::pin(std::future::ready(reads.lock().unwrap().clone()))
            }));
        let state = TempDir::new().unwrap();
        let service = PullRequests::open(state.path(), forges);
        // On `local`, and on the default branch `main` with a commit of its
        // own.
        let sessions = ["local", "main"].map(|branch| {
            let workspace = TempDir::new().unwrap();
            let initial = format!("--initial-branch={branch}");
            git(workspace.path(), &["init", "--quiet", &initial]);
            let origin = "git@git.example.com:group/sub/app.git";
            git(workspace.path(), &["remote", "add", "origin", origin]);
            let head = "refs/remotes/origin/HEAD";
            let args = ["symbolic-ref", head, "refs/remotes/origin/main"];
            git(workspace.path(), &args);
            let oid = commit(workspace.path());
            (SessionId::new(), workspace, oid)
        });
        let resolve_each = || async {
            let mut checkouts = Vec::new();
            for (_, workspace, _) in &sessions {
                let workspace = workspace.path();
                checkouts.push(
                    resolve(service.forges(), workspace, Worktree::Shared)
                        .await
                        .unwrap(),
                );
            }
            checkouts
        };
        let look_up = |checkouts: Vec<Checkout>| async {
            for ((session, ..), checkout) in sessions.iter().zip(&checkouts) {
                service.list(session, checkout.clone(), NOW);
            }
            for ((session, ..), checkout) in sessions.iter().zip(checkouts) {
                match look {
                    Look::List => {}
                    Look::Show => {
                        let (target, read) = (ShowTarget::Branch, ShowRead::Cached);
                        let shown = service.show(session, checkout, target, read, NOW);
                        let (shown, ()) = tokio::join!(shown, service.tick(NOW));
                        shown.unwrap();
                    }
                }
            }
            service.tick(NOW).await;
        };

        // This would wait for the adapter's `sleep` if it asked it.
        let first = resolve_each().await;
        let overlapping = resolve_each().await;
        let carried: Vec<_> = first
            .iter()
            .map(|checkout| checkout.branch().and_then(|branch| branch.head.oid()))
            .collect();
        let heads: Vec<_> = sessions
            .iter()
            .map(|(.., oid)| Some(oid.as_str()))
            .collect();
        assert_eq!(carried, heads, "{case}: each has its commit");

        write_program(&adapter, &answering(describes));
        look_up(first).await;
        let [(_, local, local_oid), (.., main_oid)] = &sessions;
        let expected = match (describes, look) {
            (says, _) if says == by_commit => vec![
                format!("branch local {local_oid}"),
                format!("branch main {main_oid}"),
                "describe".to_owned(),
            ],
            (says, _) if says == by_branch => {
                vec!["branch local".to_owned(), "describe".to_owned()]
            }
            // One read of both, and a read of each.
            (_, Look::List) => vec!["describe".to_owned()],
            (_, Look::Show) => vec!["describe".to_owned(); 2],
        };
        assert_eq!(requests(), expected, "{case}: the first lookups");
        if describes == "exit 1" {
            continue;
        }

        for (checkouts, when) in [
            (overlapping, "resolved before it described itself"),
            (resolve_each().await, "resolved again"),
        ] {
            look_up(checkouts).await;
            assert_eq!(requests(), Vec::<String>::new(), "{case}: {when}");
        }

        let oid = commit(local.path());
        look_up(resolve_each().await).await;
        let expected = if describes == by_commit {
            vec![format!("branch local {oid}")]
        } else {
            Vec::new()
        };
        assert_eq!(requests(), expected, "{case}: after a local commit");

        if describes == by_commit {
            continue;
        }
        // The default branch asks an edited entry how it goes now, and only
        // one that goes by commit is asked about it.
        for (edited, expected) in [
            (by_branch, vec!["describe".to_owned()]),
            (
                by_commit,
                vec![format!("branch main {main_oid}"), "describe".to_owned()],
            ),
        ] {
            write_program(&adapter, &answering(edited));
            *entry.lock().unwrap() = config(if edited == by_branch { "a" } else { "b" });
            look_up(resolve_each().await).await;
            assert_eq!(requests(), expected, "{case}: edited to {edited}");
        }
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

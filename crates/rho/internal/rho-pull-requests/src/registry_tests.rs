use std::{
    future,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;
use rho_protocol::{methods::ForgeSource, PullRequestTrouble};
use rho_sdk::SessionId;
use tempfile::TempDir;

use super::ForgeRegistry;
use crate::{
    checkout::{resolve, Worktree},
    gh::ReadError,
    model::{BranchId, Head, PrState, RepoId},
    record::LinkOrigin,
    script::host::{built_in, ScriptFile},
    service::PullRequests,
    test_forge::ScriptedForge,
    test_script::on,
};
use rho_git::git::test_git::git;
use rho_host_process::user_login::UserLogin;

/// In unix milliseconds.
const NOW: u64 = 1_700_000_000_000;
/// A host with an entry of its own, besides github.com.
const REGISTERED: &str = "forge.example";
const UNREGISTERED: &str = "ghe.example";

/// Which forge a host's reads went through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Through {
    Gh,
    /// The entry of [`REGISTERED`].
    Entry,
}

/// A service over two forges: `gh`, and `entry` for [`REGISTERED`].
struct Fixture {
    dir: TempDir,
    gh: Arc<ScriptedForge>,
    entry: Arc<ScriptedForge>,
    service: PullRequests,
}

impl Fixture {
    /// Its workspace is on branch `feature`, with `origin` at `url`.
    fn with_origin(url: &str) -> Self {
        let dir = TempDir::new().unwrap();
        git(dir.path(), &["init", "--quiet", "--initial-branch=feature"]);
        git(dir.path(), &["remote", "add", "origin", url]);
        let (gh, entry) = (ScriptedForge::new(), ScriptedForge::new());
        let forges = ForgeRegistry::from(gh.clone()).with(REGISTERED, entry.clone());
        let service = PullRequests::open(&dir.path().join("state"), forges);
        Self {
            dir,
            gh,
            entry,
            service,
        }
    }

    fn workspace(&self) -> &Path {
        self.dir.path()
    }

    /// The branches asked for since the last call, and through which forge.
    fn branches_asked(&self) -> Vec<(Through, BranchId)> {
        [(Through::Gh, &self.gh), (Through::Entry, &self.entry)]
            .into_iter()
            .flat_map(|(through, forge)| {
                let plans = forge.take_asked();
                let branches = plans.into_iter().flat_map(|plan| plan.branches);
                branches.map(move |branch| (through, branch))
            })
            .collect()
    }
}

// Covers: a listed session's branch is looked up through the forge
// registered for its origin's host, and not at all on a host without one,
// which would send that host the user's sign-in.
// Owner: PR service
#[tokio::test]
async fn a_branch_is_looked_up_through_its_hosts_entry() {
    let cases = [
        ("github.com", "github.com", Some(Through::Gh)),
        ("Forge.Example", REGISTERED, Some(Through::Entry)),
        (UNREGISTERED, UNREGISTERED, None),
    ];
    for (written, host, through) in cases {
        let fixture = Fixture::with_origin(&format!("https://{written}/acme/widgets.git"));
        let forges = fixture.service.forges();
        let checkout = resolve(forges, fixture.workspace(), Worktree::Shared)
            .await
            .unwrap();

        fixture.service.list(&SessionId::new(), checkout, NOW);
        fixture.service.tick(NOW).await;

        let branch = BranchId {
            repo: RepoId {
                host: host.to_owned(),
                owner: "acme".to_owned(),
                name: "widgets".to_owned(),
            },
            head: Head::Branch("feature".to_owned()),
        };
        let expected: Vec<_> = through
            .map(|through| (through, branch))
            .into_iter()
            .collect();
        assert_eq!(fixture.branches_asked(), expected, "origin on {written}");
    }
}

// Covers: a linked pull request is read through its host's entry whatever
// the workspace's origin, and one on an origin host without an entry is
// still linked and read through gh, as on GitHub Enterprise.
// Owner: PR service
#[tokio::test]
async fn a_linked_pull_request_is_read_through_its_hosts_forge() {
    let cases = [(REGISTERED, Through::Entry), (UNREGISTERED, Through::Gh)];
    for (host, through) in cases {
        let fixture = Fixture::with_origin(&format!("git@{UNREGISTERED}:acme/widgets.git"));
        let url = format!("https://{host}/acme/widgets/pull/12");
        // Only the expected forge has it, so only its answer reads.
        match through {
            Through::Gh => fixture.gh.set_open(&url, &[], &[]),
            Through::Entry => fixture.entry.set_open(&url, &[], &[]),
        }
        let inbox = fixture
            .service
            .inbox(&SessionId::new(), fixture.workspace());

        inbox.link(&url, LinkOrigin::Agent, NOW).await.unwrap();
        fixture.service.tick(NOW).await;

        let read: Vec<_> = inbox
            .list(NOW)
            .into_iter()
            .map(|listed| (listed.url, listed.last_read.map(|read| read.state)))
            .collect();
        assert_eq!(read, [(url, Some(PrState::Open))], "on {host}");
    }
}

/// A script for every server the program `signed_in` says: one that answers
/// `says`.
fn for_signed_in(name: &str, says: &str) -> ScriptFile {
    ScriptFile {
        name: name.into(),
        source: format!("extension(runs=['true'], git_hosts={{'*': {{'name': '{name}'}}}})\ndef branch(ask):\n    return None\ndef summary(ask):\n    return None\ndef signed_in(host):\n    {says}\n"),
        from: ForgeSource::Extension,
        on: true,
    }
}

// Covers: which forge serves a server nothing names: the first script whose
// program is signed in to it, before gh, which is never asked about an empty
// host, its default one; and a program that couldn't tell is no "none", and
// hides no other's yes.
// Owner: forge registry
#[cfg(unix)]
#[tokio::test]
async fn a_sign_in_serves_a_host_nothing_names() {
    let login = || {
        let path = [("HOME", "/"), ("PATH", "/usr/bin:/bin")];
        UserLogin::given(
            path.map(|(name, value)| (name.into(), value.into()))
                .into_iter()
                .collect(),
        )
    };
    let own = || for_signed_in("own", &format!("return host == '{UNREGISTERED}'"));
    let other = || for_signed_in("other", "return True");
    let unsure = || for_signed_in("unsure", "failed('The keyring is locked.')");
    let no_one = Ok(None);
    let gh = Ok(Some("gh".to_owned()));
    let by = |name: &str| Ok(Some(name.to_owned()));
    let locked = Err("The keyring is locked.".to_owned());
    for (files, host, gh_signed_in, expected) in [
        (vec![], "github.com", false, gh.clone()),
        (vec![], UNREGISTERED, true, gh.clone()),
        (vec![], UNREGISTERED, false, no_one.clone()),
        (vec![other()], "", true, no_one.clone()),
        (vec![own(), other()], UNREGISTERED, true, by("own")),
        (vec![own(), other()], "git.example", true, by("other")),
        (vec![own()], "git.example", true, gh.clone()),
        (vec![unsure(), other()], UNREGISTERED, false, by("other")),
        (vec![unsure()], UNREGISTERED, true, gh),
        (vec![unsure()], UNREGISTERED, false, locked),
    ] {
        let names: Vec<_> = files.iter().map(|file| file.name.clone()).collect();
        let forges = ForgeRegistry::scripted(ScriptedForge::new(), login()).with_scripts(on(files));
        let signed_in = || future::ready(Ok::<_, ReadError>(gh_signed_in));
        let served = forges.serving(host, signed_in).await;
        let served = served
            .map(|served| {
                let script = served?.forge.script();
                Some(script.map_or_else(|| "gh".to_owned(), |script| script.offers().name.clone()))
            })
            .map_err(|error| error.to_string());
        assert_eq!(served, expected, "{host} with {names:?}");
    }
}

// Covers: which of two files answers for a host, the person's own before a
// built-in one, and a script turned off or on counting at once, with the way
// to turn it on again.
// Owner: forge registry
#[tokio::test]
async fn the_scripts_that_are_on_serve_their_hosts() {
    let own = ScriptFile {
        name: "user/mine".into(),
        source: "extension(runs=['tool'], git_hosts={'codeberg.org': {'name': 'Mine'}})\ndef branch(ask):\n    return None\ndef summary(ask):\n    return None\n".into(),
        from: ForgeSource::Extension,
        on: true,
    };
    let on = Arc::new(Mutex::new(built_in()));
    let reads = Arc::clone(&on);
    let forges = ForgeRegistry::from(ScriptedForge::new()).with_scripts(Box::new(move || {
        Box::pin(future::ready(reads.lock().unwrap().clone()))
    }));
    let source = async |host: &str| {
        let trusted = forges.trusted().await;
        let served = trusted.into_iter().find(|served| served.host == host)?;
        Some(served.source)
    };
    assert_eq!(source("codeberg.org").await, Some(ForgeSource::BuiltIn));

    on.lock().unwrap().insert(0, own);
    assert_eq!(source("codeberg.org").await, Some(ForgeSource::Extension));
    assert_eq!(source("gitea.com").await, Some(ForgeSource::BuiltIn));

    for script in on.lock().unwrap().iter_mut() {
        script.on = false;
    }
    assert_eq!(source("codeberg.org").await, None);
    let way_back = forges.unserved("codeberg.org").await;
    assert!(
        way_back.contains("`rho extensions enable gitea`"),
        "{way_back}"
    );
    // Not there at all, as when the person's own file took its name.
    on.lock().unwrap().clear();
    let gone = forges.unserved("codeberg.org").await;
    assert!(!gone.contains("rho extensions enable"), "{gone}");
    assert_eq!(source("gitlab.com").await, Some(ForgeSource::BuiltIn));
}

// Covers: a server a program is signed in to is read for a pull request
// someone asks for, by the page's own form, and by nothing else: not when a
// folder's branch is listed, which runs no program either.
// Owner: PR service
#[cfg(unix)]
#[tokio::test]
async fn a_server_of_a_sign_in_is_read_only_when_asked() {
    let home = TempDir::new().unwrap();
    git(
        home.path(),
        &["init", "--quiet", "--initial-branch=feature"],
    );
    let origin = "git@git.example:acme/widgets.git";
    git(home.path(), &["remote", "add", "origin", origin]);
    rho_tui_pty::write_program(&home.path().join("tool"), "#!/bin/sh\necho x >> asked\n");
    let file = ScriptFile {
        name: "mine".into(),
        source: "extension(runs=['tool'], git_hosts={'*': {'name': 'Mine', 'page': '/{owner}/{repo}/pulls/{number}'}})\ndef branch(ask):\n    run(['tool'])\n    return None\ndef summary(ask):\n    run(['tool'])\n    failed('read')\ndef signed_in(host):\n    run(['tool'])\n    return host == 'git.example'\n".into(),
        from: ForgeSource::Extension,
        on: true,
    };
    let path = home.path().to_str().unwrap();
    let login =
        [("HOME", path), ("PATH", path)].map(|(name, value)| (name.to_owned(), value.to_owned()));
    let gh = ScriptedForge::new();
    gh.sign_out();
    let forges = ForgeRegistry::scripted(gh, UserLogin::given(login.into_iter().collect()))
        .with_scripts(on(vec![file]));
    let service = PullRequests::open(&home.path().join("state"), forges);
    let asked = || std::fs::read_to_string(home.path().join("asked")).unwrap_or_default();

    let checkout = resolve(service.forges(), home.path(), Worktree::Shared)
        .await
        .unwrap();
    service.list(&SessionId::new(), checkout, NOW);
    service.tick(NOW).await;
    assert_eq!(asked(), "");

    let inbox = service.inbox(&SessionId::new(), home.path());
    let page = "https://git.example/acme/widgets/pulls/7";
    for target in ["#7", page] {
        let linked = inbox.link(target, LinkOrigin::User, NOW).await.unwrap();
        assert_eq!(linked.url, page);
    }
    service.tick(NOW).await;
    // The sign-in, then the read.
    assert_eq!(asked(), "x\nx\n");
}

// Covers: a pull request linked on an origin host that gh holds no sign-in
// for is not read, and clients see that nothing serves its host.
// Owner: PR service
#[tokio::test]
async fn a_host_nothing_serves_is_told_and_not_read() {
    let fixture = Fixture::with_origin(&format!("git@{UNREGISTERED}:acme/widgets.git"));
    let session = SessionId::new();
    fixture.gh.sign_out();
    let inbox = fixture.service.inbox(&session, fixture.workspace());

    inbox.link("#12", LinkOrigin::Agent, NOW).await.unwrap();
    fixture.service.tick(NOW).await;

    let troubles: Vec<_> = fixture
        .service
        .view(&session, NOW)
        .linked
        .into_iter()
        .map(|linked| linked.trouble)
        .collect();
    let host = UNREGISTERED.to_owned();
    assert_eq!(troubles, [Some(PullRequestTrouble::NoForge { host })]);
    assert_eq!(fixture.gh.take_asked(), []);
}

// Covers: a host that never answers holds up only its own reads: the poll
// loop reads another host in the tick that waits, and again in later ones.
// Owner: PR service
#[tokio::test(start_paused = true)]
async fn a_host_that_hangs_holds_up_no_other() {
    let fixture = Fixture::with_origin("https://github.com/acme/widgets.git");
    fixture.entry.hang();
    let inbox = fixture
        .service
        .inbox(&SessionId::new(), fixture.workspace());
    let link = |url: String| {
        let inbox = &inbox;
        async move { inbox.link(&url, LinkOrigin::Agent, NOW).await.unwrap() }
    };
    link(format!("https://{REGISTERED}/acme/widgets/pull/1")).await;

    let polled = async {
        for number in [2, 3] {
            let url = format!("https://github.com/acme/widgets/pull/{number}");
            fixture.gh.set_open(&url, &[], &[]);
            link(url.clone()).await;
            loop {
                let changed = fixture.service.changes();
                let listed = inbox.list(NOW);
                if listed
                    .iter()
                    .any(|pr| pr.url == url && pr.last_read.is_some())
                {
                    break;
                }
                changed.await;
            }
        }
    };
    // The clock is paused, so this passes only while nothing else can run.
    tokio::select! {
        () = fixture.service.run(future::pending(), || NOW) => unreachable!("it runs until stopped"),
        read = tokio::time::timeout(Duration::from_secs(600), polled) => read.unwrap(),
    }
}

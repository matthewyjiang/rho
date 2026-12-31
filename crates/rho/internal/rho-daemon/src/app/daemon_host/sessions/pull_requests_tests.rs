use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, PullRequestRead, PullRequestTarget};
use tempfile::TempDir;

use crate::app::{
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        sessions::{
            pull_request_wake::TEST_PULL_REQUEST,
            test_sessions::{git, load, Load},
            LoadedSession, Sessions,
        },
        wire::session_to_wire,
    },
    mesh::children::RemoteChildren,
};
use rho_host_process::user_login::UserLogin;
use rho_pull_requests::{ForgeRegistry, LinkOrigin, ScriptedForge};
use rho_sessions::app::unix_ms;

/// When each test's requests and polls start, in unix milliseconds.
const NOW: u64 = 1_700_000_000_000;

fn scripted(forge: Arc<ScriptedForge>) -> ForgeRegistry {
    ForgeRegistry::scripted(
        forge,
        UserLogin::new(
            /*login*/ None,
            rho_sessions::caller_context::SESSION_NAMES,
        ),
    )
}

/// Sessions in a daemon whose rho home is `home`, reading `forge`.
fn daemon_sessions(home: &TempDir, forge: &Arc<ScriptedForge>) -> Arc<Sessions> {
    Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        scripted(Arc::clone(forge)),
    )
}

/// The pull requests `session`'s feed sent its clients, oldest first.
fn sent(session: &LoadedSession) -> Vec<wire::SessionPullRequests> {
    session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::PullRequests { pull_requests } => Some(*pull_requests),
            _ => None,
        })
        .collect()
}

/// [`TEST_PULL_REQUEST`] as the session lists it: linked by its user at
/// [`NOW`], not watched, with checks rolled up as `rollup` at its
/// `updated_at`, once read.
fn linked(read: Option<(wire::PullRequestRollup, &str)>) -> wire::LinkedPullRequest {
    let id = wire::PullRequestId::new("github.com", "acme", "widgets", 12);
    let url = "https://github.com/acme/widgets/pull/12";
    let origin = wire::PullRequestLinkOrigin::User;
    let mut linked = wire::LinkedPullRequest::new(id.clone(), url, origin, NOW / 1000);
    linked.summary = read.map(|(rollup, updated_at)| {
        let state = wire::PullRequestState::Open;
        let mut summary = wire::PullRequestSummary::new(
            id,
            "Widgets",
            url,
            state,
            rollup,
            "1a2b3c4d5e6f",
            updated_at,
        );
        summary.mergeable = Some(wire::PullRequestMergeable::Clean);
        summary.review = Some(wire::PullRequestReview::None);
        summary
    });
    linked
}

// Covers: a link and a show each tell the session's attached clients its
// pull requests once, before they answer; a poll that reads the same
// pull request again tells them nothing; one that reads a failed check
// tells them once, through the reporter. Otherwise a client misses the
// change, or is sent the set on every poll until its 4,096-event backlog
// fills and it is detached as lagged.
// Owner: daemon session pull requests.
#[tokio::test]
async fn a_change_reaches_an_attached_client_once() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let forge = ScriptedForge::new();
    let sessions = daemon_sessions(&home, &forge);
    let session = load(&sessions, &root, Load::Saved).await;
    let id = session_to_wire(session.id.clone());
    forge.set_open(TEST_PULL_REQUEST, &["ci", "lint"], &[]);
    let after = |seconds: u64| NOW + seconds * 1000;

    let link = wire::SessionPullRequestLinkParams::new(id.clone(), TEST_PULL_REQUEST);
    sessions.pull_request_link(link, NOW).await.unwrap();
    let target = PullRequestTarget::Linked {
        pull_request: TEST_PULL_REQUEST.into(),
    };
    let mut show = wire::SessionPullRequestShowParams::new(id, target);
    show.read = PullRequestRead::Fresh;
    sessions.pull_request_show(show, NOW).await.unwrap();
    forge.take_asked();

    let reporter = sessions.report_pull_requests(|| NOW);
    tokio::pin!(reporter);
    // Its first pass finds nothing new, then waits for a change.
    assert!(futures_util::poll!(reporter.as_mut()).is_pending());
    let service = sessions.pull_requests.service();
    // Due again for the show's lease, its checks still running, unchanged.
    service.tick(after(20)).await;
    let quiet_reads = forge.take_asked().len();
    assert!(futures_util::poll!(reporter.as_mut()).is_pending());
    forge.set_open(TEST_PULL_REQUEST, &["lint"], &["ci"]);
    service.tick(after(40)).await;
    assert!(futures_util::poll!(reporter.as_mut()).is_pending());

    let not_git = Some(wire::BranchPullRequest::new(
        None,
        wire::BranchLookup::NotGit,
        None,
    ));
    let pending = (wire::PullRequestRollup::Pending, "2026-11-22T00:00:00Z");
    let failing = (wire::PullRequestRollup::Failing, "2026-11-22T00:01:00Z");
    assert_eq!(
        (quiet_reads, sent(&session)),
        (
            1,
            vec![
                wire::SessionPullRequests::new(None, vec![linked(None)]),
                wire::SessionPullRequests::new(not_git.clone(), vec![linked(Some(pending))]),
                wire::SessionPullRequests::new(not_git, vec![linked(Some(failing))]),
            ]
        )
    );
}

// Covers: a merge that may finish a session that is not loaded tells those who
// follow the jobs to list the sessions again, and a poll that reads the same
// pull request again does not. Otherwise such a client shows the session as
// active until something else makes it list.
// Owner: daemon session pull requests.
#[tokio::test]
async fn a_merge_of_a_session_not_loaded_has_the_list_read_again() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let forge = ScriptedForge::new();
    let sessions = daemon_sessions(&home, &forge);
    let children = RemoteChildren::load(home.path());
    sessions.list_remote_children(children.clone());
    let told = children.changes();
    let after = |minutes: u64| NOW + minutes * 60_000;
    let service = sessions.pull_requests.service();
    let inbox = sessions
        .pull_requests
        .inbox(&rho_sdk::SessionId::new(), root.path());
    forge.set_open(TEST_PULL_REQUEST, &[], &[]);
    let linked = inbox.link(TEST_PULL_REQUEST, LinkOrigin::Agent, NOW);
    linked.await.unwrap();
    service.tick(after(6)).await;

    let reporter = sessions.report_pull_requests(|| NOW);
    tokio::pin!(reporter);
    assert!(futures_util::poll!(reporter.as_mut()).is_pending());
    forge.take_asked();
    service.tick(after(12)).await;
    let read_again = forge.take_asked().len();
    assert!(futures_util::poll!(reporter.as_mut()).is_pending());
    assert_eq!((read_again, told.has_changed().unwrap()), (1, false));

    forge.set_merged(TEST_PULL_REQUEST);
    service.tick(after(18)).await;
    assert!(futures_util::poll!(reporter.as_mut()).is_pending());
    assert!(told.has_changed().unwrap());
}

/// What a case's session works in.
enum Workspace {
    /// A plain directory.
    Plain,
    /// A repository with its head detached, whose `origin` is acme/widgets
    /// on github.com.
    DetachedOnGithub,
}

// Covers: a client shows a linked pull request by the text that linked it,
// resolved the same way in the session's workspace, a detached head's
// included: `#N` names a PR in the origin's repository whatever is checked
// out. Otherwise a panel that just linked `#12` cannot show it.
// Owner: daemon session pull requests.
#[tokio::test]
async fn a_linked_pull_request_shows_by_the_text_that_linked_it() {
    let cases = [
        (
            "a plain workspace, by owner/name#N",
            Workspace::Plain,
            TEST_PULL_REQUEST,
        ),
        (
            "a detached head whose origin is on github.com, by #N",
            Workspace::DetachedOnGithub,
            "#12",
        ),
    ];
    for (name, workspace, text) in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        match workspace {
            Workspace::Plain => {}
            Workspace::DetachedOnGithub => {
                git(root.path(), &["init", "--quiet", "--initial-branch=main"]);
                git(
                    root.path(),
                    &["commit", "--quiet", "--allow-empty", "-m", "base"],
                );
                git(root.path(), &["checkout", "--quiet", "--detach"]);
                let origin = "git@github.com:acme/widgets.git";
                git(root.path(), &["remote", "add", "origin", origin]);
            }
        }
        let forge = ScriptedForge::new();
        forge.set_open(TEST_PULL_REQUEST, &[], &[]);
        let sessions = daemon_sessions(&home, &forge);
        let session = load(&sessions, &root, Load::Saved).await;
        let id = session_to_wire(session.id.clone());

        let link = wire::SessionPullRequestLinkParams::new(id.clone(), text);
        let linked = sessions.pull_request_link(link, NOW).await.unwrap();
        let target = PullRequestTarget::Linked {
            pull_request: text.into(),
        };
        let show = wire::SessionPullRequestShowParams::new(id, target);
        let shown = sessions.pull_request_show(show, NOW).await;

        let pr = wire::PullRequestId::new("github.com", "acme", "widgets", 12);
        assert_eq!(
            (
                linked.pull_request,
                shown.map(|shown| shown.detail.map(|detail| detail.summary.id)),
            ),
            (pr.clone(), Ok(Some(pr))),
            "{name}"
        );
    }
}

// Covers: an edit of `[forges]` in config.toml reaches the running daemon's
// registry without a restart, a host's removal included, while a file that
// does not load keeps the entries it had.
// Owner: daemon wiring
#[tokio::test]
async fn an_edit_of_the_forges_applies_without_a_restart() {
    let home = TempDir::new().unwrap();
    let sessions = daemon_sessions(&home, &ScriptedForge::new());
    let config = home.path().join("config.toml");
    let trusted = || async {
        let trusted = sessions.forges().trusted().await;
        trusted
            .into_iter()
            .map(|served| served.host)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        trusted().await,
        [
            "codeberg.org",
            "git.cafe",
            "gitea.com",
            "github.com",
            "gitlab.com"
        ]
    );

    std::fs::write(&config, "[forges.\"ghe.example.com\"]\ngh = \"gh\"\n").unwrap();
    assert_eq!(
        trusted().await,
        [
            "codeberg.org",
            "git.cafe",
            "gitea.com",
            "github.com",
            "gitlab.com",
            "ghe.example.com"
        ]
    );

    std::fs::write(&config, "[forges.\"https://broken\"]\n").unwrap();
    assert_eq!(
        trusted().await,
        [
            "codeberg.org",
            "git.cafe",
            "gitea.com",
            "github.com",
            "gitlab.com",
            "ghe.example.com"
        ]
    );

    std::fs::write(&config, "").unwrap();
    assert_eq!(
        trusted().await,
        [
            "codeberg.org",
            "git.cafe",
            "gitea.com",
            "github.com",
            "gitlab.com"
        ]
    );
}

// Covers: while an adapter hangs, a link and an unlink that wait for it
// hold up no other request on their session, such as its delete; and once
// it answers, they save no record for the session deleted meanwhile.
// Owner: daemon session pull requests.
#[cfg(unix)]
#[tokio::test]
async fn a_hanging_adapter_holds_up_no_other_request_on_the_session() {
    use std::{
        fs::OpenOptions,
        io::{Read as _, Write as _},
    };

    /// Bounds each wait on an explicit signal; never the way a test syncs.
    const TRIPWIRE: std::time::Duration = std::time::Duration::from_secs(30);

    let Some(home) = super::super::test_sessions::isolated_delete_home() else {
        return;
    };
    let root = TempDir::new().unwrap();
    let pipe = |name: &str| {
        let path = root.path().join(name);
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.unwrap().success());
        // Open to write too, so it never reads as ended between two writers.
        let mut both = OpenOptions::new();
        both.read(true).write(true).open(path).unwrap()
    };
    let (mut started, mut go) = (pipe("started"), pipe("go"));
    let dir = root.path().display();
    let adapter = root.path().join("adapter");
    rho_tui_pty::write_program(
        &adapter,
        &format!(
            "#!/bin/sh\ncat > /dev/null\necho > '{dir}/started'\nread -r go < '{dir}/go'\necho '{{\"protocol\":1,\"name\":\"Slow\"}}'\n"
        ),
    );
    let entry = format!("[forges.\"git.example.com\"]\ncommand = [{adapter:?}]\n");
    std::fs::write(home.join("config.toml"), entry).unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::new(jobs, &home, scripted(ScriptedForge::new()));
    let session = load(&sessions, &root, Load::Saved).await;
    let id = session_to_wire(session.id.clone());

    let link = wire::SessionPullRequestLinkParams::new(id.clone(), TEST_PULL_REQUEST);
    let unlink = wire::SessionPullRequestUnlinkParams::new(id.clone(), TEST_PULL_REQUEST);
    // A thread of its own, which a failed test doesn't wait for.
    let (both_wait, waiting) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        started.read_exact(&mut [0; 2]).unwrap();
        both_wait.send(()).unwrap();
    });
    let delete = async {
        waiting.await.unwrap();
        let deleted = sessions.delete(wire::SessionDeleteParams {
            session: id,
            unless_attached: true,
            work: wire::DeleteWork::Refuse,
        });
        deleted.await.unwrap();
        go.write_all(b"\n\n").unwrap();
    };
    let (linked, unlinked, ()) = tokio::time::timeout(TRIPWIRE, async {
        tokio::join!(
            sessions.pull_request_link(link, NOW),
            sessions.pull_request_unlink(unlink, NOW),
            delete
        )
    })
    .await
    .expect("the delete doesn't wait for the adapter");

    let not_found = Err(Some(wire::ErrorCode::SessionNotFound));
    assert_eq!(
        (
            linked.map(drop).map_err(|error| error.error_code()),
            unlinked.map(drop).map_err(|error| error.error_code()),
        ),
        (not_found, not_found)
    );
    let view = sessions.pull_requests.service().view(&session.id, NOW);
    assert_eq!(view.linked, []);
}

// Covers: a pull request on an adapter's host, unchanged for a day and read
// 10 minutes ago, waits for its hour, but is read at once when a client
// attaches to its session or observes it, and when its session watches it.
// Owner: daemon session pull requests.
#[cfg(unix)]
#[tokio::test]
async fn a_look_at_a_session_reads_its_unchanged_pull_requests_at_once() {
    /// Bounds the wait for a read. Shorter than the poll loop's period, so a
    /// read that waits for it fails.
    const TRIPWIRE: std::time::Duration = std::time::Duration::from_secs(30);

    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (adapter, runs) = (root.path().join("adapter"), root.path().join("runs"));
    let script = r#"#!/bin/sh
number=$(sed 's/.*"number":\([0-9]*\).*/\1/')
for verb; do :; done
if [ $verb = describe ]; then echo '{"protocol":1,"name":"Fake"}'; exit; fi
echo $number >> RUNS
echo '{"repo":{"owner":"acme","name":"widgets"},"number":'$number',"title":"Widgets","url":"https://git.example.com/acme/widgets/pulls/'$number'","state":"open","updated_at":"2020-01-01T00:00:00Z"}'
"#;
    let script = script.replace("RUNS", runs.to_str().unwrap());
    rho_tui_pty::write_program(&adapter, &script);
    let entry = format!("[forges.\"git.example.com\"]\ncommand = [{adapter:?}]\n");
    std::fs::write(home.path().join("config.toml"), entry).unwrap();
    let sessions = daemon_sessions(&home, &ScriptedForge::new());
    let service = sessions.pull_requests.service();
    let read = || {
        let runs = std::fs::read_to_string(&runs).unwrap();
        let mut runs: Vec<u32> = runs.lines().map(|run| run.parse().unwrap()).collect();
        runs.sort_unstable();
        runs
    };
    let now = unix_ms();
    let before = now - 10 * 60_000;
    let url = |number: u32| format!("https://git.example.com/acme/widgets/pulls/{number}");
    let mut opened = Vec::new();
    for number in 1..=3 {
        let session = load(&sessions, &root, Load::Saved).await;
        let inbox = sessions.pull_requests.inbox(&session.id, root.path());
        let url = url(number);
        let link = inbox.link(&url, LinkOrigin::User, before);
        link.await.unwrap();
        opened.push((session_to_wire(session.id.clone()), inbox));
    }
    service.tick(before).await;
    service.tick(now).await;
    assert_eq!(read(), [1, 2, 3], "none again after 10 minutes");

    let look = async {
        let attach = wire::SessionAttachParams {
            session: opened[0].0.clone(),
            environment: Default::default(),
            setup: Default::default(),
            after: None,
        };
        let _attached = Box::pin(sessions.attach(attach.into())).await.unwrap();
        let observe = wire::SessionObserveParams {
            session: opened[1].0.clone(),
            after: None,
        };
        let _observed = sessions.observe(observe.into()).await.unwrap();
        loop {
            let changed = service.changes();
            if read() == [1, 1, 2, 2, 3] {
                break;
            }
            changed.await;
        }
    };
    tokio::select! {
        looked = tokio::time::timeout(TRIPWIRE, look) => looked.expect("both are read again"),
        () = service.run(std::future::pending(), unix_ms) => unreachable!("it runs until stopped"),
    }

    opened[2].1.watch(&url(3), now).await.unwrap();
    assert_eq!(read(), [1, 1, 2, 2, 3, 3], "the watch reads its own");
}

// Covers: a list still looking at its sessions' folders when the daemon
// stops is refused at once, so the looks of many sessions don't hold up the
// stop. Owner: daemon session pull requests.
#[tokio::test]
async fn a_stop_ends_a_list_under_way() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = daemon_sessions(&home, &ScriptedForge::new());
    let session = load(&sessions, &root, Load::Saved).await;
    let list = wire::SessionPullRequestListParams::new(vec![session_to_wire(session.id.clone())]);

    let (listed, ()) = tokio::join!(
        // First, so it waits for its look as the stop begins.
        sessions.pull_request_list(list, NOW),
        async { sessions.begin_stop(wire::DetachReason::Restarting) },
    );

    assert_eq!(
        listed.unwrap_err().error_code(),
        Some(wire::ErrorCode::DaemonStopping)
    );
}

// Covers: a session in a folder that holds repositories lists the one on
// a branch by its absolute folder, as `rho/git/repos` names it, with the
// pull request a poll's lookup finds, and links none; a show by that
// folder answers its detail, and one by a folder it does not follow is
// refused. Otherwise a client can name no repository's pull request, or a
// merge in one marks every session in the folder done.
// Owner: daemon session pull requests.
#[tokio::test]
async fn a_session_in_a_folder_of_repositories_shows_each_by_its_folder() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let forge = ScriptedForge::new();
    let sessions = daemon_sessions(&home, &forge);
    let session = load(&sessions, &root, Load::Saved).await;
    let app = session.workspace.join("app");
    std::fs::create_dir(&app).unwrap();
    git(&app, &["init", "--quiet", "--initial-branch=feature"]);
    let origin = "git@github.com:acme/widgets.git";
    git(&app, &["remote", "add", "origin", origin]);
    forge.set_open(TEST_PULL_REQUEST, &[], &[]);
    forge.set_branch(TEST_PULL_REQUEST, "feature");
    let id = session_to_wire(session.id.clone());
    let list = wire::SessionPullRequestListParams::new(vec![id.clone()]);

    sessions.pull_request_list(list.clone(), NOW).await.unwrap();
    sessions.pull_requests.service().tick(NOW).await;
    let listed = sessions.pull_request_list(list, NOW).await.unwrap();
    let show = |folder: &std::path::Path| {
        let folder = wire::HostPath::new(folder.to_str().unwrap());
        let target = PullRequestTarget::Repo { folder };
        sessions.pull_request_show(
            wire::SessionPullRequestShowParams::new(id.clone(), target),
            NOW,
        )
    };
    let shown = show(&app)
        .await
        .unwrap()
        .detail
        .map(|detail| detail.summary.id.number);
    let refused = show(&session.workspace.join("notes"))
        .await
        .unwrap_err()
        .code;

    let pull_requests = &listed.sessions[0].pull_requests;
    let repos: Vec<(&str, Option<u32>)> = pull_requests
        .repos
        .iter()
        .map(|repo| {
            let number = match &repo.branch.lookup {
                wire::BranchLookup::Found { pull_request } => Some(pull_request.id.number),
                _ => None,
            };
            (repo.folder.as_str(), number)
        })
        .collect();
    assert_eq!(
        (repos, pull_requests.linked.len(), shown, refused),
        (
            vec![(app.to_str().unwrap(), Some(12))],
            0,
            Some(12),
            wire::ErrorCode::InvalidParams.code(),
        )
    );
}

// Covers: the pull request of each repository's branch in a folder of
// worktrees rho made for a session is linked to it, as a single worktree's
// is, and only once all of them merged has its work merged. Otherwise such a
// session is never marked done, or is with half of its work open.
// Owner: daemon session pull requests.
#[tokio::test]
async fn a_folder_of_its_own_worktrees_links_the_pull_request_of_each() {
    const OTHER_PULL_REQUEST: &str = "acme/gadgets#7";
    // Past the list's 5-minute cadence, so each list reads again.
    const LATER: u64 = 6 * 60 * 1000;
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let forge = ScriptedForge::new();
    let sessions = daemon_sessions(&home, &forge);
    let session = load(&sessions, &root, Load::WakingInOwnWorktree).await;
    for (name, pull_request) in [
        ("widgets", TEST_PULL_REQUEST),
        ("gadgets", OTHER_PULL_REQUEST),
    ] {
        let repository = session.workspace.join(name);
        std::fs::create_dir(&repository).unwrap();
        git(&repository, &["init", "--quiet", "--initial-branch=made"]);
        let origin = format!("git@github.com:acme/{name}.git");
        git(&repository, &["remote", "add", "origin", &origin]);
        forge.set_open(pull_request, &[], &[]);
        forge.set_branch(pull_request, "made");
    }
    let service = sessions.pull_requests.service();
    let id = session_to_wire(session.id.clone());
    let list_and_poll = async |now: u64| {
        let list = wire::SessionPullRequestListParams::new(vec![id.clone()]);
        sessions.pull_request_list(list, now).await.unwrap();
        service.tick(now).await;
        service.standing(&session.id).all_merged_at.is_some()
    };

    let mut merged = vec![list_and_poll(NOW).await];
    let mut linked: Vec<_> = service
        .view(&session.id, NOW)
        .linked
        .into_iter()
        .map(|linked| (linked.id.number, linked.origin))
        .collect();
    linked.sort_by_key(|(number, _)| *number);
    for (nth, pull_request) in (1..).zip([OTHER_PULL_REQUEST, TEST_PULL_REQUEST]) {
        forge.set_merged(pull_request);
        merged.push(list_and_poll(NOW + nth * LATER).await);
    }

    let branch = wire::PullRequestLinkOrigin::Branch;
    assert_eq!(
        (linked, merged),
        (vec![(7, branch), (12, branch)], vec![false, false, true])
    );
}

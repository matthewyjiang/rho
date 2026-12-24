//! A session's pull requests over the daemon's socket, through the real
//! binary: a client links one, shows it, lists it, and unlinks it, and an
//! attached client hears each change. The daemon reads GitHub with the `gh`
//! on its own `PATH`, here a script that answers with a captured read.

use std::{os::unix::fs::PermissionsExt, process::Command};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        SessionPullRequestLink, SessionPullRequestList, SessionPullRequestShow,
        SessionPullRequestUnlink,
    },
    BranchLookup, BranchPullRequest, ListedSessionPullRequests, PullRequestId, PullRequestTarget,
    SessionEvent, SessionPullRequestLinkParams, SessionPullRequestListParams,
    SessionPullRequestListResponse, SessionPullRequestShowParams, SessionPullRequestUnlinkParams,
    SessionPullRequests,
};

use super::sessions::{Follower, Sandbox};

/// The pull request the captured read is of.
const PULL_REQUEST: &str = "cli/cli#14578";

/// A detail read of [`PULL_REQUEST`] as `gh api graphql` printed it, its
/// one repository aliased `r0` and the pull request `p0`: the query the
/// daemon builds to read one pull request's detail.
const CAPTURED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/app/pull_requests/fixtures/gh_conversation.json"
);

/// A detail read, as [`CAPTURED`] is, of [`OPEN_PULL_REQUEST`], which is
/// open with its checks running.
const CAPTURED_OPEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/app/pull_requests/fixtures/gh_checks_running.json"
);

/// The pull request [`CAPTURED_OPEN`] is of.
pub(super) const OPEN_PULL_REQUEST: &str = "https://github.com/matthewyjiang/rho-ui/pull/105";

/// What a sandbox's `gh` answers of [`OPEN_PULL_REQUEST`], which a test
/// changes while daemons run.
pub(super) struct FakeGitHub(String);

impl FakeGitHub {
    /// The pull request with its checks running, as [`CAPTURED_OPEN`].
    pub(super) fn checks_running(sandbox: &Sandbox) -> Self {
        let answer = sandbox.isolated.rho_home().join("gh-answer.json");
        std::fs::copy(CAPTURED_OPEN, &answer).unwrap();
        Self(answer.to_str().unwrap().to_owned())
    }

    /// The file with the answer, for [`rho_reading_github`].
    pub(super) fn answer(&self) -> &str {
        &self.0
    }

    /// One of its running checks failed.
    pub(super) fn fail_a_check(&self) {
        let running = r#""status": "IN_PROGRESS",
            "conclusion": null"#;
        let failed = r#""status": "COMPLETED",
            "conclusion": "FAILURE""#;
        let answer = std::fs::read_to_string(&self.0).unwrap();
        assert!(answer.contains(running), "a check runs");
        // Whole at once: the daemon may read it meanwhile.
        let next = format!("{}.next", self.0);
        std::fs::write(&next, answer.replacen(running, failed, 1)).unwrap();
        std::fs::rename(next, &self.0).unwrap();
    }
}

/// `rho` in `sandbox` with the fixture provider in `mode`, as
/// [`Sandbox::rho`], whose `PATH` leads with a `gh` that answers every read
/// with `captured`, under the alias it is asked: `p0` for a detail read,
/// else `l0`, which a summary read of the one linked pull request asks and
/// which the same object answers, a detail holding every field of a
/// summary. So a poll that reads the link between a test's requests, as
/// one 15 s after a show's read may, reads it as the show did, however slow
/// the run.
pub(super) fn rho_reading_github(sandbox: &Sandbox, mode: &str, captured: &str) -> Command {
    let bin = sandbox.isolated.rho_home().join("fake-gh-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let gh = bin.join("gh");
    let script = format!(
        "#!/bin/sh\n\
         case \"$*\" in\n\
         *'p0: pullRequest'*) cat '{captured}' ;;\n\
         *) sed 's/\"p0\":/\"l0\":/' '{captured}' ;;\n\
         esac\n"
    );
    std::fs::write(&gh, script).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut command = sandbox.rho(mode);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    command.env("PATH", path);
    command
}

/// Whether an event carries the session's pull requests, as `done` wants
/// them.
fn carrying(done: impl Fn(&SessionPullRequests) -> bool) -> impl Fn(&SessionEvent) -> bool {
    move |event| matches!(event, SessionEvent::PullRequests { pull_requests } if done(pull_requests))
}

// Covers: the daemon serves a client's link, show, list and unlink of a
// session's pull request: the link is saved under the rho home, the show
// reads the pull request through `gh` before it answers, the list carries
// that read and the workspace's checkout, the unlink deletes the record,
// and an attached client hears each change as a `pull_requests` event.
// Owner: CLI process (daemon protocol).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_links_shows_lists_and_unlinks_a_pull_request() {
    let sandbox = Sandbox::new();
    let command = rho_reading_github(&sandbox, "fixed", CAPTURED);
    let (_daemon, client) = sandbox.spawn_daemon(command, &[]).await;
    let session = sandbox.new_session(&client).await;
    let (mut follower, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    let record = sandbox
        .isolated
        .rho_home()
        .join("daemon")
        .join("pull-requests")
        .join(format!("{}.json", session.as_str()));
    let list = async || {
        let params = SessionPullRequestListParams::new(vec![session.clone()]);
        client
            .request::<SessionPullRequestList>(&params)
            .await
            .unwrap()
    };

    let linked = client
        .request::<SessionPullRequestLink>(&SessionPullRequestLinkParams::new(
            session.clone(),
            PULL_REQUEST,
        ))
        .await
        .unwrap();
    follower
        .read_until(carrying(|set| set.linked.len() == 1))
        .await;
    let saved = record.exists();

    let target = PullRequestTarget::Linked {
        pull_request: PULL_REQUEST.into(),
    };
    let shown = client
        .request::<SessionPullRequestShow>(&SessionPullRequestShowParams::new(
            session.clone(),
            target,
        ))
        .await
        .unwrap();
    follower
        .read_until(carrying(|set| {
            set.linked.iter().any(|link| link.summary.is_some())
        }))
        .await;
    let listed = list().await;

    let unlinked = client
        .request::<SessionPullRequestUnlink>(&SessionPullRequestUnlinkParams::new(
            session.clone(),
            PULL_REQUEST,
        ))
        .await
        .unwrap();
    follower
        .read_until(carrying(|set| set.linked.is_empty()))
        .await;
    let listed_after = list().await;

    let id = PullRequestId::new("github.com", "cli", "cli", 14578);
    let detail = shown.detail.expect("the show read the pull request");
    let not_git = Some(BranchPullRequest::new(None, BranchLookup::NotGit, None));
    let [mut link] = <[_; 1]>::try_from(linked.pull_requests.linked.clone()).unwrap();
    let read_before = link.summary.clone();
    link.summary = Some(detail.summary.clone());
    let listed_as = |links| {
        SessionPullRequestListResponse::new(vec![ListedSessionPullRequests::new(
            session.clone(),
            SessionPullRequests::new(not_git.clone(), links),
        )])
    };
    assert_eq!(
        (
            (linked.pull_request, read_before, saved),
            detail.summary.id.clone(),
            listed,
            (unlinked.pull_requests.linked, record.exists()),
            listed_after,
        ),
        (
            (id.clone(), None, true),
            id,
            listed_as(vec![link]),
            (Vec::new(), false),
            listed_as(Vec::new()),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

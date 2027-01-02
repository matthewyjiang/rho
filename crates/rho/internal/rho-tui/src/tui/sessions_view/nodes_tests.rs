use std::{collections::HashMap, path::PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{
    Ask, BranchLookup, BranchPullRequest, DetailedSessionSummary, InputAsker, InputRequest,
    InputRequestId, JobId, JobKind, JobLive, JobState, JobSummary, LinkedPullRequest, ModelRef,
    PromptedBy, PullRequestId, PullRequestLinkOrigin, PullRequestRollup, PullRequestState,
    PullRequestSummary, SessionId, SessionPullRequests, SessionSeen, SessionSummary,
};

use super::{super::Scope, nodes, Sources};

/// Session `id`'s job, started by `starter`'s, whose turn is in `state` or
/// ended so unseen, last changed at `updated_at` and titled by its id.
pub(in crate::tui::sessions_view) fn job(
    id: &str,
    starter: Option<&str>,
    state: JobState,
    updated_at: u64,
) -> JobSummary {
    let asks = state == JobState::WaitingForInput;
    JobSummary {
        id: JobId::new(id),
        kind: JobKind::Session,
        state,
        workspace: PathBuf::from("/work/parcel"),
        parent: starter.map(JobId::new),
        parent_address: None,
        started_by_machine: None,
        session: Some(SessionId::new(id)),
        run: None,
        workflow_run: None,
        result_pending: false,
        created_at: 0,
        updated_at,
        error: None,
        queue: None,
        live: Some(JobLive {
            background: Vec::new(),
            title: Some(id.to_owned()),
            model: ModelRef {
                provider: "xai".into(),
                model: "grok-fixture".into(),
            },
            turn_elapsed_ms: None,
            usage: None,
            activity: None,
            inputs: asks
                .then_some(InputRequest {
                    id: InputRequestId(1),
                    ask: Ask::Unknown,
                    tool_call: None,
                    timeout: None,
                    asker: InputAsker::Turn,
                    subagent: None,
                    told_starter: false,
                    held_by: None,
                })
                .into_iter()
                .collect(),
        }),
        grant: None,
        grant_limit: None,
        worktree: None,
        worktree_stale: false,
        child: None,
        seen: SessionSeen::new(state.ended().then_some(updated_at * 1000), None),
        prompted_by: Some(PromptedBy::Person),
        waiting: None,
        agent: None,
        engine: None,
        title: None,
        bot_channel: None,
    }
}

/// Session `id` as saved in `/work/<folder>`, its last turn ended `seen` or
/// not.
fn saved(id: &str, folder: &str, seen: SessionSeen) -> DetailedSessionSummary {
    let summary = SessionSummary {
        session: SessionId::new(id),
        cwd: PathBuf::from("/work").join(folder),
        added_dirs: Vec::new(),
        title: Some(format!("saved {id}")),
        first_user_message: None,
        last_user_message: None,
        updated_at: 1,
    };
    DetailedSessionSummary::new(summary, None, None, None).with_seen(seen)
}

fn pull_request(number: u32, state: PullRequestState) -> PullRequestSummary {
    PullRequestSummary::new(
        PullRequestId::new("github.com", "o", "r", number),
        "",
        "",
        state,
        PullRequestRollup::Passing,
        "",
        "",
    )
}

/// A set with the branch's pull request 1, open.
fn on_branch() -> SessionPullRequests {
    let lookup = BranchLookup::Found {
        pull_request: Box::new(pull_request(1, PullRequestState::Open)),
    };
    SessionPullRequests::new(
        Some(BranchPullRequest::new(Some("topic".into()), lookup, None)),
        Vec::new(),
    )
}

/// A set with pull request 2 linked and watched.
fn watching(state: PullRequestState) -> SessionPullRequests {
    let pull_request = pull_request(2, state);
    let mut link =
        LinkedPullRequest::new(pull_request.id.clone(), "", PullRequestLinkOrigin::Agent, 0);
    link.watched = true;
    link.summary = Some(pull_request);
    SessionPullRequests::new(None, vec![link])
}

// Covers: a saved session and its job are one entry, titled and in the state
// the job says; one the daemon has not loaded is done while its saved mark
// is unseen; at rest or woken by the news it watches an open pull request,
// but a turn the person prompted ends as done; and a branch's pull request
// is named by the newest session of its folder alone.
// Owner: how the list joins what the daemon says, pure
#[test]
fn what_the_daemon_says_of_a_session_is_one_entry() {
    let ended = SessionSeen::new(Some(1000), None);
    let quiet = SessionSeen::default();
    let mut woken = job("woken", None, JobState::Completed, 3);
    woken.prompted_by = None;
    let jobs = [
        job("loaded", None, JobState::Running, 2),
        woken,
        job("asked", None, JobState::Completed, 4),
    ];
    let saved = [
        saved("loaded", "a", quiet),
        saved("ended", "b", ended),
        saved("woken", "c", quiet),
        saved("asked", "d", quiet),
        saved("rests", "e", quiet),
        saved("merged", "f", quiet),
        saved("newest", "g", quiet),
        saved("older", "g", quiet),
    ];
    let open = watching(PullRequestState::Open);
    let pull_requests = HashMap::from(
        [
            ("woken", open.clone()),
            ("asked", open.clone()),
            ("rests", open),
            ("merged", watching(PullRequestState::Merged)),
            ("newest", on_branch()),
            ("older", on_branch()),
        ]
        .map(|(id, set)| (SessionId::new(id), set)),
    );

    let entries: Vec<String> = nodes(&Sources {
        scope: &Scope::All,
        jobs: &jobs,
        saved: &saved,
        pull_requests: &pull_requests,
        followed: None,
    })
    .iter()
    .map(|node| {
        let number = node.pull_request_number();
        format!("{}|{}|{number}", node.title, node.state.label())
    })
    .collect();

    assert_eq!(
        entries,
        [
            "loaded|working|",
            "saved ended|done|",
            "woken|watching|#2",
            "asked|done|#2",
            "saved rests|watching|#2",
            "saved merged||#2",
            "saved newest||#1",
            "saved older||",
        ]
    );
}

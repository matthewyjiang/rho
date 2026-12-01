use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, ContentBlock, MessageId};
use rho_sdk::SessionId;
use tokio::sync::watch;

use super::{ChildFeeds, Listed, Runs, KEPT_STREAM_BYTES};
use crate::app::{daemon_host::jobs::JobState, subagent_pool::RunSession};

fn options() -> wire::SessionOptions {
    wire::SessionOptions {
        model: wire::ModelOptions {
            current: wire::ModelRef {
                provider: "antigravity".into(),
                model: "default".into(),
            },
            auth: "antigravity".into(),
            available: Vec::new(),
        },
        reasoning: None,
        fast_mode: None,
        permission_mode: wire::PermissionModeOptions {
            current: wire::PermissionMode::Bypass,
            available: Vec::new(),
        },
        commands: Vec::new(),
        added_dirs: Vec::new(),
    }
}

// Covers: once a run ends, an external run's stream, which nothing else
// holds, stays listed and replays what the run showed; a Rho run's leaves
// the list, as an observe reads its session's file.
#[test]
fn an_ended_external_runs_stream_stays_listed() {
    let replayed = |session: fn(SessionId) -> RunSession| {
        let feeds = ChildFeeds::default();
        let id = SessionId::new();
        let stream = feeds.list(
            session(id.clone()),
            /*owner*/ None,
            PathBuf::from("/work"),
            &JobState::Running,
        );
        stream.open(options(), "worker".into());
        stream.publish([wire::SessionEvent::UserMessage {
            message: MessageId::new("m0"),
            content: vec![ContentBlock::Text { text: "Go.".into() }],
            steer: None,
        }]);
        drop(stream);
        feeds
            .attach(&id, /*after*/ None)
            .map(|(response, _)| response.replay_events > 0)
    };

    assert_eq!(
        [replayed(RunSession::Followed), replayed(RunSession::Saved)],
        [Some(true), None]
    );
}

// Covers: the kept streams of ended runs drop the oldest once together
// they hold more than their budget.
#[test]
fn kept_streams_past_their_budget_drop_the_oldest() {
    let mut runs = Runs::default();
    let sessions = [(); 4].map(|()| SessionId::new());
    let third_of_budget = KEPT_STREAM_BYTES / 3;
    // Three thirds fit, rounded down; the fourth's last byte does not.
    for (session, bytes) in sessions.iter().zip([
        third_of_budget,
        third_of_budget,
        third_of_budget,
        KEPT_STREAM_BYTES - 3 * third_of_budget + 1,
    ]) {
        runs.listed.insert(
            session.clone(),
            Listed {
                workspace: PathBuf::from("/work"),
                feed: watch::channel(None).1,
                owner: None,
            },
        );
        runs.keep(session.clone(), bytes);
    }

    assert_eq!(
        sessions
            .each_ref()
            .map(|session| runs.listed.contains_key(session)),
        [false, true, true, true]
    );
}

// Covers: forgetting a deleted session's runs takes off the list the kept
// streams of its ended external runs and the streams of those still under
// way, which are not kept once they end; other sessions' runs stay.
#[test]
fn a_deleted_sessions_runs_are_not_kept() {
    let feeds = ChildFeeds::default();
    let [deleted, other] = [SessionId::new(), SessionId::new()];
    let run = |owner: &SessionId| {
        let id = SessionId::new();
        let stream = feeds.list(
            RunSession::Followed(id.clone()),
            Some(owner.clone()),
            PathBuf::from("/work"),
            &JobState::Running,
        );
        stream.open(options(), "worker".into());
        (id, stream)
    };
    let (ended, stream) = run(&deleted);
    drop(stream);
    let (running, stream) = run(&deleted);
    let (others, other_stream) = run(&other);
    drop(other_stream);

    feeds.forget(std::slice::from_ref(&deleted));
    // Its run ends after the delete.
    drop(stream);

    assert_eq!(
        [&ended, &running, &others].map(|session| feeds.attach(session, /*after*/ None).is_some()),
        [false, false, true]
    );
}

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, ContentBlock, MessageId};
use rho_sdk::SessionId;
use tokio::sync::watch;

use super::{ChildFeeds, Listed, Runs, KEPT_STREAM_BYTES};
use crate::app::{daemon_host::jobs::JobState, subagent_pool::RunTranscript};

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
    let replayed = |transcript: RunTranscript| {
        let feeds = ChildFeeds::default();
        let session = SessionId::new();
        let stream = feeds.list(
            session.clone(),
            PathBuf::from("/work"),
            &JobState::Running,
            transcript,
        );
        stream.open(options(), "worker".into());
        stream.publish([wire::SessionEvent::UserMessage {
            message: MessageId::new("m0"),
            content: vec![ContentBlock::Text { text: "Go.".into() }],
            steer: None,
        }]);
        drop(stream);
        feeds
            .attach(&session, /*after*/ None)
            .map(|(response, _)| response.replay_events > 0)
    };

    assert_eq!(
        [
            replayed(RunTranscript::Followed),
            replayed(RunTranscript::SessionFile)
        ],
        [Some(true), None]
    );
}

// Covers: the kept streams of ended runs drop the oldest once together
// they hold more than their budget, and a run listed again is no longer
// counted as kept.
#[test]
fn kept_streams_past_their_budget_drop_the_oldest() {
    let mut runs = Runs::default();
    let listed = || Listed {
        workspace: PathBuf::from("/work"),
        feed: watch::channel(None).1,
    };
    let [first, second, third] = [SessionId::new(), SessionId::new(), SessionId::new()];
    let third_of_budget = KEPT_STREAM_BYTES / 3;
    for session in [&first, &second, &third] {
        runs.insert(session.clone(), listed());
        runs.keep(session.clone(), third_of_budget);
    }
    // Listed again, as a workflow node that runs again is: it stops
    // counting, so one more just fits.
    runs.insert(second.clone(), listed());
    let fourth = SessionId::new();
    runs.insert(fourth.clone(), listed());
    runs.keep(fourth.clone(), third_of_budget + 1);
    let mut kept = runs.kept.iter().map(|(session, _)| session.clone());
    let kept = [kept.next(), kept.next(), kept.next()];
    let one_more = SessionId::new();
    runs.insert(one_more.clone(), listed());
    runs.keep(one_more.clone(), 1);

    assert_eq!(
        (
            kept,
            [&first, &second, &third, &fourth, &one_more]
                .map(|session| runs.listed.contains_key(session)),
        ),
        (
            [
                Some(first.clone()),
                Some(third.clone()),
                Some(fourth.clone())
            ],
            [false, true, true, true, true]
        )
    );
}

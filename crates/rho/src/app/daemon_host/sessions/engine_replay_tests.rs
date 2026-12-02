use pretty_assertions::assert_eq;
use rho_protocol as wire;

use super::replay;
use crate::{
    app::daemon_host::jobs::{JobState, TurnEnd},
    run_artifacts::AttachmentEvent,
    subagent::{RunState, RunStatus},
};
use rho_protocol::display::{ToolCard, ToolCardStatus, ToolFamily, ToolHeader};

// Covers: a replayed external run ends as its job did while the daemon
// knows the job, else as its status says, and as interrupted when its
// status never ended, as when the daemon that ran it died mid-run.
// Owner: daemon session observe (engine replay).
#[test]
fn a_replayed_run_ends_as_its_job_or_status_did() {
    let ended = |state: RunState, job: Option<TurnEnd>| {
        let status = RunStatus {
            state,
            ..RunStatus::default()
        };
        replay(&status, &[], wire::PermissionMode::Bypass, job)
            .attach(/*after*/ None)
            .job
    };
    let shown = |end: TurnEnd| wire::JobState::from(&JobState::Ended(end));

    assert_eq!(
        [
            ended(RunState::Ok, /*job*/ None),
            ended(RunState::Stopped, /*job*/ None),
            ended(RunState::Running, /*job*/ None),
            ended(RunState::Stopped, Some(TurnEnd::Interrupted)),
        ],
        [
            shown(TurnEnd::Completed),
            shown(TurnEnd::Cancelled),
            shown(TurnEnd::Interrupted),
            shown(TurnEnd::Interrupted),
        ]
    );
}

// Covers: a replayed run whose journal ends mid-call, as when the daemon
// running it died, shows the call interrupted, while one whose journal
// records its end shows the call as that end closed it, with no update
// after.
// Owner: daemon session observe (engine replay).
#[test]
fn a_replay_closes_the_calls_a_cut_off_journal_left_running() {
    let calls = |end: Option<AttachmentEvent>| {
        let status = RunStatus {
            state: RunState::Running,
            ..RunStatus::default()
        };
        let card = ToolCard::new(
            ToolCardStatus::Running,
            ToolFamily::FileCommand,
            ToolHeader::shell("$", Some("cargo test".into())),
        );
        let events: Vec<_> = [
            AttachmentEvent::Prompt("Run the tests.".into()),
            AttachmentEvent::ToolStarted {
                key: Some("call-1".into()),
                card,
            },
        ]
        .into_iter()
        .chain(end)
        .collect();
        replay(
            &status,
            &events,
            wire::PermissionMode::Bypass,
            /*ended*/ None,
        )
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::ToolCall(update) => update.status,
            _ => None,
        })
        .collect::<Vec<_>>()
    };

    assert_eq!(
        [calls(/*end*/ None), calls(Some(AttachmentEvent::Completed))],
        [
            vec![wire::ToolStatus::InProgress, wire::ToolStatus::Cancelled],
            vec![wire::ToolStatus::InProgress, wire::ToolStatus::Completed],
        ]
    );
}

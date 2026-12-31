use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol as wire;
use rho_sdk::{model::Message, SessionId};

use super::{before_first_turn, replay};
use crate::app::daemon_host::{
    jobs::{JobId, JobRecord, JobState, TurnEnd, TurnRecord},
    sessions::feed::Feed,
};
use rho_other_agents::{
    run_artifacts::AttachmentEvent,
    subagent::{RunState, RunStatus},
};
use rho_protocol::display::{ToolCard, ToolCardStatus, ToolFamily, ToolHeader};
use rho_sessions::session::tree::{DisplayRowOrigin, NodeId, ProjectedMessage};

/// A session job whose last turn ended as `end`.
fn ended_job(end: TurnEnd) -> JobRecord {
    let mut job = JobRecord::new_session(JobId::generate(), "/work".into(), SessionId::new());
    job.state = JobState::Ended(end);
    job
}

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
        replay(
            &status,
            &[],
            &[],
            Path::new("/work"),
            wire::PermissionMode::Bypass,
            /*added_dirs*/ Vec::new(),
            job.map(ended_job).as_ref(),
        )
        .attach(crate::app::daemon_host::sessions::feed::ResumeFrom::default())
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

// Covers: a job whose last turn was cancelled before the agent's journal had
// anything of it does not close the journal's last turn, while the replay
// still ends as the job did.
// Owner: daemon session observe (engine replay).
#[test]
fn a_turn_the_journal_lacks_closes_no_saved_turn() {
    let mut job = ended_job(TurnEnd::Cancelled);
    job.turn = Some(TurnRecord::starting(/*key*/ None));
    let ends: Vec<_> = replay(
        &RunStatus {
            state: RunState::Stopped,
            ..RunStatus::default()
        },
        &[AttachmentEvent::Prompt("go on".into())],
        /*earlier*/ &[],
        Path::new("/work"),
        wire::PermissionMode::Bypass,
        /*added_dirs*/ Vec::new(),
        Some(&job),
    )
    .buffered_for_tests()
    .into_iter()
    .filter_map(|event| match event {
        wire::SessionEvent::PastTurnEnd { .. } => Some("past turn end"),
        wire::SessionEvent::TurnEnded { .. } => Some("turn ended"),
        _ => None,
    })
    .collect();

    assert_eq!(ends, ["turn ended"]);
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
            /*earlier*/ &[],
            Path::new("/work"),
            wire::PermissionMode::Bypass,
            /*added_dirs*/ Vec::new(),
            /*job*/ None,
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

// Covers: a replayed journal shows what a served call showed besides its
// card as it went out live, but for the terminal of the process a served
// `process` start ran, which ended with the load that ran it: a Rho
// session's replay shows a process's terminal only while it runs.
// Kills: `publish_journal` without `without_terminals` (a client follows a
// terminal whose process is gone).
// Owner: daemon session observe (engine replay).
#[test]
fn a_replayed_journal_shows_no_terminal_of_a_served_process() {
    let status = RunStatus {
        state: RunState::Ok,
        ..RunStatus::default()
    };
    let card = ToolCard::new(
        ToolCardStatus::Running,
        ToolFamily::FileCommand,
        ToolHeader::shell("$", Some("cargo test".into())),
    );
    let started = wire::ToolContent::Text {
        text: "process_id: p1".into(),
    };
    let events = [
        AttachmentEvent::ToolStarted {
            key: Some("call-1".into()),
            card,
        },
        AttachmentEvent::ToolContent {
            key: "call-1".into(),
            content: vec![
                started.clone(),
                wire::ToolContent::Terminal {
                    process: "p1".into(),
                },
            ],
        },
    ];
    let shown: Vec<_> = replay(
        &status,
        &events,
        /*earlier*/ &[],
        Path::new("/work"),
        wire::PermissionMode::Bypass,
        /*added_dirs*/ Vec::new(),
        /*job*/ None,
    )
    .buffered_for_tests()
    .into_iter()
    .filter_map(|event| match event {
        wire::SessionEvent::ToolCall(update) => update.content.clone(),
        _ => None,
    })
    .collect();

    assert_eq!(shown, vec![vec![started]]);
}

// Covers: a replayed journal shows a person's steer as history, a user
// message with no steer id, which marks only a steer that just applied.
// Owner: daemon session observe (engine replay).
#[test]
fn a_replayed_journal_shows_a_steer_as_a_plain_user_message() {
    let content = vec![wire::ContentBlock::Text {
        text: "go left".into(),
    }];
    let events = [AttachmentEvent::Steered {
        steer: wire::SteerId::new("acp-steer-1"),
        content: content.clone(),
    }];
    let shown: Vec<_> = replay(
        &RunStatus::default(),
        &events,
        /*earlier*/ &[],
        Path::new("/work"),
        wire::PermissionMode::Bypass,
        /*added_dirs*/ Vec::new(),
        /*job*/ None,
    )
    .buffered_for_tests()
    .into_iter()
    .filter_map(|event| match event {
        wire::SessionEvent::UserMessage { content, steer, .. } => Some((content.clone(), steer)),
        _ => None,
    })
    .collect();

    assert_eq!(shown, vec![(content, None)]);
}

/// The prompts and the agent's whole replies a client replays from `feed`
/// as it attaches with no cursor, in order.
fn conversation(feed: &Feed) -> Vec<String> {
    let mut shown: Vec<String> = Vec::new();
    let mut in_reply = false;
    for event in feed.reset_replay_for_tests() {
        match event {
            wire::SessionEvent::UserMessage { content, .. } => {
                in_reply = false;
                shown.extend(content.into_iter().filter_map(|block| match block {
                    wire::ContentBlock::Text { text } => Some(format!("person: {text}")),
                    _ => None,
                }));
            }
            wire::SessionEvent::AgentMessageChunk { text, .. } if in_reply => {
                shown.last_mut().unwrap().push_str(&text);
            }
            wire::SessionEvent::AgentMessageChunk { text, .. } => {
                in_reply = true;
                shown.push(format!("agent: {text}"));
            }
            _ => in_reply = false,
        }
    }
    shown
}

// Covers: an unloaded session a handoff moved from Rho's loop to an agent
// replays what Rho showed before the handoff, then what the agent's journal
// holds; before the agent's first turn, which leaves no run, it replays
// the former alone, idle, rather than failing for want of a run.
// Kills: `replay` or `before_first_turn` without `publish_earlier` (a
// client sees none of the conversation before the handoff).
// Owner: daemon session observe (engine replay).
#[test]
fn a_handed_off_sessions_replay_starts_with_what_rho_showed() {
    let node = NodeId::new();
    let earlier: Vec<_> = [
        Message::user_text("do the task"),
        Message::assistant_text("done"),
    ]
    .into_iter()
    .enumerate()
    .map(|(row, message)| ProjectedMessage {
        in_turn: true,
        message_origin: None,
        about: None,
        output: None,
        origin: Some(DisplayRowOrigin {
            node: node.clone(),
            row,
        }),
        message,
        saved_at: None,
        key: None,
        turn_end: None,
        settled: None,
        subagent: None,
    })
    .collect();
    let status = RunStatus {
        state: RunState::Ok,
        ..RunStatus::default()
    };
    let journal = [
        AttachmentEvent::Prompt("go on".into()),
        AttachmentEvent::AssistantTextDelta("went on".into()),
    ];
    let workspace = Path::new("/work");
    let before = before_first_turn(
        &earlier,
        /*title*/ None,
        "antigravity",
        workspace,
        wire::PermissionMode::Plan,
        /*added_dirs*/ Vec::new(),
    );
    let after = replay(
        &status,
        &journal,
        &earlier,
        workspace,
        wire::PermissionMode::Plan,
        /*added_dirs*/ Vec::new(),
        /*job*/ None,
    );

    assert_eq!(
        [
            (conversation(&before), before.attach(Default::default()).job),
            (conversation(&after), after.attach(Default::default()).job),
        ],
        [
            (
                vec!["person: do the task".into(), "agent: done".into()],
                wire::JobState::Idle,
            ),
            (
                vec![
                    "person: do the task".into(),
                    "agent: done".into(),
                    "person: go on".into(),
                    "agent: went on".into(),
                ],
                wire::JobState::from(&JobState::Ended(TurnEnd::Completed)),
            ),
        ]
    );
}

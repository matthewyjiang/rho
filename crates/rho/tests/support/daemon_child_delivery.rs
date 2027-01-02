//! How a daemon session hears that a child it started has finished, through
//! either door: a subagent the `agent` tool starts and a session the
//! `sessions` tool starts. The finished child's notice reaches the parent
//! at the next boundary of a turn still under way, or, once the parent sits
//! idle, in one turn the daemon starts for it.
//!
//! The `tool-call` fixture makes the calls each prompt spells out as JSON:
//! the child blocks in bash until the test lets it go, and so, for a
//! delivery during the turn, does the parent's own second call.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::JobList, BackgroundItem, BackgroundStatus, BackgroundWork, Client, IdleWake,
    JobListParams, JobState, JobSummary, SessionEvent, SessionId, SessionSetup,
};
use serde_json::{json, Value};

use crate::sessions::{settled, settled_job, Follower, Sandbox};

/// Which tool starts the child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    Agent,
    Sessions,
}

/// When the child's notice arrives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum When {
    /// After the parent's turn ended.
    Idle,
    /// While the parent's turn still runs a tool.
    MidTurn,
}

/// A bash call that blocks until the file `go` exists in its directory.
fn blocked_until(go: &str) -> Value {
    json!({
        "id": format!("wait-{go}"),
        "name": "bash",
        "arguments": {"command": format!("while [ ! -e {go} ]; do sleep 0.02; done; echo {go}")},
    })
}

/// The call through `door` that starts a child blocked until `child-go`.
fn start_child(door: Door, workspace: &std::path::Path) -> Value {
    let prompt = blocked_until("child-go").to_string();
    match door {
        Door::Agent => json!({
            "id": "child",
            "name": "agent",
            "arguments": {"agent_id": "worker", "prompt": prompt},
        }),
        Door::Sessions => json!({
            "id": "child",
            "name": "sessions",
            "arguments": {"action": "new", "workspace": workspace, "prompt": prompt},
        }),
    }
}

/// The header that starts a notice of a child the door started.
fn header(door: Door) -> &'static str {
    match door {
        Door::Agent => "[agent notification]",
        Door::Sessions => "[session notification]",
    }
}

/// What a parent saved just before a notice it took.
#[derive(Clone, Debug, PartialEq, Eq)]
enum After {
    /// A tool's result: a turn under way took it at its next boundary.
    ToolResult,
    /// The answer that ended a turn: a later turn took it.
    Answer,
    /// Any other message, by its kind.
    Other(String),
}

/// What `session` saved just before each boundary input that starts with
/// `header`.
fn delivered_after(sandbox: &Sandbox, session: &SessionId, header: &str) -> Vec<After> {
    let history: Vec<Value> = sandbox
        .session_records(session)
        .iter()
        .flat_map(|record| {
            record["transition"]["delta"]["appended_history"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .collect();
    let kind = |message: &Value| {
        let kind = message
            .as_object()
            .and_then(|message| message.keys().next().cloned())
            .unwrap_or_default();
        match kind.as_str() {
            "ToolResult" => After::ToolResult,
            "Assistant" | "EnrichedAssistant" => After::Answer,
            _ => After::Other(kind),
        }
    };
    history
        .iter()
        .enumerate()
        .filter(|(_, message)| {
            message["BoundaryInput"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|block| {
                    block["Text"]
                        .as_str()
                        .is_some_and(|text| text.starts_with(header))
                })
        })
        .map(|(at, _)| match at.checked_sub(1) {
            Some(before) => kind(&history[before]),
            None => After::Other("nothing".to_owned()),
        })
        .collect()
}

/// The child job of `parent`, once the daemon lists it.
async fn child_of(sandbox: &Sandbox, client: &Client, parent: &JobSummary) -> JobSummary {
    sandbox
        .poll_until("the child's job", async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            jobs.jobs
                .into_iter()
                .find(|job| job.parent.as_ref() == Some(&parent.id))
        })
        .await
}

/// The job of `session`'s turns, as the daemon lists it now.
async fn job_of(sandbox: &Sandbox, client: &Client, session: &SessionId) -> JobSummary {
    sandbox
        .poll_until("the parent's job", async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            jobs.jobs
                .into_iter()
                .find(|job| job.session.as_ref() == Some(session))
        })
        .await
}

/// Waits until the background work `session` lists shows its subagent
/// finished: the run is complete and its result not yet taken, so the
/// session's next boundary takes it. The attach reports the list as it is;
/// a later change comes as an event.
async fn subagent_finished(sandbox: &Sandbox, session: &SessionId) {
    let finished = |work: &[BackgroundWork]| {
        work.iter().any(|work| {
            matches!(work.item, BackgroundItem::Subagent { .. })
                && work.status == BackgroundStatus::Completed
        })
    };
    let (mut follower, attached) = Follower::attach(sandbox, session, Vec::new(), None).await;
    if finished(&attached.background) {
        return;
    }
    follower
        .read_until(|event| match event {
            SessionEvent::Background { work } => finished(work),
            _ => false,
        })
        .await;
}

/// Waits until `session` tells its clients that its turn ended. An attach
/// after that replays it.
async fn turn_ended(sandbox: &Sandbox, session: &SessionId) {
    let (mut follower, _) = Follower::attach(sandbox, session, Vec::new(), None).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::TurnEnded { .. }))
        .await;
}

/// Starts a child through `door` from a parent whose turn, `when` says,
/// has ended or still runs as the child finishes; what the parent saved
/// before each notice of the child, once it settled.
async fn deliveries(door: Door, when: When) -> Vec<After> {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox
        .new_session_with_setup(
            &client,
            SessionSetup {
                idle_wake: IdleWake::Turn,
                ..SessionSetup::default()
            },
        )
        .await;
    let child = start_child(door, &sandbox.workspace);
    let prompt = match when {
        When::Idle => child,
        When::MidTurn => json!([child, blocked_until("parent-go")]),
    };
    sandbox.prompt_tool_call(&client, &parent, &prompt).await;
    let parent_job = job_of(&sandbox, &client, &parent).await;
    let child_job = child_of(&sandbox, &client, &parent_job).await;
    match when {
        When::Idle => {
            let ended = settled_job(&sandbox, &client, &parent).await;
            assert_eq!(ended.state, JobState::Completed, "the parent's turn ended");
        }
        When::MidTurn => {}
    }
    std::fs::write(sandbox.workspace.join("child-go"), "").unwrap();
    // Ended, not idle: a started session's job lists as idle from its
    // opening until its first turn begins.
    settled(&sandbox, &client, |job| {
        job.id == child_job.id && job.state != JobState::Idle
    })
    .await;
    match when {
        When::Idle => {}
        When::MidTurn => {
            // The parent's turn resumes only once the notice waits for it.
            // A subagent's job ends with its status, before the run
            // completes and its result can be taken. A started session
            // hands its starter the notice a few statements after it tells
            // its clients that its turn ended, in the same call, with
            // nothing a client can wait on between; the parent's tool polls
            // far slower than that gap. Its job lists as ended before, while
            // the disk takes the record.
            match door {
                Door::Agent => subagent_finished(&sandbox, &parent).await,
                Door::Sessions => turn_ended(&sandbox, child_job.session.as_ref().unwrap()).await,
            }
            std::fs::write(sandbox.workspace.join("parent-go"), "").unwrap();
        }
    }
    sandbox
        .poll_until(
            &format!("the parent to take the notice ({door:?}, {when:?})"),
            async || (!delivered_after(&sandbox, &parent, header(door)).is_empty()).then_some(()),
        )
        .await;
    settled_job(&sandbox, &client, &parent).await;
    delivered_after(&sandbox, &parent, header(door))
}

// Covers: a child's notice reaches its parent once, through either door: a
// subagent's result, and a started session's turn end. While the parent's
// turn still runs a tool, the turn takes it at its next boundary, after the
// tool's result; once the parent sits idle, the daemon starts one turn,
// which takes it after the answer that ended the last. A miss leaves the parent never told, told twice, or woken
// for a notice its own turn could take.
// Owner: boundary delivery of children's results (daemon hosts).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_childs_notice_reaches_its_parent_once_mid_turn_or_idle() {
    let cases = [
        (Door::Agent, When::MidTurn),
        (Door::Agent, When::Idle),
        (Door::Sessions, When::MidTurn),
        (Door::Sessions, When::Idle),
    ];
    let mut seen = Vec::new();
    for (door, when) in cases {
        seen.push(((door, when), deliveries(door, when).await));
    }
    let expected = cases.map(|(door, when)| {
        let after = match when {
            When::MidTurn => After::ToolResult,
            When::Idle => After::Answer,
        };
        ((door, when), vec![after])
    });

    assert_eq!(seen, expected);
}

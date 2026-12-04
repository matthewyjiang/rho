use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use crate::{
    acp_runtime::{
        policy::{AcpAgentPolicy, AcpProtocol},
        runtime_children::{RuntimeChild, RuntimeChildren},
        scripted_agent::{Script, ScriptedAgent, V2Script, V2Step},
        session::run_on_channel,
        test_support::{read_artifacts, request, TestPolicy, TEST_BUDGET},
    },
    cli_runtime::{status_sink::StatusSink, CliPrompt},
    run_artifacts::AttachmentEvent,
    subagent::{RunState, RunStatus},
};

/// The agent's id for the child, and its root's, as the fake names it.
const CHILD: &str = "child-1";
const ROOT: &str = "scripted-session";

/// A host that records each child it hears of under `dir`, a folder each.
struct Recorded {
    dir: PathBuf,
    started: Mutex<Vec<RuntimeChild>>,
}

impl RuntimeChildren for Recorded {
    fn started(&self, child: RuntimeChild) -> Option<StatusSink> {
        let dir = self.dir.join(&child.id);
        std::fs::create_dir_all(&dir).unwrap();
        let label = TestPolicy::new(&self.dir).label();
        let identity = request(&dir, None).identity;
        let sink = StatusSink::new(
            dir.join("result.json"),
            &identity,
            &child.task,
            /*status_tx*/ None,
            /*rate_limits*/ None,
            label,
        )
        .unwrap();
        self.started.lock().unwrap().push(child);
        Some(sink)
    }
}

/// A step of the fake's turn: `update` on `session`, the root's when `None`.
fn update(session: Option<&str>, update: Value) -> V2Step {
    serde_json::from_value(json!({"step": "update", "session": session, "update": update})).unwrap()
}

fn said(session: Option<&str>, text: &str) -> V2Step {
    update(
        session,
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "m", "content": {"type": "text", "text": text}}),
    )
}

/// The root's announcement of the child, in `state`.
fn announced(state: Value) -> V2Step {
    update(
        None,
        json!({
            "sessionUpdate": "subagent_update",
            "sessionId": CHILD,
            "title": "Reply pong",
            "description": "general-purpose",
            "capabilities": {"cancel": {}},
            "state": state,
        }),
    )
}

/// What the child's run recorded, when it has one: its state, and the text
/// it recorded for its task, what it said, and how it ended.
fn child_run(dir: &Path) -> Option<(RunState, Vec<AttachmentEvent>)> {
    if !dir.join("result.json").exists() {
        return None;
    }
    let (RunStatus { state, .. }, events) = read_artifacts(dir);
    let shown = events
        .into_iter()
        .filter(|event| {
            matches!(
                event,
                AttachmentEvent::Prompt(_)
                    | AttachmentEvent::Notice(_)
                    | AttachmentEvent::Completed
                    | AttachmentEvent::Cancelled
                    | AttachmentEvent::Failed(_)
            )
        })
        .collect();
    Some((state, shown))
}

// Covers: a subagent a v2 agent starts is recorded as a run of its own from
// the task it got: what it says goes into its run, not the root's, and its
// run ends as it goes idle, from its own state or its root's mirror of it
// (cancelled), or stopped with a notice when the agent's process ends
// first; the root's turn ends as before, with its own reply.
// Owner: v2 runtime children (acp_runtime/v2/children.rs).
#[tokio::test]
async fn a_subagent_is_recorded_as_a_run_of_its_own() {
    let idle = |stop: &str| json!({"state": "idle", "stopReason": stop, "background": []});
    let outlived =
        AttachmentEvent::Notice("acp: the agent's process ended before this subagent did".into());
    // How the child ends, and how its run did.
    let cases = [
        (
            "the child goes idle",
            vec![update(
                Some(CHILD),
                json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn", "background": []}),
            )],
            RunState::Ok,
            vec![AttachmentEvent::Completed],
        ),
        (
            "the root mirrors the child's cancel",
            vec![announced(idle("cancelled"))],
            RunState::Stopped,
            vec![AttachmentEvent::Cancelled],
        ),
        (
            "the agent's process ends first",
            vec![],
            RunState::Stopped,
            vec![outlived, AttachmentEvent::Cancelled],
        ),
    ];
    for (name, ends, state, end) in cases {
        let dir = tempfile::tempdir().unwrap();
        let mut turn = vec![
            V2Step::Running,
            announced(json!({"state": "running", "background": []})),
            update(
                None,
                json!({
                    "sessionUpdate": "session_message",
                    "messageId": "toolu_1",
                    "senderSessionId": ROOT,
                    "recipientSessionId": CHILD,
                    "content": [{"type": "text", "text": "Reply pong"}],
                }),
            ),
            said(Some(CHILD), "pong"),
        ];
        turn.extend(ends);
        turn.extend([
            said(None, "done"),
            serde_json::from_value(json!({"step": "idle"})).unwrap(),
        ]);
        let script = Script {
            v2: Some(V2Script {
                turns: vec![turn],
                ..V2Script::default()
            }),
            ..Script::default()
        };
        let host = std::sync::Arc::new(Recorded {
            dir: dir.path().join("children"),
            started: Mutex::new(Vec::new()),
        });
        let mut policy = TestPolicy::new(dir.path());
        policy.protocol = AcpProtocol::V2;
        let mut asked = request(dir.path(), None);
        asked.overrides.runtime_children = Some(host.clone());
        let (client, agent) = agent_client_protocol::Channel::duplex();
        let (fake, _record, _signals) = ScriptedAgent::new(script);
        tokio::time::timeout(TEST_BUDGET, async {
            let (client, agent) =
                tokio::join!(run_on_channel(asked, policy, client), fake.run(agent));
            client.unwrap();
            agent.unwrap();
        })
        .await
        .expect("ACP runtime/agent finished");
        let (root, _) = read_artifacts(dir.path());

        assert_eq!(
            (
                host.started.lock().unwrap().clone(),
                child_run(&dir.path().join("children").join(CHILD)),
                root.result,
            ),
            (
                vec![RuntimeChild {
                    id: CHILD.into(),
                    title: Some("Reply pong".into()),
                    description: Some("general-purpose".into()),
                    task: CliPrompt::text("Reply pong"),
                }],
                Some((
                    state,
                    [vec![AttachmentEvent::Prompt("Reply pong".into())], end].concat()
                )),
                Some("done".into()),
            ),
            "{name}"
        );
    }
}

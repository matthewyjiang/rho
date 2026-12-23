//! The directories a session has beside its own, on each request that opens
//! or reopens it, on both protocol versions.

use std::path::Path;

use agent_client_protocol::{v2::schema as v2, Channel};
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::{
    policy::AcpProtocol,
    scripted_agent::{LoadScript, Script, ScriptedAgent, Step, V2Script, V2Step},
    session::run_on_channel,
    test_support::*,
};
use crate::subagent::RunState;

/// What asks the agent for its session.
#[derive(Clone, Copy, Debug)]
enum Opens {
    New,
    Resume,
    Load,
}

/// The agent of `opens` on `protocol`, which advertises that it takes added
/// directories if `takes`, and ends its one turn at once.
fn script(protocol: AcpProtocol, opens: Opens, takes: bool) -> Script {
    let turns = || {
        vec![vec![Step::Stop {
            reason: agent_client_protocol::v1::schema::StopReason::EndTurn,
        }]]
    };
    Script {
        turns: turns(),
        added_dirs: takes,
        resumed_turns: matches!(opens, Opens::Resume).then(turns),
        load: matches!(opens, Opens::Load).then(|| LoadScript {
            turns: turns(),
            ..LoadScript::default()
        }),
        v2: matches!(protocol, AcpProtocol::V2).then(|| V2Script {
            added_dirs: takes,
            turns: vec![vec![
                V2Step::Running,
                V2Step::Idle {
                    stop_reason: Some(v2::StopReason::EndTurn),
                },
            ]],
            ..V2Script::default()
        }),
        ..Script::default()
    }
}

/// How a run in `dir` with `added` beside it ends, and the requests its
/// agent got after `initialize`: each one's method and its directories.
async fn run(dir: &Path, added: &Path, protocol: AcpProtocol, script: Script, opens: Opens) -> Ran {
    let mut request = request(dir, None);
    request.overrides.added_dirs = vec![added.to_owned()];
    request.overrides.resume = match opens {
        Opens::New => None,
        Opens::Resume | Opens::Load => Some("scripted-session".into()),
    };
    let mut policy = TestPolicy::new(dir);
    policy.protocol = protocol;
    let (client, agent) = Channel::duplex();
    let (fake, record, _signals) = ScriptedAgent::new(script);
    tokio::time::timeout(TEST_BUDGET, async {
        let (client, _agent) =
            tokio::join!(run_on_channel(request, policy, client), fake.run(agent));
        client.unwrap();
    })
    .await
    .expect("ACP runtime/agent finished");
    let (status, _) = read_artifacts(dir);
    let requests = record.lock().unwrap().requests[1..]
        .iter()
        .map(|request| {
            json!([
                request["method"],
                request["params"].get("additionalDirectories")
            ])
        })
        .collect();
    Ran {
        state: status.state,
        says_update: status
            .error
            .is_some_and(|error| error.contains("update the adapter")),
        requests,
    }
}

#[derive(Debug, PartialEq)]
struct Ran {
    state: RunState,
    says_update: bool,
    requests: Vec<Value>,
}

// Covers: a session's added directories go with whichever request opens or
// reopens the agent's conversation, on ACP v1 and v2. An agent that does
// not advertise that it takes them gets no such request: the run fails and
// says to update the adapter, rather than work without the directories.
// Owner: ACP driver (opening a session).
#[tokio::test]
async fn added_directories_go_with_each_open_or_the_run_fails() {
    let added = tempfile::tempdir().unwrap();
    for (protocol, opens, method) in [
        (AcpProtocol::V1, Opens::New, "session/new"),
        (AcpProtocol::V1, Opens::Resume, "session/resume"),
        (AcpProtocol::V1, Opens::Load, "session/load"),
        (AcpProtocol::V2, Opens::New, "session/new"),
        (AcpProtocol::V2, Opens::Resume, "session/resume"),
    ] {
        let mut ran = Vec::new();
        for takes in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let script = script(protocol, opens, takes);
            ran.push(run(dir.path(), added.path(), protocol, script, opens).await);
        }
        assert_eq!(
            ran,
            [
                Ran {
                    state: RunState::Ok,
                    says_update: false,
                    requests: vec![
                        json!([method, [added.path()]]),
                        json!(["session/prompt", null]),
                    ],
                },
                Ran {
                    state: RunState::Error,
                    says_update: true,
                    requests: Vec::new(),
                },
            ],
            "{method} on {protocol:?}"
        );
    }
}

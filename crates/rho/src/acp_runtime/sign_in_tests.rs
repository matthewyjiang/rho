//! Runs whose agent wants a sign-in, on each protocol version.

use super::{
    policy::AcpProtocol,
    scripted_agent::{Script, ScriptedAgent, V2Script, V2Step},
    session::run_on_channel,
    test_support::*,
};
use crate::subagent::{RunFailure, RunState};
use agent_client_protocol::{v2::schema as v2, Channel};
use pretty_assertions::assert_eq;

/// How a run on `protocol` against `script`'s agent failed, resuming a
/// session if `resumes`.
async fn failure(
    protocol: AcpProtocol,
    resumes: bool,
    script: Script,
) -> (RunState, Option<RunFailure>) {
    let dir = tempfile::tempdir().unwrap();
    let mut request = request(dir.path(), None);
    request.overrides.resume = resumes.then(|| "earlier".to_owned());
    let mut policy = TestPolicy::new(dir.path());
    policy.protocol = protocol;
    let (client, agent) = Channel::duplex();
    let (fake, _record, _signals) = ScriptedAgent::new(script);
    tokio::time::timeout(TEST_BUDGET, async {
        let (client, agent) =
            tokio::join!(run_on_channel(request, policy, client), fake.run(agent));
        client.unwrap();
        agent.unwrap();
    })
    .await
    .expect("ACP runtime/agent finished");
    let (status, _) = read_artifacts(dir.path());
    (status.state, status.failure)
}

fn ends_with(error: v2::Error) -> Script {
    Script {
        v2: Some(V2Script {
            turns: vec![vec![
                V2Step::Running,
                V2Step::Idle {
                    stop_reason: Some(v2::StopReason::Error(
                        v2::ErrorStopReason::new().error(error),
                    )),
                },
            ]],
            ..V2Script::default()
        }),
        ..Script::default()
    }
}

// Covers: a run fails as wanting a sign-in wherever the agent says so: as it
// opens, resumes or prompts its session, on both protocol versions, and as
// the reason a v2 turn ended. A turn that ended on another error does not.
// `session/load` is `reopen_tests.rs`'s.
// Owner: ACP driver (typed run failure).
#[tokio::test]
async fn an_agent_that_wants_a_sign_in_fails_the_run_as_such() {
    for protocol in [AcpProtocol::V1, AcpProtocol::V2] {
        for (method, resumes) in [
            ("session/new", false),
            ("session/resume", true),
            ("session/prompt", false),
        ] {
            let script = Script {
                wants_sign_in_at: Some(method.to_owned()),
                resumed_turns: Some(Vec::new()),
                v2: (protocol == AcpProtocol::V2).then(V2Script::default),
                ..Script::default()
            };
            assert_eq!(
                failure(protocol, resumes, script).await,
                (RunState::Error, Some(RunFailure::SignInRequired)),
                "{protocol:?} {method}"
            );
        }
    }
    for (error, expected) in [
        (v2::Error::auth_required(), Some(RunFailure::SignInRequired)),
        (v2::Error::internal_error(), None),
    ] {
        let label = format!("{error:?}");
        assert_eq!(
            failure(AcpProtocol::V2, /*resumes*/ false, ends_with(error)).await,
            (RunState::Error, expected),
            "{label}"
        );
    }
}

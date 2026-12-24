use pretty_assertions::assert_eq;

use super::*;
use crate::{
    app::triggers::test_support::triggers_in,
    caller_context::{Access, CallerContext, Scope, Workspaces},
    session_environment::Ambient,
};

// Covers: an agent running a command or reaching another session through a
// trigger without the approval, or against the rights, that doing so itself
// has, or in the daemon's folder for one it named by `.`
// Owner: trigger tool
#[tokio::test]
async fn a_trigger_asks_for_what_the_agent_would_do_itself() {
    let folder = tempfile::tempdir().unwrap();
    let limited = CallerContext {
        scope: Scope::of(Access::Read, Workspaces::Any),
        ..CallerContext::ROOT
    };
    let limited = limited.env();
    let limited: Vec<_> = limited.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let tool = |may_check, may_reach_sessions, variables: &[(&str, &str)]| TriggerTool {
        inbox: triggers_in(folder.path()).inbox(SessionId::new("own")),
        may_check,
        may_reach_sessions,
        environment: SessionEnvironment::new(Ambient::client(variables)),
        max_session_depth: 3,
        max_output_bytes: 1_000,
    };
    let denied = || Err(ToolErrorKind::PolicyDenied);
    let relative = json!({"action": "add", "name": "ci", "prompt": "Look.", "workspace": "."});
    let relative = tool(true, true, &[]).parse(relative);
    assert_eq!(
        relative.err().map(|error| error.kind()),
        Some(ToolErrorKind::InvalidArguments)
    );
    let cases = [
        (tool(true, true, &[]), "own", None, Ok(vec![])),
        (
            tool(true, true, &[]),
            "own",
            Some("ci"),
            Ok(vec![CapabilityKind::Process]),
        ),
        (tool(false, true, &[]), "own", Some("ci"), denied()),
        (tool(true, false, &[]), "other", None, denied()),
        (tool(true, true, &limited), "other", None, denied()),
    ];
    for (tool, session, check, expected) in cases {
        let target = TriggerTarget::Session {
            session: SessionId::new(session),
        };
        let mut trigger = Trigger::new("ci", "Look at it.", target);
        trigger.check = check.map(str::to_owned);
        let asked = tool.capabilities(&trigger).await;
        let asked = asked
            .map(|asked| {
                asked
                    .iter()
                    .map(CapabilityRequest::kind)
                    .collect::<Vec<_>>()
            })
            .map_err(|error| error.kind());
        assert_eq!(asked, expected, "{session} {check:?}");
    }
}

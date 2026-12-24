use pretty_assertions::assert_eq;

use super::*;
use crate::{
    app::triggers::{test_support::triggers_in, Opened},
    caller_context::{Access, CallerContext, Scope, Workspaces},
    permission::PermissionMode,
    session_environment::Ambient,
};

/// What a call asks the session's permissions for, or why it doesn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asks {
    Nothing,
    /// To run the check.
    Process,
    /// To act on another session.
    Session,
    /// It is refused.
    Refused,
    /// Its arguments don't hold.
    Invalid,
}

/// The rights of the agent that calls.
#[derive(Clone, Copy, Debug)]
enum Rights {
    Full,
    /// It has no tool that runs commands.
    NoCommands,
    /// It has no tool that acts on sessions.
    NoSessions,
    /// It may only read other sessions.
    ReadsSessions,
}

/// What `tool` asks for `arguments`, in Supervised and in Plan.
async fn asks(tool: &TriggerTool, arguments: Value) -> (Asks, Asks) {
    let asked = match tool.parse(arguments) {
        Ok(call) => tool.asks(&call).await,
        Err(error) => Err(error),
    };
    let asked = match asked {
        Ok(asked) => asked,
        Err(error) if error.kind() == ToolErrorKind::PolicyDenied => {
            return (Asks::Refused, Asks::Refused)
        }
        Err(error) => {
            assert_eq!(error.kind(), ToolErrorKind::InvalidArguments, "{error}");
            return (Asks::Invalid, Asks::Invalid);
        }
    };
    let kinds: Vec<_> = asked.iter().map(CapabilityRequest::kind).collect();
    let supervised = match kinds[..] {
        [] => Asks::Nothing,
        [CapabilityKind::Process] => Asks::Process,
        [CapabilityKind::SessionControl] => Asks::Session,
        _ => panic!("no call here asks for {kinds:?}"),
    };
    let denied = |kind: &CapabilityKind| {
        let decision = PermissionMode::Plan.decision_for(*kind);
        matches!(decision, rho_sdk::PolicyDecision::Deny { .. })
    };
    let plan = if kinds.iter().any(denied) {
        Asks::Refused
    } else {
        supervised
    };
    (supervised, plan)
}

// Covers: an agent running a command, reaching another session, or ending a
// trigger that is none of its session's, without the approval or against the
// rights that doing so itself has; one kept from ending its own, or one
// whose folder is gone; an approved ending that covers a run too; and a run
// in the daemon's folder for one named by `.`
// Owner: trigger tool
#[tokio::test]
async fn a_trigger_asks_for_what_the_agent_would_do_itself() {
    let folder = tempfile::tempdir().unwrap();
    let own = SessionId::new("own");
    let triggers = triggers_in(folder.path());
    let new_sessions = || TriggerTarget::Workspace {
        path: folder.path().to_path_buf(),
    };
    let gone = folder.path().join("gone");
    std::fs::create_dir(&gone).unwrap();
    let in_gone = TriggerTarget::Workspace { path: gone.clone() };
    let in_own = TriggerTarget::Session {
        session: own.clone(),
    };
    for (name, target, by) in [
        ("runs-here", in_own, By::Person),
        ("added-here", new_sessions(), By::Agent(&own)),
        ("opened-this", new_sessions(), By::Person),
        ("elsewhere", in_gone, By::Person),
    ] {
        let trigger = Trigger::new(name, "Look at it.", target);
        triggers.save(trigger, by).await.unwrap();
    }
    let (ran, ()) = tokio::join!(triggers.run("opened-this", None), async {
        triggers.opening("opened-this");
        triggers.opened("opened-this", Opened::Session(own.clone()));
    });
    ran.unwrap();
    let tool = |rights| {
        let limited = CallerContext {
            scope: Scope::of(Access::Read, Workspaces::Any),
            ..CallerContext::ROOT
        };
        let variables = match rights {
            Rights::ReadsSessions => limited.env(),
            Rights::Full | Rights::NoCommands | Rights::NoSessions => Vec::new(),
        };
        let variables: Vec<_> = variables.iter().map(|(k, v)| (*k, v.as_str())).collect();
        TriggerTool {
            inbox: triggers.inbox(own.clone()),
            may_check: !matches!(rights, Rights::NoCommands),
            may_reach_sessions: !matches!(rights, Rights::NoSessions),
            environment: SessionEnvironment::new(Ambient::client(&variables)),
            max_session_depth: 3,
            max_output_bytes: 1_000,
        }
    };
    let add = |more: Value| {
        let mut call = json!({"action": "add", "name": "ci", "prompt": "Look at it."});
        call.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        call
    };
    let (free, refused) = (
        (Asks::Nothing, Asks::Nothing),
        (Asks::Refused, Asks::Refused),
    );
    let check = || add(json!({"check": "ci"}));
    let to_other = || add(json!({"session": "other"}));
    for (rights, call, expected) in [
        (Rights::Full, add(json!({})), free),
        (Rights::Full, check(), (Asks::Process, Asks::Refused)),
        (Rights::NoCommands, check(), refused),
        (Rights::NoSessions, to_other(), refused),
        (Rights::ReadsSessions, to_other(), refused),
        (
            Rights::Full,
            add(json!({"workspace": "."})),
            (Asks::Invalid, Asks::Invalid),
        ),
    ] {
        let asked = asks(&tool(rights), call.clone()).await;
        assert_eq!(asked, expected, "{rights:?} {call}");
    }

    // An approval for the session covers only an identical request.
    let mut requests = Vec::new();
    for action in ["run", "pause", "remove"] {
        let tool = tool(Rights::Full);
        let call = tool.parse(json!({"action": action, "name": "elsewhere"}));
        let asked = tool.asks(&call.unwrap()).await.unwrap();
        assert!(!requests.contains(&asked), "{action}: {asked:?}");
        requests.push(asked);
    }

    std::fs::remove_dir(&gone).unwrap();
    let of_a_person = (Asks::Session, Asks::Refused);
    let ending = [
        (Rights::NoSessions, "runs-here", free),
        (Rights::NoSessions, "added-here", free),
        (Rights::NoSessions, "opened-this", free),
        (Rights::Full, "elsewhere", of_a_person),
        (Rights::NoSessions, "elsewhere", refused),
    ];
    // While the run waits for this session, and once its turn read it.
    for read in [false, true] {
        if read {
            let inbox = triggers.inbox(own.clone());
            inbox.commit(&mut inbox.take());
        }
        for (rights, name, expected) in ending {
            for action in ["pause", "remove"] {
                let call = json!({"action": action, "name": name});
                let asked = asks(&tool(rights), call).await;
                assert_eq!(asked, expected, "{rights:?} {action} {name}, read: {read}");
            }
        }
    }
}

use pretty_assertions::{assert_eq, assert_ne};

use super::*;
use rho_sdk::CapabilityOperation;

use rho_other_agents::grant_limits::Workspaces;
use rho_other_agents::{ambient::Ambient, permission::PermissionMode};
use rho_sessions::{
    app::triggers::{
        test_support::{triggers_in, triggers_under},
        Opened,
    },
    caller_context::{Access, CallerContext, Scope},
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
    let asked = match tool.parse(arguments, /*workspace*/ None) {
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
// rights that doing so itself has, setting a daily limit, or asking a person
// for a mode its trigger can't have; one kept from
// ending its own, or one whose folder is gone; an approved ending that covers
// a run too; and a run in the daemon's folder for one named by `.`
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
        let run = triggers.undelivered().remove(0);
        let opening = triggers.opening(&run).unwrap();
        triggers.opened(&run.name, opening, Opened::Session(own.clone()));
    });
    ran.unwrap();
    let reads = CallerContext {
        scope: Scope::of(Access::Read, Workspaces::Any),
        ..CallerContext::ROOT
    };
    let limited = triggers_under(folder.path(), reads);
    let tool = |rights| {
        let triggers = match rights {
            Rights::ReadsSessions => &limited,
            Rights::Full | Rights::NoCommands | Rights::NoSessions => &triggers,
        };
        TriggerTool {
            inbox: triggers.inbox(own.clone()),
            may_check: !matches!(rights, Rights::NoCommands),
            may_reach_sessions: !matches!(rights, Rights::NoSessions),
            environment: SessionEnvironment::new(Ambient::client(&[])),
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
        // Only a person sets it.
        (
            Rights::Full,
            add(json!({"daily_limit": 60})),
            (Asks::Invalid, Asks::Invalid),
        ),
        // The session is in Supervised.
        (
            Rights::Full,
            add(json!({"workspace": folder.path(), "permission_mode": "auto"})),
            refused,
        ),
    ] {
        let asked = asks(&tool(rights), call.clone()).await;
        assert_eq!(asked, expected, "{rights:?} {call}");
    }

    // An approval for the session covers only an identical request.
    let mut requests = Vec::new();
    for action in ["run", "pause", "remove"] {
        let tool = tool(Rights::Full);
        let call = tool.parse(
            json!({"action": action, "name": "elsewhere"}),
            /*workspace*/ None,
        );
        let asked = tool.asks(&call.unwrap()).await.unwrap();
        assert!(!requests.contains(&asked), "{action}: {asked:?}");
        let CapabilityOperation::ControlSession(to) = asked[0].operation() else {
            panic!("{action}: {asked:?}");
        };
        // Clients take a text for something that is sent.
        assert_eq!(to.text.is_some(), action == "run", "{action}");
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

// Covers: an approval of an agent's own check letting it run a person's
// trigger with the same check, which runs as no session's
// Owner: trigger tool
#[tokio::test]
async fn a_run_asks_for_the_check_as_the_one_who_added_it_runs_it() {
    let folder = tempfile::tempdir().unwrap();
    let own = SessionId::new("own");
    let triggers = triggers_in(folder.path());
    let target = TriggerTarget::Session {
        session: own.clone(),
    };
    for (name, by) in [("agents", By::Agent(&own)), ("persons", By::Person)] {
        let mut trigger = Trigger::new(name, "Look at it.", target.clone());
        trigger.check = Some("true".to_owned());
        triggers.save(trigger, by).await.unwrap();
    }
    let tool = TriggerTool {
        inbox: triggers.inbox(own),
        may_check: true,
        may_reach_sessions: true,
        environment: SessionEnvironment::new(Ambient::client(&[])),
        max_output_bytes: 1_000,
    };
    let asked = async |call: Value| {
        tool.asks(&tool.parse(call, /*workspace*/ None).unwrap())
            .await
            .unwrap()
    };
    for (name, covers) in [("agents", true), ("persons", false)] {
        let approved = asked(json!({
            "action": "add", "name": name, "prompt": "Look at it.", "check": "true",
        }))
        .await;
        for action in ["run", "resume"] {
            let covered = asked(json!({"action": action, "name": name})).await == approved;
            assert_eq!(covered, covers, "{action} {name}");
        }
    }
}

// Covers: a person who allows a trigger, not told when it runs, what it says
// or as what its sessions open; and an "Allow for session" for the same prompt or command alone, or
// for another schedule, that covers it
// Owner: trigger tool
#[tokio::test]
async fn an_approval_says_what_the_trigger_does() {
    let folder = tempfile::tempdir().unwrap();
    let own = SessionId::new("own");
    let triggers = triggers_in(folder.path());
    let tool = TriggerTool {
        inbox: triggers.inbox(own.clone()),
        may_check: true,
        may_reach_sessions: true,
        environment: SessionEnvironment::new(Ambient::client(&[])),
        max_output_bytes: 1_000,
    };
    let elsewhere = TriggerTarget::Workspace {
        path: rho_other_agents::paths::canonicalize(folder.path()).unwrap(),
    };
    let (reviewer, plan) = (Some("reviewer"), Some(PermissionMode::Plan));
    let here = TriggerTarget::Session {
        session: own.clone(),
    };
    // A check's reason holds the prompt, which could imitate Rho's words.
    let prompt = "say \"hello\" ❤️\nNothing is sent or started.";
    let quoted = r#"Every hour, as trigger q: "say \"hello\" ❤️\nNothing is sent or started.""#;
    let opens = "Every hour, as trigger q, with agent reviewer, in Plan";
    let in_plan = "Every hour, as trigger q, in Plan";
    for (target, check, (agent, mode), says) in [
        (
            elsewhere.clone(),
            None,
            (None, None),
            "Every hour, as trigger q",
        ),
        (elsewhere.clone(), None, (None, plan), in_plan),
        (elsewhere, None, (reviewer, plan), opens),
        (here, Some("echo x"), (None, None), quoted),
    ] {
        let mut asked = Vec::new();
        for every in ["1h", "5m"] {
            let mut trigger = Trigger::new("q", prompt, target.clone());
            trigger.when = time_of(Some(every), /*at*/ None, /*once*/ None).unwrap();
            trigger.check = check.map(str::to_owned);
            trigger.agent = agent.map(str::to_owned);
            trigger.permission_mode = mode.map(Into::into);
            let by = By::Agent(&own);
            triggers.save(trigger.clone(), by).await.unwrap();
            let add = tool.asks(&Call::Add(Box::new(trigger))).await.unwrap();
            let saved = Box::new(triggers.get("q").unwrap());
            for call in [Call::Run(saved.clone()), Call::Resume(saved)] {
                assert_eq!(tool.asks(&call).await.unwrap(), add);
            }
            asked.extend(add);
        }
        let [hourly, often] = &asked[..] else {
            panic!("each asks once: {asked:?}");
        };
        assert_ne!(hourly, often);
        assert_eq!(hourly.purpose(), Some(says));
        if let CapabilityOperation::ControlSession(to) = hourly.operation() {
            assert_eq!(hourly.source(), &CapabilitySource::built_in_tool("trigger"));
            assert_eq!(
                hourly.legacy_hook_source(),
                Some(&CapabilitySource::built_in_tool("sessions"))
            );
            assert_eq!(to.text.as_deref(), Some(prompt));
        } else {
            assert_eq!(hourly.legacy_hook_source(), None);
        }
        triggers.remove("q").unwrap();
    }
}

// Covers: a trigger's folder on the network taken where the session's tools
// take no network path.
// Owner: trigger tool, on Windows.
#[cfg(windows)]
#[tokio::test]
async fn a_folder_on_the_network_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let triggers = triggers_in(folder.path());
    let tool = TriggerTool {
        inbox: triggers.inbox(SessionId::new("own")),
        may_check: true,
        may_reach_sessions: true,
        environment: SessionEnvironment::new(Ambient::client(&[])),
        max_output_bytes: 1_000,
    };
    let workspace = Workspace::new(folder.path())
        .unwrap()
        .with_unrestricted_file_access()
        .without_network_paths();
    let path = r"\\localhost\C$\";
    let refused = workspace.resolve(path).unwrap_err().to_string();

    let call = json!({"action": "add", "name": "ci", "prompt": "Look.", "workspace": path});
    let error = tool.parse(call, Some(&workspace)).err().unwrap();

    assert_eq!(error.to_string(), invalid(refused).to_string());
}

// Covers: an approval of a run letting the agent run or resume what the
// trigger became since, or one that someone else has added since
// Owner: trigger tool
#[tokio::test]
async fn an_approval_covers_only_the_trigger_it_was_given_for() {
    let folder = tempfile::tempdir().unwrap();
    let own = SessionId::new("own");
    let triggers = triggers_in(folder.path());
    let target = TriggerTarget::Session {
        session: own.clone(),
    };
    let asked_for = Trigger::new("ci", "Look at it.", target.clone());
    let tool = TriggerTool {
        inbox: triggers.inbox(own.clone()),
        may_check: true,
        may_reach_sessions: true,
        environment: SessionEnvironment::new(Ambient::client(&[])),
        max_output_bytes: 1_000,
    };
    let mut reworded = asked_for.clone();
    reworded.prompt = "Do something else.".to_owned();
    let mut paused = asked_for.clone();
    paused.paused = true;
    for (since, by, runs) in [
        (reworded, By::Agent(&own), false),
        (asked_for.clone(), By::Person, false),
        (paused, By::Agent(&own), true),
    ] {
        for action in ["run", "resume"] {
            let before = triggers.save(asked_for.clone(), By::Agent(&own)).await;
            before.unwrap();
            let call = json!({"action": action, "name": "ci"});
            let call = tool.parse(call, /*workspace*/ None).unwrap();
            triggers.save(since.clone(), by).await.unwrap();
            let done = tool.run(call).await;
            let expected = match runs {
                true => Ok(()),
                false => Err(Refused::Changed("ci".to_owned())),
            };
            assert_eq!(done.map(drop), expected, "{action} {since:?} {by:?}");
        }
    }
}

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{ContentBlock, Message, ModelIdentity, ModelResponse, ToolCall},
    provider::{ScriptedProvider, ScriptedTurn},
    Rho, RunEvent, ScopedWorkspacePolicy, SessionId, SessionOptions, ToolCompletion, ToolHost,
    ToolHostCall, UserInput, Workspace,
};
use serde_json::{json, Value};

use super::*;
use rho_bot::test_support::channel_session_with_chat;

// Covers: the model-facing tool must authorize the outside-workspace archive
// before it opens or builds a cache. The allowed path exercises real SDK dispatch.
// Owner: host tool / SDK capability contract, not the storage query tests.
#[tokio::test]
async fn archive_access_is_authorized_before_search_execution() {
    let root = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let prior = rho_sessions::session::Session::create_in_root(root.path(), cwd.path()).unwrap();
    prior
        .append_message(&Message::user_text("permissionneedle"))
        .unwrap();
    let original = std::fs::read(prior.path()).unwrap();
    for allow_archive in [false, true] {
        let binding = SessionBinding::default();
        let tool = Sessions {
            reach: Reach::All,
            binding: binding.clone(),
            recall: Default::default(),
            max_output_bytes: rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
            environment: Default::default(),
            agent_concurrency: Some(rho_sessions::config::DEFAULT_AGENT_CONCURRENCY),
            max_session_depth: rho_sessions::config::DEFAULT_MAX_SESSION_DEPTH,
            root: Ok(root.path().to_path_buf()),
        };
        let provider = ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            [
                ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
                    ToolCall::new(
                        "search".into(),
                        "sessions".into(),
                        json!({"action":"search","query":"permissionneedle"}),
                    ),
                )])),
                ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
                    "done".into(),
                )])),
            ],
        );
        let mut policy = ScopedWorkspacePolicy::new().allow_read_paths();
        if allow_archive {
            policy = policy.allow_outside_workspace_paths();
        }
        let runtime = Rho::builder()
            .provider(provider)
            .workspace(Workspace::new(cwd.path()).unwrap())
            .workspace_policy(policy)
            .tool(tool)
            .build()
            .unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        binding.bind(session.id().as_str());
        let mut run = session
            .start(UserInput::text("search prior evidence"))
            .await
            .unwrap();
        let mut result = None;
        while let Some(event) = run.next_event().await {
            if let RunEvent::ToolFinished {
                result: completion, ..
            } = event
            {
                result = Some(completion);
            }
        }
        run.outcome().await.unwrap();
        match (allow_archive, result.unwrap()) {
            (true, ToolCompletion::Completed(output)) => {
                let output: Value = serde_json::from_str(output.content()).unwrap();
                assert_eq!(output["sessions"][0]["id"], prior.id());
            }
            (false, ToolCompletion::Failure(error)) => {
                assert_eq!(error.kind(), ToolErrorKind::PolicyDenied);
                assert!(!root.path().join("search-11.sqlite3").exists());
            }
            (_, other) => panic!("unexpected tool outcome: {other:?}"),
        }
        assert_eq!(std::fs::read(prior.path()).unwrap(), original);
        runtime.shutdown();
    }
}

// Covers: the core's argument schemas merge into the tool's as standalone
// schemas: an argument whose type the core defines once, such as `list`'s
// `state`, carries that definition instead of a `$ref` to a `$defs` the
// merged schema does not have, which providers reject (#1714).
// Owner: sessions tool schema, generated from the session-control core.
#[test]
fn control_arguments_carry_their_definitions() {
    let schema = input_schema(Some(&RecallStore::default()));
    let state = &schema["properties"]["state"];

    assert_eq!(
        (
            schema.to_string().contains("$ref"),
            // The job states, as `enum` or `oneOf` of `const`s.
            state.to_string().contains(r#""waiting_for_input""#),
        ),
        (false, true),
        "state: {state}"
    );
}

// Covers: an argument a model fills with `null`, as models do with the flat
// schema's unused arguments, counts as absent for every action: a history
// call is not refused for a control argument it does not take, and a `read`
// with a `null` anchor reads the live session, not history (#1714).
// Owner: sessions tool's argument routing.
#[test]
fn null_arguments_count_as_absent_for_every_action() {
    let route = |arguments: Value| match Action::parse(arguments) {
        Ok(Action::Index(_)) => "history",
        Ok(Action::Recall(_)) => "recall",
        Ok(Action::Control(_)) => "control",
        Err(_) => "refused",
    };
    let nulls = json!({
        "workspace": null, "prompt": null, "timeout_secs": null, "cursor": null,
        "anchor": null, "scope": null, "recall_id": null,
    });
    let with_nulls = |call: Value| {
        let mut call = call;
        for (name, null) in nulls.as_object().unwrap() {
            call.as_object_mut()
                .unwrap()
                .entry(name.clone())
                .or_insert(null.clone());
        }
        call
    };

    let routes: Vec<&str> = [
        json!({"action": "search", "query": "q"}),
        json!({"action": "recall", "recall_id": "r"}),
        json!({"action": "read", "session": "s", "anchor": "a"}),
        json!({"action": "read", "session": "s"}),
    ]
    .into_iter()
    .map(|call| route(with_nulls(call)))
    .collect();

    assert_eq!(routes, ["history", "recall", "history", "control"]);
}

/// The tool as the session `own` calls it, with the sessions of `root`.
fn own_host(root: &Path, cwd: &Path, own: &str, reach: Reach) -> ToolHost {
    let binding = SessionBinding::default();
    binding.bind(own);
    let tool = Sessions {
        reach,
        binding,
        recall: Some(RecallStore::default()),
        max_output_bytes: rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
        environment: Default::default(),
        agent_concurrency: None,
        max_session_depth: 0,
        root: Ok(root.to_path_buf()),
    };
    let policy = ScopedWorkspacePolicy::new()
        .allow_read_paths()
        .allow_outside_workspace_paths();
    ToolHost::builder()
        .tool(tool)
        .workspace(Workspace::new(cwd).unwrap())
        .workspace_policy(policy)
        .build()
        .unwrap()
}

async fn call(host: &ToolHost, arguments: Value) -> Result<String, String> {
    let output = host.invoke(ToolHostCall::new("sessions", arguments));
    match output.await {
        Ok(output) => Ok(output.content().to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

// Covers: a session that answers in a channel of the bot reads its own
// conversation, and no session but its bot's Rho chat, whatever its model
// passes: every action and scope the full tool has, with the id, handle and
// anchor of another session that holds the searched word, gives nothing of
// that session, and drives none.
// Owner: sessions tool, for a session that answers other people.
#[tokio::test]
async fn an_own_reach_gives_nothing_of_another_session() {
    let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let saved = |text: &str| {
        let session =
            rho_sessions::session::Session::create_in_root(root.path(), cwd.path()).unwrap();
        session.append_message(&Message::user_text(text)).unwrap();
        session.id().to_owned()
    };
    let (own, other) = (saved("needle mine"), saved("needle theirs"));
    let host = |reach| own_host(root.path(), cwd.path(), &own, reach);

    let search = json!({"action": "search", "query": "theirs", "scope": "all"});
    let found = call(&host(Reach::All), search).await.unwrap();
    let found: Value = serde_json::from_str(&found).unwrap();
    let theirs = &found["sessions"][0];
    assert_eq!(theirs["id"], other);
    let (handle, anchor) = (&theirs["session"], &theirs["excerpts"][0]["anchor"]);
    assert!(handle.is_string() && anchor.is_string(), "{found}");

    let (_fake, channel) = rho_bot::test_support::channel_session().await;
    let limited = host(Reach::Own(channel));
    let schema = input_schema(Some(&RecallStore::default()));
    let names = |argument: &str| {
        let names = schema["properties"][argument]["enum"].as_array().unwrap();
        names.clone()
    };
    let mut worked = std::collections::BTreeSet::new();
    for action in names("action").iter().chain([&json!("quiet_handoff")]) {
        for scope in names("scope").iter().chain([&Value::Null]) {
            for session in [&json!(other), handle] {
                // Its action's arguments alone, as another is refused.
                let taken = match action.as_str().unwrap() {
                    "search" => json!({"scope": scope, "query": "needle", "refresh": true}),
                    "read" => json!({"scope": scope, "session": session, "anchor": anchor}),
                    "recall" => json!({"recall_id": session}),
                    "list" => json!({}),
                    "new" => json!({"prompt": "hi", "workspace": cwd.path()}),
                    _ => json!({"session": session, "prompt": "hi"}),
                };
                let live = json!({"session": session});
                for mut arguments in [taken, live] {
                    arguments["action"] = action.clone();
                    let result = call(&limited, arguments.clone()).await;
                    let said = result.as_ref().unwrap_or_else(|error| error);
                    assert!(!said.contains("theirs"), "{arguments}: {said}");
                    if result.is_ok() {
                        assert!(!said.contains(&other), "{arguments}: {said}");
                        worked.insert(action.to_string());
                    }
                }
            }
        }
    }
    for elsewhere in [
        json!({"action": "search", "query": "needle", "machine": "*"}),
        json!({"action": "search", "query": "needle", "machine": "mac"}),
        json!({"action": "read", "session": "mac:handle", "anchor": anchor}),
    ] {
        let refused = format!("tool failed: {OWN_ONLY}");
        assert_eq!(call(&limited, elsewhere).await, Err(refused));
    }
    let cancel = json!({"action": "cancel", "session": other});
    let refused = call(&limited, cancel).await.unwrap_err();
    let why = rho_bot::Refused::NoOpenWork.to_string();
    assert!(refused.contains(&why), "{refused}");
    // It does find its own word and list its channel's work, and nothing else
    // worked at all.
    let worked: Vec<_> = worked.into_iter().collect();
    assert_eq!(worked, ["\"list\"", "\"search\""]);
}

// Covers: "@bot tell them what we decided", asked by someone who isn't the
// owner, that can't find or read the decision; a bot that reaches another
// bot's chat, another channel or an ordinary session; and a lookup that goes
// on in a chat, or from a session, that is no longer the bot's.
// Owner: sessions tool, for a session that answers in a channel.
#[tokio::test]
async fn a_channel_reads_the_rho_chat_of_its_own_bot_alone() {
    let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let saved = |text: &str| {
        let session =
            rho_sessions::session::Session::create_in_root(root.path(), cwd.path()).unwrap();
        session.append_message(&Message::user_text(text)).unwrap();
        SessionId::from_string(session.id()).unwrap()
    };
    let own = saved("What about the release?");
    let pips = saved("We decided: the release is on Friday.");
    let robins = saved("We decided: the release is on Monday.");
    saved("Another channel: the release is on Tuesday.");
    saved("An ordinary session: the release is on Sunday.");
    let search = json!({"action": "search", "query": "release"});

    // What a session finds of others, by the handle it is told to read them
    // with, and what it reads there.
    let reads = async |host: &ToolHost| {
        let page = call(host, search.clone()).await.unwrap();
        let page: Value = serde_json::from_str(&page).unwrap();
        let mut texts = Vec::new();
        for found in page["matches"].as_array().unwrap() {
            let Some(session) = found["session"].as_str() else {
                continue;
            };
            let anchor = &found["anchor"];
            let read = json!({"action": "read", "session": session, "anchor": anchor});
            let read: Value = serde_json::from_str(&call(host, read).await.unwrap()).unwrap();
            texts.push(read["text"].as_str().unwrap().to_owned());
        }
        assert_eq!(page["total_matches"], texts.len() + 1, "{page}");
        texts
    };
    let tool = |channel| own_host(root.path(), cwd.path(), own.as_str(), Reach::Own(channel));
    let friday = ["We decided: the release is on Friday."];
    let monday = ["We decided: the release is on Monday."];

    let (_pips_discord, pip, channel) = channel_session_with_chat(&pips).await;
    let of_pip = tool(channel);
    let (_robins_discord, _robin, channel) = channel_session_with_chat(&robins).await;
    let of_robin = tool(channel);
    assert_eq!(reads(&of_pip).await, friday);
    assert_eq!(reads(&of_robin).await, monday);

    // Nor by the handle and anchor of what the other finds.
    let everything = own_host(root.path(), cwd.path(), own.as_str(), Reach::All);
    let all = json!({"action": "search", "query": "release", "scope": "all"});
    let all: Value = serde_json::from_str(&call(&everything, all).await.unwrap()).unwrap();
    let others = all["sessions"].as_array().unwrap();
    assert_eq!(others.len(), 4);
    for other in others {
        let anchor = &other["excerpts"][0]["anchor"];
        let read = json!({"action": "read", "session": other["session"], "anchor": anchor});
        let is_pips = other["id"] == pips.as_str();
        assert_eq!(call(&of_pip, read).await.is_ok(), is_pips, "{other}");
    }

    pip.set_chat(&robins).unwrap();
    assert_eq!(reads(&of_pip).await, monday);
    pip.forget_session(&SessionId::from_string("channel").unwrap());
    assert_eq!(reads(&of_pip).await, [""; 0]);
}

// Covers: what rho's tools tell a model, their schemas, the agents they
// offer and the errors that list runtimes included, leaves out Kiro while it
// is a preview, so no agent starts it unasked; yet `kiro` is accepted, by
// the schema too, from one told to use it.
// Owner: application tool registry (the text for models).
#[test]
fn text_for_models_leaves_out_kiro_which_still_works() {
    use rho_sessions::session::command::{params::NewParams, parse_arguments, Action};
    use rho_sessions::tools::sdk_registry::inventory_fixture::every_tool;

    let root = tempfile::tempdir().unwrap();
    let (_, tools) = every_tool(
        super::host(crate::usage::ledger(cfg!(test))),
        root.path(),
        rho_sessions::config::EditTool::default(),
    );
    let mut told: Vec<String> = tools
        .tools()
        .iter()
        .map(|tool| {
            let spec = tool.spec();
            format!("{}: {} {}", spec.name, spec.description, spec.input_schema)
        })
        .collect();
    // What `rho mcp serve` tells other agents.
    told.extend(Action::ALL.into_iter().map(|action| {
        let schema = serde_json::Value::Object(action.input_schema());
        format!("{}: {} {schema}", action.name(), action.description())
    }));
    let new = |runtime: &str| {
        let call = json!({"workspace": "/w", "prompt": "go", "runtime": runtime});
        parse_arguments::<NewParams>("new", call.as_object().unwrap().clone())
    };
    told.push(new("nonsense").unwrap_err().to_string());
    told.push(
        "nonsense"
            .parse::<rho_other_agents::agent_runtime::AgentRuntime>()
            .unwrap_err()
            .to_string(),
    );
    let on_rho = rho_other_agents::runtime_options::RuntimeOptionError::OnRho {
        options: "platform".into(),
    };
    told.push(on_rho.to_string());

    let names = |runtime: &str| -> Vec<&String> {
        let names = told.iter();
        names
            .filter(|text| text.to_lowercase().contains(runtime))
            .collect()
    };
    assert_eq!(names("kiro"), Vec::<&String>::new());
    // The texts that name runtimes are among those read: the `sessions`
    // tool, the server's `new`, and the three errors.
    assert_eq!(names("antigravity").len(), 5);
    let runtime = &Action::New.input_schema()["properties"]["runtime"];
    assert!(!runtime.to_string().contains("enum"), "{runtime}");
    assert!(new("kiro").is_ok());
}

// Covers: every tool rho serves an agent, as listed to it, fits the
// description Claude Code keeps whole, so none reaches the agent cut short,
// whether or not the daemon wakes the session (each says how results reach
// the agent, which differs). agy kept a 20,000
// character description whole (`ANTIGRAVITY_MCP_DESCRIPTION_KEPT`), so
// what fits Claude Code fits agy too.
// Owner: daemon sessions on an external runtime (served tools' listing).
#[test]
fn every_served_tool_fits_the_description_claude_code_keeps() {
    use rho_other_agents::agent_runtime::AgentRuntime;
    use rho_pull_requests::{PullRequests, ScriptedForge};
    use rho_sessions::{
        app::served_tools::{
            fixture::{description_chars, served_set},
            CLAUDE_MCP_DESCRIPTION_LIMIT,
        },
        tools::sdk_registry::IdleDelivery,
    };

    let mut seen = Vec::new();
    for idle in [IdleDelivery::WakeTurn, IdleDelivery::NextPrompt] {
        let root = tempfile::tempdir().unwrap();
        let inbox = PullRequests::open(root.path(), Arc::new(ScriptedForge::default()))
            .inbox(&rho_sdk::SessionId::new(), root.path());
        let set = served_set(
            host(crate::usage::ledger(cfg!(test))),
            root.path(),
            AgentRuntime::Antigravity,
            idle,
            inbox,
        );
        let too_long: Vec<(String, usize)> = description_chars(&set)
            .into_iter()
            .filter(|(_, chars)| *chars > CLAUDE_MCP_DESCRIPTION_LIMIT)
            .collect();
        let lists_ui = set.tools().iter().any(|tool| tool.spec().name == "ui");
        seen.push((idle, lists_ui, too_long));
    }

    assert_eq!(
        seen,
        vec![
            (IdleDelivery::WakeTurn, true, Vec::new()),
            (IdleDelivery::NextPrompt, true, Vec::new()),
        ],
        "(woken, the served set lists `ui`, served tools (name, description \
         characters) over Claude Code's {CLAUDE_MCP_DESCRIPTION_LIMIT}-character \
         description limit)"
    );
}

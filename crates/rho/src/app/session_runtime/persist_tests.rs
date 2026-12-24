use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{MessageOrigin, SessionId};
use rho_sdk::model::{AbortedAssistant, AssistantMessage, ContentBlock, Message, ToolCall};

use super::{Anchor, SaveScope, SessionStorage, Steered, StoredSession, TurnDisplay};
use crate::{
    agent::{AgentCapabilities, ToolCapability},
    app::session_runtime::{
        test_support::idle_built, ChildChoice, ChoiceWrite, SessionRuntime, StartedSessions,
    },
    config::Config,
    diagnostics::RuntimeDiagnostics,
    permission::PermissionMode,
    tools::sdk_registry::{AppToolSet, ToolSetOptions},
};

// Covers: a compaction that rewrites history before or during the turn must
// not make display copy unrelated rows, even once history grows past the
// turn's old position; the turn then shows its final reply instead. A
// continuation of an empty conversation holds to the first row it wrote.
// Owner: session runtime turn persistence
#[test]
fn turn_display_follows_only_history_that_extends_the_turn() {
    let earlier = Message::user_text("earlier");
    let input = Message::user_text("input");
    let reply = Message::assistant_text("reply");
    let summary = Message::user_text("summary");
    let later = Message::assistant_text("later");

    let shown = Message::user_text("shown");

    // Compacted mid-turn, after a save wrote the reply.
    let mut display = TurnDisplay::new(shown.clone(), input.clone(), 1, /*user_origin*/ None);
    let extended = vec![earlier.clone(), input.clone(), reply.clone()];
    let pending = display.pending_rows(&extended, SaveScope::Step);
    assert_eq!(pending.rows, vec![shown.clone(), reply.clone()]);
    display.mark_written(pending);
    let compacted = vec![summary.clone(), reply.clone(), later.clone()];
    assert!(!display.follows(&compacted));
    assert_eq!(
        display.pending_rows(&compacted, SaveScope::Settle).rows,
        Vec::<Message>::new()
    );

    // Compacted before the first save, then grown past the turn's position.
    let mut display = TurnDisplay::new(shown.clone(), input, 1, /*user_origin*/ None);
    for (history, written) in [
        (vec![summary.clone()], vec![shown]),
        (vec![summary, reply, later.clone(), later], Vec::new()),
    ] {
        assert!(!display.follows(&history));
        let pending = display.pending_rows(&history, SaveScope::Step);
        assert_eq!(pending.rows, written);
        display.mark_written(pending);
    }

    // A continuation of an empty conversation, compacted after a save
    // wrote its first row.
    let reply = Message::assistant_text("reply");
    let mut display = TurnDisplay::continuing(Anchor::Empty { first: None });
    let extended = vec![reply.clone()];
    let pending = display.pending_rows(&extended, SaveScope::Step);
    assert_eq!(pending.rows, vec![reply.clone()]);
    display.mark_written(pending);
    let next = Message::assistant_text("next");
    assert!(display.follows(&[reply.clone(), next.clone()]));
    assert!(!display.follows(&[Message::user_text("summary"), next.clone()]));

    // Its first save stopped at a background result whose row is not
    // recorded yet, then a compaction rewrote history.
    let result = Message::BoundaryInput(vec![ContentBlock::Text("result".into())].into());
    let mut display = TurnDisplay::continuing(Anchor::Empty { first: None });
    let pending = display.pending_rows(std::slice::from_ref(&result), SaveScope::Step);
    assert_eq!(pending.rows, Vec::<Message>::new());
    display.mark_written(pending);
    assert!(!display.follows(&[Message::user_text("summary"), next]));
}

// Covers: a turn's saves key its model replies (whole or aborted) and its
// steers by their place in the turn, counting rows earlier saves wrote, and
// leave other rows, as a host's batch of calls, unkeyed.
// Owner: session runtime turn persistence
#[test]
fn turn_saves_key_replies_and_steers_in_turn_order() {
    let input = Message::user_text("input");
    let reply = |text: &str| {
        Message::assistant(AssistantMessage::from_content(vec![ContentBlock::Text(
            text.into(),
        )]))
    };
    let result = Message::ToolResult(rho_sdk::model::ToolResult::succeeded("call", "file").into());
    let batch = Message::assistant_text("host batch");
    let steer = Message::user_text("[stamped] use tabs");
    let steer_shown = Message::user_text("use tabs");
    let aborted = Message::AbortedAssistant(Arc::new(AbortedAssistant {
        content: vec![ContentBlock::Text("partial".into())],
        ..Default::default()
    }));
    let mut display = TurnDisplay::new(input.clone(), input.clone(), 0, /*user_origin*/ None);
    display.steered.push(Steered {
        model: steer.clone(),
        shown: steer_shown.clone(),
        origin: None,
    });
    let names = display.turn_keys.clone();

    let mut history = vec![input.clone()];
    for (added, scope, rows, keys) in [
        (
            vec![reply("a")],
            SaveScope::Step,
            vec![input.clone(), reply("a")],
            vec![(1, names.reply(1))],
        ),
        // A step save stops at a user row, whose shown row may not be
        // recorded yet.
        (
            vec![result.clone(), batch.clone(), steer, reply("b")],
            SaveScope::Step,
            vec![result, batch],
            Vec::new(),
        ),
        (
            vec![aborted.clone()],
            SaveScope::Settle,
            vec![steer_shown, reply("b"), aborted],
            vec![
                (0, names.steer(1)),
                (1, names.reply(2)),
                (2, names.reply(3)),
            ],
        ),
    ] {
        history.extend(added);
        let pending = display.pending_rows(&history, scope);
        assert_eq!(
            (pending.rows.clone(), pending.marks.keys.clone()),
            (rows, keys.into_iter().collect())
        );
        display.mark_written(pending);
    }
}

// Covers: a turn's saves mark who wrote its message and each steer on the
// row that save writes for it, once, at its place in that save; a person's
// rows carry no mark.
// Owner: session runtime turn persistence
#[test]
fn turn_saves_mark_message_origins_on_their_rows() {
    let sender = |name: &str| MessageOrigin::session(SessionId::new(name), Some(name.into()));
    let (prompter, steerer) = (sender("prompter"), sender("steerer"));
    let input = Message::user_text("input");
    let reply = Message::assistant_text("reply");
    let steer = Message::user_text("[from session] use tabs");
    let steer_shown = Message::user_text("use tabs");
    let person_steer = Message::user_text("also lint");
    let mut display = TurnDisplay::new(input.clone(), input.clone(), 0, Some(prompter.clone()));
    display.steered.push(Steered {
        model: steer.clone(),
        shown: steer_shown.clone(),
        origin: Some(steerer.clone()),
    });
    display.steered.push(Steered {
        model: person_steer.clone(),
        shown: person_steer.clone(),
        origin: None,
    });

    let mut history = vec![input.clone()];
    for (added, rows, origins) in [
        (
            vec![reply.clone()],
            vec![input, reply.clone()],
            vec![(0, prompter)],
        ),
        (
            vec![person_steer.clone(), reply.clone(), steer, reply.clone()],
            vec![person_steer, reply.clone(), steer_shown, reply],
            vec![(2, steerer)],
        ),
    ] {
        history.extend(added);
        let pending = display.pending_rows(&history, SaveScope::Settle);
        assert_eq!(
            (pending.rows.clone(), pending.marks.origins.clone()),
            (rows, origins)
        );
        display.mark_written(pending);
    }
}

// Covers: a refusal rolls back only a turn that produced nothing but model
// replies; a turn that ran tools or took other input keeps its history, and a
// compacted turn cannot be cut at its old position.
// Owner: session runtime turn persistence
#[test]
fn only_a_prompt_answered_by_replies_alone_rolls_back() {
    let earlier = Message::user_text("earlier");
    let input = Message::user_text("input");
    let reply = Message::assistant_text("refused");
    let call = Message::Assistant(
        (vec![ContentBlock::ToolCall(ToolCall::new(
            "call".into(),
            "read_file".into(),
            serde_json::json!({}),
        ))])
        .into(),
    );
    let result = Message::ToolResult(rho_sdk::model::ToolResult::succeeded("call", "file").into());
    let steer = Message::user_text("steer");
    let display = TurnDisplay::new(input.clone(), input.clone(), 1, /*user_origin*/ None);

    for (history, expected) in [
        (vec![earlier.clone(), input.clone(), reply.clone()], Some(1)),
        (
            vec![earlier.clone(), input.clone(), call, result, reply.clone()],
            None,
        ),
        (
            vec![earlier.clone(), input.clone(), steer, reply.clone()],
            None,
        ),
        (vec![Message::user_text("summary"), reply], None),
    ] {
        assert_eq!(display.prompt_only_start(&history), expected, "{history:?}");
    }
}

// Covers: a background result reaches history before the pump records the
// row shown for it, so a step save must wait for that row rather than write
// the model's copy; once recorded, the shown row takes its place in order.
// Owner: session runtime turn persistence
#[test]
fn turn_display_shows_recorded_rows_for_background_results() {
    let input = Message::user_text("input");
    let result = Message::user_text("<background result>");
    let card = Message::System("card".into());
    let reply = Message::assistant_text("reply");
    let history = vec![input.clone(), result.clone(), reply.clone()];
    let mut display = TurnDisplay::new(input.clone(), input.clone(), 0, /*user_origin*/ None);

    let pending = display.pending_rows(&history, SaveScope::Step);
    assert_eq!(pending.rows, vec![input]);
    display.mark_written(pending);

    display.applied.push_back((result, card.clone()));
    let pending = display.pending_rows(&history, SaveScope::Step);
    assert_eq!(pending.rows, vec![card, reply]);
    display.mark_written(pending);
    assert_eq!(
        display.pending_rows(&history, SaveScope::Settle).rows,
        Vec::<Message>::new()
    );
}

// Covers: a fork whose child settings are edited before its first prompt
// keeps what its parent's agent saw of files once it is opened again from
// disk. A miss lets the agent's next `write` wipe out a person's change.
// Kills: a first save that only the runtime binds the tools at.
// Owner: session runtime persistence, whoever makes the first save.
#[tokio::test]
async fn a_fork_first_saved_by_a_child_edit_keeps_what_its_parent_saw() {
    use rho_sdk::{ScopedWorkspacePolicy, ToolHost, ToolHostCall, Workspace};
    use serde_json::json;

    let root = tempfile::tempdir().unwrap();
    let notes = root.path().join("notes.md");
    let config = Config::with_model("test", "model", "none");
    let file_tools = || {
        let options = ToolSetOptions::new(AgentCapabilities::new(
            ["read_file", "write"]
                .map(|name| ToolCapability::parse(name.to_owned()))
                .into(),
        ));
        AppToolSet::new(&config, RuntimeDiagnostics::new(&config), options)
    };
    let call = async |tools: &AppToolSet, name: &str, arguments| {
        let policy = ScopedWorkspacePolicy::new()
            .allow_read_paths()
            .allow_write_paths();
        let mut host = ToolHost::builder()
            .workspace(Workspace::new(root.path()).unwrap())
            .workspace_policy(policy);
        for tool in tools.tools() {
            host = host.tool_shared(Arc::clone(tool));
        }
        let host = host.build().unwrap();
        host.invoke(ToolHostCall::new(name, arguments))
            .await
            .is_ok()
    };

    std::fs::write(&notes, "parent saw this\n").unwrap();
    let parent = StoredSession::create_in_root(root.path(), root.path()).unwrap();
    let parents = file_tools();
    parents.bind_storage(Some(&parent));
    let read = call(&parents, "read_file", json!({"path": "notes.md"})).await;

    let id = rho_sdk::SessionId::new();
    let mut built = idle_built(&config, id.clone()).await;
    built.tools = file_tools();
    let (file_root, file_id) = (root.path().to_owned(), id.to_string());
    let storage = SessionStorage::unsaved(
        root.path().to_owned(),
        Box::new(move || {
            StoredSession::create_with_id_in_root_for_test(&file_root, &file_root, &file_id)
        }),
    );
    let fork = SessionRuntime::for_tests(built, storage, &config);
    // As `open_fork` does, once the runtime holds the tools.
    fork.built.tools.inherit_seen_files(&parent);
    let plan = StartedSessions::default().with_permission_mode(Some(PermissionMode::Plan));
    fork.choice_editor()
        .save(ChildChoice::Own(plan), ChoiceWrite::Edit)
        .unwrap();
    fork.shutdown().await;

    std::fs::write(&notes, "a person's change\n").unwrap();
    let (fork, _) =
        StoredSession::open_by_id_in_root(root.path(), root.path(), id.as_str()).unwrap();
    let reopened = file_tools();
    reopened.bind_storage(Some(&fork));
    let write = json!({"path": "notes.md", "content": "the agent's\n"});
    let wrote = call(&reopened, "write", write).await;

    assert_eq!(
        (read, wrote, std::fs::read_to_string(&notes).unwrap()),
        (true, false, "a person's change\n".to_owned())
    );
}

use std::{
    future::Future,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;
use rho_protocol::{MessageOrigin, SessionId};
use rho_sdk::{
    model::{AbortedAssistant, AssistantMessage, ContentBlock, Message, ToolCall},
    SessionStore, SteeringId, UserInput,
};

use super::{
    steers::{SteerRow, Steered},
    Anchor, Receipt, SaveScope, SessionStorage, SteerSave, StoredSession, TurnDisplay,
};
use crate::{
    agent::{AgentCapabilities, ToolCapability},
    app::session_runtime::{
        test_support::{idle_built, idle_runtime},
        ChildChoice, ChoiceWrite, SessionRuntime, StartedSessions,
    },
    config::Config,
    diagnostics::RuntimeDiagnostics,
    session::{
        settled_turn::TurnEnd,
        tree::{MessageKey, SessionTree},
    },
    tools::{
        sdk_registry::{AppToolSet, ToolSetOptions},
        todo::restated_for_tests,
    },
};
use rho_other_agents::permission::PermissionMode;

/// Bounds each wait on an explicit signal; never the way a test syncs.
const TRIPWIRE: Duration = Duration::from_secs(30);

/// The display rows in `stored`'s file, in the order saves wrote them.
fn shown(stored: &StoredSession) -> Vec<Message> {
    SessionTree::load(stored.path())
        .unwrap()
        .nodes_in_storage_order()
        .flat_map(|node| node.shown_rows())
        .map(|(_, row)| row.message.clone())
        .collect()
}

/// A session file no save can write until the test lets it, as on a slow
/// disk.
struct SlowDisk {
    release: mpsc::Sender<()>,
    held: std::thread::JoinHandle<Result<(), mpsc::RecvTimeoutError>>,
}

impl SlowDisk {
    /// Returns once saves to `stored` wait.
    fn under(stored: StoredSession) -> Self {
        let (release, released) = mpsc::channel();
        let (holding, holds) = mpsc::channel();
        let held = std::thread::spawn(move || {
            let mut answer = Ok(());
            stored
                .with_session_tree(|_| {
                    holding.send(()).unwrap();
                    answer = released.recv_timeout(TRIPWIRE);
                    Ok(())
                })
                .unwrap();
            answer
        });
        holds.recv_timeout(TRIPWIRE).unwrap();
        Self { release, held }
    }

    /// Lets saves write again; fails when they had stopped the caller for
    /// so long that the disk gave up.
    fn answer(self) -> Result<(), mpsc::RecvTimeoutError> {
        let _ = self.release.send(());
        self.held.join().unwrap()
    }
}

// Covers: a compaction that rewrites history before or during the turn must
// not make display copy unrelated rows, even once history grows past the
// turn's old position; the turn goes on after its last saved row where the
// compaction kept it, and else shows its final reply instead. A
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

    // Compacted mid-turn, after a save wrote the reply: gone, then kept.
    let mut display = TurnDisplay::new(
        shown.clone(),
        input.clone(),
        1,
        /*user_origin*/ None,
        /*about*/ None,
    );
    let extended = vec![earlier.clone(), input.clone(), reply.clone()];
    let pending = display.pending_rows(&extended, SaveScope::Step);
    assert_eq!(pending.rows, vec![shown.clone(), reply.clone()]);
    let _ = display.mark_written(pending);
    let compacted = vec![summary.clone(), later.clone()];
    assert!(display.appended(&compacted).is_none());
    assert_eq!(
        display.pending_rows(&compacted, SaveScope::Settle).rows,
        Vec::<Message>::new()
    );
    let mut compacted = vec![summary.clone(), reply.clone(), later.clone()];
    for written in [vec![later.clone()], vec![summary.clone()]] {
        let pending = display.pending_rows(&compacted, SaveScope::Settle);
        assert_eq!(pending.rows, written);
        let _ = display.mark_written(pending);
        compacted.push(summary.clone());
    }

    // Compacted before the first save, then grown past the turn's position.
    let mut display = TurnDisplay::new(
        shown.clone(),
        input,
        1,
        /*user_origin*/ None,
        /*about*/ None,
    );
    for (history, written) in [
        (vec![summary.clone()], vec![shown]),
        (vec![summary, reply, later.clone(), later], Vec::new()),
    ] {
        assert!(display.appended(&history).is_none());
        let pending = display.pending_rows(&history, SaveScope::Step);
        assert_eq!(pending.rows, written);
        let _ = display.mark_written(pending);
    }

    // A continuation of an empty conversation, compacted after a save
    // wrote its first row.
    let reply = Message::assistant_text("reply");
    let mut display = TurnDisplay::continuing(Anchor::Empty { first: None });
    let extended = vec![reply.clone()];
    let pending = display.pending_rows(&extended, SaveScope::Step);
    assert_eq!(pending.rows, vec![reply.clone()]);
    let _ = display.mark_written(pending);
    let next = Message::assistant_text("next");
    assert!(display.appended(&[reply.clone(), next.clone()]).is_some());
    assert!(display
        .appended(&[Message::user_text("summary"), next.clone()])
        .is_none());

    // Its first save stopped at a background result whose row is not
    // recorded yet, then a compaction rewrote history.
    let result = Message::BoundaryInput(vec![ContentBlock::Text("result".into())].into());
    let mut display = TurnDisplay::continuing(Anchor::Empty { first: None });
    let pending = display.pending_rows(std::slice::from_ref(&result), SaveScope::Step);
    assert_eq!(pending.rows, Vec::<Message>::new());
    let _ = display.mark_written(pending);
    assert!(display
        .appended(&[Message::user_text("summary"), next])
        .is_none());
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
    let mut display = TurnDisplay::new(
        input.clone(),
        input.clone(),
        0,
        /*user_origin*/ None,
        /*about*/ None,
    );
    display.steered.push(Steered {
        model: steer.clone(),
        shown: steer_shown.clone(),
        origin: None,
        save: None,
        id: None,
        row: SteerRow::Unwritten,
    });
    let names = display.turn_keys.clone();
    let unrecorded = Message::user_text("not recorded");

    let mut history = vec![input.clone()];
    for (added, scope, rows, keys) in [
        (
            vec![reply("a")],
            SaveScope::Step,
            vec![input.clone(), reply("a")],
            vec![(1, names.reply(1))],
        ),
        // A step save stops at a user row whose shown row is not recorded.
        (
            vec![
                result.clone(),
                batch.clone(),
                steer,
                unrecorded.clone(),
                reply("b"),
            ],
            SaveScope::Step,
            vec![result, batch, steer_shown],
            vec![(2, names.steer(1))],
        ),
        (
            vec![aborted.clone()],
            SaveScope::Settle,
            vec![unrecorded, reply("b"), aborted],
            vec![(1, names.reply(2)), (2, names.reply(3))],
        ),
    ] {
        history.extend(added);
        let pending = display.pending_rows(&history, scope);
        assert_eq!(
            (pending.rows.clone(), pending.marks.keys.clone()),
            (rows, keys.into_iter().collect())
        );
        let _ = display.mark_written(pending);
    }
}

// Covers: a compaction's checklist restatement, which only the model reads, is
// saved as a row someone sees, or keeps a step save from the rows after it;
// or the keys, or where the next save begins, go wrong past it, also when the
// next compaction moves it. A steer with its text still shows.
// Owner: session runtime turn persistence
#[test]
fn a_checklist_restatement_is_no_row_of_a_turn() {
    let reply = |text: &str| {
        Message::assistant(AssistantMessage::from_content(vec![ContentBlock::Text(
            text.into(),
        )]))
    };
    let input = Message::user_text("input");
    let summary = Message::user_text("summary");
    let (first, second) = (restated_for_tests("first"), restated_for_tests("second"));
    let steer = restated_for_tests("pasted");
    let mut display = TurnDisplay::new(
        input.clone(),
        input.clone(),
        0,
        /*user_origin*/ None,
        /*about*/ None,
    );
    display.steered.push(Steered {
        model: steer.clone(),
        shown: steer.clone(),
        origin: None,
        save: None,
        id: None,
        row: SteerRow::Unwritten,
    });
    let names = display.turn_keys.clone();

    let mut history = vec![input.clone(), reply("a"), first.clone()];
    for (then, rows, keys) in [
        (
            vec![input.clone(), reply("a"), first.clone(), reply("b")],
            vec![input, reply("a")],
            vec![(1, names.reply(1))],
        ),
        (
            vec![summary.clone(), reply("b"), second.clone()],
            vec![reply("b")],
            vec![(0, names.reply(2))],
        ),
        (
            vec![summary, reply("b"), second, reply("c"), steer.clone()],
            Vec::new(),
            Vec::new(),
        ),
        (
            Vec::new(),
            vec![reply("c"), steer],
            vec![(0, names.reply(3)), (1, names.steer(1))],
        ),
    ] {
        let pending = display.pending_rows(&history, SaveScope::Step);
        assert_eq!(
            (pending.rows.clone(), pending.marks.keys.clone()),
            (rows, keys)
        );
        let _ = display.mark_written(pending);
        history = then;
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
    let mut display = TurnDisplay::new(
        input.clone(),
        input.clone(),
        0,
        Some(prompter.clone()),
        /*about*/ None,
    );
    display.steered.push(Steered {
        model: steer.clone(),
        shown: steer_shown.clone(),
        origin: Some(steerer.clone()),
        save: None,
        id: None,
        row: SteerRow::Unwritten,
    });
    display.steered.push(Steered {
        model: person_steer.clone(),
        shown: person_steer.clone(),
        origin: None,
        save: None,
        id: None,
        row: SteerRow::Unwritten,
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
        let _ = display.mark_written(pending);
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
    let display = TurnDisplay::new(
        input.clone(),
        input.clone(),
        1,
        /*user_origin*/ None,
        /*about*/ None,
    );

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
    let mut display = TurnDisplay::new(
        input.clone(),
        input.clone(),
        0,
        /*user_origin*/ None,
        /*about*/ None,
    );

    let pending = display.pending_rows(&history, SaveScope::Step);
    assert_eq!(pending.rows, vec![input]);
    let _ = display.mark_written(pending);

    display.applied.push_back((result, card.clone()));
    let pending = display.pending_rows(&history, SaveScope::Step);
    assert_eq!(pending.rows, vec![card, reply]);
    let _ = display.mark_written(pending);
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
        AppToolSet::new(
            crate::tools::sdk_registry::test_host(),
            &config,
            RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled),
            options,
        )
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

/// The conversation a daemon that opens `stored`'s file gives the model.
fn model_reads(stored: &StoredSession) -> Vec<Message> {
    let tree = SessionTree::load(stored.path()).unwrap();
    let leaf = tree.active_leaf_id().expect("a saved session has a leaf");
    tree.state_for(leaf).unwrap().model
}

// Covers: a message is saved for the model with the row that shows it, and
// still only once after the run saved it too. Saved later, a daemon killed in
// between, or before a compaction at the turn's start is done, shows a message
// that no later request has.
// Owner: session runtime turn persistence
#[tokio::test]
async fn a_shown_message_is_saved_for_the_model_too_and_once() {
    let home = tempfile::tempdir().unwrap();
    let config = Config::with_test_model();
    let mut runtime = idle_runtime(home.path(), &config).await;
    let prompt = runtime.begin_prompt(&config).await.unwrap();
    let (display, model) = (UserInput::text("/shown"), UserInput::text("read"));
    let checkpoint = runtime
        .install_turn_checkpoint(&display, &model, /*origin*/ None, /*about*/ None)
        .unwrap();
    let stored = runtime.storage.file().unwrap().clone();
    let session = runtime.built.session.clone();
    let before = session.history();
    let [display, model] = [display, model].map(|input| Message::User(input.blocks().into()));
    let reply = Message::assistant_text("reply");

    runtime.insert_user_message(&checkpoint, &prompt).unwrap();
    let cut_off = (shown(&stored), model_reads(&stored));
    // The run adds it itself.
    let live = session.history();
    session.append_message(model.clone()).unwrap();
    session.append_message(reply.clone()).unwrap();
    checkpoint.0.save(session.snapshot()).await.unwrap();

    let with = |rows: &[&Message]| {
        let rows = rows.iter().map(|row| (*row).clone());
        before.iter().cloned().chain(rows).collect::<Vec<_>>()
    };
    assert_eq!(cut_off, (vec![display.clone()], with(&[&model])));
    assert_eq!(live, before);
    assert_eq!(
        (shown(&stored), model_reads(&stored)),
        (vec![display, reply.clone()], with(&[&model, &reply]))
    );
}

// Covers: a turn that fails before its run took the message on still saves how
// it ended. The live history lacks the message then, and a save of it under
// the revision that has it is refused.
// Owner: session runtime turn persistence
#[tokio::test]
async fn a_turn_that_fails_before_its_run_saves_its_end() {
    let home = tempfile::tempdir().unwrap();
    let config = Config::with_test_model();
    let mut runtime = idle_runtime(home.path(), &config).await;
    let prompt = runtime.begin_prompt(&config).await.unwrap();
    let input = UserInput::text("prompt");
    let checkpoint = runtime
        .install_turn_checkpoint(&input, &input, /*origin*/ None, /*about*/ None)
        .unwrap();
    let stored = runtime.storage.file().unwrap().clone();

    runtime.insert_user_message(&checkpoint, &prompt).unwrap();
    let saved = runtime.persist_turn(
        &checkpoint,
        TurnEnd::Failed.into(),
        /*assistant_text*/ None,
    );

    assert_eq!(saved.map_err(|error| error.to_string()), Ok(()));
    assert_eq!(shown(&stored), [Message::User(input.blocks().into())]);
}

/// Runs `save` on the runtime's one worker while `disk` holds it up, and
/// `other` on the same worker once it waits. Fails when `other` could not run
/// until the disk gave up.
async fn save_beside<T>(
    disk: SlowDisk,
    other: impl FnOnce() + Send + 'static,
    save: impl Future<Output = T>,
) -> (T, Result<(), mpsc::RecvTimeoutError>) {
    // An earlier save may have left this task beside the worker. Back on it,
    // nothing runs `other` before the save blocks.
    tokio::task::yield_now().await;
    let other = tokio::spawn(async move {
        other();
        disk.answer()
    });
    let saved = save.await;
    (saved, other.await.unwrap())
}

// Covers: while the disk holds up a save of a turn's prompt, of a step or of
// its end, the only async worker still runs other tasks, those that record
// what the turn shows included, and the turn goes on only once the save is in
// the file, each after the one before.
// Owner: session runtime turn persistence
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_save_waiting_on_the_disk_leaves_the_worker_free() {
    let test = async {
        let home = tempfile::tempdir().unwrap();
        let config = Config::with_test_model();
        let mut runtime = idle_runtime(home.path(), &config).await;
        let prompt = runtime.begin_prompt(&config).await.unwrap();
        let input = UserInput::text("prompt");
        let checkpoint = runtime
            .install_turn_checkpoint(&input, &input, /*origin*/ None, /*about*/ None)
            .unwrap();
        let stored = runtime.storage.file().unwrap().clone();
        let reads_display = || {
            let checkpoint = checkpoint.clone();
            move || drop(checkpoint.keys())
        };
        let user = Message::User(input.blocks().into());
        let reply = Message::assistant_text("reply");
        let last = Message::assistant_text("last");

        let disk = SlowDisk::under(stored.clone());
        let (saved, prompt_ran) = save_beside(disk, reads_display(), async {
            runtime.insert_user_message(&checkpoint, &prompt)
        })
        .await;
        saved.unwrap();
        let after_prompt = shown(&stored);

        let session = runtime.built.session.clone();
        session.append_message(user.clone()).unwrap();
        session.append_message(reply.clone()).unwrap();
        let disk = SlowDisk::under(stored.clone());
        let step = checkpoint.0.save(session.snapshot());
        let (saved, step_ran) = save_beside(disk, reads_display(), step).await;
        saved.unwrap();
        let after_step = shown(&stored);

        session.append_message(last.clone()).unwrap();
        let disk = SlowDisk::under(stored.clone());
        let (saved, end_ran) = save_beside(disk, reads_display(), async {
            runtime.persist_turn(
                &checkpoint,
                TurnEnd::Completed.into(),
                /*assistant_text*/ None,
            )
        })
        .await;
        saved.unwrap();

        assert_eq!([prompt_ran, step_ran, end_ran], [Ok(()); 3]);
        assert_eq!(
            [after_prompt, after_step, shown(&stored)],
            [
                vec![user.clone()],
                vec![user.clone(), reply.clone()],
                vec![user, reply, last],
            ]
        );
    };
    // The test's own future is polled off the worker.
    tokio::spawn(test).await.unwrap();
}

// Covers: of steers with the same words, each kept one is saved once under
// its own key and tells its host then, and one that was withdrawn neither is
// nor tells. Kills: a message taken back that a later load takes for read,
// while the one that was read runs again.
// Owner: session runtime turn persistence
#[test]
fn a_kept_steer_is_saved_under_its_own_key_among_equal_ones() {
    let input = Message::user_text("input");
    let steer = Message::user_text("[stamped] again");
    let saved = Arc::new(Mutex::new(Vec::new()));
    let mut display = TurnDisplay::new(
        input.clone(),
        input.clone(),
        0,
        /*user_origin*/ None,
        /*about*/ None,
    );
    let key = |name: &str| MessageKey::new(name);
    for (name, row) in [
        ("withdrawn", SteerRow::Withdrawn),
        ("first", SteerRow::Unwritten),
        ("second", SteerRow::Unwritten),
    ] {
        let saved = Arc::clone(&saved);
        display.steered.push(Steered {
            model: steer.clone(),
            shown: Message::user_text("again"),
            origin: None,
            save: Some(SteerSave {
                about: None,
                key: key(name),
                saved: Receipt::new(move || saved.lock().unwrap().push(name)),
            }),
            id: None,
            row,
        });
    }

    let mut history = vec![input];
    let mut keys = Vec::new();
    for _ in 0..2 {
        history.push(steer.clone());
        let pending = display.pending_rows(&history, SaveScope::Step);
        keys.extend(pending.marks.keys.iter().map(|(_, key)| key.clone()));
        let written = display.mark_written(pending);
        written.iter().for_each(Receipt::run);
    }

    assert_eq!(
        (keys, saved.lock().unwrap().clone()),
        (vec![key("first"), key("second")], vec!["first", "second"])
    );
}

// Covers: a compaction that takes the turn's rows and a steer from history
// leaves the kept steer its row and its receipt at the next save, a step's
// too, once the run said it applied it. One with the same words that the run
// has not applied gets neither.
// Kills: a message the model read that runs again after a compaction, and one
// it never read that is lost.
// Owner: session runtime turn persistence
#[test]
fn a_kept_steer_a_compaction_took_is_saved_as_read() {
    let input = Message::user_text("input");
    let saved = Arc::new(Mutex::new(Vec::new()));
    let mut display = TurnDisplay::new(
        input.clone(),
        input.clone(),
        0,
        /*user_origin*/ None,
        /*about*/ None,
    );
    let pending = display.pending_rows(&[input, Message::assistant_text("reply")], SaveScope::Step);
    let _ = display.mark_written(pending);
    for name in ["read", "unread"] {
        let id = SteeringId::from_string(name).unwrap();
        if name == "read" {
            display.steered.applied.insert(id.clone());
        }
        let saved = Arc::clone(&saved);
        display.steered.push(Steered {
            model: Message::user_text("[stamped] again"),
            shown: Message::user_text("again"),
            origin: None,
            save: Some(SteerSave {
                about: None,
                key: MessageKey::new(name),
                saved: Receipt::new(move || saved.lock().unwrap().push(name)),
            }),
            id: Some(id),
            row: SteerRow::Unwritten,
        });
    }

    let mut rows = Vec::new();
    for scope in [SaveScope::Step, SaveScope::Settle] {
        let pending = display.pending_rows(&[Message::user_text("summary")], scope);
        let keys = pending.marks.keys.iter().map(|(_, key)| key.clone());
        rows.push((pending.rows.clone(), keys.collect::<Vec<_>>()));
        let written = display.mark_written(pending);
        written.iter().for_each(Receipt::run);
    }

    assert_eq!(
        (rows, saved.lock().unwrap().clone()),
        (
            vec![
                (
                    vec![Message::user_text("again")],
                    vec![MessageKey::new("read")]
                ),
                (Vec::new(), Vec::new()),
            ],
            vec!["read"],
        )
    );
}

// Covers: changing the defaults for children as a refusal returns to its
// previous node must keep the edit and drop the refused prompt.
// Owner: session runtime persistence.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_child_edit_during_refusal_rollback_keeps_both_changes() {
    tokio::spawn(async {
        let home = tempfile::tempdir().unwrap();
        let runtime = idle_runtime(home.path(), &Config::with_test_model()).await;
        let stored = runtime.storage.file().unwrap();
        let first = Message::user_text("first");
        stored.append_message(&first).unwrap();
        let base = stored
            .session_tree()
            .unwrap()
            .active_leaf_id()
            .unwrap()
            .clone();
        stored
            .append_message(&Message::user_text("refused"))
            .unwrap();
        let editor = runtime.choice_editor();
        let next = ChildChoice::Own(
            StartedSessions::default().with_permission_mode(Some(PermissionMode::Plan)),
        );
        let asked = next.clone();
        let disk = SlowDisk::under(stored.clone());
        // The edit runs on the replacement worker once the rollback waits
        // for the cursor. Neither operation may invalidate the other's read.
        tokio::task::yield_now().await;
        let edit = tokio::spawn(async move {
            disk.answer().unwrap();
            editor.save(asked, ChoiceWrite::Edit)
        });
        runtime.started_sessions.select_leaf(stored, &base).unwrap();
        edit.await.unwrap().unwrap();
        assert_eq!(model_reads(stored), vec![first]);
        assert_eq!(ChildChoice::saved_in(stored).unwrap(), next);
    })
    .await
    .unwrap();
}

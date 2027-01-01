use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{DiscordMessage, MessageOrigin};
use rho_providers::model::{Message, ModelIdentity, ToolResult};
use rho_sdk::{CompactionState, Revision, SessionId, SessionSnapshot};

use super::super::loaded_history::active_display_from_tree;
use super::super::search_evidence;
use super::super::settled_turn::{TurnEnd, TurnMark, TurnSave, UserRow};
use super::super::tree::{
    DisplayKeys, DisplayMarks, DisplayRowOrigin, HandoffAgent, MessageKey, NodeId, RowPrompt,
    SessionNodeKind, SessionTree, SessionTreeItemContent, ShownOutput, StoredCompactionFacts,
    StoredStateTransition,
};
use super::super::Session;
use super::NodeMarks;

pub(in crate::session) fn snapshot(
    session: &Session,
    revision: u64,
    history: Vec<Message>,
) -> SessionSnapshot {
    compacted_snapshot(session, revision, history, CompactionState::default())
}

fn compacted_snapshot(
    session: &Session,
    revision: u64,
    history: Vec<Message>,
    compaction: CompactionState,
) -> SessionSnapshot {
    SessionSnapshot::new(
        SessionId::from_string(session.id().to_owned()).unwrap(),
        Revision::from_u64(revision),
        history,
        ModelIdentity::new("provider", "api", "model"),
        compaction,
    )
    .with_prompt_cache_key(format!("rho:{}", session.id()))
}

pub(in crate::session) fn create_session() -> (tempfile::TempDir, tempfile::TempDir, Session) {
    let root = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    (root, cwd, session)
}

// Covers: a daemon can die after the append but before receipt cleanup.
// Owner: session storage; reopening must find the UUID with the result.
#[cfg(unix)]
#[test]
fn process_consumption_survives_an_interrupted_commit() -> anyhow::Result<()> {
    let (root, cwd, session) = create_session();
    let id = session.id().to_owned();
    let process = uuid::Uuid::new_v4().to_string();
    session.save_snapshot(&snapshot(&session, 1, Vec::new()), &[])?;
    let pending = |candidate: &str| candidate == process;
    assert!(session.consumed_processes(pending)?.is_empty());

    let result = snapshot(&session, 2, vec![Message::user_text("task ended")]);
    let mut turn = TurnMark::from(TurnSave::Step);
    turn.consumed_processes.push(process.clone());
    session.interrupt_next_append_for_tests(super::Interrupted::Fails);
    assert!(session
        .save_turn(&result, result.history(), DisplayMarks::default(), turn)
        .is_err());
    drop(session);

    let (reopened, history) = Session::open_by_id_in_root(root.path(), cwd.path(), &id)?;
    assert_eq!(history.len(), 1);
    assert_eq!(reopened.consumed_processes(pending)?, vec![process]);
    Ok(())
}

// Covers: the durable pre-turn baseline is a session start, not a phantom turn.
// Owner: session tree projection; assert classification, not picker label copy.
#[test]
fn empty_root_is_session_start_and_remains_restorable() -> anyhow::Result<()> {
    let (_root, _cwd, session) = create_session();
    let baseline = snapshot(&session, 1, Vec::new());
    session.save_snapshot(&baseline, &[])?;
    let baseline_id = session.active_checkpoint_target()?.unwrap().0;
    let first_turn = snapshot(&session, 2, vec![Message::user_text("first prompt")]);
    session.save_snapshot(&first_turn, first_turn.history())?;
    // Missing user text alone must not classify a later commit as a session
    // start: it carries the turn before it on.
    let assistant_turn = snapshot(
        &session,
        3,
        vec![
            Message::user_text("first prompt"),
            Message::assistant_text("reply"),
        ],
    );
    session.save_snapshot(&assistant_turn, &assistant_turn.history()[1..])?;

    let tree = SessionTree::load(session.path())?;
    let items = tree.turn_items()?;
    assert!(
        matches!(
            items
                .iter()
                .map(|item| &item.content)
                .collect::<Vec<_>>()
                .as_slice(),
            [
                SessionTreeItemContent::SessionStart,
                SessionTreeItemContent::Turn { .. }
            ]
        ),
        "{items:?}"
    );
    assert_eq!(items[0].id, baseline_id);
    session.set_leaf(&baseline_id)?;
    assert_eq!(
        session.snapshot_for_resume(baseline.provider().clone(), "unused".into())?,
        baseline
    );
    assert!(session.active_display_history()?.is_empty());
    Ok(())
}

// Covers: `/tree` lists one row for each prompt however many nodes its turn
// saved: the row names the turn's last node, so restoring it gives the
// conversation once the turn ended, follows the row its first node follows,
// and keeps where its prompt was saved, which names the message a replay
// shows; a branch from that node starts a row of its own, and the row
// holding the active leaf is the active one; a node names the prompt of the
// turn that saved it.
// Owner: session tree projection.
#[test]
fn turn_rows_join_the_nodes_that_carry_a_prompt_on() -> anyhow::Result<()> {
    let (_root, _cwd, session) = create_session();
    let system = || Message::System("prompt".into());
    let saved = |revision: u64, history: Vec<Message>, shown: usize| {
        let snapshot = snapshot(&session, revision, history);
        let rows = &snapshot.history()[snapshot.history().len() - shown..];
        session.save_snapshot_node(&snapshot, rows, DisplayMarks::default(), UserRow::Context)
    };
    let user = Message::user_text;
    let reply = Message::assistant_text;
    // A host that saves before the first prompt, then at each step.
    let start = saved(1, vec![system()], 0)?;
    let first = saved(2, vec![system(), user("first")], 1)?;
    let first_end = saved(3, vec![system(), user("first"), reply("one")], 1)?;
    let second_start = saved(
        4,
        vec![system(), user("first"), reply("one"), user("second")],
        1,
    )?;
    let second = [system(), user("first"), reply("one"), user("second")];
    let second_end = saved(5, [&second[..], &[reply("two")]].concat(), 1)?;
    // Back to the first turn's end, then a prompt that is still running.
    session.set_leaf(&first_end)?;
    let branch = saved(
        6,
        vec![system(), user("first"), reply("one"), user("other")],
        1,
    )?;

    let tree = SessionTree::load(session.path())?;
    let rows = tree
        .turn_items()?
        .into_iter()
        .map(|item| (item.content, (item.id, item.parent, item.run), item.active))
        .collect::<Vec<_>>();
    // A node a turn saved after its prompt still names that prompt.
    assert_eq!(
        [&first_end, &second_end, &branch].map(|node| tree.turn_prompt(node)),
        ["first", "second", "other"].map(|prompt| Some(prompt.to_owned()))
    );
    let row = |text: &str, run: &[&NodeId], parent: &NodeId, active| {
        let run = run.iter().map(|&node| node.clone()).collect::<Vec<_>>();
        let id = run.last().unwrap().clone();
        let prompt = RowPrompt {
            source: rho_protocol::TreePromptSource::Person,
            origin: DisplayRowOrigin {
                node: run[0].clone(),
                row: 0,
            },
            key: None,
            text: Some(text.to_owned()),
        };
        (
            SessionTreeItemContent::Turn {
                prompt: Some(prompt),
                end: None,
            },
            (id, Some(parent.clone()), run),
            active,
        )
    };
    assert_eq!(
        rows,
        [
            (
                SessionTreeItemContent::SessionStart,
                (start.clone(), None, vec![start.clone()]),
                false
            ),
            row("first", &[&first, &first_end], &start, false),
            row("second", &[&second_start, &second_end], &first_end, false),
            row("other", &[&branch], &first_end, true),
        ]
    );
    Ok(())
}

// Covers: a turn from Discord listed, summed up or found by the JSON its model
// reads rather than by what people wrote.
// Owner: session tree projection.
#[test]
fn a_turn_from_discord_is_listed_by_its_askers_words() -> anyhow::Result<()> {
    let (_root, _cwd, session) = create_session();
    let said = |name: &str, text: &str| DiscordMessage::new(name, text, /*bot*/ false);
    let mut john = said("john", "@rho why?\nnow");
    let hash = "0123456789abcdef0123456789abcdef";
    john.avatar_url = Some(format!("https://cdn.discordapp.com/avatars/1/{hash}.png"));
    john.member_avatar_url = Some(format!(
        "https://cdn.discordapp.com/guilds/50/users/1/avatars/{hash}.png"
    ));
    let mut matt = said("matt", "it\rbroke\r\nagain");
    matt.owner = true;
    let origin = MessageOrigin::discord(
        "1",
        "john",
        "agents",
        vec![matt, john],
        /*older_left_out*/ false,
    );
    let marks = DisplayMarks {
        origins: vec![(0, origin.clone())],
        ..DisplayMarks::default()
    };
    let snapshot = snapshot(
        &session,
        1,
        vec![Message::user_text(r#"{"text":"@rho why?\\nnow"}"#)],
    );
    let node =
        session.save_snapshot_node(&snapshot, snapshot.history(), marks, UserRow::Context)?;

    let tree = SessionTree::load(session.path())?;
    let listed = tree.turn_items()?.into_iter().map(|row| match row.content {
        SessionTreeItemContent::Turn { prompt, .. } => prompt.and_then(|prompt| prompt.text),
        other => panic!("not a turn: {other:?}"),
    });
    let asked = Some("@rho why?\nnow".to_owned());
    assert_eq!(
        (listed.collect::<Vec<_>>(), tree.turn_prompt(&node)),
        (vec![asked.clone()], asked.clone())
    );
    let summary = tree.summary_record(session.path(), Path::new("/"))?.summary;
    assert_eq!(summary.last_user_message, asked);
    let rows = active_display_from_tree(&tree)?;
    assert_eq!(rows[0].message_origin.as_ref(), Some(&origin));
    let locations = vec![None; rows.len()];
    let found = search_evidence::extract(&rows, locations);
    let found: Vec<_> = found.iter().map(|found| &*found.text).collect();
    assert_eq!(
        found,
        ["matt: it\n  broke\n  again\n\njohn: @rho why?\n  now"]
    );
    Ok(())
}

// Covers: a turn that compacts part way saves its later steps on the
// compaction's row, yet its prompt's row says how the turn ended, also once
// a prompt branches from that row's node, which ends on a row of its own;
// the turn's first node is found from the node it began at, past the
// compaction.
// Owner: session tree projection.
#[test]
fn a_turn_that_compacts_part_way_ends_on_its_prompts_row() -> anyhow::Result<()> {
    let (_root, _cwd, session) = create_session();
    let leaf = || {
        session
            .active_checkpoint_target()
            .map(|target| target.unwrap().0)
    };
    let (user, reply) = (Message::user_text, Message::assistant_text);
    session.save_snapshot(&snapshot(&session, 1, Vec::new()), &[])?;
    let start = leaf()?;
    session.save_snapshot(
        &snapshot(&session, 2, vec![user("prompt")]),
        &[user("prompt")],
    )?;
    let prompt = leaf()?;
    let compacted = CompactionState::from_parts(1, 1, Some(Revision::from_u64(3)));
    let summary = vec![user("summary")];
    session.save_snapshot(
        &compacted_snapshot(&session, 3, summary.clone(), compacted.clone()),
        &[],
    )?;
    let compaction = leaf()?;
    let settled = [summary, vec![reply("done")]].concat();
    session.save_turn(
        &compacted_snapshot(&session, 4, settled, compacted),
        &[reply("done")],
        DisplayMarks::default(),
        TurnMark::settling(TurnSave::Step, TurnEnd::Completed.into()),
    )?;
    let last = leaf()?;
    session.set_leaf(&prompt)?;
    let branched = [user("prompt"), user("branch"), reply("stopped")];
    session.save_turn(
        &snapshot(&session, 5, branched.to_vec()),
        &branched[1..],
        DisplayMarks::default(),
        TurnMark::settling(TurnSave::Step, TurnEnd::Cancelled.into()),
    )?;
    let branch = leaf()?;

    let tree = SessionTree::load(session.path())?;
    let rows = tree
        .turn_items()?
        .into_iter()
        .map(|item| match item.content {
            SessionTreeItemContent::Compaction(_) => (None, item.run),
            content => (Some(content), item.run),
        })
        .collect::<Vec<_>>();
    let turn = SessionTreeItemContent::Turn {
        prompt: Some(RowPrompt {
            source: rho_protocol::TreePromptSource::Person,
            origin: DisplayRowOrigin {
                node: prompt.clone(),
                row: 0,
            },
            key: None,
            text: Some("prompt".into()),
        }),
        end: Some(TurnEnd::Completed),
    };
    assert_eq!(
        (rows, tree.turn_start(&start, &last)),
        (
            vec![
                (
                    Some(SessionTreeItemContent::SessionStart),
                    vec![start.clone()]
                ),
                (Some(turn), vec![prompt.clone()]),
                (None, vec![compaction, last.clone()]),
                (
                    Some(SessionTreeItemContent::Turn {
                        prompt: Some(RowPrompt {
                            source: rho_protocol::TreePromptSource::Person,
                            origin: DisplayRowOrigin {
                                node: branch.clone(),
                                row: 0,
                            },
                            key: None,
                            text: Some("branch".into()),
                        }),
                        end: Some(TurnEnd::Cancelled),
                    }),
                    vec![branch.clone()]
                ),
            ],
            Some(&prompt)
        )
    );
    Ok(())
}

// Covers: a quiet session's compaction moving its `updated_at`, by which the
// lists sort it and `rho -c` picks it, or another compaction not moving it,
// as the transcript reads back.
// Owner: session tree projection
#[test]
fn a_quiet_compaction_is_no_activity() -> anyhow::Result<()> {
    const HOUR: u64 = 3600;
    for (quiet, moves_by) in [(true, 0), (false, HOUR)] {
        let (_root, cwd, session) = create_session();
        let prompt = [Message::user_text("prompt")];
        let before = session
            .save_snapshot_mirrored_record(&snapshot(&session, 1, prompt.to_vec()), &prompt)?;
        let compacted = CompactionState::from_parts(1, 1, Some(Revision::from_u64(2)));
        let marks = NodeMarks {
            compaction: Some(StoredCompactionFacts {
                previous_messages: 1,
                current_messages: 1,
                previous_tokens: 0,
                current_tokens: 0,
                cost_usd_micros: None,
                handoff: None,
                instructions: None,
                quiet,
                handoff_agent: HandoffAgent::default(),
            }),
            ..NodeMarks::default()
        };
        let summary = vec![Message::user_text("summary")];
        session.save_node(
            &compacted_snapshot(&session, 2, summary, compacted),
            &[],
            marks,
        )?;
        // The compaction's record, as if it ran an hour later.
        let text = std::fs::read_to_string(session.path())?;
        let (earlier, last) = text.trim_end().rsplit_once('\n').unwrap();
        let mut last: serde_json::Value = serde_json::from_str(last)?;
        last["timestamp"] = (before.summary.updated_at + HOUR).to_string().into();
        std::fs::write(session.path(), format!("{earlier}\n{last}\n"))?;

        let after =
            SessionTree::load(session.path())?.summary_record(session.path(), cwd.path())?;

        assert_eq!(
            after.summary.updated_at - before.summary.updated_at,
            moves_by,
            "quiet: {quiet}"
        );
    }
    Ok(())
}

// Covers: a separator added to a complete last line, or a torn record
// repaired before a save, must not shift the records used when rewinding.
// Owner: session persistence.
#[test]
fn branches_remain_selectable_across_tail_repair() -> anyhow::Result<()> {
    for tail in ["", "\n\n{\"type\":\"node\""] {
        let (_root, _cwd, session) = create_session();
        let save = |revision, text: &str| {
            let snapshot = snapshot(
                &session,
                revision,
                vec![Message::user_text(text.to_owned())],
            );
            session.save_snapshot_node(&snapshot, &[], DisplayMarks::default(), UserRow::Context)
        };
        let first = save(1, "first")?;
        let file = std::fs::read_to_string(session.path())?;
        std::fs::write(session.path(), format!("{}{tail}", file.trim_end()))?;
        let second = save(2, "second")?;
        save(3, "third")?;
        for (id, text) in [(first, "first"), (second, "second")] {
            session.set_leaf(&id)?;
            let tree = SessionTree::load(session.path())?;
            assert_eq!(
                tree.active_state().unwrap().model,
                vec![Message::user_text(text)]
            );
        }
    }
    Ok(())
}

// Covers: an old branch is read before a runtime rebuild. A later save
// must not be lost by publishing that now-stale selection.
// Owner: session persistence.
#[test]
fn a_branch_selection_cannot_overtake_a_save() -> anyhow::Result<()> {
    let (_root, _cwd, session) = create_session();
    let first = snapshot(&session, 1, vec![Message::user_text("old")]);
    session.save_snapshot(&first, &[])?;
    let target = session.session_tree()?.active_leaf_id().unwrap().clone();
    let next = snapshot(&session, 2, vec![Message::user_text("new")]);
    session.save_snapshot(&next, &[])?;
    let prepared = session.prepare_selection(&target)?;
    let newest = snapshot(&session, 3, vec![Message::user_text("latest")]);
    session.save_snapshot(&newest, &[])?;
    assert!(session.select_prepared(prepared).is_err());
    assert_eq!(
        SessionTree::load(session.path())?
            .active_state()
            .unwrap()
            .model,
        newest.history()
    );
    session.set_leaf(&target)?;
    assert_eq!(
        session.session_tree()?.active_state().unwrap().model,
        first.history()
    );
    Ok(())
}

// Covers: a replaced file must not supply another node at the same
// offset when reading a prepared selection.
// Owner: session record reader.
#[test]
fn a_changed_record_cannot_supply_an_old_branch() -> anyhow::Result<()> {
    let (_root, _cwd, session) = create_session();
    let first = snapshot(&session, 1, vec![Message::user_text("first prompt")]);
    session.save_snapshot(&first, &[])?;
    let target = session.session_tree()?.active_leaf_id().unwrap().clone();
    let next = snapshot(&session, 2, vec![Message::user_text("current prompt")]);
    session.save_snapshot(&next, &[])?;
    let tree = session.session_tree()?;
    let plan = tree.restore_plan(&target)?;
    let file = std::fs::read_to_string(session.path())?;
    let other = tree.active_leaf_id().unwrap();
    std::fs::write(
        session.path(),
        file.replacen(target.as_str(), other.as_str(), 1),
    )?;
    assert!(plan
        .read()
        .unwrap_err()
        .to_string()
        .contains("file changed"));
    assert_eq!(tree.active_state().unwrap().model, next.history());
    Ok(())
}

// Covers: saves leave the cached active state as a pending replay. Deltas,
// rewritten prefixes, and compactions built on it, and readers after it, must
// match a fresh reload, without depending on a stale disk parse.
// Owner: session persistence
#[test]
fn sequential_saves_match_fresh_reload() {
    let (_root, _cwd, session) = create_session();
    let compacted = CompactionState::from_parts(1, 3, Some(Revision::from_u64(6)))
        .with_removed_tokens(30)
        .with_last_compaction_tokens(40, 10);
    let at = |revision: u64, history: &[&str], compaction: &CompactionState| {
        let history = history.iter().copied().map(Message::user_text).collect();
        compacted_snapshot(&session, revision, history, compaction.clone())
    };
    let resume = || {
        session
            .snapshot_for_resume(
                ModelIdentity::new("unused", "unused", "unused"),
                "unused".into(),
            )
            .unwrap()
    };
    let none = CompactionState::default();
    let saves = [
        at(1, &["u1"], &none),
        at(2, &["u1", "a1"], &none),
        at(3, &["u1", "a1", "u2"], &none),
        at(4, &["u1", "a1", "u2", "a2"], &none),
        at(5, &["u1", "a1", "u2", "a2", "u3"], &none),
        at(6, &["summary"], &compacted),
        at(7, &["summary", "a3"], &compacted),
        at(8, &["edited", "a3", "u4"], &compacted),
    ];
    for (index, snapshot) in saves.iter().enumerate() {
        session.save_snapshot(snapshot, &[]).unwrap();
        // A mid-chain read must leave the pending replay intact.
        if index == 2 {
            assert_eq!(resume(), *snapshot);
        }
    }

    let cached = session.session_tree().unwrap();
    let reloaded = SessionTree::load(session.path()).unwrap();
    assert_eq!(cached.facts(), reloaded.facts());
    assert_eq!(
        cached.active_state().map(|state| state.model.clone()),
        reloaded.active_state().map(|state| state.model.clone())
    );
    assert_eq!(resume(), saves[saves.len() - 1]);
    let transitions: Vec<_> = reloaded
        .nodes_in_storage_order()
        .map(|node| {
            let stored = match node.transition() {
                StoredStateTransition::Snapshot { .. } | StoredStateTransition::SnapshotRefs(_) => {
                    "snapshot"
                }
                StoredStateTransition::SnapshotDelta { .. } => "delta",
            };
            let previous_messages = node.compaction_facts().map(|facts| facts.previous_messages);
            (node.kind(), stored, previous_messages)
        })
        .collect();
    assert_eq!(
        transitions,
        [
            (SessionNodeKind::Commit, "snapshot", None),
            (SessionNodeKind::Commit, "delta", None),
            (SessionNodeKind::Commit, "delta", None),
            (SessionNodeKind::Commit, "delta", None),
            (SessionNodeKind::Commit, "delta", None),
            (SessionNodeKind::Compaction, "snapshot", Some(5)),
            (SessionNodeKind::Commit, "delta", None),
            (SessionNodeKind::Commit, "snapshot", None),
        ]
    );
}

// Covers: the keys a save gives its display rows survive a fresh load of
// the transcript, on the rows they were given to, so a replay or the search
// index reading the file names a live turn's messages as it showed them.
// Owner: session persistence
#[test]
fn keyed_display_rows_load_with_their_keys() {
    let (_root, _cwd, session) = create_session();
    let rows = [
        Message::user_text("prompt"),
        Message::assistant_text("reply"),
    ];
    let marks = DisplayMarks {
        keys: DisplayKeys::from([(1, MessageKey::new("turn-1"))]),
        ..DisplayMarks::default()
    };
    session
        .save_turn(
            &snapshot(&session, 1, rows.to_vec()),
            &rows,
            marks,
            TurnSave::Step.into(),
        )
        .unwrap();

    let loaded = active_display_from_tree(&SessionTree::load(session.path()).unwrap()).unwrap();
    assert_eq!(
        loaded.into_iter().map(|row| row.key).collect::<Vec<_>>(),
        vec![None, Some(MessageKey::new("turn-1"))]
    );
}

// Covers: what results showed that the model did not get loads on the rows
// of their own calls, whether saved with the result or by a later node, and
// though calls after it reused the id, one of them interrupted; no message
// the model gets holds it.
// Owner: session persistence
#[test]
fn saved_outputs_load_on_their_calls_results() {
    let (_root, _cwd, session) = create_session();
    let result = |id: &str, text: &str| Message::ToolResult(ToolResult::succeeded(id, text).into());
    let output = |call: &str, newer: usize, diff: &str| {
        Arc::new(ShownOutput {
            call: call.into(),
            newer,
            diff: Some(diff.into()),
            script_calls: None,
            todo: None,
            surfaces: Vec::new(),
        })
    };
    let mut history = Vec::new();
    for (revision, (rows, outputs)) in [
        (
            vec![result("a", "1"), result("b", "2"), result("a", "3")],
            vec![output("a", 1, "a1")],
        ),
        (
            vec![Message::assistant_text("next")],
            vec![output("b", 0, "b1")],
        ),
        (
            vec![
                result("a", "4"),
                Message::ToolResult(ToolResult::interrupted("a").into()),
            ],
            vec![output("a", 0, "a3")],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        history.extend(rows.clone());
        let marks = DisplayMarks {
            outputs,
            ..DisplayMarks::default()
        };
        session
            .save_turn(
                &snapshot(&session, revision as u64 + 1, history.clone()),
                &rows,
                marks,
                TurnMark::settling(TurnSave::Step, TurnEnd::Completed.into()),
            )
            .unwrap();
    }

    let tree = SessionTree::load(session.path()).unwrap();
    let diffs: Vec<_> = active_display_from_tree(&tree)
        .unwrap()
        .into_iter()
        .map(|row| row.output.and_then(|output| output.diff.clone()))
        .collect();
    let diff = |text: &str| Some(text.to_owned());
    assert_eq!(
        diffs,
        vec![diff("a1"), diff("b1"), None, None, diff("a3"), None]
    );
    let grouped = super::super::TreeReader::of(&session)
        .feed_plan(/*after*/ None)
        .unwrap()
        .unwrap()
        .groups()
        .flat_map(|group| group.unwrap().rows)
        .collect::<Vec<_>>();
    assert_eq!(grouped, active_display_from_tree(&tree).unwrap());
    let leaf = tree.active_leaf_id().unwrap();
    assert_eq!(session.history_for_node(leaf).unwrap(), history);
}

// Covers: a turn's final save records how the turn ended, and its rows load
// with it, while other saves' rows load with none. A node a later rho wrote,
// with an end or a field this one does not know, still loads, its end read
// as unknown, as rho before turn ends reads the field this one writes.
// Owner: session persistence
#[test]
fn a_turns_final_save_records_how_it_ended() {
    let (_root, _cwd, session) = create_session();
    let prompt = [Message::user_text("prompt")];
    let reply = [Message::assistant_text("reply")];
    let history = [prompt.clone(), reply.clone()].concat();
    session
        .save_snapshot(&snapshot(&session, 1, prompt.to_vec()), &prompt)
        .unwrap();
    session
        .save_turn(
            &snapshot(&session, 2, history.clone()),
            &reply,
            DisplayMarks::default(),
            TurnMark::settling(TurnSave::Step, TurnEnd::Cancelled.into()),
        )
        .unwrap();
    let ends = |session: &Session| {
        active_display_from_tree(&SessionTree::load(session.path()).unwrap())
            .unwrap()
            .into_iter()
            .map(|row| row.turn_end)
            .collect::<Vec<_>>()
    };
    assert_eq!(ends(&session), vec![None, Some(TurnEnd::Cancelled)]);

    let text = std::fs::read_to_string(session.path()).unwrap();
    let mut lines: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let last = lines.last_mut().unwrap();
    last["turn_end"] = "abandoned".into();
    last["a_later_field"] = serde_json::json!({"kept": true});
    let rewritten: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(session.path(), rewritten).unwrap();
    assert_eq!(ends(&session), vec![None, Some(TurnEnd::Unknown)]);
}

// Covers: the keys of the rows a session saved are read from every branch
// of its tree, so a prompt key still names a message on a branch the session
// moved away from.
// Owner: session persistence
#[test]
fn saved_message_keys_cover_every_branch() -> anyhow::Result<()> {
    let (_root, _cwd, session) = create_session();
    let system = || Message::System("prompt".into());
    let start = session.save_snapshot_node(
        &snapshot(&session, 1, vec![system()]),
        &[],
        DisplayMarks::default(),
        UserRow::Context,
    )?;
    let keyed = |revision: u64, text: &str, key: &str| {
        let history = vec![system(), Message::user_text(text)];
        let snapshot = snapshot(&session, revision, history);
        let rows = &snapshot.history()[1..];
        session.save_snapshot_node(
            &snapshot,
            rows,
            DisplayMarks {
                keys: vec![(0, MessageKey::new(key))],
                ..DisplayMarks::default()
            },
            UserRow::Context,
        )
    };
    keyed(2, "first", "prompt-a")?;
    session.set_leaf(&start)?;
    keyed(3, "other", "prompt-b")?;

    assert_eq!(
        session.saved_message_keys()?,
        vec![MessageKey::new("prompt-a"), MessageKey::new("prompt-b")]
    );
    Ok(())
}

// Covers: an external append that grows the transcript must not be ignored by
// the cached tree on the next save.
// Owner: session persistence
#[test]
fn external_file_growth_is_visible_on_next_save() {
    let (_root, _cwd, session) = create_session();
    let first = snapshot(&session, 1, vec![Message::user_text("root")]);
    session.save_snapshot(&first, first.history()).unwrap();
    let root_id = session
        .session_tree()
        .unwrap()
        .active_leaf_id()
        .unwrap()
        .clone();

    let sibling = snapshot(
        &session,
        2,
        vec![Message::user_text("root"), Message::assistant_text("side")],
    );
    session
        .save_snapshot(
            &sibling,
            std::slice::from_ref(sibling.history().last().unwrap()),
        )
        .unwrap();
    session.set_leaf(&root_id).unwrap();

    OpenOptions::new()
        .append(true)
        .open(session.path())
        .unwrap()
        .write_all(
            b"{\"type\":\"set_leaf\",\"timestamp\":\"1\",\"target_id\":\"missing-external\"}\n",
        )
        .unwrap();

    let error = session
        .save_snapshot(
            &snapshot(
                &session,
                3,
                vec![Message::user_text("root"), Message::assistant_text("next")],
            ),
            &[Message::assistant_text("next")],
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("missing"),
        "cached tree ignored external growth: {error:#}"
    );
}

// Covers: a checklist restatement Rho 3.36 saved as a display row shows in a
// replay, an export or search, or as a prompt in the session tree or the
// session's list row; the rows around it lose their places, which name them to
// clients; or a message someone sent with that text goes with it.
// Owner: session persistence
#[test]
fn a_saved_checklist_restatement_is_shown_nowhere() -> anyhow::Result<()> {
    let (root, cwd, session) = create_session();
    let restated = crate::tools::todo::restated_for_tests("task");
    let prompt = Message::user_text("prompt");
    session.save_snapshot(
        &snapshot(&session, 1, vec![prompt.clone()]),
        std::slice::from_ref(&prompt),
    )?;
    let rows = [
        restated.clone(),
        Message::assistant_text("reply"),
        restated.clone(),
    ];
    let marks = DisplayMarks {
        keys: DisplayKeys::from([(2, MessageKey::new("steer"))]),
        ..DisplayMarks::default()
    };
    let compacted = CompactionState::from_parts(1, 1, Some(Revision::from_u64(2)));
    let mut history = vec![prompt.clone()];
    history.extend(rows.clone());
    session.save_turn(
        &compacted_snapshot(&session, 2, history.clone(), compacted.clone()),
        &rows,
        marks,
        TurnSave::Step.into(),
    )?;
    history.push(restated.clone());
    session.save_turn(
        &compacted_snapshot(&session, 3, history, compacted),
        std::slice::from_ref(&restated),
        DisplayMarks::default(),
        TurnMark::settling(TurnSave::Step, TurnEnd::Completed.into()),
    )?;

    let tree = SessionTree::load(session.path())?;
    let shown = active_display_from_tree(&tree)?;
    let evidence = search_evidence::extract(&shown, vec![None; shown.len()]);
    // The last is the compaction's own row, after the three saved with it.
    assert_eq!(
        shown
            .iter()
            .map(|row| row.origin.as_ref().unwrap().row)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 3]
    );
    let kept = [&prompt, &rows[1], &restated];
    assert_eq!(
        shown
            .iter()
            .take(3)
            .map(|row| &row.message)
            .collect::<Vec<_>>(),
        kept
    );
    assert_eq!(evidence.len(), 3);
    let exported = Session::export_by_id_in_root(root.path(), cwd.path(), session.id())?;
    assert_eq!(
        exported
            .messages
            .iter()
            .take(3)
            .map(|row| &row.message)
            .collect::<Vec<_>>(),
        kept
    );
    assert_eq!(
        tree.summary_record(session.path(), cwd.path())?
            .summary
            .message_count,
        3
    );
    // The last node shows no prompt of its own, so it has no row of its own.
    assert_eq!(tree.turn_items()?.len(), 2);
    Ok(())
}

// Covers: an omitted map follows the actual parent, not the last record. A
// settings rewrite must not change descendants on another revision.
// Owner: session snapshot persistence.
#[test]
fn metadata_follows_the_parent_across_branches_and_rewrites() -> anyhow::Result<()> {
    let (_root, _cwd, session) = create_session();
    let save = |snapshot: &SessionSnapshot| {
        session.save_snapshot_node(snapshot, &[], DisplayMarks::default(), UserRow::Context)
    };
    let original = |revision| snapshot(&session, revision, vec![]).with_metadata("host", "first");
    let root = save(&original(1))?;
    save(&original(2))?;
    save(&original(3))?;
    save(&snapshot(&session, 4, vec![]))?;
    session.set_leaf(&root)?;
    save(&original(2))?;
    save(&original(2))?;
    session.set_leaf(&root)?;
    let text = std::fs::read_to_string(session.path())?;
    let maps: Vec<_> = text
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|row| {
            row["transition"]
                .get("delta")
                .map(|delta| delta.get("metadata").cloned())
        })
        .collect();
    assert_eq!(maps, [None, None, Some(serde_json::json!({})), None, None]);
    assert!(session.replace_session_metadata(&[("host", "edited")])?);
    let tree = SessionTree::load(session.path())?;
    let values = tree
        .nodes_in_storage_order()
        .map(|node| {
            let state = tree.state_for(node.id()).unwrap();
            state.snapshot.unwrap().metadata().get("host").cloned()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        values,
        [
            Some("first"),
            Some("edited"),
            Some("first"),
            None,
            Some("edited"),
            Some("edited")
        ]
        .map(|v| v.map(str::to_owned))
    );
    assert_eq!(tree.newest_node_metadata("host"), Some("edited"));
    Ok(())
}

// Covers: a branch switch while a child settings edit is being prepared
// must neither discard the selection nor reject the unrelated edit.
// Owner: session persistence.
#[test]
fn a_branch_switch_during_a_metadata_edit_keeps_both() -> anyhow::Result<()> {
    let (_root, _cwd, session) = create_session();
    let first = session.save_snapshot_node(
        &snapshot(&session, 1, vec![]),
        &[],
        DisplayMarks::default(),
        UserRow::Context,
    )?;
    session.save_snapshot(
        &snapshot(&session, 2, vec![Message::user_text("next")]),
        &[],
    )?;
    let switching = session.clone();
    let target = first.clone();
    super::BEFORE_METADATA_PUBLISH
        .with(|hook| hook.set(Some(Box::new(move || switching.set_leaf(&target).unwrap()))));
    assert!(session.replace_session_metadata(&[("host", "edited")])?);
    for tree in [session.session_tree()?, SessionTree::load(session.path())?] {
        assert_eq!(tree.active_leaf_id(), Some(&first));
        assert_eq!(tree.newest_node_metadata("host"), Some("edited"));
    }
    Ok(())
}

// Covers: a child edit during runtime rebuild cannot make a valid rewind
// fail or leave stale settings on its target.
// Owner: session persistence.
#[test]
fn a_metadata_edit_during_selection_keeps_both() -> anyhow::Result<()> {
    let (_root, _cwd, session) = create_session();
    let first = session.save_snapshot_node(
        &snapshot(&session, 1, vec![]),
        &[],
        DisplayMarks::default(),
        UserRow::Context,
    )?;
    let target = session.save_snapshot_node(
        &snapshot(&session, 2, vec![Message::user_text("next")]),
        &[],
        DisplayMarks::default(),
        UserRow::Context,
    )?;
    session.set_leaf(&first)?;
    let key = super::super::child_choice::STARTED_SESSION_DEFAULTS_METADATA;
    let prepared = session.prepare_selection(&target)?;
    session.replace_session_metadata(&[(key, "edited")])?;
    session.select_prepared(prepared)?;
    for tree in [session.session_tree()?, SessionTree::load(session.path())?] {
        assert_eq!(tree.active_leaf_id(), Some(&target));
        assert_eq!(
            tree.active_state()
                .unwrap()
                .snapshot
                .as_ref()
                .unwrap()
                .metadata()
                .get(key)
                .map(String::as_str),
            Some("edited")
        );
    }
    Ok(())
}

// Covers: a second cursor appending just after a settings rename must not
// leave the first cursor stamped as current without the new branch.
// Owner: session persistence.
#[test]
fn a_side_save_after_settings_publication_is_visible_to_the_next_save() -> anyhow::Result<()> {
    let (home, cwd, session) = create_session();
    let prompt = Message::user_text("prompt");
    session.save_snapshot(&snapshot(&session, 1, vec![prompt.clone()]), &[])?;
    let side = Session::from_parts(
        home.path(),
        cwd.path(),
        session.id().into(),
        session.path().to_owned(),
    )?;
    let answer = snapshot(&session, 2, vec![prompt, Message::assistant_text("answer")])
        .with_metadata("host", "edited");
    let next = answer.clone();
    super::AFTER_METADATA_PUBLISH.set(Some(Box::new(move || {
        side.save_snapshot(&next, &[]).unwrap()
    })));
    session.replace_session_metadata(&[("host", "edited")])?;
    assert_eq!(
        session.session_tree()?.active_state().unwrap().model,
        answer.history()
    );
    Ok(())
}

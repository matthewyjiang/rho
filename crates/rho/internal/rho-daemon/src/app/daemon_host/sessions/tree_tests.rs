use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use futures_util::FutureExt as _;
use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, ContentBlock, ErrorCode, MessageId, SessionChange, SessionConfigureParams,
    SessionTreeParams, TreeRowContent,
};
use rho_sdk::model::Message;
use tempfile::TempDir;
use tokio::time::timeout;

use super::super::{
    test_sessions::{load, sessions_folder, Load, TEST_BUDGET},
    LoadedSession, Sessions,
};
use super::rewind_to_wire;
use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore, TurnRecord},
    wire::session_to_wire,
};
use rho_pull_requests::ScriptedForge;
use rho_sessions::{
    caller_context::CallerContext,
    session::{
        tree::MessageKey,
        workspace_checkpoint::{CheckpointOutcome, WorkspaceCheckpointTracker},
        RunArtifacts, Session, SessionEngine,
    },
};

/// Saves `text` as a prompt of `session`'s conversation, under `key` as a
/// live turn would save it, and has its feed take the saved rows.
async fn prompt(session: &LoadedSession, text: &str, key: Option<&str>) {
    let mut runtime = session.engine.lock().await;
    let runtime = runtime.as_mut().unwrap().as_rho_mut().unwrap();
    runtime
        .append_context(
            text.into(),
            Message::user_text(text),
            key.map(MessageKey::new),
            [],
        )
        .unwrap();
    super::super::turn::save_transcript(session, runtime);
}

/// The prompts a client attaching now is replayed, by text.
fn replayed(session: &LoadedSession) -> Vec<(String, MessageId)> {
    session
        .feed
        .reset_replay_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            wire::SessionEvent::UserMessage {
                message, content, ..
            } => match content.as_slice() {
                [ContentBlock::Text { text }] => Some((text.clone(), message)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

// Covers: a client lists a session's tree with each turn's place in it, the
// row it follows and which row the conversation continues from, and finds
// each row's prompt in its transcript by the id a replay gives it, keyed by
// the live turn or not, on the branch it left too; a row it then selects is
// one the daemon takes.
// Owner: daemon session tree.
#[tokio::test]
async fn a_client_finds_each_tree_rows_prompt_in_its_replay() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Unsaved).await;
    let tree = || sessions.tree(SessionTreeParams::new(session_to_wire(session.id.clone())));
    // The tree reader must see later prompts even when a child edit
    // created the file, without listing that save as a turn.
    sessions
        .configure(SessionConfigureParams {
            session: session_to_wire(session.id.clone()),
            change: SessionChange::StartedSessionPermissionMode {
                mode: Some(wire::PermissionMode::Supervised),
            },
        })
        .await
        .unwrap();
    let initial = tree().await.unwrap();
    assert_eq!(initial.rows.len(), 1);
    assert_eq!(initial.rows[0].content, TreeRowContent::SessionStart);
    prompt(&session, "first", None).await;
    prompt(&session, "second", Some("live-key")).await;
    let before_branch = replayed(&session);
    let first = tree()
        .await
        .unwrap()
        .rows
        .into_iter()
        .find_map(|row| match row.content {
            TreeRowContent::Turn(turn) if turn.prompt.as_ref().unwrap().text == "first" => {
                Some(row.id)
            }
            _ => None,
        });
    sessions
        .configure(SessionConfigureParams {
            session: session_to_wire(session.id.clone()),
            change: SessionChange::SelectNode {
                node: rho_protocol::TreeNodeId::new(first.unwrap().as_str()),
            },
        })
        .await
        .unwrap();
    // A settings-only edit on the old leaf must neither advance that
    // leaf nor prevent the next display-only save on this branch.
    let selected = tree().await.unwrap();
    sessions
        .configure(SessionConfigureParams {
            session: session_to_wire(session.id.clone()),
            change: SessionChange::StartedSessionPermissionMode {
                mode: Some(wire::PermissionMode::Plan),
            },
        })
        .await
        .unwrap();
    assert_eq!(tree().await.unwrap(), selected);
    prompt(&session, "other", None).await;
    let after_branch = replayed(&session);

    let listed = tree().await.unwrap();
    let text_of = |id: &Option<wire::TreeNodeId>| {
        listed
            .rows
            .iter()
            .find(|row| Some(&row.id) == id.as_ref())
            .and_then(|row| match &row.content {
                TreeRowContent::Turn(turn) => Some(turn.prompt.as_ref().unwrap().text.clone()),
                _ => None,
            })
    };
    let turns = listed
        .rows
        .iter()
        .filter_map(|row| match &row.content {
            TreeRowContent::Turn(turn) => {
                let prompt = turn.prompt.clone().unwrap();
                Some(((prompt.text, prompt.message), text_of(&row.parent)))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let id = |replay: &[(String, MessageId)], text: &str| {
        let (text, id) = replay.iter().find(|(shown, _)| shown == text).unwrap();
        (text.clone(), id.clone())
    };
    assert_eq!(
        (turns, text_of(&listed.current)),
        (
            vec![
                (id(&after_branch, "first"), None),
                (id(&before_branch, "second"), Some("first".to_owned())),
                (id(&after_branch, "other"), Some("first".to_owned())),
            ],
            Some("other".to_owned())
        )
    );
}

/// Saves `text` as [`prompt`] does, as a turn that took a workspace
/// checkpoint.
async fn checkpointed_prompt(session: &LoadedSession, text: &str) {
    let stored = {
        let engine = session.engine.lock().await;
        let runtime = engine.as_ref().unwrap().as_rho().unwrap();
        runtime.saved_file().expect("a saved session").clone()
    };
    let tracker = WorkspaceCheckpointTracker::new(/*enabled*/ true);
    tracker.begin_turn(Some(&stored)).unwrap();
    prompt(session, text, None).await;
    let (node, revision) = stored.active_checkpoint_target().unwrap().unwrap();
    tracker
        .finalize_turn(node, revision, CheckpointOutcome::Completed)
        .unwrap()
        .expect("the turn saved a node");
}

// Covers: a client reads the tree while a turn holds the session, without
// waiting for it: the running prompt is in it and is where the conversation
// stands, and no row offers a checkpoint, which come back once the turn
// ended; a rewind's preview is refused as busy meanwhile.
// Owner: daemon session tree.
#[tokio::test]
async fn a_tree_read_during_a_turn_shows_its_prompt_and_offers_no_rewind() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Saved).await;
    let id = || session_to_wire(session.id.clone());
    prompt(&session, "before", None).await;
    checkpointed_prompt(&session, "earlier").await;
    // Each prompt with how many checkpoints its row has, and the one the
    // conversation stands at.
    let listed = || async {
        let tree = timeout(TEST_BUDGET, sessions.tree(SessionTreeParams::new(id())))
            .await
            .expect("the tree waits for no turn")
            .unwrap();
        let mut current = None;
        let mut turns = Vec::new();
        for row in tree.rows {
            let TreeRowContent::Turn(turn) = row.content else {
                continue;
            };
            let text = turn.prompt.unwrap().text;
            if Some(&row.id) == tree.current.as_ref() {
                current = Some(text.clone());
            }
            turns.push((text, row.checkpoints.len()));
        }
        (turns, current)
    };
    let checkpoint = sessions
        .tree(SessionTreeParams::new(id()))
        .await
        .unwrap()
        .current
        .unwrap();

    // The provider never answers, so the turn runs until it is cancelled.
    let prompted = sessions.prompt(wire::SessionPromptParams {
        author: wire::PromptAuthor::Person,
        session: id(),
        content: vec![ContentBlock::Text {
            text: "running".into(),
        }],
        timeout_ms: None,
        environment: std::iter::empty::<(String, String)>().collect(),
        idempotency_key: None,
        grant: None,
    });
    timeout(TEST_BUDGET, prompted)
        .await
        .expect("the turn saves its prompt")
        .unwrap();
    let during = listed().await;
    let preview = sessions
        .rewind_preview(wire::SessionRewindPreviewParams::new(id(), checkpoint))
        .await
        .map(drop)
        .map_err(|error| error.code);
    session.cancel_turn();
    // The turn holds the runtime until its end is recorded.
    drop(
        timeout(TEST_BUDGET, session.engine.lock())
            .await
            .expect("the cancelled turn lets go of the runtime"),
    );
    let after = listed().await;

    let rows = |earlier| {
        vec![
            ("before".to_owned(), 0),
            ("earlier".to_owned(), earlier),
            ("running".to_owned(), 0),
        ]
    };
    let running = Some("running".to_owned());
    assert_eq!(
        (during, preview, after),
        (
            (rows(0), running.clone()),
            Err(ErrorCode::SessionBusy.code()),
            (rows(1), running),
        )
    );
}

// Covers: a turn that starts while the tree is read leaves the answer
// without checkpoints too, though the read began at rest.
// Owner: daemon session tree.
#[tokio::test]
async fn a_turn_that_starts_during_the_read_takes_its_checkpoints() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Saved).await;
    prompt(&session, "before", None).await;
    checkpointed_prompt(&session, "earlier").await;
    let stored = {
        let engine = session.engine.lock().await;
        let runtime = engine.as_ref().unwrap().as_rho().unwrap();
        runtime.saved_file().expect("a saved session").clone()
    };
    let checkpoints = |tree: wire::SessionTreeResponse| {
        let rows = tree.rows.into_iter();
        rows.map(|row| row.checkpoints.len()).sum::<usize>()
    };
    let params = || SessionTreeParams::new(session_to_wire(session.id.clone()));
    let at_rest = checkpoints(sessions.tree(params()).await.unwrap());

    let tree = sessions.tree(params());
    tokio::pin!(tree);
    stored
        .with_session_tree(|_| {
            // The read waits for this one, so the turn starts before it ends.
            assert!(tree.as_mut().now_or_never().is_none());
            sessions
                .jobs
                .start_turn(
                    &session.job,
                    TurnRecord::starting(/*key*/ None),
                    CallerContext::ROOT,
                )
                .unwrap();
            Ok(())
        })
        .unwrap();
    let started = timeout(TEST_BUDGET, tree)
        .await
        .expect("the tree waits for no turn")
        .unwrap();

    assert_eq!((at_rest, checkpoints(started)), (1, 0));
}

// Covers: a rewind held to a tip the conversation moved on from is
// `ConversationMoved`, before the checkpoint is looked at, so a client
// re-previews rather than reading a stale checkpoint as a bad one; held to
// the tip it is at, the checkpoint is judged as without a tip.
// Owner: daemon session tree.
#[tokio::test]
async fn a_rewind_held_to_a_tip_the_conversation_left_is_conversation_moved() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Saved).await;
    let tree = || sessions.tree(SessionTreeParams::new(session_to_wire(session.id.clone())));
    prompt(&session, "previewed", None).await;
    let previewed = tree().await.unwrap().current.unwrap();
    prompt(&session, "unseen", None).await;
    let now = tree().await.unwrap().current.unwrap();
    let rewind = |tip: &wire::TreeNodeId| {
        sessions.rewind(wire::SessionRewindParams::new(
            session_to_wire(session.id.clone()),
            // No turn of this session took a checkpoint.
            previewed.clone(),
            tip.clone(),
        ))
    };

    let stale = rewind(&previewed).await.unwrap_err();
    let current = rewind(&now).await.unwrap_err();

    assert_eq!(
        (stale.code, current.code),
        (
            ErrorCode::ConversationMoved.code(),
            ErrorCode::InvalidParams.code()
        )
    );
}

// Covers: what a rewind answers says, per file, whether it was written,
// left, or failed, and whether the conversation moved to the row before the
// turn, stayed, or could not move, so a client reads the outcome rather than
// the notice or a detach.
// Owner: daemon session tree (rewind outcome on the wire).
#[test]
fn a_rewind_answers_what_became_of_each_file_and_the_conversation() {
    use std::path::PathBuf;

    use rho_sessions::{
        app::session_runtime::{RewoundConversation, SelectNodeError, WorkspaceRewind},
        session::{
            tree::NodeId,
            workspace_checkpoint::{RestoreAudit, RestoreAuditEntry, RestoreClassification},
        },
    };

    let node = |id: &str| NodeId::from_string(id).unwrap();
    let entry = |path: &str, classification, changed, error: Option<&str>| RestoreAuditEntry {
        path: PathBuf::from(path),
        classification,
        changed,
        error: error.map(str::to_owned),
    };
    let rewind = |conversation| WorkspaceRewind {
        turns: vec![node("first"), node("second")],
        audit: RestoreAudit {
            entries: vec![
                entry("/w/a", RestoreClassification::Modify, true, None),
                entry("/w/b", RestoreClassification::Conflict, false, None),
                entry("/w/c", RestoreClassification::Delete, false, Some("denied")),
            ],
            limitations: Vec::new(),
            uncaptured_turns: 1,
        },
        conversation,
    };

    let moved = rewind_to_wire(rewind(RewoundConversation::Moved { row: node("row") }));
    let outcomes = [
        RewoundConversation::Stayed,
        RewoundConversation::MoveFailed(SelectNodeError::Unsaved),
    ]
    .map(|conversation| rewind_to_wire(rewind(conversation)).conversation);

    let file =
        |path: &str, action, result| wire::RewoundFile::new(PathBuf::from(path), action, result);
    assert_eq!(
        (moved, outcomes),
        (
            wire::SessionRewindResponse::new(
                vec![
                    wire::TreeNodeId::new("first"),
                    wire::TreeNodeId::new("second")
                ],
                vec![
                    file(
                        "/w/a",
                        wire::RewindAction::Restore,
                        wire::RewoundFileResult::Written
                    ),
                    file(
                        "/w/b",
                        wire::RewindAction::Conflict,
                        wire::RewoundFileResult::Left
                    ),
                    file(
                        "/w/c",
                        wire::RewindAction::Delete,
                        wire::RewoundFileResult::Failed {
                            error: "denied".to_owned()
                        }
                    ),
                ],
                Vec::new(),
                1,
                wire::RewoundConversation::Moved {
                    to: wire::TreeNodeId::new("row")
                },
            ),
            [
                wire::RewoundConversation::Stayed,
                wire::RewoundConversation::MoveFailed {
                    error: "the session has no saved conversation yet".to_owned()
                },
            ]
        )
    );
}

// Covers: search and expansion on a branch left behind use all the
// display text, not a preview or the model's stamped/contextual copy.
// Owner: daemon session tree.
#[tokio::test]
async fn full_tree_prompts_keep_their_authors_and_only_their_display_text() {
    use rho_sessions::app::session_runtime::IMPLEMENT_PLAN;
    use wire::{MessageOrigin, TreePromptSource as Source};

    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Saved).await;
    let id = session_to_wire(session.id.clone());
    let params = || SessionTreeParams::new(id.clone());
    prompt(&session, "first", None).await;
    let first = sessions.tree(params()).await.unwrap().current.unwrap();
    let prefix = "界".repeat(200);
    let long = format!("  {prefix}needle\n");
    {
        let mut engine = session.engine.lock().await;
        let runtime = engine.as_mut().unwrap().as_rho_mut().unwrap();
        let sender = MessageOrigin::session(wire::SessionId::new("sender"), None);
        let notice = MessageOrigin::rho(wire::RhoNotice::Notification);
        let discord = MessageOrigin::discord(
            "id",
            "asker",
            "room",
            vec![
                wire::DiscordMessage::new("other", "earlier", /*bot*/ false),
                wire::DiscordMessage::new("asker", "question", /*bot*/ false),
            ],
            /*older_left_out*/ false,
        );
        let bot = MessageOrigin::discord(
            "id",
            "asker",
            "room",
            vec![wire::DiscordMessage::new(
                "worker",
                "check release",
                /*bot*/ true,
            )],
            /*older_left_out*/ false,
        );
        for (text, origin) in [
            (long.as_str(), sender),
            ("notice", notice),
            ("private model context", discord),
            ("private task context", bot),
        ] {
            runtime
                .keep_prompt(
                    &rho_sdk::UserInput::text(text),
                    Some(origin),
                    /*about*/ None,
                    /*key*/ None,
                )
                .unwrap();
        }
    }
    sessions
        .configure(SessionConfigureParams {
            session: id.clone(),
            change: SessionChange::SelectNode {
                node: rho_protocol::TreeNodeId::new(first.as_str()),
            },
        })
        .await
        .unwrap();
    prompt(&session, "branch", None).await;
    prompt(&session, IMPLEMENT_PLAN, None).await;
    let prompts = |tree: wire::SessionTreeResponse| {
        tree.rows
            .into_iter()
            .filter_map(|row| match row.content {
                TreeRowContent::Turn(turn) => {
                    turn.prompt.map(|prompt| (prompt.source, prompt.text))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let summary = sessions.tree(params()).await.unwrap();
    let full = sessions
        .tree(params().with_full_text(rho_protocol::TreeTextPage::first()))
        .await
        .unwrap();
    assert_eq!((&full.current, &full.next), (&summary.current, &None));
    assert_eq!(
        prompts(summary)[1],
        (Some(Source::Agent), format!("{prefix}…"))
    );
    assert_eq!(
        prompts(full),
        [
            (Some(Source::Person), "first".into()),
            (Some(Source::Agent), long),
            (Some(Source::Automatic), "notice".into()),
            (Some(Source::Person), "question".into()),
            (Some(Source::Agent), "check release".into()),
            (Some(Source::Person), "branch".into()),
            (Some(Source::Automatic), IMPLEMENT_PLAN.into()),
        ]
    );
}

// Covers: escaped and multibyte text larger than a page is recovered
// exactly across cursor reads, and a stale or misaligned cursor fails.
// Owner: daemon tree page boundary.
#[test]
fn tree_pages_resume_whole_rows_and_split_prompts_on_character_boundaries() {
    use wire::{SessionTreeRow, TreeNodeId, TreePrompt, TreeTextCursor, TreeTurn};

    let row = |id: &str, text: &str| {
        SessionTreeRow::new(
            TreeNodeId::new(id),
            /*parent*/ None,
            /*saved_at*/ None,
            TreeRowContent::Turn(TreeTurn::new(
                Some(TreePrompt::new(MessageId::new(id), text.into())),
                /*end*/ None,
            )),
            Vec::new(),
        )
    };
    let first = row("first", "start");
    let limit = serde_json::to_vec(&first).unwrap().len() * 2;
    let body = "界\u{1}\"".repeat(limit);
    let last = row("last", &body);
    let read = |cursor| {
        super::page::read(
            [first.clone(), last.clone()].into_iter(),
            Some(last.id.clone()),
            cursor,
            limit,
        )
    };
    let page = read(None).unwrap();
    assert_eq!(page.rows, std::slice::from_ref(&first));
    let mut next = page.next;
    assert_eq!(next, Some(TreeTextCursor::new(last.id.clone(), 0)));
    let mut text = String::new();
    while let Some(cursor) = next {
        assert_eq!(cursor.offset, text.len() as u64);
        let page = read(Some(cursor)).unwrap();
        assert!(serde_json::to_vec(&page.rows).unwrap().len() <= limit + 1);
        let [only] = page.rows.as_slice() else {
            panic!("expected a prompt fragment")
        };
        let TreeRowContent::Turn(turn) = &only.content else {
            panic!("expected a turn")
        };
        let fragment = &turn.prompt.as_ref().unwrap().text;
        assert!(!fragment.is_empty());
        text.push_str(fragment);
        next = page.next;
    }
    assert_eq!(text, body);
    for (row, error) in [
        ("gone", ErrorCode::ConversationMoved),
        ("last", ErrorCode::InvalidParams),
    ] {
        let cursor = TreeTextCursor::new(TreeNodeId::new(row), 1);
        assert_eq!(read(Some(cursor)).unwrap_err().error_code(), Some(error));
    }
}

/// Each prompt of `tree` with how many checkpoints its row has, and the
/// row the conversation stands at.
fn listed(tree: wire::SessionTreeResponse) -> (Vec<(String, usize)>, Option<wire::TreeNodeId>) {
    let turns = tree
        .rows
        .into_iter()
        .filter_map(|row| match row.content {
            TreeRowContent::Turn(turn) => Some((turn.prompt.unwrap().text, row.checkpoints.len())),
            _ => None,
        })
        .collect();
    (turns, tree.current)
}

/// Every file under `folder` with what it holds, but the index's, which a
/// lookup opens.
fn files_in(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                folders.push(path);
            } else if !entry.file_name().to_string_lossy().starts_with("index.") {
                files.insert(path.clone(), fs::read(path).unwrap());
            }
        }
    }
    files
}

// Covers: a client lists the turns of a session the daemon has not loaded:
// the tree a loaded one answers, but with no checkpoint to rewind. Asking
// neither loads the session nor writes or leaves a file, and rewinding it
// still needs it loaded. An id nothing is saved under stays not found.
// Owner: daemon session tree.
#[tokio::test]
async fn an_unloaded_sessions_tree_is_read_from_its_file_alone() {
    let Some(home) = super::super::test_sessions::isolated_delete_home() else {
        return;
    };
    let root = sessions_folder(&home);
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::new(jobs, &home, ScriptedForge::new());
    let session = load(&sessions, &root, Load::Saved).await;
    let id = session_to_wire(session.id.clone());
    prompt(&session, "before", None).await;
    checkpointed_prompt(&session, "earlier").await;
    let tree = |id: &wire::SessionId| sessions.tree(SessionTreeParams::new(id.clone()));
    let (loaded, current) = listed(tree(&id).await.unwrap());
    let node = current.clone().unwrap();
    // Seen idle, then unloaded.
    drop(session);
    for _ in 0..2 {
        sessions.sweep(Duration::ZERO).await;
    }
    let files = files_in(root.path());

    let unloaded = listed(tree(&id).await.unwrap());
    let nobodys = tree(&wire::SessionId::new("nobodys")).await.map(drop);
    let still_unloaded = sessions.loaded().is_empty();
    let unchanged = files_in(root.path()) == files;
    let preview = wire::SessionRewindPreviewParams::new(id.clone(), node.clone());
    let preview = sessions.rewind_preview(preview).await.map(drop);
    let select = sessions.configure(SessionConfigureParams {
        session: id,
        change: SessionChange::SelectNode {
            node: rho_protocol::TreeNodeId::new(node.as_str()),
        },
    });
    let select = select.await.map(drop);
    // The helper looks for it once this process ends.
    let _ = root.keep();

    let turns = |earlier| vec![("before".to_owned(), 0), ("earlier".to_owned(), earlier)];
    let refused = |answer: Result<(), wire::RpcError>| answer.map_err(|error| error.error_code());
    assert_eq!(
        (loaded, unloaded, still_unloaded, unchanged),
        (turns(1), (turns(0), current), true, true)
    );
    assert_eq!(
        (refused(nobodys), refused(preview), refused(select)),
        (
            Err(Some(ErrorCode::SessionNotFound)),
            Err(Some(ErrorCode::SessionNotLoaded)),
            Err(Some(ErrorCode::SessionNotLoaded)),
        )
    );
}

// Covers: the tree of a session that is not loaded is answered while a run
// has the session open and writes it, and one that loads while its tree is
// read is answered without checkpoints all the same.
// Owner: daemon session tree.
#[tokio::test]
async fn an_unloaded_sessions_tree_waits_for_nobody_who_has_the_session() {
    let home = TempDir::new().unwrap();
    let root = sessions_folder(home.path());
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let session = load(&sessions, &root, Load::Saved).await;
    prompt(&session, "before", None).await;
    checkpointed_prompt(&session, "earlier").await;
    let tree = || {
        let id = session_to_wire(session.id.clone());
        timeout(TEST_BUDGET, sessions.tree(SessionTreeParams::new(id)))
    };
    let turns = |tree: wire::SessionTreeResponse| listed(tree).0;
    // Whoever loads it holds this through the load, and `session` keeps the
    // file open.
    sessions.loaded().remove(&session.id);
    let loading = sessions.reopening.lock(&session.id).await;

    let loads_meanwhile = tree();
    tokio::pin!(loads_meanwhile);
    // Under way from here on, or already answered.
    let answered = loads_meanwhile.as_mut().now_or_never();
    sessions
        .loaded()
        .insert(session.id.clone(), Arc::clone(&session));
    let loads_meanwhile = match answered {
        Some(answered) => answered,
        None => loads_meanwhile.await,
    };
    let loads_meanwhile = turns(loads_meanwhile.unwrap().unwrap());
    let loaded = turns(tree().await.unwrap().unwrap());
    sessions.loaded().remove(&session.id);
    let turn = TurnRecord::starting(/*key*/ None);
    sessions
        .jobs
        .start_turn(&session.job, turn, CallerContext::ROOT)
        .unwrap();
    let written = turns(tree().await.unwrap().unwrap());
    drop(loading);

    let rows = |earlier| vec![("before".to_owned(), 0), ("earlier".to_owned(), earlier)];
    assert_eq!(
        (loads_meanwhile, loaded, written),
        (rows(0), rows(1), rows(0))
    );
}

// Covers: why the tree of a session that is not loaded is refused: an
// agent on another runtime runs it, as for a loaded one, or an engine this
// rho does not know, or its file is damaged, both as for a reopen.
// Owner: daemon session tree.
#[tokio::test]
async fn an_unloaded_session_without_a_tree_to_read_is_refused() {
    let home = TempDir::new().unwrap();
    let root = home.path().join("sessions");
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let on_engine = |header: &str, engine: SessionEngine| {
        let mut header: serde_json::Value = serde_json::from_str(header).unwrap();
        header["engine"] = serde_json::to_value(engine).unwrap();
        format!("{header}\n")
    };
    let agent = || SessionEngine::AgentSession {
        artifacts: RunArtifacts::try_from(PathBuf::from("agent")).unwrap(),
        permission_mode: wire::PermissionMode::Plan,
        runtime: wire::AgentRuntime::ClaudeCli,
    };
    type Contents<'a> = &'a dyn Fn(&str) -> String;
    let cases: [(&str, Contents<'_>, ErrorCode); 3] = [
        (
            "agent",
            &|header| on_engine(header, agent()),
            ErrorCode::EngineUnsupported,
        ),
        (
            "unknown-engine",
            &|header| on_engine(header, SessionEngine::Unknown),
            ErrorCode::SessionOpenFailed,
        ),
        (
            "damaged",
            &|header| format!("{header}{{\"type\": nonsense}}\n"),
            ErrorCode::SessionOpenFailed,
        ),
    ];

    for (id, contents, refused) in cases {
        let stored = Session::create_with_id_in_root_for_test(&root, home.path(), id).unwrap();
        let header = fs::read_to_string(stored.path()).unwrap();
        fs::write(stored.path(), contents(&header)).unwrap();
        let params = SessionTreeParams::new(wire::SessionId::new(id));
        let answer = sessions.tree(params).await.map(drop);
        assert_eq!(
            answer.map_err(|error| error.error_code()),
            Err(Some(refused)),
            "{id}"
        );
    }
}

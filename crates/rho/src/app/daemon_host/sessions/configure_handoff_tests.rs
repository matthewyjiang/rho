use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, CompactionId, CompactionStatus, CompactionTrigger, ContentBlock as WireBlock,
    ErrorCode, PromptAuthor, SessionEvent as WireEvent, SessionPromptParams, SessionTreeParams,
    TreeRowContent,
};
use rho_sdk::{
    model::{ContentBlock, Message, ModelIdentity, ModelResponse, SemanticMessage},
    provider::{ModelProvider, ScriptedProvider, ScriptedTurn},
    ProviderError, ProviderErrorKind, Retryability,
};
use tempfile::TempDir;
use tokio::time::timeout;

use super::switch_to;
use crate::app::{
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        sessions::{
            test_sessions::{load_on, Load, TEST_BUDGET},
            LoadedSession, Sessions,
        },
        wire::session_to_wire,
    },
    pull_requests::ScriptedForge,
    session_runtime::ModelSwitch,
};

fn model(name: &str) -> ModelIdentity {
    ModelIdentity::new("test", "test", name)
}

fn answer(text: &str) -> ScriptedTurn {
    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
        text.into(),
    )]))
}

fn failed() -> ScriptedTurn {
    ScriptedTurn::failed(ProviderError::new(
        ProviderErrorKind::RateLimit,
        "rate limited",
        Retryability::Permanent,
    ))
}

/// A saved session on `outgoing`, after one prompt `outgoing` answered.
async fn answered_session(
    sessions: &Sessions,
    root: &TempDir,
    outgoing: ScriptedProvider,
) -> Arc<LoadedSession> {
    let session = load_on(sessions, root, Load::Saved, Arc::new(outgoing)).await;
    let prompted = sessions.prompt(SessionPromptParams {
        author: PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![WireBlock::Text {
            text: "do the task".into(),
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
    // The turn holds the runtime until its end is recorded.
    drop(
        timeout(TEST_BUDGET, session.engine.lock())
            .await
            .expect("the turn ends"),
    );
    session
}

/// Switches `session` to `provider`'s model as a person's change does;
/// the change's answer, as its error code.
async fn switch(session: &LoadedSession, provider: ScriptedProvider) -> Result<(), i64> {
    let mut runtime = session.engine.lock().await;
    let runtime = runtime.as_mut().unwrap().as_rho_mut().unwrap();
    let config = session.config();
    let provider: Arc<dyn ModelProvider> = Arc::new(provider);
    switch_to(
        session,
        runtime,
        ModelSwitch::to_provider_for_tests(provider, &config),
        /*setup*/ false,
        &config,
    )
    .await
    .map(|_| ())
    .map_err(|error| error.code)
}

/// A compaction or handoff event, as a client keys it.
#[derive(Debug, PartialEq)]
enum Seen {
    Started(Option<CompactionTrigger>),
    Handoff { from: String, to: String },
    Completed,
    Failed,
}

/// The compaction and handoff events among `events`, and whether they all
/// name one compaction.
fn compactions(events: Vec<WireEvent>) -> (Vec<Seen>, bool) {
    let side = |side: &wire::HandoffSide| side.model.as_ref().unwrap().model.clone();
    let seen: Vec<(CompactionId, Seen)> = events
        .into_iter()
        .filter_map(|event| match event {
            WireEvent::Compaction { id, status } => Some((
                id,
                match status {
                    CompactionStatus::Started { trigger } => Seen::Started(trigger),
                    CompactionStatus::Completed { .. } => Seen::Completed,
                    CompactionStatus::Failed { .. } => Seen::Failed,
                    other => panic!("unexpected compaction status {other:?}"),
                },
            )),
            WireEvent::Handoff {
                compaction,
                handoff,
            } => Some((
                compaction,
                Seen::Handoff {
                    from: side(&handoff.from),
                    to: side(&handoff.to),
                },
            )),
            _ => None,
        })
        .collect();
    let one = seen.windows(2).all(|pair| pair[0].0 == pair[1].0);
    (seen.into_iter().map(|(_, seen)| seen).collect(), one)
}

/// What the session's history holds, by kind, and the summary's text.
fn history(session: &LoadedSession) -> (Vec<&'static str>, Option<String>) {
    let runtime = session.engine.try_lock().unwrap();
    let history = runtime
        .as_ref()
        .unwrap()
        .as_rho()
        .unwrap()
        .history_for_tests();
    let summary = history.iter().find_map(|message| match message {
        Message::CompactionSummary(summary) => Some(summary.text.clone()),
        _ => None,
    });
    let kinds = history
        .iter()
        .map(|message| match message.semantic() {
            SemanticMessage::System(_) => "system",
            SemanticMessage::User(_) => "user",
            SemanticMessage::Assistant(_) | SemanticMessage::EnrichedAssistant(_) => "assistant",
            SemanticMessage::CompactionSummary(_) => "summary",
            _ => "other",
        })
        .collect();
    (kinds, summary)
}

fn running_model(session: &LoadedSession) -> String {
    let runtime = session.engine.try_lock().unwrap();
    runtime
        .as_ref()
        .unwrap()
        .as_rho()
        .unwrap()
        .current_model()
        .model
}

// Covers: a person's switch to another model of a conversation under way
// hands it off: clients see the compaction start as a handoff with its
// `handoff` event under the same id, then its end; a completed one switches
// the model, keeps only portable history, replays as the handoff then its
// completion, and lists as a handoff tree row. One whose every summary
// writer fails answers `HandoffFailed` and leaves the session on its model
// with its history and tree as they were; its events stay live only.
// Owner: daemon model switch handoff.
#[tokio::test]
async fn a_model_switch_hands_off_and_a_failed_one_keeps_the_model() {
    struct Case {
        name: &'static str,
        /// What the outgoing model answers the summary request with.
        outgoing: ScriptedTurn,
        /// What the incoming model answers, should it be asked.
        incoming: Vec<ScriptedTurn>,
        answer: Result<(), i64>,
        live: Vec<Seen>,
        model: &'static str,
        kinds: Vec<&'static str>,
        replayed: Vec<Seen>,
        tree_handoffs: usize,
    }
    let handoff = || Seen::Handoff {
        from: "outgoing".into(),
        to: "incoming".into(),
    };
    let cases = [
        Case {
            name: "the outgoing model writes the summary",
            outgoing: answer("summary text"),
            incoming: vec![],
            answer: Ok(()),
            live: vec![
                Seen::Started(Some(CompactionTrigger::Handoff)),
                handoff(),
                Seen::Completed,
            ],
            model: "incoming",
            // The switch notice comes after the summary.
            kinds: vec!["user", "summary", "user"],
            replayed: vec![handoff(), Seen::Completed],
            tree_handoffs: 1,
        },
        Case {
            name: "every summary writer fails",
            outgoing: failed(),
            incoming: vec![failed()],
            answer: Err(ErrorCode::HandoffFailed.code()),
            live: vec![
                Seen::Started(Some(CompactionTrigger::Handoff)),
                handoff(),
                Seen::Failed,
            ],
            model: "outgoing",
            kinds: vec!["user", "assistant"],
            // Live only, so a reset replays them until a turn saves.
            replayed: vec![
                Seen::Started(Some(CompactionTrigger::Handoff)),
                handoff(),
                Seen::Failed,
            ],
            tree_handoffs: 0,
        },
    ];

    for case in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
            home.path(),
            ScriptedForge::new(),
        );
        let outgoing = ScriptedProvider::new(
            model("outgoing"),
            [answer("done the first part"), case.outgoing],
        );
        let session = answered_session(&sessions, &root, outgoing).await;

        let answered = switch(
            &session,
            ScriptedProvider::new(model("incoming"), case.incoming),
        )
        .await;

        let (live, live_one) = compactions(session.feed.buffered_for_tests());
        let (replayed, replayed_one) = compactions(session.feed.reset_replay_for_tests());
        let (kinds, summary) = history(&session);
        let tree = sessions
            .tree(SessionTreeParams::new(session_to_wire(session.id.clone())))
            .await
            .unwrap();
        let tree_handoffs = tree
            .rows
            .iter()
            .filter(|row| matches!(row.content, TreeRowContent::Handoff { .. }))
            .count();
        assert_eq!(
            (answered, live, live_one, running_model(&session), kinds),
            (
                case.answer,
                case.live,
                true,
                case.model.to_owned(),
                case.kinds
            ),
            "{}",
            case.name
        );
        assert_eq!(
            (replayed, replayed_one, tree_handoffs, summary.is_some()),
            (
                case.replayed,
                true,
                case.tree_handoffs,
                case.tree_handoffs > 0
            ),
            "{}",
            case.name
        );
    }
}

// Covers: only a change of model with a reply to hand off writes a summary:
// a switch that keeps the model id keeps the history, and a second switch
// before any reply (A→B→C, as queued changes apply) writes no second one.
// Owner: daemon model switch handoff.
#[tokio::test]
async fn only_a_new_model_with_a_reply_to_hand_off_writes_a_summary() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let outgoing = ScriptedProvider::new(model("outgoing"), [answer("done the first part")]);
    let session = answered_session(&sessions, &root, outgoing).await;
    let started = |session: &LoadedSession| {
        compactions(session.feed.buffered_for_tests())
            .0
            .into_iter()
            .filter(|seen| matches!(seen, Seen::Started(_)))
            .count()
    };

    let mut steps = Vec::new();
    // The same model on a new provider, which then writes the summary.
    let switches = [
        ("outgoing", vec![answer("summary text")]),
        ("second", vec![]),
        ("third", vec![]),
    ];
    for (to, turns) in switches {
        let answered = switch(&session, ScriptedProvider::new(model(to), turns)).await;
        steps.push((answered, running_model(&session), started(&session)));
    }

    assert_eq!(
        steps,
        [
            (Ok(()), "outgoing".to_owned(), 0),
            (Ok(()), "second".to_owned(), 1),
            (Ok(()), "third".to_owned(), 1),
        ]
    );
}

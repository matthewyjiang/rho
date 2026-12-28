//! Sessions, providers, and event readers for tests of handoffs: a model
//! change's (`configure_handoff_tests`) and a turn's (`handoff_tests`).

use std::sync::Arc;

use rho_protocol::{
    self as wire, CompactionId, CompactionStatus, CompactionTrigger, ContentBlock as WireBlock,
    ErrorCode, PromptAuthor, SessionEvent as WireEvent, SessionPromptParams, TurnOutcome,
};
use rho_sdk::{
    model::{
        ContentBlock, Message, ModelEvent, ModelIdentity, ModelResponse, ReplayScope,
        SemanticMessage,
    },
    provider::{ModelProvider, ScriptedProvider, ScriptedTurn},
    ProviderError, ProviderErrorKind, Retryability,
};
use serde_json::json;
use tempfile::TempDir;
use tokio::time::timeout;

use super::{
    test_sessions::{load_on, Load, TEST_BUDGET},
    LoadedSession, Sessions,
};
use crate::app::{
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        wire::session_to_wire,
    },
    pull_requests::ScriptedForge,
};

/// What the summary writer answers, which the summary holds as is.
pub(super) const SUMMARY: &str = "summary text";

pub(super) fn model(name: &str) -> ModelIdentity {
    ModelIdentity::new("test", "test", name)
}

pub(super) fn answer(text: &str) -> ScriptedTurn {
    ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
        text.into(),
    )]))
}

pub(super) fn failed() -> ScriptedTurn {
    ScriptedTurn::failed(ProviderError::new(
        ProviderErrorKind::RateLimit,
        "rate limited",
        Retryability::Permanent,
    ))
}

/// Sessions of a daemon whose home is `home`.
pub(super) fn sessions_in(home: &TempDir) -> Arc<Sessions> {
    sessions_at(home.path())
}

pub(super) fn sessions_at(home: &std::path::Path) -> Arc<Sessions> {
    Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home).unwrap())),
        home,
        ScriptedForge::new(),
    )
}

/// A saved session on `outgoing`, after one prompt `outgoing` answered.
pub(super) async fn answered_session(
    sessions: &Sessions,
    root: &TempDir,
    outgoing: ScriptedProvider,
) -> Arc<LoadedSession> {
    let session = load_on(sessions, root, Load::Saved, Arc::new(outgoing)).await;
    let ended_early = prompt(sessions, &session, "do the task").await;
    assert_eq!(ended_early, None, "the first turn runs");
    session
}

/// Prompts `session` with `text` as a person does, and waits for the turn
/// to end. How it ended when it ended before it began, which the prompt
/// answers with.
pub(super) async fn prompt(
    sessions: &Sessions,
    session: &LoadedSession,
    text: &str,
) -> Option<TurnOutcome> {
    let prompted = sessions.prompt(SessionPromptParams {
        author: PromptAuthor::Person,
        session: session_to_wire(session.id.clone()),
        content: vec![WireBlock::Text { text: text.into() }],
        timeout_ms: None,
        environment: std::iter::empty::<(String, String)>().collect(),
        idempotency_key: None,
        grant: None,
    });
    let answered = timeout(TEST_BUDGET, prompted)
        .await
        .expect("the prompt is answered");
    let ended_early = match answered {
        Ok(_) => None,
        Err(error) if error.error_code() == Some(ErrorCode::TurnEnded) => {
            Some(serde_json::from_value(error.data.expect("the outcome")).unwrap())
        }
        Err(error) => panic!("the prompt was refused: {error:?}"),
    };
    // The turn holds the runtime until its end is recorded.
    drop(
        timeout(TEST_BUDGET, session.engine.lock())
            .await
            .expect("the turn ends"),
    );
    ended_early
}

/// A reply that carries signed thinking only the model that wrote it may
/// be sent again.
pub(super) fn native_answer(text: &str) -> ScriptedTurn {
    ScriptedTurn::streaming(
        vec![ModelEvent::ProviderContext {
            kind: "anthropic_content_block".into(),
            position: Some(0),
            data: json!({"type": "thinking", "thinking": "weighing it", "signature": "sig"}),
            replay: ReplayScope::ExactModel,
        }],
        ModelResponse::Assistant(vec![ContentBlock::Text(text.into())]),
    )
}

/// Moves `session` onto `provider`'s model without a handoff, as a reopen on
/// another model, or onto a node another model wrote, leaves it.
pub(super) async fn run_on(session: &LoadedSession, provider: impl ModelProvider + 'static) {
    let mut runtime = session.engine.lock().await;
    let runtime = runtime.as_mut().unwrap().as_rho_mut().unwrap();
    let provider: Arc<dyn ModelProvider> = Arc::new(provider);
    let switch = runtime.switch_to_provider_for_tests(provider, &session.config());
    runtime.apply_model_switch(switch).unwrap();
}

/// A compaction or handoff event, as a client keys it.
#[derive(Debug, PartialEq)]
pub(super) enum Seen {
    Started(Option<CompactionTrigger>),
    Handoff {
        from: String,
        to: String,
        summary: Option<String>,
    },
    Completed,
    Failed,
}

/// The compaction and handoff events among `events`, and whether they all
/// name one compaction.
pub(super) fn compactions(events: Vec<WireEvent>) -> (Vec<Seen>, bool) {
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
                    summary: handoff.summary.clone(),
                },
            )),
            _ => None,
        })
        .collect();
    let one = seen.windows(2).all(|pair| pair[0].0 == pair[1].0);
    (seen.into_iter().map(|(_, seen)| seen).collect(), one)
}

/// What the session's history holds, by kind, and the summary's text.
pub(super) fn history(session: &LoadedSession) -> (Vec<&'static str>, Option<String>) {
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

pub(super) fn running_model(session: &LoadedSession) -> String {
    let runtime = session.engine.try_lock().unwrap();
    runtime
        .as_ref()
        .unwrap()
        .as_rho()
        .unwrap()
        .current_model()
        .model
}

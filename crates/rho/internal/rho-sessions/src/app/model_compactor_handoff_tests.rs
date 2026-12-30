use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{Message, ModelEvent, ModelIdentity, ModelResponse, ModelStopReason, ServiceTier},
    provider::{ScriptedProvider, ScriptedTurn},
    ProviderError, ProviderErrorKind, Retryability,
};

use super::{
    session_tests::{
        cached_session_request, read_spec, sent, session_compactor, summary_text, SentSummary,
    },
    tests::RecordingUsage,
    IncomingModel, Outgoing, Summarizer,
};
use crate::compaction_metrics::{CompactionRunOutcome, CompactionTier};

/// A summary a content filter stopped before any text.
fn filtered() -> ScriptedTurn {
    ScriptedTurn::streaming(
        vec![ModelEvent::Stopped(ModelStopReason::Refusal)],
        ModelResponse::Assistant(Vec::new()),
    )
}

// Covers: a handoff summary comes from the outgoing model on its own cached
// history first, then the configured summarizer, then the incoming model,
// both on a transcript; a source that fails, is stopped by a content filter,
// or does not fit falls through,
// and the handoff fails only when every source does. An outgoing model that
// did not write the history is never asked, and one the session no longer
// runs gets no session service tier. The native tier never runs, and the
// replacement keeps no tail.
// Owner: ModelCompactor handoff summary plans.
#[tokio::test]
async fn handoff_summary_tries_outgoing_then_configured_then_incoming() {
    let outgoing = ModelIdentity::new("anthropic", "anthropic-messages", "claude-out");
    let configured = ModelIdentity::new("openai", "openai-responses", "gpt-mini");
    let incoming = ModelIdentity::new("google", "gemini-generate-content", "gemini-in");
    let cached = || SentSummary {
        session_history: true,
        tools: vec![read_spec()],
        reasoning: rho_sdk::ReasoningLevel::High,
        service_tier: Some(ServiceTier::Priority),
        prompt_cache_key: Some("rho:session".into()),
    };
    let transcript = |reasoning| SentSummary {
        session_history: false,
        tools: Vec::new(),
        reasoning,
        service_tier: None,
        prompt_cache_key: None,
    };
    let failed = || {
        ScriptedTurn::failed(ProviderError::new(
            ProviderErrorKind::RateLimit,
            "rate limited",
            Retryability::Permanent,
        ))
    };
    struct Case {
        name: &'static str,
        window: u64,
        outgoing: Outgoing,
        outgoing_turns: Vec<ScriptedTurn>,
        /// `None` when no compaction model is configured.
        configured_turns: Option<Vec<ScriptedTurn>>,
        incoming_turns: Vec<ScriptedTurn>,
        sent: Vec<(ModelIdentity, SentSummary)>,
        /// The last model asked, which wrote the summary when one did.
        last: &'static str,
        outcome: CompactionRunOutcome,
    }
    let cases = [
        Case {
            name: "outgoing model on its own history",
            window: 100_000,
            outgoing: Outgoing::Session,
            outgoing_turns: vec![summary_text()],
            configured_turns: Some(vec![]),
            incoming_turns: vec![],
            sent: vec![(outgoing.clone(), cached())],
            last: "anthropic/claude-out",
            outcome: CompactionRunOutcome::Completed,
        },
        Case {
            name: "a writer the session no longer runs, on its own history",
            window: 100_000,
            outgoing: Outgoing::Writer,
            outgoing_turns: vec![summary_text()],
            configured_turns: Some(vec![]),
            incoming_turns: vec![],
            sent: vec![(
                outgoing.clone(),
                SentSummary {
                    service_tier: None,
                    ..cached()
                },
            )],
            last: "anthropic/claude-out",
            outcome: CompactionRunOutcome::Completed,
        },
        Case {
            name: "configured model takes over",
            window: 100_000,
            outgoing: Outgoing::Session,
            outgoing_turns: vec![failed()],
            configured_turns: Some(vec![summary_text()]),
            incoming_turns: vec![],
            sent: vec![
                (outgoing.clone(), cached()),
                (configured.clone(), transcript(rho_sdk::ReasoningLevel::Low)),
            ],
            last: "openai/gpt-mini",
            outcome: CompactionRunOutcome::Completed,
        },
        Case {
            name: "incoming model takes over",
            window: 100_000,
            outgoing: Outgoing::Session,
            outgoing_turns: vec![failed()],
            configured_turns: Some(vec![failed()]),
            incoming_turns: vec![summary_text()],
            sent: vec![
                (outgoing.clone(), cached()),
                (configured.clone(), transcript(rho_sdk::ReasoningLevel::Low)),
                (
                    incoming.clone(),
                    transcript(rho_sdk::ReasoningLevel::Medium),
                ),
            ],
            last: "google/gemini-in",
            outcome: CompactionRunOutcome::Completed,
        },
        Case {
            name: "a content filter stopped the models before",
            window: 100_000,
            outgoing: Outgoing::Session,
            outgoing_turns: vec![filtered()],
            configured_turns: Some(vec![filtered()]),
            incoming_turns: vec![summary_text()],
            sent: vec![
                (outgoing.clone(), cached()),
                (configured.clone(), transcript(rho_sdk::ReasoningLevel::Low)),
                (
                    incoming.clone(),
                    transcript(rho_sdk::ReasoningLevel::Medium),
                ),
            ],
            last: "google/gemini-in",
            outcome: CompactionRunOutcome::Completed,
        },
        Case {
            name: "no configured model",
            window: 100_000,
            outgoing: Outgoing::Session,
            outgoing_turns: vec![failed()],
            configured_turns: None,
            incoming_turns: vec![summary_text()],
            sent: vec![
                (outgoing.clone(), cached()),
                (
                    incoming.clone(),
                    transcript(rho_sdk::ReasoningLevel::Medium),
                ),
            ],
            last: "google/gemini-in",
            outcome: CompactionRunOutcome::Completed,
        },
        Case {
            name: "history larger than the outgoing window",
            window: 2_000,
            outgoing: Outgoing::Session,
            outgoing_turns: vec![],
            configured_turns: None,
            incoming_turns: vec![summary_text()],
            sent: vec![(
                incoming.clone(),
                transcript(rho_sdk::ReasoningLevel::Medium),
            )],
            last: "google/gemini-in",
            outcome: CompactionRunOutcome::Completed,
        },
        Case {
            name: "every source fails",
            window: 100_000,
            outgoing: Outgoing::Session,
            outgoing_turns: vec![failed()],
            configured_turns: Some(vec![failed()]),
            incoming_turns: vec![failed()],
            sent: vec![
                (outgoing.clone(), cached()),
                (configured.clone(), transcript(rho_sdk::ReasoningLevel::Low)),
                (
                    incoming.clone(),
                    transcript(rho_sdk::ReasoningLevel::Medium),
                ),
            ],
            last: "google/gemini-in",
            outcome: CompactionRunOutcome::Failed,
        },
        Case {
            name: "the writer is unavailable",
            window: 100_000,
            outgoing: Outgoing::Unavailable,
            outgoing_turns: vec![],
            configured_turns: Some(vec![summary_text()]),
            incoming_turns: vec![],
            sent: vec![(configured.clone(), transcript(rho_sdk::ReasoningLevel::Low))],
            last: "openai/gpt-mini",
            outcome: CompactionRunOutcome::Completed,
        },
        Case {
            name: "the writer is unavailable and no model is configured",
            window: 100_000,
            outgoing: Outgoing::Unavailable,
            outgoing_turns: vec![],
            configured_turns: None,
            incoming_turns: vec![summary_text()],
            sent: vec![(
                incoming.clone(),
                transcript(rho_sdk::ReasoningLevel::Medium),
            )],
            last: "google/gemini-in",
            outcome: CompactionRunOutcome::Completed,
        },
    ];

    for case in cases {
        let history = vec![
            Message::System("system".into()),
            Message::user_text("do the task"),
            Message::assistant_text("y".repeat(8_000)),
            Message::user_text("now do the second part"),
        ];
        // A native compaction the handoff must not take.
        let native = rho_sdk::CompactionOutput::new(vec![Message::user_text("native")]).unwrap();
        let outgoing_provider = ScriptedProvider::new(outgoing.clone(), case.outgoing_turns)
            .with_native_compactions([Ok(native)]);
        let configured_provider = case
            .configured_turns
            .map(|turns| ScriptedProvider::new(configured.clone(), turns));
        let incoming_provider = ScriptedProvider::new(incoming.clone(), case.incoming_turns);
        let compactor = session_compactor(
            outgoing_provider.clone(),
            RecordingUsage::default(),
            Some(case.window),
            configured_provider.clone().map(|provider| {
                Summarizer::with_provider(
                    crate::agent::ResolvedRhoModel {
                        providers: Default::default(),
                        provider: "openai".into(),
                        model: "gpt-mini".into(),
                        auth: "api-key".into(),
                        auth_origin: crate::config::AuthOrigin::Configured,
                        reasoning: rho_sdk::ReasoningLevel::Low,
                    },
                    Arc::new(provider),
                )
            }),
        );
        let target = IncomingModel {
            provider: Arc::new(incoming_provider.clone()),
            reasoning: rho_sdk::ReasoningLevel::Medium,
        };

        let result = compactor
            .hand_off(
                cached_session_request(history.clone()),
                &target,
                case.outgoing,
            )
            .await;

        let recorded = [
            Some(outgoing_provider),
            configured_provider,
            Some(incoming_provider),
        ]
        .into_iter()
        .flatten()
        .flat_map(|provider| {
            let identity = rho_sdk::provider::ModelProvider::identity(&provider);
            provider
                .recorded_requests()
                .into_iter()
                .map(move |request| (identity.clone(), request))
        })
        .map(|(identity, request)| (identity, sent(&request, &history)))
        .collect::<Vec<_>>();
        assert_eq!(recorded, case.sent, "{}", case.name);
        let record = compactor.diagnostics.last_compaction().unwrap();
        assert_eq!(
            (record.outcome, record.tier, record.model.as_deref()),
            (
                case.outcome,
                Some(CompactionTier::TextSummary),
                Some(case.last)
            ),
            "{}",
            case.name
        );
        if case.outcome == CompactionRunOutcome::Completed {
            assert_eq!(
                result.unwrap().messages(),
                [
                    history[0].clone(),
                    history[1].clone(),
                    Message::compaction_summary(rho_sdk::CompactionTrigger::Manual, "summary text"),
                    history[3].clone(),
                ],
                "{}",
                case.name
            );
        }
    }
}

// Covers: a second handoff before any reply asks no model for a summary, even
// though the first one appended a checklist restatement after its result.
// Owner: ModelCompactor handoff with checklist restatement.
#[tokio::test]
async fn second_handoff_before_any_reply_sends_no_request() {
    let outgoing = ScriptedProvider::new(
        ModelIdentity::new("anthropic", "anthropic-messages", "claude-out"),
        [summary_text()],
    );
    let incoming = ScriptedProvider::new(
        ModelIdentity::new("google", "gemini-generate-content", "gemini-in"),
        [],
    );
    let mut compactor = session_compactor(
        outgoing.clone(),
        RecordingUsage::default(),
        Some(100_000),
        None,
    );
    let todo = crate::tools::todo::TodoState::default();
    todo.replace(Some(
        serde_json::from_value::<crate::tools::todo::TodoList>(serde_json::json!({
            "todos": [{"content": "ship the fix", "status": "pending"}]
        }))
        .unwrap(),
    ));
    compactor.todo = Some(todo);
    let target = IncomingModel {
        provider: Arc::new(incoming.clone()),
        reasoning: rho_sdk::ReasoningLevel::Medium,
    };
    let history = vec![
        Message::System("system".into()),
        Message::user_text("do the task"),
        Message::assistant_text("done"),
    ];

    let first = compactor
        .hand_off(cached_session_request(history), &target, Outgoing::Session)
        .await
        .unwrap();
    let second = compactor
        .hand_off(
            cached_session_request(first.messages().to_vec()),
            &target,
            Outgoing::Session,
        )
        .await
        .unwrap();

    assert!(
        crate::tools::todo::is_restatement(first.messages().last().unwrap()),
        "{:?}",
        first.messages()
    );
    assert_eq!(second.messages(), first.messages());
    assert_eq!(
        (
            outgoing.recorded_requests().len(),
            incoming.recorded_requests().len()
        ),
        (1, 0)
    );
}

// Covers: a handoff to the model whose content filter stopped the summary, as
// `/handoff` runs one, does not send it the conversation again
// Owner: ModelCompactor handoff summary plans.
#[tokio::test]
async fn a_handoff_never_asks_a_model_again_after_its_content_filter() {
    let provider = ScriptedProvider::new(
        ModelIdentity::new("anthropic", "anthropic-messages", "claude-out"),
        [filtered(), summary_text()],
    );
    let compactor = session_compactor(
        provider.clone(),
        RecordingUsage::default(),
        Some(100_000),
        None,
    );
    let itself = IncomingModel {
        provider: Arc::new(provider.clone()),
        reasoning: rho_sdk::ReasoningLevel::Medium,
    };
    let history = vec![
        Message::System("system".into()),
        Message::user_text("do the task"),
        Message::assistant_text("done"),
    ];

    let result = compactor
        .hand_off(cached_session_request(history), &itself, Outgoing::Session)
        .await;

    assert!(
        matches!(&result, Err(rho_sdk::Error::Provider(error))
            if error.message() == super::SUMMARY_FILTERED),
        "{result:?}"
    );
    assert_eq!(provider.recorded_requests().len(), 1);
}

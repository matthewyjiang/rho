use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{
        ContentBlock, Message, ModelEvent, ModelIdentity, ModelResponse, ModelStopReason,
        ModelUsage, ServiceTier,
    },
    provider::{ModelProvider, ScriptedProvider, ScriptedTurn},
    CompactionRequest, Compactor, ProviderError, ProviderErrorKind, ProviderRequestUsageEvent,
    ProviderRequestUsageRecorder, ProviderRequestUsageRecorderFuture,
    ProviderRequestUsageRecording, Retryability,
};

use super::{
    super::runtime_builder::{build_compaction, CompactionSetup},
    session_tests::read_spec,
    ModelCompactor,
};
use crate::{
    compaction::CompactionConfig,
    compaction_metrics::CompactionTier,
    config::{CompactionLevels, CompactionPercents},
};

#[derive(Clone, Default)]
pub(super) struct RecordingUsage {
    events: Arc<Mutex<Vec<ProviderRequestUsageEvent>>>,
}

impl RecordingUsage {
    pub(super) fn events(&self) -> Vec<ProviderRequestUsageEvent> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl ProviderRequestUsageRecorder for RecordingUsage {
    fn record(&self, event: ProviderRequestUsageEvent) -> ProviderRequestUsageRecorderFuture<'_> {
        let events = Arc::clone(&self.events);
        Box::pin(async move {
            events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(event);
            Ok(())
        })
    }
}

fn messages() -> Vec<Message> {
    vec![
        Message::System("system".into()),
        Message::user_text("hello"),
        Message::assistant_text("world"),
    ]
}

pub(super) fn compactor(
    provider: ScriptedProvider,
    usage: RecordingUsage,
    context_window: Option<u64>,
) -> ModelCompactor {
    build_compaction(CompactionSetup {
        provider: Arc::new(provider) as Arc<dyn ModelProvider>,
        tool_specs: Vec::new(),
        reasoning: rho_sdk::ReasoningLevel::Off,
        compaction: CompactionConfig {
            auto_compact: false,
            levels: CompactionLevels::Own(CompactionPercents {
                threshold: 85,
                target: 20,
            }),
            summarizer: None,
        },
        context_window,
        usage_recording: ProviderRequestUsageRecording::new(usage),
        diagnostics: crate::diagnostics::test_diagnostics("test", "test"),
        recall: None,
        next_prompt: Default::default(),
        todo: None,
        credentials: Arc::new(crate::credential_store::AppCredentialStore),
    })
    .0
}

// Covers: native compaction returns the replacement, records successful usage,
// and receives the session service tier so xAI fast mode can stamp the request
// model without rebuilding the provider
// Owner: ModelCompactor runtime.
#[tokio::test]
async fn native_compaction_success_records_usage_and_returns_replacement() {
    let usage = RecordingUsage::default();
    let replacement = vec![Message::System("system".into()), Message::user_text("kept")];
    let provider = ScriptedProvider::new(
        ModelIdentity::new("openai", "openai-responses", "gpt-test"),
        [],
    )
    .with_native_compactions([Ok(rho_sdk::CompactionOutput::with_usage(
        replacement.clone(),
        ModelUsage {
            input_tokens: Some(11),
            output_tokens: Some(2),
            total_tokens: Some(13),
            ..ModelUsage::default()
        },
    )
    .unwrap())]);
    let compactor = compactor(provider.clone(), usage.clone(), Some(8_000));

    let output = compactor
        .compact(
            CompactionRequest::new(messages(), Default::default())
                .with_service_tier(ServiceTier::Priority),
        )
        .await
        .unwrap();

    assert_eq!(output.messages(), replacement.as_slice());
    assert_eq!(
        provider.recorded_requests()[0].service_tier,
        Some(ServiceTier::Priority)
    );
    assert_eq!(output.usage().input_tokens, Some(11));
    let events = usage.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].usage().input_tokens, Some(11));
    assert_eq!(events[0].context().attempt_index(), Some(1));
    assert!(matches!(
        events[0].outcome(),
        rho_sdk::ProviderRequestOutcome::Completed
    ));
    assert!(provider
        .recorded_requests()
        .iter()
        .all(|request| request.tools.is_empty() && request.prompt_cache_key.is_none()));
}

// Covers: the usage of a handoff no runtime asks for, as when a session leaves
// Claude Code, counts as its session's.
// Kills: a session whose cost leaves out the summary.
// Owner: ModelCompactor usage attribution.
#[tokio::test]
async fn usage_of_a_session_without_a_runtime_is_recorded_as_its_own() {
    let usage = RecordingUsage::default();
    let provider = ScriptedProvider::new(
        ModelIdentity::new("openai", "openai-responses", "gpt-test"),
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("summary text".into()),
        ]))],
    );
    let id = rho_sdk::SessionId::from_string("moving".to_owned()).unwrap();
    let workspace = std::path::Path::new("workspace");
    let compactor =
        compactor(provider, usage.clone(), Some(8_000)).for_session(id.clone(), workspace);

    compactor
        .compact(CompactionRequest::new(messages(), Default::default()))
        .await
        .unwrap();

    let events = usage.events();
    let recorded = events.last().unwrap().context();
    assert_eq!(
        (recorded.session_id(), recorded.workspace_path()),
        (Some(&id), Some(workspace))
    );
}

// Covers: native failure falls back to summary with monotonic usage attempts
// Owner: ModelCompactor runtime.
#[tokio::test]
async fn native_compaction_failure_falls_back_to_summary_path() {
    let usage = RecordingUsage::default();
    let provider = ScriptedProvider::new(
        ModelIdentity::new("openai", "openai-responses", "gpt-test"),
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("summary text".into()),
        ]))],
    )
    .with_native_compactions([Err(ProviderError::new(
        ProviderErrorKind::Unavailable,
        "compact unavailable",
        Retryability::Retryable,
    ))]);
    let compactor = compactor(provider.clone(), usage.clone(), Some(1_000));
    let history = vec![
        Message::System("system".into()),
        Message::user_text("x".repeat(8_000)),
        Message::assistant_text("y".repeat(8_000)),
        Message::user_text("recent"),
    ];

    let output = compactor
        .compact(CompactionRequest::new(history, Default::default()))
        .await
        .unwrap();

    assert!(output.messages().iter().any(|message| {
        matches!(
            message,
            Message::CompactionSummary(summary) if summary.text.contains("summary text")
        )
    }));
    let events = usage.events();
    assert!(events.len() >= 2);
    assert_eq!(events[0].context().attempt_index(), Some(1));
    assert!(matches!(
        events[0].outcome(),
        rho_sdk::ProviderRequestOutcome::Failed(ProviderErrorKind::Unavailable)
    ));
    assert_eq!(
        events.last().unwrap().context().attempt_index(),
        Some(events.len())
    );
    assert!(matches!(
        events.last().unwrap().outcome(),
        rho_sdk::ProviderRequestOutcome::Completed
    ));
    // First request is native compact with empty tools and no invented cache key.
    assert!(provider.recorded_requests()[0].tools.is_empty());
    assert!(provider.recorded_requests()[0].prompt_cache_key.is_none());
}

// Covers: once a content filter stops a compaction request, native or summary,
// no other request with the same conversation follows
// Owner: ModelCompactor runtime.
#[tokio::test]
async fn a_content_filter_stops_compaction_after_one_request() {
    let text = || ModelResponse::Assistant(vec![ContentBlock::Text("half a summary".into())]);
    let refusal = ModelEvent::Stopped(ModelStopReason::Refusal);
    let scripted = |turns: Vec<ScriptedTurn>| {
        ScriptedProvider::new(
            ModelIdentity::new("openai", "openai-responses", "gpt-test"),
            turns,
        )
    };
    let unused = || ScriptedTurn::completed(text());
    let cases = [
        (
            "native",
            scripted(vec![unused()])
                .with_native_compactions([Err(crate::usage::content_filtered())]),
        ),
        (
            "summary",
            scripted(vec![
                ScriptedTurn::streaming(vec![refusal], text()),
                unused(),
            ]),
        ),
    ];
    for (name, provider) in cases {
        let compactor = compactor(provider.clone(), RecordingUsage::default(), Some(10_000));
        let history = vec![
            Message::System("system".into()),
            Message::user_text("x".repeat(8_000)),
            Message::assistant_text("y".repeat(8_000)),
            Message::user_text("recent"),
        ];

        let error = compactor
            .compact(CompactionRequest::new(history, Default::default()))
            .await
            .unwrap_err();

        assert!(
            matches!(&error, rho_sdk::Error::Provider(error)
                if error.message() == super::SUMMARY_FILTERED && !error.is_retryable()),
            "{name}: {error:?}"
        );
        assert_eq!(provider.recorded_requests().len(), 1, "{name}");
    }
}

// Covers: `/compact <instructions>` is silently ignored because native
// compaction, which cannot take guidance, wins, or because the text summary
// request never shows the instructions to the summarizer.
// Owner: ModelCompactor runtime.
#[tokio::test]
async fn instructions_skip_native_compaction_and_reach_the_summarizer() {
    let provider = ScriptedProvider::new(
        ModelIdentity::new("openai", "openai-responses", "gpt-test"),
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("summary text".into()),
        ]))],
    )
    .with_native_compactions([Ok(rho_sdk::CompactionOutput::new(vec![
        Message::user_text("native"),
    ])
    .unwrap())]);
    let compactor = compactor(provider.clone(), RecordingUsage::default(), Some(1_000));
    let history = vec![
        Message::System("system".into()),
        Message::user_text("x".repeat(8_000)),
        Message::assistant_text("y".repeat(8_000)),
        Message::user_text("recent"),
    ];

    let output = compactor
        .compact(
            CompactionRequest::new(history, Default::default())
                .with_instructions("keep the deploy plan"),
        )
        .await
        .unwrap();

    let summarized = output.messages().iter().any(|message| {
        matches!(message, Message::CompactionSummary(summary) if summary.text.contains("summary text"))
    });
    assert!(summarized, "{:?}", output.messages());
    let requests = provider.recorded_requests();
    assert_eq!(requests.len(), 1, "native compaction must not run");
    let Some(Message::User(blocks)) = requests[0].messages.last() else {
        panic!("expected a trailing user instruction");
    };
    let [ContentBlock::Text(instruction)] = blocks.as_ref() else {
        panic!("expected one text block, got {blocks:?}");
    };
    assert!(
        instruction.contains("keep the deploy plan"),
        "{instruction}"
    );
}

// Covers: auth refresh attempts retain their outcomes and monotonic indexes
// Owner: ModelCompactor runtime.
#[tokio::test]
async fn native_compaction_auth_retry_keeps_monotonic_attempt_indexes() {
    use rho_sdk::{
        model::ModelUsage,
        provider::{NativeCompactionFailedAttempt, NativeCompactionResponse},
    };

    let usage = RecordingUsage::default();
    let provider = ScriptedProvider::new(
        ModelIdentity::new("openai", "openai-responses", "gpt-test"),
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("summary text".into()),
        ]))],
    )
    .with_native_compactions([NativeCompactionResponse::failure(ProviderError::new(
        ProviderErrorKind::Unavailable,
        "compact unavailable after refresh",
        Retryability::Retryable,
    ))
    .with_failed_attempts([NativeCompactionFailedAttempt::new(
        ProviderErrorKind::Authentication,
        ModelUsage::default(),
    )])]);
    let compactor = compactor(provider, usage.clone(), Some(1_000));
    let history = vec![
        Message::System("system".into()),
        Message::user_text("x".repeat(8_000)),
        Message::assistant_text("y".repeat(8_000)),
        Message::user_text("recent"),
    ];

    let output = compactor
        .compact(CompactionRequest::new(history, Default::default()))
        .await
        .unwrap();
    assert!(output.messages().iter().any(|message| {
        matches!(
            message,
            Message::CompactionSummary(summary) if summary.text.contains("summary text")
        )
    }));

    let events = usage.events();
    assert!(events.len() >= 3);
    assert_eq!(events[0].context().attempt_index(), Some(1));
    assert!(matches!(
        events[0].outcome(),
        rho_sdk::ProviderRequestOutcome::Failed(ProviderErrorKind::Authentication)
    ));
    assert_eq!(events[1].context().attempt_index(), Some(2));
    assert!(matches!(
        events[1].outcome(),
        rho_sdk::ProviderRequestOutcome::Failed(ProviderErrorKind::Unavailable)
    ));
    assert_eq!(
        events.last().unwrap().context().attempt_index(),
        Some(events.len())
    );
    assert!(matches!(
        events.last().unwrap().outcome(),
        rho_sdk::ProviderRequestOutcome::Completed
    ));
}

/// A 1M-window model with a 175k-token session: automatic compaction has
/// nothing to do, but an explicit `/compact` must still remove history.
// Covers: manual compaction removes history even below the automatic target
// Owner: ModelCompactor runtime.
#[tokio::test]
async fn manual_trigger_summarizes_below_automatic_target() {
    let history = vec![
        Message::System("system".into()),
        Message::user_text("x".repeat(8_000)),
        Message::assistant_text("y".repeat(8_000)),
        Message::user_text("recent"),
    ];
    let summarized = |messages: &[Message]| {
        messages.iter().any(|message| {
            matches!(
                message,
                Message::CompactionSummary(summary) if summary.text.contains("summary text")
            )
        })
    };
    let provider = || {
        ScriptedProvider::new(
            ModelIdentity::new("opencode-go", "openai-responses", "muse-test"),
            [ScriptedTurn::completed(ModelResponse::Assistant(vec![
                ContentBlock::Text("summary text".into()),
            ]))],
        )
    };

    let automatic = compactor(provider(), RecordingUsage::default(), Some(1_000_000))
        .compact(
            CompactionRequest::new(history.clone(), Default::default())
                .with_trigger(rho_sdk::CompactionTrigger::Automatic),
        )
        .await
        .unwrap();
    assert_eq!(automatic.messages(), history.as_slice());

    let manual = compactor(provider(), RecordingUsage::default(), Some(1_000_000))
        .compact(CompactionRequest::new(history.clone(), Default::default()))
        .await
        .unwrap();
    assert!(summarized(manual.messages()));
    let tokens = |messages: &[Message]| rho_sdk::model::context::estimate_messages_tokens(messages);
    assert!(tokens(manual.messages()) < tokens(&history));
}

// Covers: native cancellation returns Cancelled and records a cancelled outcome
// Owner: ModelCompactor runtime.
#[tokio::test]
async fn native_compaction_cancellation_is_explicit() {
    let usage = RecordingUsage::default();
    let provider = ScriptedProvider::new(
        ModelIdentity::new("openai", "openai-responses", "gpt-test"),
        [],
    )
    .with_native_compactions([Err(ProviderError::interrupted("cancelled"))]);
    let compactor = compactor(provider, usage.clone(), Some(8_000));
    let cancellation = rho_sdk::CancellationToken::new();
    cancellation.cancel();

    let error = compactor
        .compact(CompactionRequest::new(messages(), cancellation))
        .await
        .unwrap_err();

    assert!(matches!(error, rho_sdk::Error::Cancelled));
    let events = usage.events();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0].outcome(),
        rho_sdk::ProviderRequestOutcome::Cancelled
    ));
}

fn elision_history() -> (rho_sdk::model::ToolResult, Vec<Message>) {
    let old = rho_sdk::model::ToolResult::succeeded("old", "x".repeat(40_000));
    let history = vec![
        Message::System("system".into()),
        Message::user_text("read it"),
        Message::Assistant(
            (vec![ContentBlock::ToolCall(rho_sdk::model::ToolCall::new(
                "old".into(),
                "read_file".into(),
                serde_json::json!({"path": "big.rs"}),
            ))])
            .into(),
        ),
        Message::ToolResult(old.clone().into()),
        Message::user_text("recent"),
        Message::assistant_text("ok"),
    ];
    (old, history)
}

fn tiered_compactor(
    provider: ScriptedProvider,
    usage: RecordingUsage,
    recall: Option<crate::session::recall::RecallStore>,
) -> (ModelCompactor, crate::diagnostics::RuntimeDiagnostics) {
    let diagnostics = crate::diagnostics::test_diagnostics("test", "test");
    let compactor = build_compaction(CompactionSetup {
        provider: Arc::new(provider) as Arc<dyn ModelProvider>,
        tool_specs: Vec::new(),
        reasoning: rho_sdk::ReasoningLevel::Off,
        compaction: CompactionConfig::default(),
        context_window: Some(1_000_000),
        usage_recording: ProviderRequestUsageRecording::new(usage),
        diagnostics: diagnostics.clone(),
        recall,
        next_prompt: Default::default(),
        todo: None,
        credentials: Arc::new(crate::credential_store::AppCredentialStore),
    })
    .0;
    (compactor, diagnostics)
}

fn last_tier(diagnostics: &crate::diagnostics::RuntimeDiagnostics) -> Option<CompactionTier> {
    diagnostics.last_compaction().and_then(|record| record.tier)
}

fn summary_provider() -> ScriptedProvider {
    ScriptedProvider::new(
        ModelIdentity::new("opencode-go", "openai-responses", "muse-test"),
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("summary text".into()),
        ]))],
    )
}

// Covers: hidden schemas must not shrink the retained tail or force extra
// elision, including when the live projection advertises no tools.
// Owner: ModelCompactor context accounting and tier escalation.
#[tokio::test]
async fn compaction_sizes_partition_and_elision_against_advertised_tools() {
    use rho_sdk::model::context::estimate_context_tokens;

    let (old, mut history) = elision_history();
    // A distinct recent tool group: a reused id would pair it with the old one.
    history.splice(
        4..4,
        [
            Message::Assistant(
                (vec![ContentBlock::ToolCall(rho_sdk::model::ToolCall::new(
                    "recent-tool".into(),
                    "read_file".into(),
                    serde_json::json!({"path": "recent.rs"}),
                ))])
                .into(),
            ),
            Message::ToolResult(
                (rho_sdk::model::ToolResult::succeeded(
                    "recent-tool",
                    old.content[..old.content.len() / 10].to_owned(),
                ))
                .into(),
            ),
        ],
    );
    let mut registry = vec![read_spec(), read_spec()];
    registry[1].name = "hidden".into();
    registry[1].input_schema = serde_json::json!({"description": "h".repeat(old.content.len())});
    for (case, advertised, can_recall) in [
        ("subset summary", vec![read_spec()], false),
        ("subset elision", vec![read_spec()], true),
        ("empty summary", Vec::new(), false),
        ("empty elision", Vec::new(), true),
    ] {
        // Twice the tail leaves room for the summary reserve, but not the old result or schema.
        let target = estimate_context_tokens(&history[..2], &advertised)
            + 2 * estimate_context_tokens(&history[4..], &advertised);
        let context_tokens = estimate_context_tokens(&history, &advertised);
        assert!(context_tokens > target);
        assert!(estimate_context_tokens(&[], &registry) > target);
        let dir = tempfile::tempdir().unwrap();
        let recall = crate::session::recall::RecallStore::default();
        recall.bind(Some(dir.path().join("recall")));
        let (mut compactor, diagnostics) = tiered_compactor(
            summary_provider(),
            RecordingUsage::default(),
            can_recall.then_some(recall),
        );
        compactor.context_window = Some(2 * target);
        compactor.tool_specs = registry.clone();
        let trigger = rho_sdk::CompactionTrigger::Automatic;
        let output = compactor
            .compact(
                CompactionRequest::new(history.clone(), Default::default())
                    .with_trigger(trigger)
                    .with_tool_specs(advertised.clone()),
            )
            .await
            .unwrap();
        let mut actual = output.messages().to_vec();
        let mut expected = history.clone();
        let tier = if can_recall {
            actual[3] = Message::ToolResult(old.clone().into());
            CompactionTier::Elision
        } else {
            expected.splice(2..4, [Message::compaction_summary(trigger, "summary text")]);
            CompactionTier::TextSummary
        };
        assert_eq!(actual, expected, "{case}");
        let record = diagnostics.last_compaction().unwrap();
        assert_eq!(
            (
                record.tier,
                record.elided_tool_results,
                record.context_tokens
            ),
            (Some(tier), usize::from(can_recall), context_tokens),
            "{case}"
        );
    }
}

// Covers: elision that reaches the target commits without a model request,
// records the tier, and saves the original so the stub is recallable.
// Owner: ModelCompactor tier escalation.
#[tokio::test]
async fn elision_that_reaches_target_skips_the_model_and_saves_originals() {
    let (old, history) = elision_history();
    let dir = tempfile::tempdir().unwrap();
    let recall = crate::session::recall::RecallStore::default();
    recall.bind(Some(dir.path().join("recall")));
    let usage = RecordingUsage::default();
    let (compactor, diagnostics) = tiered_compactor(
        ScriptedProvider::new(
            ModelIdentity::new("opencode-go", "openai-responses", "muse-test"),
            Vec::<ScriptedTurn>::new(),
        ),
        usage.clone(),
        Some(recall),
    );

    let compacted = compactor
        .compact(CompactionRequest::new(history.clone(), Default::default()))
        .await
        .unwrap();

    assert_eq!(usage.events(), Vec::new());
    assert_eq!(last_tier(&diagnostics), Some(CompactionTier::Elision));
    let recall_id = crate::compaction::recall_id(&old);
    assert!(matches!(
        &compacted.messages()[3],
        Message::ToolResult(stub) if stub.id == "old" && stub.content.contains(&recall_id)
    ));
    let saved: rho_sdk::model::ToolResult = serde_json::from_slice(
        &std::fs::read(dir.path().join("recall").join(format!("{recall_id}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(saved, old);
}

// Covers: when stubs could not be recalled (no `sessions` tool, or no durable
// session bound), compaction skips elision and summarizes the original text.
// Owner: ModelCompactor tier gating.
#[tokio::test]
async fn elision_is_skipped_when_results_cannot_be_recalled() {
    let (_, history) = elision_history();
    let cases = [
        ("no sessions tool", None),
        ("unbound session", Some(Default::default())),
    ];

    for (case, recall) in cases {
        let usage = RecordingUsage::default();
        let (compactor, diagnostics) = tiered_compactor(summary_provider(), usage.clone(), recall);

        compactor
            .compact(CompactionRequest::new(history.clone(), Default::default()))
            .await
            .unwrap();

        assert_eq!(usage.events().len(), 1, "{case}");
        assert_eq!(
            last_tier(&diagnostics),
            Some(CompactionTier::TextSummary),
            "{case}"
        );
    }
}

// Covers: when elision alone misses the target, the session-model summary
// resends the unelided history the provider cached, while a transcript summary
// sees the stubs so a large history cannot overflow it. Diagnostics count
// elided results only when the committed summary was written from them.
// Owner: ModelCompactor tier escalation.
#[tokio::test]
async fn escalation_elides_only_the_transcript_summary() {
    let (old, mut history) = elision_history();
    // A large verbatim user turn keeps the context above target after elision.
    history.insert(4, Message::user_text("u".repeat(40_000)));
    history.insert(5, Message::assistant_text("noted"));
    for (case, configured, sees_stub, elided) in [
        ("session model", false, false, 0),
        ("configured summarizer", true, true, 1),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let recall = crate::session::recall::RecallStore::default();
        recall.bind(Some(dir.path().join("recall")));
        let session = summary_provider();
        let summarizer = summary_provider();
        let (mut compactor, diagnostics) =
            tiered_compactor(session.clone(), RecordingUsage::default(), Some(recall));
        if configured {
            compactor.summarizer = Some(super::Summarizer::with_provider(
                crate::agent::ResolvedRhoModel {
                    providers: Default::default(),
                    provider: "opencode-go".into(),
                    model: "muse-mini".into(),
                    auth: "api-key".into(),
                    auth_origin: crate::config::AuthOrigin::Configured,
                    reasoning: rho_sdk::ReasoningLevel::Low,
                },
                Arc::new(summarizer.clone()),
            ));
        }

        compactor
            .compact(CompactionRequest::new(history.clone(), Default::default()))
            .await
            .unwrap();

        let record = diagnostics.last_compaction().unwrap();
        assert_eq!(
            (record.tier, record.elided_tool_results),
            (Some(CompactionTier::TextSummary), elided),
            "{case}"
        );
        let requests = [session.recorded_requests(), summarizer.recorded_requests()].concat();
        let [request] = requests.as_slice() else {
            panic!(
                "{case}: expected one summary request, got {}",
                requests.len()
            );
        };
        let prompt = serde_json::to_string(&request.messages).unwrap();
        assert_eq!(
            (
                prompt.contains(&crate::compaction::recall_id(&old)),
                prompt.contains(&old.content)
            ),
            (sees_stub, !sees_stub),
            "{case}"
        );
    }
}

// Covers: the request that writes a summary sends the prompt the session ran
// on, whose prefix is cached, and the replacement leads with its next one,
// whichever tier made it; a compaction nobody asked for that changed nothing
// keeps the prompt, and with it the cached prefix.
// Owner: ModelCompactor output.
#[tokio::test]
async fn a_replacement_leads_with_the_next_prompt() {
    use rho_sdk::CompactionTrigger::{Automatic, ContextOverflow, Manual};

    let irreducible = vec![Message::System("system".into())];
    let (_, elidable) = elision_history();
    let native = || {
        summary_provider().with_native_compactions([Ok(rho_sdk::CompactionOutput::new(vec![
            Message::System("system".into()),
            Message::user_text("native"),
        ])
        .unwrap())])
    };
    for (history, provider, can_recall, trigger, tier, prompt) in [
        (
            &elidable,
            summary_provider(),
            false,
            Automatic,
            CompactionTier::TextSummary,
            "next",
        ),
        (
            &elidable,
            summary_provider(),
            false,
            ContextOverflow,
            CompactionTier::TextSummary,
            "next",
        ),
        (
            &elidable,
            native(),
            false,
            Automatic,
            CompactionTier::Native,
            "next",
        ),
        (
            &elidable,
            summary_provider(),
            true,
            Automatic,
            CompactionTier::Elision,
            "next",
        ),
        (
            &irreducible,
            summary_provider(),
            false,
            Manual,
            CompactionTier::Unchanged,
            "next",
        ),
        (
            &irreducible,
            summary_provider(),
            false,
            Automatic,
            CompactionTier::Unchanged,
            "system",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let recall = crate::session::recall::RecallStore::default();
        recall.bind(Some(dir.path().join("recall")));
        let (mut compactor, diagnostics) = tiered_compactor(
            provider.clone(),
            RecordingUsage::default(),
            can_recall.then_some(recall),
        );
        // Small enough for the tool result alone to miss the target.
        compactor.context_window = Some(2_000);
        compactor.next_prompt.set(Some("next".into()));

        let output = compactor
            .compact(
                CompactionRequest::new(history.clone(), Default::default()).with_trigger(trigger),
            )
            .await
            .unwrap();

        assert_eq!(
            (last_tier(&diagnostics), output.messages().first()),
            (Some(tier), Some(&Message::System(prompt.into()))),
            "{tier:?} {trigger:?}"
        );
        for request in provider.recorded_requests() {
            assert!(
                !request
                    .messages
                    .iter()
                    .any(|message| *message == Message::System("next".into())),
                "{tier:?} {trigger:?}: the summary request sent the next prompt"
            );
        }
    }
}

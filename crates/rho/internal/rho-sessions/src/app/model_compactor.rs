//! Host compactor. Tiers, cheapest first: elide old tool results, then
//! provider-native compaction, then a text summary. Requests with
//! instructions (`/compact <focus>`) skip the native tier, which cannot take
//! them, and pass them to the summarizer.
//!
//! A text summary normally comes from the session model and resends the
//! session's own history, tool specs, and prompt cache key, so the provider
//! serves most of the request from the cache the session's last turn wrote. A configured summarizer model (`[internal_agents.compaction]`)
//! cannot share that cache and gets a rendered transcript instead.
//!
//! A handoff to another model ([`ModelCompactor::hand_off`]) runs only the
//! text summary, in [`CompactionScope::Handoff`]: elision and the native tier
//! both keep the outgoing model's own blocks, which the next model may not
//! read.

use std::sync::Arc;

use rho_providers::credentials::CredentialStore;

use rho_sdk::{
    model::{
        context::estimate_context_tokens, Message, ModelIdentity, ModelRequest, ModelResponse,
        ModelUsage, ToolSpec,
    },
    provider::{ModelProvider, ModelRequestOptions},
    CompactionFuture, CompactionOutput, CompactionRequest, Compactor, ContextEstimate, Error,
    ProviderError, ProviderRequestOutcome, ProviderRequestUsageContext, ProviderRequestUsageEvent,
    ProviderRequestUsageRecording,
};

use super::next_system_prompt::NextSystemPrompt;
use crate::{
    agent::ResolvedRhoModel,
    compaction::{
        build_session_summary_request, build_summary_request_messages, elide_tool_results,
        summary_replacement, CompactionConfig, CompactionPartition, CompactionScope,
    },
    compaction_metrics::{
        removed_tool_calls, CompactionRecord, CompactionRunOutcome, CompactionTier,
        CompactionTriggerKind, RecordIdentity, SummaryRequestPath,
    },
    diagnostics::RuntimeDiagnostics,
    session::recall::RecallStore,
    tools::todo::TodoCheckpoint,
};

/// What a compaction or handoff a content filter stopped says. A session too
/// full to go on needs one of these ways out, in words that fit any client.
const SUMMARY_FILTERED: &str = "the provider's content filter stopped the summary of \
     this conversation; switch to another model, go back to an earlier point, or start a new \
     session";

pub(crate) struct ModelCompactor {
    pub(super) provider: Arc<dyn ModelProvider>,
    pub(super) usage_recording: ProviderRequestUsageRecording,
    pub(super) tool_specs: Vec<ToolSpec>,
    pub(super) reasoning: rho_sdk::ReasoningLevel,
    pub(super) config: CompactionConfig,
    pub(super) context_window: Option<u64>,
    pub(super) diagnostics: RuntimeDiagnostics,
    pub(super) recall: Option<RecallStore>,
    pub(super) todo: Option<crate::tools::todo::TodoState>,
    /// The system prompt a compaction moves the session to, if any.
    pub(super) next_prompt: NextSystemPrompt,
    /// Built from `config.summarizer`; `None` summarizes with the session model.
    pub(super) summarizer: Option<Summarizer>,
}

/// The configured summarizer model. Its provider is built on first use and
/// kept for the compactor's lifetime; a config change rebuilds the compactor.
pub(super) struct Summarizer {
    model: ResolvedRhoModel,
    /// Whose sign-in the provider is built with.
    credentials: Arc<dyn CredentialStore>,
    provider: tokio::sync::OnceCell<Arc<dyn ModelProvider>>,
}

impl Summarizer {
    /// A summarizer on `model`, signed in with `credentials` when it first
    /// runs.
    pub(super) fn new(model: ResolvedRhoModel, credentials: Arc<dyn CredentialStore>) -> Self {
        Self {
            model,
            credentials,
            provider: tokio::sync::OnceCell::new(),
        }
    }

    /// A summarizer whose provider is already built.
    #[cfg(test)]
    pub(super) fn with_provider(model: ResolvedRhoModel, provider: Arc<dyn ModelProvider>) -> Self {
        Self {
            model,
            credentials: Arc::new(crate::credential_store::AppCredentialStore),
            provider: tokio::sync::OnceCell::new_with(Some(provider)),
        }
    }

    async fn provider(&self) -> Result<&Arc<dyn ModelProvider>, Error> {
        self.provider
            .get_or_try_init(|| async {
                let ResolvedRhoModel {
                    providers,
                    provider,
                    model,
                    reasoning,
                    ..
                } = &self.model;
                let auth = self.model.auth_for(self.credentials.as_ref());
                crate::credential_store::build_provider(
                    providers,
                    provider,
                    model,
                    *reasoning,
                    &auth,
                    Arc::clone(&self.credentials),
                )
                .await
                .map_err(|error| Error::InvalidConfiguration {
                    message: format!(
                        "could not build the compaction model {}: {error}",
                        rho_providers::provider::model_reference(provider, model)
                    ),
                    source: None,
                })
            })
            .await
    }
}

/// The model a handoff moves the session to. It writes the summary only when
/// neither the outgoing model nor the configured summarizer can.
pub(crate) struct IncomingModel {
    pub(crate) provider: Arc<dyn ModelProvider>,
    pub(crate) reasoning: rho_sdk::ReasoningLevel,
}

/// The compactor a session runs a handoff with: every compaction it runs
/// hands the conversation off to `incoming`. A host installs it for the one
/// compaction, then puts `inner` back.
pub(crate) struct HandoffCompactor {
    pub(crate) inner: Arc<ModelCompactor>,
    pub(crate) incoming: IncomingModel,
    pub(crate) outgoing: Outgoing,
}

impl Compactor for HandoffCompactor {
    fn compact<'a>(&'a self, request: CompactionRequest) -> CompactionFuture<'a> {
        self.inner.hand_off(request, &self.incoming, self.outgoing)
    }

    fn cancellation_mode(&self) -> rho_sdk::CompactorCancellationMode {
        self.inner.cancellation_mode()
    }
}

/// Who a handoff's outgoing model, the compactor's own, is: whether it
/// writes the summary first, and with which service tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outgoing {
    /// The session's model, on its own history and cache: it goes first,
    /// with the session's service tier.
    Session,
    /// The model that wrote the history, though the session runs another
    /// now: it goes first, without that model's service tier, which it may
    /// not offer and which would bill it at that model's rate.
    Writer,
    /// The model that wrote the history cannot be reached, so the
    /// configured summarizer, then the incoming model, write it.
    Unavailable,
}

/// What a compactor call is for.
#[derive(Clone, Copy)]
enum Goal<'a> {
    /// `/compact` and automatic compaction: the cheapest tier that reaches
    /// the target.
    Shrink,
    /// A handoff to the incoming model: one text summary that keeps nothing
    /// native.
    HandOff(&'a IncomingModel, Outgoing),
}

impl<'a> Goal<'a> {
    /// Who writes the text summary, in the order [`ModelCompactor::summarize`]
    /// tries them.
    fn summary_order(self, request: &CompactionRequest) -> SummaryOrder<'a> {
        match self {
            // A configured summarizer is the model the person asked for; the
            // session model backs it up.
            Self::Shrink => SummaryOrder {
                first: &[SummarySource::Configured, SummarySource::SessionHistory],
                last: TranscriptWriter::Session,
                service_tier: request.service_tier(),
            },
            // The outgoing model is the only one that reads its own signed or
            // encrypted reasoning, and its cache is warm. The incoming model
            // comes last so a handoff still works when the outgoing provider
            // is down, which is often why people switch.
            Self::HandOff(incoming, Outgoing::Session) => SummaryOrder {
                first: &[SummarySource::SessionHistory, SummarySource::Configured],
                last: TranscriptWriter::Incoming(incoming),
                service_tier: request.service_tier(),
            },
            Self::HandOff(incoming, Outgoing::Writer) => SummaryOrder {
                first: &[SummarySource::SessionHistory, SummarySource::Configured],
                last: TranscriptWriter::Incoming(incoming),
                service_tier: None,
            },
            Self::HandOff(incoming, Outgoing::Unavailable) => SummaryOrder {
                first: &[SummarySource::Configured],
                last: TranscriptWriter::Incoming(incoming),
                service_tier: None,
            },
        }
    }
}

/// Who writes a text summary, in order.
struct SummaryOrder<'a> {
    /// Tried first, each only when it is available.
    first: &'static [SummarySource],
    /// Always available, so every summary has a last plan to try.
    last: TranscriptWriter<'a>,
    /// What [`SummarySource::SessionHistory`] sends: the session turn's,
    /// so its cached prefix matches, unless another model writes on it.
    service_tier: Option<rho_sdk::model::ServiceTier>,
}

/// A summary source that may be unavailable.
#[derive(Clone, Copy)]
enum SummarySource {
    /// The session model on the session's own history, tools, reasoning,
    /// service tier ([`SummaryOrder::service_tier`]), and cache key, so the
    /// provider serves the prefix from its cache. During a handoff, this is
    /// the outgoing model. Unavailable when recovering from overflow or
    /// when it would not fit the window.
    SessionHistory,
    /// The configured summarizer on a rendered transcript, when one is
    /// configured.
    Configured,
}

/// The model that writes the last-resort summary, on a rendered transcript.
#[derive(Clone, Copy)]
enum TranscriptWriter<'a> {
    /// The session model.
    Session,
    /// A handoff's incoming model.
    Incoming(&'a IncomingModel),
}

impl Compactor for ModelCompactor {
    fn compact<'a>(&'a self, request: CompactionRequest) -> CompactionFuture<'a> {
        self.run(request, Goal::Shrink)
    }

    fn cancellation_mode(&self) -> rho_sdk::CompactorCancellationMode {
        rho_sdk::CompactorCancellationMode::Cooperative
    }
}

impl ModelCompactor {
    /// Compacts `request`, the outgoing model's history, for a handoff to
    /// `incoming`: the replacement keeps only portable messages
    /// ([`CompactionScope::Handoff`]), so `incoming` reads all of it. The
    /// outgoing model, this compactor's, writes the summary on its own
    /// history unless it is [`Outgoing::Unavailable`]; the configured
    /// summarizer, then `incoming`, take over when it fails. When every
    /// source fails, so does the handoff. Returns the history unchanged when
    /// there is nothing to hand off.
    pub(crate) fn hand_off<'a>(
        &'a self,
        request: CompactionRequest,
        incoming: &'a IncomingModel,
        outgoing: Outgoing,
    ) -> CompactionFuture<'a> {
        self.run(request, Goal::HandOff(incoming, outgoing))
    }

    /// Runs `goal` on `request`, then moves the replacement to the session's
    /// next system prompt, restates the checklist, and records the run.
    fn run<'a>(&'a self, request: CompactionRequest, goal: Goal<'a>) -> CompactionFuture<'a> {
        Box::pin(async move {
            let started = std::time::Instant::now();
            let occurred_at_ms = chrono::Utc::now().timestamp_millis();
            let mut trace = Trace::default();
            let todo = self.todo.as_ref().map(|todo| todo.checkpoint());
            let tools = self.tool_specs(&request);
            let context = request.context_estimate().unwrap_or_else(|| {
                ContextEstimate::from_estimated_tokens(estimate_context_tokens(
                    request.messages(),
                    tools,
                ))
            });
            let context_window = match (self.context_window, context.reported_context_window()) {
                (Some(configured), Some(reported)) => Some(configured.min(reported)),
                (configured, reported) => configured.or(reported),
            };
            let result = match goal {
                Goal::Shrink => {
                    self.compact_tiers(&request, todo.as_ref(), context, context_window, &mut trace)
                        .await
                }
                Goal::HandOff(incoming, outgoing) => {
                    self.hand_off_summary(&request, context, incoming, outgoing, &mut trace)
                        .await
                }
            }
            .and_then(|output| {
                // A compaction nobody asked for that changed nothing keeps the
                // prefix its provider still has cached.
                let unasked = !matches!(request.trigger(), rho_sdk::CompactionTrigger::Manual);
                if unasked && trace.tier == Some(CompactionTier::Unchanged) {
                    return Ok(output);
                }
                self.next_prompt.lead(output)
            })
            .and_then(|output| match todo {
                Some(todo) => {
                    // Irreducible history can leave no room for the
                    // restatement; appending it anyway would overflow the
                    // next request. The list stays in snapshot metadata.
                    let fits = context_window.is_none_or(|window| {
                        todo.estimate_retained_tokens(request.messages(), output.messages(), tools)
                            <= context.estimated_budget(window)
                    });
                    let todo = if fits {
                        todo
                    } else {
                        todo.without_restatement()
                    };
                    todo.retain(request.messages(), output)
                }
                None => Ok(output),
            });
            let result = result.map_err(|error| match error {
                Error::Provider(error) if crate::usage::is_content_filtered(&error) => {
                    ProviderError::new(
                        error.kind(),
                        SUMMARY_FILTERED,
                        rho_sdk::Retryability::Permanent,
                    )
                    .into()
                }
                error => error,
            });
            let removed = match &result {
                Ok(output) => removed_tool_calls(request.messages(), output.messages()),
                Err(_) => Default::default(),
            };
            let record = CompactionRecord {
                identity: record_identity(&request, occurred_at_ms),
                outcome: CompactionRunOutcome::of(&result),
                trigger: match goal {
                    Goal::Shrink => request.trigger().into(),
                    Goal::HandOff(..) => CompactionTriggerKind::Handoff,
                },
                tier: trace.tier,
                request_path: trace.request_path,
                model: trace.model,
                elided_tool_results: trace.elided_tool_results,
                context_tokens: trace.context_tokens,
                prompt_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                cost_usd_micros: None,
                latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                next_prompt_tokens: None,
                reread: None,
            }
            .with_usage(&trace.usage);
            let diagnostics = self.diagnostics.clone();
            request.report_when_applied(move || diagnostics.record_compaction(record, removed));
            result
        })
    }
}

/// What one compactor call did, filled in as tiers run.
#[derive(Default)]
struct Trace {
    tier: Option<CompactionTier>,
    request_path: Option<SummaryRequestPath>,
    model: Option<String>,
    elided_tool_results: usize,
    context_tokens: u64,
    /// The models whose content filter stopped a summary, not asked again.
    filtered: Vec<ModelIdentity>,
    /// Usage from every compaction request whose usage came back.
    usage: ModelUsage,
}

impl Trace {
    fn charge(&mut self, identity: &ModelIdentity, usage: &ModelUsage) {
        self.model = Some(rho_providers::provider::model_reference(
            &identity.provider,
            &identity.model,
        ));
        self.usage = self.usage.saturating_add(usage);
    }
}

#[derive(Debug)]
enum NativeCompactionResult {
    Success(CompactionOutput),
    Failed,
    Unavailable,
    SkippedForInstructions,
    /// Cancelled, or stopped by the provider's content filter: no summary is
    /// asked for either.
    Stopped(Error),
}

/// Context accounting a text summary is sized against.
#[derive(Clone, Copy)]
struct SummaryBudget {
    /// Accounting for the uncompacted request history.
    context: ContextEstimate,
    /// What stays verbatim, which for a tail carries the post-compaction
    /// target in local-estimator units.
    scope: CompactionScope,
}

struct Summary {
    replacement: Vec<Message>,
    usage: ModelUsage,
    /// Whether the summary was written from the elided history.
    from_elided: bool,
}

/// One way to ask for a text summary. [`ModelCompactor::summarize`] tries
/// plans in order and falls through to the next on any failure other than
/// cancellation or, except in a handoff, a content filter's stop.
struct SummaryPlan<'a> {
    path: SummaryRequestPath,
    /// `None` means the configured summarizer, built on first use.
    provider: Option<&'a dyn ModelProvider>,
    messages: Vec<Message>,
    /// The partition `messages` summarizes; the replacement is built around it.
    partition: CompactionPartition<'a>,
    tools: &'a [ToolSpec],
    reasoning: rho_sdk::ReasoningLevel,
    /// Only the session-history plan sends one. It has to match the session
    /// turn or the cache misses. Other plans share no prefix, and copying the
    /// session tier onto them can bill a summarizer or a transcript at the
    /// priority rate.
    service_tier: Option<rho_sdk::model::ServiceTier>,
    prompt_cache_key: Option<&'a str>,
    from_elided: bool,
}

impl<'a> SummaryPlan<'a> {
    /// `provider` (`None` for the configured summarizer) on the rendered
    /// transcript of `partition`.
    fn transcript(
        path: SummaryRequestPath,
        provider: Option<&'a dyn ModelProvider>,
        reasoning: rho_sdk::ReasoningLevel,
        request: &CompactionRequest,
        partition: &CompactionPartition<'a>,
    ) -> Self {
        Self {
            path,
            provider,
            messages: build_summary_request_messages(partition, request.instructions()),
            partition: partition.clone(),
            tools: &[],
            reasoning,
            service_tier: None,
            prompt_cache_key: None,
            from_elided: true,
        }
    }
}

impl ModelCompactor {
    /// Prefer the live advertised schemas; the snapshot is only for callers
    /// that did not supply a session tool projection.
    fn tool_specs<'a>(&'a self, request: &'a CompactionRequest) -> &'a [ToolSpec] {
        request.tool_specs().unwrap_or(&self.tool_specs)
    }

    /// Tier 1 elides old tool results and commits without a model request
    /// when that alone reaches the target; later tiers see the elided history.
    async fn compact_tiers(
        &self,
        request: &CompactionRequest,
        todo: Option<&TodoCheckpoint>,
        context: ContextEstimate,
        context_window: Option<u64>,
        trace: &mut Trace,
    ) -> Result<CompactionOutput, Error> {
        let cancellation = request.cancellation().clone();
        let mut next_attempt_index = 1usize;
        let tools = self.tool_specs(request);
        trace.context_tokens = context.tokens();
        let total_target =
            self.config
                .target_tokens_for_context(context_window, request.trigger(), context);
        // Retention is a soft goal: a fixed prompt or the newest message group
        // can exceed it. Only the actual model window is a capacity limit.
        let capacity = context_window.map(|window| context.estimated_budget(window));
        // Leave room for the checklist restatement appended after the tiers.
        // Irreducible history may still crowd it; the list stays in metadata.
        let retained_tokens = todo
            .and_then(TodoCheckpoint::restatement)
            .map_or(0, |message| {
                rho_sdk::model::context::estimate_messages_tokens(&[message])
            });
        let target_tokens = total_target.saturating_sub(retained_tokens);
        let (elided, elided_tool_results) = match self.elide(request, target_tokens) {
            Some(elision) => (Some(elision.messages), elision.originals.len()),
            None => (None, 0),
        };
        trace.elided_tool_results = elided_tool_results;
        let elided = match elided {
            Some(elided) if estimate_context_tokens(&elided, tools) <= target_tokens => {
                trace.tier = Some(CompactionTier::Elision);
                return CompactionOutput::new(elided);
            }
            elided => elided,
        };
        let messages = elided.as_deref().unwrap_or(request.messages());
        let mut rejected_native_usage = ModelUsage::default();

        // Native compaction is opaque and takes no guidance, so a request with
        // instructions goes straight to the text summary that can honor them.
        let native = match request.instructions() {
            Some(_) => {
                tracing::debug!(target: "rho_coding_agent::app::model_compactor", "skipping native compaction to honor preservation instructions");
                NativeCompactionResult::SkippedForInstructions
            }
            None => {
                self.try_native_compaction(
                    messages,
                    request.service_tier(),
                    cancellation.clone(),
                    usage_context(request, self.provider.identity()),
                    &mut next_attempt_index,
                    trace,
                )
                .await
            }
        };
        match native {
            NativeCompactionResult::Success(output) => {
                if todo.is_none_or(|todo| {
                    capacity.is_none_or(|limit| {
                        todo.estimate_retained_tokens(request.messages(), output.messages(), tools)
                            <= limit
                    })
                }) {
                    trace.tier = Some(CompactionTier::Native);
                    return Ok(output);
                }
                // A native replacement that crowds out the checklist
                // restatement is not usable; the summary gets the reduced budget.
                rejected_native_usage = output.usage().clone();
            }
            NativeCompactionResult::Stopped(error) => {
                trace.tier = Some(CompactionTier::Native);
                return Err(error);
            }
            // Explicit fallback to portable text-summary compaction.
            NativeCompactionResult::Unavailable
            | NativeCompactionResult::Failed
            | NativeCompactionResult::SkippedForInstructions => {}
        }

        let scope = CompactionScope::Tail { target_tokens };
        let Some(partition) = scope.partition(messages, tools) else {
            trace.tier = Some(match elided {
                Some(_) => CompactionTier::Elision,
                None => CompactionTier::Unchanged,
            });
            return CompactionOutput::with_usage(messages.to_vec(), rejected_native_usage);
        };
        trace.tier = Some(CompactionTier::TextSummary);
        let summary = self
            .summarize(
                request,
                &partition,
                SummaryBudget { context, scope },
                Goal::Shrink.summary_order(request),
                &mut next_attempt_index,
                trace,
            )
            .await?;
        if !summary.from_elided {
            trace.elided_tool_results = 0;
        }
        CompactionOutput::with_usage(
            summary.replacement,
            summary.usage.saturating_add(&rejected_native_usage),
        )
    }

    /// The text summary for a handoff to `incoming`, on the unelided history.
    async fn hand_off_summary(
        &self,
        request: &CompactionRequest,
        context: ContextEstimate,
        incoming: &IncomingModel,
        outgoing: Outgoing,
        trace: &mut Trace,
    ) -> Result<CompactionOutput, Error> {
        trace.context_tokens = context.tokens();
        let scope = CompactionScope::Handoff;
        let Some(partition) = scope.partition(request.messages(), self.tool_specs(request)) else {
            trace.tier = Some(CompactionTier::Unchanged);
            return CompactionOutput::new(request.messages().to_vec());
        };
        trace.tier = Some(CompactionTier::TextSummary);
        let mut next_attempt_index = 1;
        let summary = self
            .summarize(
                request,
                &partition,
                SummaryBudget { context, scope },
                Goal::HandOff(incoming, outgoing).summary_order(request),
                &mut next_attempt_index,
                trace,
            )
            .await?;
        CompactionOutput::with_usage(summary.replacement, summary.usage)
    }

    /// Elides only when the agent can recall, and only after the originals are
    /// saved. A failed save skips elision rather than stranding a stub.
    fn elide(
        &self,
        request: &CompactionRequest,
        target_tokens: u64,
    ) -> Option<crate::compaction::Elision> {
        let dir = self.recall.as_ref()?.dir()?;
        let elision =
            elide_tool_results(request.messages(), self.tool_specs(request), target_tokens)?;
        match crate::session::recall::save(&dir, &elision.originals) {
            Ok(()) => Some(elision),
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::model_compactor", %error, "could not save elided tool results; skipping elision");
                None
            }
        }
    }

    /// Writes the text summary around `partition`, which covers the history
    /// after elision, trying the plans of `order` in turn
    /// ([`Goal::summary_order`]).
    ///
    /// Transcript plans render `partition` and send no tools, service tier,
    /// or cache key: they share no prefix with the session. The
    /// session-history plan resends the unelided history instead.
    ///
    /// Any failure except cancellation and a content filter's stop moves on to
    /// the next plan, so a broken summarizer or a provider that rejects the
    /// cache-shaped request still compacts. A handoff also moves on after a
    /// content filter, or no one could switch away from the model it stops, but
    /// never asks that model again. A tool call in a reply is a failed summary
    /// and never runs.
    async fn summarize<'a>(
        &'a self,
        request: &'a CompactionRequest,
        partition: &CompactionPartition<'a>,
        budget: SummaryBudget,
        order: SummaryOrder<'a>,
        next_attempt_index: &mut usize,
        trace: &mut Trace,
    ) -> Result<Summary, Error> {
        let mut spent = ModelUsage::default();
        for &source in order.first {
            let Some(plan) =
                self.summary_plan(source, request, partition, budget, order.service_tier)
            else {
                continue;
            };
            let path = plan.path;
            match self
                .try_plan(request, plan, &mut spent, next_attempt_index, trace)
                .await
            {
                Ok(summary) => return Ok(summary),
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(error)
                    if !trace.filtered.is_empty()
                        && matches!(order.last, TranscriptWriter::Session) =>
                {
                    return Err(error);
                }
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::app::model_compactor", %error, plan = path.label(), "compaction summary failed; trying the next request");
                }
            }
        }
        // Every transcript names the model that wrote it in the record, so
        // the incoming model's shares the session model's path.
        let (provider, reasoning) = match order.last {
            TranscriptWriter::Session => (self.provider.as_ref(), self.reasoning),
            TranscriptWriter::Incoming(incoming) => {
                (incoming.provider.as_ref(), incoming.reasoning)
            }
        };
        let plan = SummaryPlan::transcript(
            SummaryRequestPath::Transcript,
            Some(provider),
            reasoning,
            request,
            partition,
        );
        self.try_plan(request, plan, &mut spent, next_attempt_index, trace)
            .await
    }

    /// How `source` asks for a summary of `partition`, or `None` when it is
    /// unavailable.
    fn summary_plan<'a>(
        &'a self,
        source: SummarySource,
        request: &'a CompactionRequest,
        partition: &CompactionPartition<'a>,
        budget: SummaryBudget,
        service_tier: Option<rho_sdk::model::ServiceTier>,
    ) -> Option<SummaryPlan<'a>> {
        match source {
            SummarySource::SessionHistory => {
                self.session_history_plan(request, budget, service_tier)
            }
            SummarySource::Configured => Some(SummaryPlan::transcript(
                SummaryRequestPath::Summarizer,
                None,
                self.summarizer.as_ref()?.model.reasoning,
                request,
                partition,
            )),
        }
    }

    /// Runs one plan, adding every response's usage to `spent`. A model
    /// whose content filter stopped an earlier plan is not asked.
    async fn try_plan(
        &self,
        request: &CompactionRequest,
        plan: SummaryPlan<'_>,
        spent: &mut ModelUsage,
        next_attempt_index: &mut usize,
        trace: &mut Trace,
    ) -> Result<Summary, Error> {
        let provider = match plan.provider {
            Some(provider) => provider,
            None => self
                .summarizer
                .as_ref()
                .expect("summarizer plans exist only with a summarizer")
                .provider()
                .await?
                .as_ref(),
        };
        let identity = provider.identity();
        if trace.filtered.contains(&identity) {
            return Err(crate::usage::content_filtered().into());
        }
        trace.request_path = Some(plan.path);
        let cancellation = request.cancellation().clone();
        let options = match plan.service_tier {
            Some(tier) => ModelRequestOptions::default().with_service_tier(tier),
            None => ModelRequestOptions::default(),
        };
        let mut reported = ModelUsage::default();
        let result = crate::usage::send_recorded_with(
            provider,
            crate::usage::RecordedRequest {
                request: ModelRequest {
                    messages: &plan.messages,
                    tools: plan.tools,
                    cancellation: cancellation.clone(),
                    reasoning_level: plan.reasoning,
                    prompt_cache_key: plan.prompt_cache_key,
                },
                options,
                context: usage_context(request, identity.clone()),
                recording: self.usage_recording.clone(),
            },
            next_attempt_index,
            &mut reported,
            |_| {},
        )
        .await;
        // Every attempt, including failed ones and internal retries, is
        // compaction cost even when the plan fails.
        trace.charge(&identity, &reported);
        let (ModelResponse::Assistant(blocks), usage) = match result {
            Ok(result) => result,
            Err(_) if cancellation.is_cancelled() => return Err(Error::Cancelled),
            Err(error) => {
                if crate::usage::is_content_filtered(&error) {
                    trace.filtered.push(identity);
                }
                return Err(error.into());
            }
        };
        *spent = spent.saturating_add(&usage);
        Ok(Summary {
            replacement: summary_replacement(&plan.partition, request.trigger(), &blocks)?,
            usage: spent.clone(),
            from_elided: plan.from_elided,
        })
    }

    /// The session-history plan, or `None` when recovering from overflow,
    /// when nothing would be summarized, or when the request would not leave
    /// room for the summary in the window. Overflow recovery skips it because
    /// the provider just rejected the context, so the window may be overstated.
    fn session_history_plan<'a>(
        &'a self,
        request: &'a CompactionRequest,
        budget: SummaryBudget,
        service_tier: Option<rho_sdk::model::ServiceTier>,
    ) -> Option<SummaryPlan<'a>> {
        if request.trigger() == rho_sdk::CompactionTrigger::ContextOverflow {
            return None;
        }
        let tools = self.tool_specs(request);
        let partition = budget.scope.partition(request.messages(), tools)?;
        let messages =
            build_session_summary_request(request.messages(), &partition, request.instructions());
        let fits = self.context_window.is_none_or(|window| {
            let tokens =
                calibrated_tokens(estimate_context_tokens(&messages, tools), budget.context);
            tokens.saturating_add(budget.scope.summary_reserve_tokens()) <= window
        });
        fits.then_some(SummaryPlan {
            path: SummaryRequestPath::SessionHistory,
            provider: Some(self.provider.as_ref()),
            messages,
            partition,
            tools,
            reasoning: self.reasoning,
            service_tier,
            prompt_cache_key: request.prompt_cache_key(),
            from_elided: false,
        })
    }

    async fn try_native_compaction(
        &self,
        messages: &[Message],
        service_tier: Option<rho_sdk::model::ServiceTier>,
        cancellation: rho_sdk::CancellationToken,
        usage_context: ProviderRequestUsageContext,
        next_attempt_index: &mut usize,
        trace: &mut Trace,
    ) -> NativeCompactionResult {
        let model_request = ModelRequest {
            messages,
            // Native compact requests do not advertise tools.
            tools: &[],
            cancellation: cancellation.clone(),
            reasoning_level: self.reasoning,
            // No provider documents cache-key support for native compaction.
            prompt_cache_key: None,
        };
        let options = match service_tier {
            Some(tier) => ModelRequestOptions::default().with_service_tier(tier),
            None => ModelRequestOptions::default(),
        };
        let Some(future) = self.provider.native_compact(model_request, options) else {
            return NativeCompactionResult::Unavailable;
        };
        let response = future.await;
        let (result, failed_attempts) = response.into_parts();
        let identity = self.provider.identity();
        for attempt in failed_attempts {
            trace.charge(&identity, &attempt.usage);
            self.usage_recording
                .record(ProviderRequestUsageEvent::observed(
                    usage_context
                        .clone()
                        .with_attempt_index(*next_attempt_index),
                    attempt.usage,
                    ProviderRequestOutcome::Failed(attempt.kind),
                ))
                .await;
            *next_attempt_index += 1;
        }
        let outcome = match &result {
            Ok(_) => ProviderRequestOutcome::Completed,
            Err(_) if cancellation.is_cancelled() => ProviderRequestOutcome::Cancelled,
            Err(error) => ProviderRequestOutcome::Failed(error.kind()),
        };
        let usage = result
            .as_ref()
            .map(|output| output.usage().clone())
            .unwrap_or_default();
        trace.charge(&identity, &usage);
        self.usage_recording
            .record(ProviderRequestUsageEvent::observed(
                usage_context.with_attempt_index(*next_attempt_index),
                usage,
                outcome,
            ))
            .await;
        *next_attempt_index += 1;
        match result {
            Ok(output) => NativeCompactionResult::Success(output),
            Err(_) if cancellation.is_cancelled() => {
                NativeCompactionResult::Stopped(Error::Cancelled)
            }
            Err(error) if crate::usage::is_content_filtered(&error) => {
                NativeCompactionResult::Stopped(error.into())
            }
            Err(_) => NativeCompactionResult::Failed,
        }
    }
}

/// Usage attribution for compaction requests sent by `identity`.
fn usage_context(
    request: &CompactionRequest,
    identity: ModelIdentity,
) -> ProviderRequestUsageContext {
    let mut context = ProviderRequestUsageContext::for_purpose(identity, "compaction");
    if let Some(session_id) = request.session_id() {
        context = context.with_session_id(session_id.clone());
    }
    if let Some(parent_session_id) = request.parent_session_id() {
        context = context.with_parent_session_id(parent_session_id.clone());
    }
    if let Some(run_id) = request.run_id() {
        context = context.with_run_id(run_id.clone());
    }
    if let Some(step_index) = request.step_index() {
        context = context.with_step_index(step_index);
    }
    if let Some(workspace_path) = request.workspace_path() {
        context = context.with_workspace_path(workspace_path.to_path_buf());
    }
    context
}

/// Ledger identity for the record of `request`.
fn record_identity(request: &CompactionRequest, occurred_at_ms: i64) -> RecordIdentity {
    RecordIdentity {
        event_id: uuid::Uuid::new_v4().to_string(),
        occurred_at_ms,
        session_id: request.session_id().map(ToString::to_string),
        parent_session_id: request.parent_session_id().map(ToString::to_string),
        run_id: request.run_id().map(ToString::to_string),
        workspace_path: request
            .workspace_path()
            .map(|path| path.to_string_lossy().into_owned()),
    }
}

/// Scales a local estimate by how much larger the provider measured the
/// session's context than the local estimate. Never scales down.
fn calibrated_tokens(local: u64, context: ContextEstimate) -> u64 {
    let estimated = context.estimated_tokens();
    let measured = context.tokens();
    if estimated == 0 || measured <= estimated {
        return local;
    }
    let scaled = u128::from(local) * u128::from(measured) / u128::from(estimated);
    u64::try_from(scaled).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "model_compactor_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "model_compactor_session_tests.rs"]
mod session_tests;

#[cfg(test)]
#[path = "model_compactor_todo_tests.rs"]
mod todo_tests;

#[cfg(test)]
#[path = "model_compactor_handoff_tests.rs"]
mod handoff_tests;

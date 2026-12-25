//! A run's events in the shape its cards and text are shown in.

use rho_protocol::display::ToolCard;
use rho_sdk::{
    model::{ContextUsage, ModelUsage},
    ModelCallMetrics, ModelCallProfile, ProviderStreamResetReason,
};

use super::compaction::{compaction_call_id, running_card, CompactionUiOutcome};

/// One change to what a run shows.
///
/// The headless reporter builds every variant but `ContextUsage` from SDK
/// events, and is the only one that builds most of them. The TUI builds the
/// text, tool start, tool finish and context ones from daemon events.
#[derive(Clone, Debug)]
pub(crate) enum ViewModelEvent {
    RunStarted,
    StepStarted(usize),
    SteeringApplied(Vec<rho_sdk::SteeringId>),
    SteeringDelivered(rho_sdk::SteeringId),
    ToolStarted {
        call_id: rho_sdk::ToolCallId,
        card: ToolCard,
    },
    ProviderStreamReset(ProviderStreamResetReason),
    ProviderRetry,
    OutputDelta(String),
    ReasoningDelta(String),
    ContextUsage(ContextUsage),
    Usage(ModelUsage),
    ModelCallCompleted {
        profile: ModelCallProfile,
        metrics: ModelCallMetrics,
    },
    ToolUpdated {
        call_id: rho_sdk::ToolCallId,
        card: ToolCard,
    },
    /// Display-only stream text for live usage estimates (tool-call JSON, etc.).
    ///
    /// Distinct from card/bind events so metering does not force tool previews
    /// to re-render and card suppress logic stays pure.
    LiveOutputText(String),
    ToolCallUpdated {
        index: usize,
        call_id: Option<rho_sdk::ToolCallId>,
        /// Present when the streamed preview card changed. Identity-only binds
        /// may omit a card so the batch can attach a late call id without a
        /// forced re-render.
        card: Option<ToolCard>,
    },
    /// Final proposal for a tool call, keyed only by call id.
    ///
    /// Distinct from stream `ToolCallUpdated` so proposal never invents a dense
    /// index in the provider output_index namespace.
    ToolCallProposed {
        call_id: rho_sdk::ToolCallId,
        card: ToolCard,
    },
    ToolFinished {
        call_id: rho_sdk::ToolCallId,
        presentation: rho_protocol::display::Presentation,
        image_asset: Option<rho_sdk::tool::ToolAsset>,
    },
    ToolDetached {
        call_id: rho_sdk::ToolCallId,
    },
}

impl ViewModelEvent {
    /// Compaction replaced older history, so the next request cannot hit the
    /// prompt prefix the previous one established.
    ///
    /// Keyed on the synthetic compaction call id here, next to the events
    /// that carry it, so consumers stay free of call-id equality checks. Both the
    /// main-loop compact job and in-run auto-compact close the card through
    /// this event, so one predicate covers both.
    pub(crate) fn rewrites_prompt_prefix(&self) -> bool {
        matches!(self, Self::ToolFinished { call_id, .. } if call_id == &compaction_call_id())
    }
}

/// Same compact-card open the main-loop job applies.
pub(crate) fn compact_started_event() -> ViewModelEvent {
    ViewModelEvent::ToolStarted {
        call_id: compaction_call_id(),
        card: running_card(),
    }
}

/// Same compact-card close the main-loop job applies.
pub(crate) fn compact_finished_event(outcome: CompactionUiOutcome) -> ViewModelEvent {
    ViewModelEvent::ToolFinished {
        call_id: compaction_call_id(),
        presentation: outcome.card().into(),
        image_asset: None,
    }
}

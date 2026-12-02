//! Stateful protocol-to-artifact translation; terminal decisions stay in the driver.

use std::{collections::HashMap, path::PathBuf};

use agent_client_protocol::v1::schema::{
    ContentBlock, Cost, Plan, PlanEntryStatus, SessionUpdate, StopReason, ToolCallId, UsageUpdate,
};
use rho_protocol::{display::ToolCardStatus, PlanEntry, PlanStatus};
use rho_sdk::model::ContextUsage;

use crate::{
    cli_runtime::{
        stream_effect::{StatusPatch, StreamEffect, MAX_TOOL_PAYLOAD_CHARS},
        stream_format::{
            bound_result_text, bound_text, reasoning_effects, text_effects, MAX_TOOL_BODY_LINES,
        },
    },
    run_artifacts::AttachmentEvent,
};

use super::{
    tool_cards::{content_notice, finished_card, started_card, StartedTool},
    AgentEvent,
};

/// Bound on tool calls retained while in flight. Carried over from the deleted
/// Cursor `-p` mapper: its spike peaked at 33 sequential calls, and parallel
/// fan-out inside one turn is the only way to exceed this. Overflow only loses
/// update enrichment and is announced with a notice.
pub(crate) const MAX_ACTIVE_TOOLS: usize = 256;

/// A reported session cost in US dollars, or why Rho cannot record it.
/// Status can represent USD only; never silently relabel another currency.
pub(crate) fn usd_cost(cost: &Cost) -> Result<f64, String> {
    if !cost.currency.eq_ignore_ascii_case("USD") {
        Err(format!("acp: unsupported cost currency {}", cost.currency))
    } else if !cost.amount.is_finite() || cost.amount < 0.0 {
        Err("acp: invalid session cost".into())
    } else {
        Ok(cost.amount)
    }
}

/// Renders one external-agent session, retaining only bounded tool snapshots
/// and final assistant text. The cwd is used for display paths, never I/O.
#[derive(Debug)]
pub(crate) struct EventRenderer {
    active_tools: HashMap<ToolCallId, StartedTool>,
    cwd: PathBuf,
    step_started: bool,
    result_text: String,
    /// Turns that reached a stop reason, including ones a later cancel or
    /// disconnect interrupts the result of.
    turns: u64,
    /// A tool call or turn end closed the current assistant segment; the next
    /// text chunk starts a fresh result instead of appending to narration.
    result_segment_closed: bool,
}

impl EventRenderer {
    pub(crate) fn new(cwd: PathBuf) -> Self {
        Self {
            active_tools: HashMap::new(),
            cwd,
            step_started: false,
            result_text: String::new(),
            turns: 0,
            result_segment_closed: false,
        }
    }

    /// Bounded final assistant text for the driver's result.json: the text after
    /// the last tool call or turn boundary, matching `-p` runtimes' `result`.
    /// Earlier segments are kept only until a newer segment produces text.
    pub(crate) fn result_text(&self) -> &str {
        &self.result_text
    }

    /// Completed turns rendered so far.
    pub(crate) fn turns(&self) -> u64 {
        self.turns
    }

    pub(crate) fn render(&mut self, event: AgentEvent) -> Vec<StreamEffect> {
        match event {
            AgentEvent::Update(update) => self.render_update(*update),
            AgentEvent::TurnEnded(reason) => {
                self.turns += 1;
                self.step_started = false;
                self.result_segment_closed = true;
                let label = match reason {
                    StopReason::EndTurn => "end_turn",
                    StopReason::MaxTokens => "max_tokens",
                    StopReason::MaxTurnRequests => "max_turn_requests",
                    StopReason::Refusal => "refusal",
                    StopReason::Cancelled => "cancelled",
                    _ => return notice("acp: unhandled stop reason".into()),
                };
                vec![StreamEffect::Status(StatusPatch {
                    last_activity: Some(format!("turn ended: {label}")),
                    ..StatusPatch::default()
                })]
            }
            AgentEvent::Notice(message) => notice(message),
        }
    }

    fn render_update(&mut self, update: SessionUpdate) -> Vec<StreamEffect> {
        match update {
            SessionUpdate::AgentMessageChunk(chunk) => match chunk.content {
                ContentBlock::Text(text) => {
                    if std::mem::take(&mut self.result_segment_closed) {
                        self.result_text.clear();
                    }
                    self.result_text.push_str(&text.text);
                    self.result_text = bound_result_text(&self.result_text);
                    self.with_step_started(text_effects(&text.text))
                }
                other => content_notice(&other).map_or_else(Vec::new, notice),
            },
            SessionUpdate::AgentThoughtChunk(chunk) => match chunk.content {
                ContentBlock::Text(text) => self.with_step_started(reasoning_effects(&text.text)),
                other => content_notice(&other).map_or_else(Vec::new, notice),
            },
            SessionUpdate::UserMessageChunk(_) => Vec::new(),
            SessionUpdate::ToolCall(call) => {
                self.result_segment_closed = true;
                let key = call.tool_call_id.clone();
                let (tool, notices) = started_card(&call, &self.cwd);
                let mut effects = notices.into_iter().flat_map(notice).collect::<Vec<_>>();
                effects.push(StreamEffect::Attachment(AttachmentEvent::ToolStarted {
                    key: Some(key.to_string()),
                    card: tool.card.clone(),
                }));
                // Terminal initial snapshots still render as ToolStarted, but
                // need no retained state unless an update follows.
                match tool.card.status {
                    ToolCardStatus::Running => {
                        if self.active_tools.contains_key(&key)
                            || self.has_tool_capacity(&mut effects)
                        {
                            self.active_tools.insert(key, tool);
                        }
                    }
                    ToolCardStatus::Ok | ToolCardStatus::Error | ToolCardStatus::Interrupted => {
                        self.active_tools.remove(&key);
                    }
                    // `Unknown`, which no ACP status maps to: never retained.
                    _ => {
                        self.active_tools.remove(&key);
                    }
                }
                self.with_step_started(effects)
            }
            SessionUpdate::ToolCallUpdate(update) => {
                let key = update.tool_call_id.clone();
                let known = self.active_tools.contains_key(&key);
                let mut tool = self
                    .active_tools
                    .remove(&key)
                    .unwrap_or_else(StartedTool::unknown);
                let (card, notices) = finished_card(&mut tool, &update, &self.cwd);
                let mut effects = notices.into_iter().flat_map(notice).collect::<Vec<_>>();
                let finished = match card.status {
                    ToolCardStatus::Ok | ToolCardStatus::Error => true,
                    ToolCardStatus::Running | ToolCardStatus::Interrupted => false,
                    // `Unknown`, which no ACP status maps to: never retained.
                    _ => true,
                };
                let event = if finished {
                    AttachmentEvent::ToolFinished {
                        key: Some(key.to_string()),
                        presentation: card.into(),
                    }
                } else {
                    if known || self.has_tool_capacity(&mut effects) {
                        self.active_tools.insert(key.clone(), tool);
                    }
                    AttachmentEvent::ToolUpdated {
                        key: Some(key.to_string()),
                        card,
                    }
                };
                effects.push(StreamEffect::Attachment(event));
                self.with_step_started(effects)
            }
            SessionUpdate::Plan(plan) => self.render_plan(plan),
            SessionUpdate::CurrentModeUpdate(mode) => vec![StreamEffect::Status(StatusPatch {
                last_activity: Some(format!("mode: {}", mode.current_mode_id)),
                ..StatusPatch::default()
            })],
            SessionUpdate::UsageUpdate(usage) => self.render_usage(usage),
            SessionUpdate::AvailableCommandsUpdate(_)
            | SessionUpdate::ConfigOptionUpdate(_)
            | SessionUpdate::SessionInfoUpdate(_) => Vec::new(),
            _ => notice("acp: unhandled session update".into()),
        }
    }

    /// Records the agent's whole plan as it stands, which replaces the one
    /// before: its first [`MAX_TOOL_BODY_LINES`] steps, and of their text
    /// [`MAX_TOOL_PAYLOAD_CHARS`] in all, the bounds the plan's card kept
    /// in the journal before plans were recorded as such. A notice says
    /// when the plan is longer.
    fn render_plan(&mut self, plan: Plan) -> Vec<StreamEffect> {
        let mut effects = Vec::new();
        let mut entries = Vec::new();
        let steps = plan.entries.len();
        let mut text_left = MAX_TOOL_PAYLOAD_CHARS;
        let mut cut = false;
        for entry in plan.entries.into_iter().take(MAX_TOOL_BODY_LINES) {
            if text_left == 0 {
                cut = true;
                break;
            }
            let chars = entry.content.chars().count();
            let content = if chars > text_left {
                cut = true;
                bound_text(&entry.content, text_left, "plan step")
            } else {
                entry.content
            };
            text_left = text_left.saturating_sub(chars);
            let status = match entry.status {
                PlanEntryStatus::Pending => PlanStatus::Pending,
                PlanEntryStatus::InProgress => PlanStatus::InProgress,
                PlanEntryStatus::Completed => PlanStatus::Completed,
                // A status a newer agent sends: the step still shows, as
                // not started.
                _ => {
                    effects.extend(notice("acp: unhandled plan entry status".into()));
                    PlanStatus::Pending
                }
            };
            entries.push(PlanEntry { content, status });
        }
        if cut || entries.len() < steps {
            effects.extend(notice(format!(
                "acp: the agent's plan has {steps} steps; recorded the first {} \
                 ({MAX_TOOL_BODY_LINES} at most, {MAX_TOOL_PAYLOAD_CHARS} characters in all)",
                entries.len()
            )));
        }
        effects.push(StreamEffect::Attachment(AttachmentEvent::Plan(entries)));
        self.with_step_started(effects)
    }

    fn render_usage(&self, usage: UsageUpdate) -> Vec<StreamEffect> {
        let mut effects = vec![StreamEffect::Attachment(AttachmentEvent::ContextUsage(
            ContextUsage::provider_reported(usage.used, Some(usage.size)),
        ))];
        match usage.cost.as_ref().map(usd_cost) {
            Some(Ok(amount)) => effects.push(StreamEffect::Status(StatusPatch {
                total_cost_usd: Some(amount),
                ..StatusPatch::default()
            })),
            Some(Err(problem)) => effects.extend(notice(problem)),
            None => {}
        }
        effects
    }

    /// Losing enrichment is fail-soft, but the budget must be visible.
    fn has_tool_capacity(&self, effects: &mut Vec<StreamEffect>) -> bool {
        let asked = self.active_tools.len() + 1;
        if asked <= MAX_ACTIVE_TOOLS {
            true
        } else {
            effects.extend(notice(format!(
                "acp: active tool budget {MAX_ACTIVE_TOOLS}, requested {asked}; card renders without retained update state"
            )));
            false
        }
    }

    fn with_step_started(&mut self, mut effects: Vec<StreamEffect>) -> Vec<StreamEffect> {
        if !self.step_started && !effects.is_empty() {
            self.step_started = true;
            effects.insert(0, StreamEffect::Attachment(AttachmentEvent::StepStarted));
        }
        effects
    }
}

fn notice(message: String) -> Vec<StreamEffect> {
    vec![StreamEffect::Attachment(AttachmentEvent::Notice(message))]
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;

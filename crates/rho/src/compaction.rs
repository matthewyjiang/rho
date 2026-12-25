use std::ops::Range;

use rho_providers::model::{
    context::{estimate_context_tokens, estimate_message_tokens},
    ContentBlock, Message,
};
use rho_sdk::model::SemanticMessage;

use crate::history_message::HistoryMessage;
use rho_tools::tool::ToolSpec;

#[path = "compaction_elide.rs"]
mod elide;
#[path = "compaction_summary.rs"]
mod summary;
pub(crate) use elide::{elide_tool_results, recall_id, Elision};
pub(crate) use summary::{
    build_session_summary_request, build_summary_request_messages, summary_replacement,
    SUMMARY_SYSTEM_PROMPT,
};

const SUMMARY_RESERVE_MIN_TOKENS: u64 = 512;
const SUMMARY_RESERVE_MAX_TOKENS: u64 = 8_192;
/// Largest first user turn, and largest latest user message, kept verbatim
/// through text-summary compaction; larger ones are only summarized. Typical
/// first turns are far below this.
const VERBATIM_USER_MAX_TOKENS: u64 = 2_048;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompactionConfig {
    pub auto_compact: bool,
    pub levels: CompactionLevels,
    /// Model that writes text summaries, from `[internal_agents.compaction]`.
    /// `None` uses the session model, which can reuse the session's prompt cache.
    pub summarizer: Option<crate::agent::ResolvedRhoModel>,
}

/// Single source of truth for compaction defaults; `Config::default()` derives
/// its compaction fields from this.
impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            auto_compact: true,
            levels: CompactionLevels::Automatic,
            summarizer: None,
        }
    }
}

/// When automatic compaction starts, and what it compacts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionLevels {
    /// Follows the size of the model's context window.
    Automatic,
    /// The same percents for every model.
    Own(CompactionPercents),
}

/// Percents of the context window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactionPercents {
    pub threshold: u8,
    pub target: u8,
}

impl CompactionLevels {
    /// The levels of a config that sets both numbers, one or neither. An
    /// unset one beside the other is 85 or 50, or halfway to its end of the
    /// scale where that would not keep the target below the threshold, so
    /// either can be cleared first.
    pub(crate) fn from_settings(threshold: Option<u8>, target: Option<u8>) -> Self {
        let (threshold, target) = match (threshold, target) {
            (None, None) => return Self::Automatic,
            (Some(threshold), Some(target)) => (threshold, target),
            (Some(threshold), None) if threshold > 50 => (threshold, 50),
            (Some(threshold), None) => (threshold, (threshold / 2).max(1)),
            (None, Some(target)) if target < 85 => (85, target),
            (None, Some(target)) => (target + (101 - target) / 2, target),
        };
        Self::Own(CompactionPercents { threshold, target })
    }

    /// The percents that hold for every model; `None` while automatic.
    pub(crate) fn own(self) -> Option<CompactionPercents> {
        match self {
            Self::Automatic => None,
            Self::Own(percents) => Some(percents),
        }
    }

    /// The percents that apply to a model with this context window. The help
    /// of the two settings in `config_registry.rs` names them too.
    ///
    /// Measured on 530 long sessions: one needs about 27k tokens right after
    /// a compaction, which is 6% of 450k, and below 100k, 60 and 15 leave less
    /// room until the next compaction than 85 and 50.
    fn percents(self, context_window: u64) -> CompactionPercents {
        let (threshold, target) = match (self, context_window) {
            (Self::Own(percents), _) => return percents,
            (Self::Automatic, 450_000..) => (40, 6),
            (Self::Automatic, 100_000..) => (60, 15),
            (Self::Automatic, _) => (85, 50),
        };
        CompactionPercents { threshold, target }
    }
}

impl CompactionConfig {
    pub fn threshold_tokens(&self, context_window: u64) -> Option<u64> {
        let CompactionPercents { threshold, .. } = self.levels.percents(context_window);
        (self.auto_compact && context_window > 0)
            .then(|| percent_tokens(context_window, normalized_percent(threshold)))
    }

    pub fn target_tokens(&self, context_window: u64) -> u64 {
        let CompactionPercents { threshold, target } = self.levels.percents(context_window);
        percent_tokens(context_window, normalized_target_percent(threshold, target))
    }

    /// Translate the model-token target into the local units used to partition
    /// history. A provider-calibrated trigger must not retain an uncalibrated tail.
    /// Manual and context-overflow requests additionally cap retention at half
    /// the current context, so `/compact` can remove history below the
    /// automatic threshold and overflow recovery shrinks even when the
    /// configured window overstates the provider's real limit.
    pub(crate) fn target_tokens_for_context(
        &self,
        context_window: Option<u64>,
        trigger: rho_sdk::CompactionTrigger,
        context: rho_sdk::ContextEstimate,
    ) -> u64 {
        let configured = context_window
            .map(|window| self.target_tokens(window))
            .unwrap_or(u64::MAX / 2);
        let target = match trigger {
            rho_sdk::CompactionTrigger::Manual | rho_sdk::CompactionTrigger::ContextOverflow => {
                configured.min(context.tokens() / 2)
            }
            // `CompactionTrigger` is `#[non_exhaustive]`; unknown future
            // triggers keep the configured automatic budget.
            rho_sdk::CompactionTrigger::Automatic | _ => configured,
        };
        context.estimated_budget(target)
    }
}

/// True when a finished compact removed messages or estimated tokens.
pub(crate) fn outcome_reduced_context(outcome: &rho_sdk::CompactionOutcome) -> bool {
    outcome.current_messages() < outcome.previous_messages() || outcome.removed_tokens() > 0
}

/// What a finished compaction did, as one line of text: the message and
/// token counts before and after, or that it ran without reducing context.
pub(crate) fn outcome_summary(outcome: &rho_sdk::CompactionOutcome) -> String {
    counts_summary(&outcome_counts(outcome))
}

/// [`outcome_summary`] for the counts clients get, live or replayed.
pub(crate) fn counts_summary(counts: &rho_protocol::CompactionCounts) -> String {
    let reduced = counts.current_messages < counts.previous_messages
        || counts.current_tokens < counts.previous_tokens;
    if reduced {
        format!("context compacted: {}", counts_line(counts))
    } else {
        "context not compacted: compaction ran but did not reduce context".into()
    }
}

/// What a finished handoff to `to` did, as one line of text, as
/// [`counts_summary`] says it for a compaction.
pub(crate) fn handoff_summary(to: &str, counts: &rho_protocol::CompactionCounts) -> String {
    format!("handed off to {to}: {}", counts_line(counts))
}

fn counts_line(counts: &rho_protocol::CompactionCounts) -> String {
    format!(
        "{} → {} messages, {} → {} tokens",
        counts.previous_messages,
        counts.current_messages,
        counts.previous_tokens,
        counts.current_tokens,
    )
}

/// A finished compaction's counts as clients get them.
pub(crate) fn outcome_counts(
    outcome: &rho_sdk::CompactionOutcome,
) -> rho_protocol::CompactionCounts {
    rho_protocol::CompactionCounts {
        previous_messages: outcome.previous_messages() as u64,
        current_messages: outcome.current_messages() as u64,
        previous_tokens: outcome.previous_tokens(),
        current_tokens: outcome.current_tokens(),
        cost_usd_micros: outcome.cost_usd_micros(),
    }
}

/// What a text-summary compaction keeps verbatim around its new summary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompactionScope {
    /// `/compact` and automatic compaction: also a recent tail, sized so the
    /// result fits `target_tokens`.
    Tail { target_tokens: u64 },
    /// A handoff to another model or runtime: the leading system messages,
    /// the first user turn when it fits [`VERBATIM_USER_MAX_TOKENS`], the
    /// summary, and the latest user message while no reply follows it. No
    /// recent tail: it would carry the outgoing model's native blocks, which
    /// the next model may not read. Every kept message is portable, so the
    /// next model reads all of it as written.
    Handoff,
}

impl CompactionScope {
    /// How this scope splits `messages`, or `None` when it would summarize
    /// nothing. For [`Self::Handoff`], `None` means there is nothing to hand
    /// off: no model reply follows the head, so every message is portable and
    /// switching models needs no summary.
    pub(crate) fn partition<'a>(
        self,
        messages: &'a [Message],
        tools: &[ToolSpec],
    ) -> Option<CompactionPartition<'a>> {
        match self {
            Self::Tail { target_tokens } => {
                partition_messages_for_compaction(messages, tools, target_tokens)
            }
            Self::Handoff => handoff_partition(messages),
        }
    }

    /// Tokens kept free for the summary. A handoff keeps no tail to trade
    /// against, so it leaves room for the longest summary.
    pub(crate) fn summary_reserve_tokens(self) -> u64 {
        match self {
            Self::Tail { target_tokens } => summary_reserve_tokens(target_tokens),
            Self::Handoff => SUMMARY_RESERVE_MAX_TOKENS,
        }
    }
}

/// History split for text-summary compaction, as positions in the partitioned
/// history.
///
/// Replacement history keeps, in order: the leading system messages, the first
/// user turn when it fits [`VERBATIM_USER_MAX_TOKENS`], one new summary, the
/// latest user message when it would otherwise be only summarized, and the
/// recent tail, which [`CompactionScope::Handoff`] leaves empty. The summary
/// an earlier compaction wrote is not summarized again: the summarizer gets
/// its text as the summary to update.
#[derive(Clone, Debug)]
pub(crate) struct CompactionPartition<'a> {
    messages: &'a [Message],
    first_turn: Range<usize>,
    previous_summary: Option<usize>,
    latest_user: Option<usize>,
    recent_start: usize,
}

impl<'a> CompactionPartition<'a> {
    /// The first user turn, kept verbatim ahead of the summary.
    pub(crate) fn first_turn(&self) -> &'a [Message] {
        &self.messages[self.first_turn.clone()]
    }

    /// Text of the summary an earlier compaction wrote.
    pub(crate) fn previous_summary(&self) -> Option<&'a str> {
        match &self.messages[self.previous_summary?] {
            Message::CompactionSummary(summary) => Some(&summary.text),
            _ => None,
        }
    }

    /// Messages the new summary covers, oldest first. The kept latest user
    /// message is included so the summary reads in order.
    pub(crate) fn summarized(&self) -> impl Iterator<Item = &'a Message> + '_ {
        self.compacted_range()
            .filter(|&index| Some(index) != self.previous_summary)
            .map(|index| &self.messages[index])
    }

    /// Positions between the first turn and the recent tail. Only tool
    /// results here may be elided.
    pub(crate) fn compacted_range(&self) -> Range<usize> {
        self.first_turn.end..self.recent_start
    }

    /// Latest user message kept verbatim even when it sits inside the
    /// summarized span.
    pub(crate) fn kept_latest_user(&self) -> Option<&'a Message> {
        self.latest_user.map(|index| &self.messages[index])
    }

    /// Messages kept verbatim after the summary.
    pub(crate) fn recent_tail(&self) -> &'a [Message] {
        &self.messages[self.recent_start..]
    }

    /// Replacement history around a newly written `summary`.
    pub(crate) fn replacement(&self, summary: Message) -> Vec<Message> {
        let mut replacement = self.messages[..self.first_turn.end].to_vec();
        replacement.push(summary);
        replacement.extend(self.latest_user.map(|index| self.messages[index].clone()));
        replacement.extend_from_slice(&self.messages[self.recent_start..]);
        replacement
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MessageGroup {
    start: usize,
    end: usize,
    tokens: u64,
}

/// Splits `messages` so the recent tail fits `target_tokens` alongside what
/// stays verbatim. Returns `None` when nothing would be summarized.
fn partition_messages_for_compaction<'a>(
    messages: &'a [Message],
    tools: &[ToolSpec],
    target_tokens: u64,
) -> Option<CompactionPartition<'a>> {
    partition(
        messages,
        tools,
        target_tokens,
        /*keep_user_turns*/ true,
    )
    // With nothing else to remove, summarize the kept user messages
    // rather than make compaction a no-op.
    .or_else(|| {
        partition(
            messages,
            tools,
            target_tokens,
            /*keep_user_turns*/ false,
        )
    })
}

/// The start of a history that compaction may keep verbatim, as positions.
struct Head {
    /// End of the leading system messages.
    leading_end: usize,
    /// End of the first user turn, or `leading_end` when it is too large to
    /// keep.
    first_turn_end: usize,
    /// The summary an earlier compaction put right after the first turn. A
    /// summary anywhere else is summarized like any other message.
    previous_summary: Option<usize>,
}

impl Head {
    fn of(messages: &[Message]) -> Self {
        let leading_end = messages
            .iter()
            .position(|message| !matches!(message, Message::System(_)))
            .unwrap_or(messages.len());
        let first_turn_end = first_turn_end(messages, leading_end);
        let previous_summary = messages
            .get(first_turn_end)
            .is_some_and(|message| matches!(message, Message::CompactionSummary(_)))
            .then_some(first_turn_end);
        Self {
            leading_end,
            first_turn_end,
            previous_summary,
        }
    }

    /// Where the history after the head starts.
    fn history_start(&self) -> usize {
        self.previous_summary
            .map_or(self.first_turn_end, |index| index + 1)
    }
}

fn partition<'a>(
    messages: &'a [Message],
    tools: &[ToolSpec],
    target_tokens: u64,
    keep_user_turns: bool,
) -> Option<CompactionPartition<'a>> {
    let Head {
        leading_end,
        first_turn_end: natural_first_turn_end,
        previous_summary,
    } = Head::of(messages);
    let first_turn_end = if keep_user_turns {
        natural_first_turn_end
    } else {
        leading_end
    };
    // Only messages after the earlier summary can stay in the recent tail.
    let history_start = previous_summary.map_or(first_turn_end, |index| index + 1);
    let groups = message_groups(messages, history_start);

    let fixed_tokens = estimate_context_tokens(&messages[..first_turn_end], tools);
    let mut recent_start = recent_tail_start(
        &groups,
        recent_tail_token_budget(fixed_tokens, target_tokens),
    )?;
    // The latest user message overall, when the tail does not already hold it.
    let latest_user = messages[history_start..]
        .iter()
        .rposition(is_user_input)
        .map(|offset| history_start + offset)
        .filter(|&index| {
            keep_user_turns
                && index < recent_start
                && estimate_message_tokens(&messages[index]) <= VERBATIM_USER_MAX_TOKENS
        });
    if let Some(index) = latest_user {
        // Less budget only moves the tail later, so `index` stays before it.
        let fixed_tokens = fixed_tokens.saturating_add(estimate_message_tokens(&messages[index]));
        recent_start = recent_tail_start(
            &groups,
            recent_tail_token_budget(fixed_tokens, target_tokens),
        )?;
    }
    // Rewriting the earlier summary around a restated latest user message
    // alone would remove nothing.
    (first_turn_end..recent_start)
        .any(|index| Some(index) != previous_summary && Some(index) != latest_user)
        .then_some(CompactionPartition {
            messages,
            first_turn: leading_end..first_turn_end,
            previous_summary,
            latest_user,
            recent_start,
        })
}

/// [`CompactionScope::Handoff`]'s split: everything after the head is
/// summarized except a latest user message no reply follows, which the next
/// model answers.
///
/// Only model replies carry native blocks, so with no reply after the head
/// there is nothing to hand off. A bare handoff result stays as it is, with
/// whatever the session appended since (a new prompt, a switch notice, a
/// checklist restatement), so a second switch before any reply costs no
/// second summary.
fn handoff_partition(messages: &[Message]) -> Option<CompactionPartition<'_>> {
    let head = Head::of(messages);
    let history_start = head.history_start();
    let last_reply = history_start + messages[history_start..].iter().rposition(is_reply)?;
    // Kept at any size: the next model's first turn reads it in full anyway.
    let unanswered_prompt = messages[last_reply..]
        .iter()
        .rposition(is_user_input)
        .map(|offset| last_reply + offset);
    Some(CompactionPartition {
        messages,
        first_turn: head.leading_end..head.first_turn_end,
        previous_summary: head.previous_summary,
        latest_user: unanswered_prompt,
        recent_start: messages.len(),
    })
}

/// A message the model wrote, finished or aborted.
fn is_reply(message: &Message) -> bool {
    match message.semantic() {
        SemanticMessage::Assistant(_)
        | SemanticMessage::EnrichedAssistant(_)
        | SemanticMessage::AbortedAssistant(_) => true,
        SemanticMessage::System(_)
        | SemanticMessage::User(_)
        | SemanticMessage::ToolResult(_)
        | SemanticMessage::CompactionSummary(_)
        | SemanticMessage::ModelContext(_)
        | SemanticMessage::BoundaryInput(_)
        | SemanticMessage::ReasoningShift(_) => false,
    }
}

/// Input a person sent, as opposed to tool images, compaction summaries,
/// runtime notices, or a checklist restatement an earlier compaction appended.
fn is_user_input(message: &Message) -> bool {
    matches!(
        HistoryMessage::of(message),
        HistoryMessage::Semantic(SemanticMessage::User(_))
    )
}

/// End of the contiguous user messages at `start`, or `start` when together
/// they exceed [`VERBATIM_USER_MAX_TOKENS`].
fn first_turn_end(messages: &[Message], start: usize) -> usize {
    let end = messages[start..]
        .iter()
        .position(|message| !is_user_input(message))
        .map_or(messages.len(), |offset| start + offset);
    let tokens: u64 = messages[start..end]
        .iter()
        .map(estimate_message_tokens)
        .sum();
    if tokens <= VERBATIM_USER_MAX_TOKENS {
        end
    } else {
        start
    }
}

fn recent_tail_token_budget(fixed_tokens: u64, target_tokens: u64) -> u64 {
    target_tokens
        .saturating_sub(fixed_tokens)
        .saturating_sub(summary_reserve_tokens(target_tokens))
}

fn recent_tail_start(groups: &[MessageGroup], token_budget: u64) -> Option<usize> {
    let mut tail_start = None;
    let mut tail_tokens = 0_u64;
    for group in groups.iter().rev() {
        let next_tokens = tail_tokens.saturating_add(group.tokens);
        if tail_start.is_some() && next_tokens > token_budget {
            break;
        }
        tail_tokens = next_tokens;
        tail_start = Some(group.start);
    }
    tail_start
}

fn message_groups(messages: &[Message], start: usize) -> Vec<MessageGroup> {
    let mut groups = Vec::new();
    let mut index = start;
    while index < messages.len() {
        let end = completed_tool_group_end(messages, index).unwrap_or(index + 1);
        let tokens = messages[index..end]
            .iter()
            .map(estimate_message_tokens)
            .sum();
        groups.push(MessageGroup {
            start: index,
            end,
            tokens,
        });
        index = end;
    }
    groups
}

fn completed_tool_group_end(messages: &[Message], index: usize) -> Option<usize> {
    let blocks = messages[index].completed_assistant_content()?;
    if !blocks
        .iter()
        .any(|block| matches!(block, ContentBlock::ToolCall(_)))
    {
        return None;
    }

    let mut end = index + 1;
    loop {
        let call_ids = messages[index..end]
            .iter()
            .filter_map(Message::completed_assistant_content)
            .flatten()
            .filter_map(|block| match block {
                ContentBlock::ToolCall(call) => Some(call.id.as_str()),
                ContentBlock::Text(_) | ContentBlock::Image(_) => None,
            })
            .collect::<std::collections::BTreeSet<_>>();
        let Some(last_result_offset) = messages[end..]
            .iter()
            .enumerate()
            .filter_map(|(offset, message)| match message.semantic() {
                SemanticMessage::ToolResult(result) if call_ids.contains(result.id.as_str()) => {
                    Some(offset)
                }
                SemanticMessage::System(_)
                | SemanticMessage::User(_)
                | SemanticMessage::Assistant(_)
                | SemanticMessage::EnrichedAssistant(_)
                | SemanticMessage::AbortedAssistant(_)
                | SemanticMessage::ToolResult(_)
                | SemanticMessage::CompactionSummary(_)
                | SemanticMessage::ModelContext(_)
                | SemanticMessage::BoundaryInput(_)
                | SemanticMessage::ReasoningShift(_) => None,
            })
            .next_back()
        else {
            return Some(end);
        };
        end += last_result_offset + 1;
    }
}

/// Tokens kept free for the summary a compaction writes. Partitioning keeps
/// this out of the retained tail, and the session-prefix summary request
/// needs this much room left in the window.
fn summary_reserve_tokens(target_tokens: u64) -> u64 {
    if target_tokens == 0 {
        return 0;
    }
    (target_tokens / 10)
        .clamp(SUMMARY_RESERVE_MIN_TOKENS, SUMMARY_RESERVE_MAX_TOKENS)
        .min(target_tokens)
}

fn percent_tokens(total: u64, percent: u8) -> u64 {
    total.saturating_mul(u64::from(percent)).div_ceil(100)
}

fn normalized_percent(percent: u8) -> u8 {
    percent.clamp(1, 100)
}

fn normalized_target_percent(threshold_percent: u8, target_percent: u8) -> u8 {
    let threshold_percent = normalized_percent(threshold_percent);
    let target_percent = normalized_percent(target_percent);
    if threshold_percent == 1 {
        1
    } else {
        target_percent.min(threshold_percent - 1)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use rho_tools::tool::{ToolCall, ToolResult};

    #[test]
    fn compaction_threshold_requires_enabled_config_and_window() {
        let config = CompactionConfig {
            auto_compact: true,
            levels: CompactionLevels::Own(CompactionPercents {
                threshold: 80,
                target: 50,
            }),
            summarizer: None,
        };

        assert_eq!(config.threshold_tokens(1_000), Some(800));
        assert_eq!(config.threshold_tokens(0), None);
        assert_eq!(
            CompactionConfig {
                auto_compact: false,
                ..config
            }
            .threshold_tokens(1_000),
            None
        );
    }

    #[test]
    fn target_percent_stays_below_threshold_when_possible() {
        let config = CompactionConfig {
            auto_compact: true,
            levels: CompactionLevels::Own(CompactionPercents {
                threshold: 85,
                target: 99,
            }),
            summarizer: None,
        };

        assert_eq!(config.target_tokens(1_000), 840);
    }

    // Covers: manual compaction budget is capped below current usage so
    // `/compact` removes history even when the auto target is far away.
    // Owner: CompactionConfig target policy
    #[test]
    fn manual_trigger_caps_target_at_half_of_current_context() {
        let config = CompactionConfig {
            auto_compact: true,
            levels: CompactionLevels::Own(CompactionPercents {
                threshold: 85,
                target: 50,
            }),
            summarizer: None,
        };
        let messages = vec![Message::user_text("x".repeat(4_000))];
        let current = estimate_context_tokens(&messages, &[]);
        let cases = [
            (rho_sdk::CompactionTrigger::Automatic, 500_000),
            (rho_sdk::CompactionTrigger::Manual, current / 2),
            (rho_sdk::CompactionTrigger::ContextOverflow, current / 2),
        ];

        for (trigger, expected) in cases {
            assert_eq!(
                config.target_tokens_for_context(
                    Some(1_000_000),
                    trigger,
                    rho_sdk::ContextEstimate::from_estimated_tokens(current),
                ),
                expected,
                "trigger={trigger:?}"
            );
        }
    }

    // Covers: the first user turn and the latest user message stay verbatim
    // only within their budget and only when something else is summarized; an
    // earlier summary is handed over for updating instead of being summarized.
    // Owner: compaction partition
    #[test]
    fn partition_keeps_user_turns_and_updates_previous_summary() {
        struct Case {
            name: &'static str,
            messages: Vec<Message>,
            previous_summary: Option<&'static str>,
            summarized: Vec<Message>,
            replacement: Vec<Message>,
        }
        let system = Message::System("system".into());
        let task = Message::user_text("x".repeat(1_000));
        let huge_task = Message::user_text("x".repeat(20_000));
        let old = Message::assistant_text("y".repeat(2_000));
        let follow_up = Message::user_text("now do the second part");
        let summary = Message::compaction_summary(rho_sdk::CompactionTrigger::Manual, "new");
        let earlier = Message::compaction_summary(rho_sdk::CompactionTrigger::Automatic, "earlier");
        let recent = [
            Message::user_text("recent user"),
            Message::assistant_text("recent assistant"),
        ];
        let history = |messages: &[&[Message]]| messages.concat();
        let cases = [
            Case {
                name: "first turn kept",
                messages: history(&[&[system.clone(), task.clone(), old.clone()], &recent]),
                previous_summary: None,
                summarized: vec![old.clone()],
                replacement: history(&[&[system.clone(), task.clone(), summary.clone()], &recent]),
            },
            Case {
                name: "oversized first turn is only summarized",
                messages: history(&[&[system.clone(), huge_task.clone(), old.clone()], &recent]),
                previous_summary: None,
                summarized: vec![huge_task.clone(), old.clone()],
                replacement: history(&[&[system.clone(), summary.clone()], &recent]),
            },
            Case {
                name: "latest user message outside the tail is restated",
                messages: vec![
                    system.clone(),
                    task.clone(),
                    old.clone(),
                    follow_up.clone(),
                    old.clone(),
                    recent[1].clone(),
                ],
                previous_summary: None,
                summarized: vec![old.clone(), follow_up.clone(), old.clone()],
                replacement: vec![
                    system.clone(),
                    task.clone(),
                    summary.clone(),
                    follow_up.clone(),
                    recent[1].clone(),
                ],
            },
            Case {
                name: "single turn falls back to summarizing it",
                messages: vec![system.clone(), task.clone(), old.clone()],
                previous_summary: None,
                summarized: vec![task.clone()],
                replacement: vec![system.clone(), summary.clone(), old.clone()],
            },
            Case {
                name: "earlier summary is updated, not summarized",
                messages: history(&[
                    &[system.clone(), task.clone(), earlier.clone(), old.clone()],
                    &recent,
                ]),
                previous_summary: Some("earlier"),
                summarized: vec![old.clone()],
                replacement: history(&[&[system.clone(), task.clone(), summary.clone()], &recent]),
            },
        ];

        for case in cases {
            let partition = partition_messages_for_compaction(&case.messages, &[], 1_000).unwrap();
            assert_eq!(
                partition.previous_summary(),
                case.previous_summary,
                "{}",
                case.name
            );
            assert_eq!(
                partition.summarized().cloned().collect::<Vec<_>>(),
                case.summarized,
                "{}",
                case.name
            );
            assert_eq!(
                partition.replacement(summary.clone()),
                case.replacement,
                "{}",
                case.name
            );
        }
    }

    // Covers: legacy and enriched assistant tool calls stay with their results
    // in the recent tail.
    // Owner: compaction partition
    #[test]
    fn partition_does_not_split_assistant_tool_call_group() {
        let tool_call = || {
            ContentBlock::ToolCall(ToolCall::new(
                "call_1".into(),
                "bash".into(),
                json!({"command": "echo hi"}),
            ))
        };
        let enriched = Message::assistant(rho_providers::model::AssistantMessage {
            content: vec![tool_call()],
            provenance: Some(rho_providers::model::ModelIdentity::new(
                "openai-codex",
                "openai-responses",
                "gpt-test",
            )),
            reasoning_summary: None,
            provider_context: Vec::new(),
        });
        let cases = [
            ("legacy", Message::Assistant(vec![tool_call()].into())),
            ("enriched", enriched),
        ];

        for (case, assistant) in cases {
            let messages = vec![
                Message::System("system".into()),
                // Over the verbatim first-turn budget, so it is summarized.
                Message::user_text("x".repeat(20_000)),
                assistant.clone(),
                Message::ToolResult(ToolResult::succeeded("call_1", "hi").into()),
                Message::user_text("new"),
            ];

            let partition = partition_messages_for_compaction(&messages, &[], 700).unwrap();

            assert_eq!(
                partition.summarized().cloned().collect::<Vec<_>>(),
                vec![messages[1].clone()],
                "{case}"
            );
            assert_eq!(
                partition.compacted_range(),
                1..2,
                "{case}: the call group stays in the tail"
            );
        }
    }

    #[test]
    fn partition_keeps_last_group_even_when_it_exceeds_budget() {
        let messages = vec![
            Message::System("system".into()),
            Message::user_text("old"),
            Message::assistant_text("z".repeat(2_000)),
        ];

        let partition = partition_messages_for_compaction(&messages, &[], 1).unwrap();

        assert_eq!(
            partition.summarized().cloned().collect::<Vec<_>>(),
            vec![messages[1].clone()]
        );
        assert_eq!(partition.compacted_range(), 1..2);
    }

    #[test]
    fn partition_skips_when_everything_fits_in_recent_tail() {
        let messages = vec![
            Message::System("system".into()),
            Message::user_text("old user"),
            Message::assistant_text("old assistant"),
        ];

        assert!(partition_messages_for_compaction(&messages, &[], 10_000).is_none());
    }
}

#[cfg(test)]
#[path = "compaction_levels_tests.rs"]
mod levels_tests;

#[cfg(test)]
#[path = "compaction_group_tests.rs"]
mod group_tests;

#[cfg(test)]
#[path = "compaction_handoff_tests.rs"]
mod handoff_tests;

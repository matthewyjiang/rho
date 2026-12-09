//! The handoff card, the compact card's twin (`compaction_display.rs`) for a
//! compaction that moves the session to another model, or starts it over on
//! its own, from a summary ([`ContextHandoff`]). It takes the compaction's
//! call id, so it holds the same place in a turn and closes the same way.

use rho_protocol::{
    display::{Presentation, ToolBody, ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader},
    AgentRuntime, ContextHandoff, PermissionModeChange,
};

use super::{
    compaction_display::{message_summary_line, token_summary_line, CompactionDisplayFacts},
    usage_cost::format_usd,
};
use crate::{display_transcript::side_label, permission::PermissionMode};

/// A handoff that ended, with what it moved between.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct HandoffUiEnd {
    pub(super) handoff: Box<ContextHandoff>,
    pub(super) outcome: HandoffUiOutcome,
}

/// How a handoff ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum HandoffUiOutcome {
    /// The session runs on `to` from the summary, whatever the counts say:
    /// a short conversation can hand off without shrinking.
    HandedOff(CompactionDisplayFacts),
    /// It stays where it was, for this reason, as the daemon says it.
    Failed {
        detail: String,
    },
    Cancelled,
}

impl HandoffUiEnd {
    /// The card, which Ctrl+O opens to the summary when the daemon sent
    /// one. A failure names the model the session is `still_on`, when the
    /// TUI knows it: that is the session's model, which a handoff before a
    /// turn does not move from, while its `from` names the history's writer.
    pub(super) fn presentation(&self, still_on: Option<&str>) -> Presentation {
        let header = header(&self.handoff);
        match &self.outcome {
            HandoffUiOutcome::HandedOff(facts) => {
                let mut card = ToolCard::new(ToolCardStatus::Ok, ToolFamily::Default, header);
                if facts.previous_tokens > 0 || facts.current_tokens > 0 {
                    card.push_fact(meta(token_summary_line(*facts)));
                }
                card.push_fact(meta(message_summary_line(*facts)));
                push_permission_change(&mut card, &self.handoff);
                if let Some(cost) = facts.cost_usd_micros.filter(|cost| *cost > 0) {
                    card.push_fact(meta(format!("cost {}", format_usd(cost))));
                }
                match &self.handoff.summary {
                    Some(summary) => Presentation::SummaryCard(card.with_body(ToolBody::Lines(
                        summary.lines().map(str::to_owned).collect(),
                    ))),
                    // A daemon that predates summaries on handoffs.
                    None => card.into(),
                }
            }
            HandoffUiOutcome::Failed { detail } => {
                let to = side_label(&self.handoff.to);
                let mut error = format!("could not hand off to {to}: {detail}");
                if let Some(model) = still_on {
                    error.push_str(&format!("; still on {model}"));
                }
                ToolCard::new(ToolCardStatus::Error, ToolFamily::Default, header)
                    .with_facts(vec![meta("failed".into()), ToolFact::Error { text: error }])
                    .into()
            }
            HandoffUiOutcome::Cancelled => {
                ToolCard::new(ToolCardStatus::Interrupted, ToolFamily::Default, header)
                    .with_facts(vec![meta("cancelled".into())])
                    .into()
            }
        }
    }

    /// What the status line says once it ended.
    pub(super) fn status_label(&self) -> &'static str {
        match self.outcome {
            HandoffUiOutcome::HandedOff(_) => "context handed off",
            HandoffUiOutcome::Failed { .. } => "handoff failed",
            HandoffUiOutcome::Cancelled => "handoff cancelled",
        }
    }
}

/// The card of `handoff` while its summary is written. The daemon does not
/// say which model writes it, so the card does not either.
pub(super) fn running_card(handoff: &ContextHandoff) -> ToolCard {
    let mut card = ToolCard::new(
        ToolCardStatus::Running,
        ToolFamily::Default,
        header(handoff),
    );
    push_permission_change(&mut card, handoff);
    card.push_fact(meta("writing the summary…".into()));
    card
}

/// What the status line says while `handoff` runs.
pub(super) fn running_status(handoff: &ContextHandoff) -> String {
    format!("handing off to {}", side_label(&handoff.to))
}

/// Whether `handoff` starts the session over on its own model, as
/// `/handoff` does, rather than moving it to another.
pub(super) fn is_restart(handoff: &ContextHandoff) -> bool {
    handoff.from == handoff.to
}

/// `handoff from → to`, or `handoff model` for a restart on one model.
fn header(handoff: &ContextHandoff) -> ToolHeader {
    let to = side_label(&handoff.to);
    let moved = if is_restart(handoff) {
        to
    } else {
        format!("{} → {to}", side_label(&handoff.from))
    };
    // One verb, as the design draws it, rather than `handoff(…)`.
    ToolHeader::call(format!("handoff {moved}"), None)
}

/// The line saying how the permission mode moved because `to`'s runtime
/// cannot run the old one, as in `Auto → Supervised: Claude Code can't run
/// Auto`.
fn push_permission_change(card: &mut ToolCard, handoff: &ContextHandoff) {
    let Some(PermissionModeChange { from, to, .. }) = handoff.permission_mode_change else {
        return;
    };
    let label = |mode| PermissionMode::try_from(mode).map_or("another mode", PermissionMode::label);
    let runtime = match handoff.to.runtime {
        AgentRuntime::Rho => "Rho",
        AgentRuntime::ClaudeCli => "Claude Code",
        AgentRuntime::Antigravity => "Antigravity",
        // `Unknown`, or a runtime a newer daemon names.
        _ => "the new runtime",
    };
    let (from, to) = (label(from), label(to));
    card.push_fact(meta(format!("{from} → {to}: {runtime} can't run {from}")));
}

fn meta(text: String) -> ToolFact {
    ToolFact::Meta { text }
}

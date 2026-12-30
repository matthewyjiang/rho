//! The handoff card, the compact card's twin (`presentation::compaction`) for a
//! compaction that moves the session to another model, or starts it over on
//! its own, from a summary ([`ContextHandoff`]). It takes the compaction's
//! call id, so it holds the same place in a turn and closes the same way.

use rho_protocol::{
    display::{Presentation, ToolBody, ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader},
    ContextHandoff, PermissionModeChange,
};

use rho_other_agents::{agent_runtime, permission::PermissionMode};
use rho_sessions::display_transcript::side_label;
use rho_sessions::presentation::compaction::{completed_facts, CompactionDisplayFacts};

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
                push_permission_change(&mut card, &self.handoff);
                for fact in completed_facts(*facts) {
                    card.push_fact(fact);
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
    if handoff.from == handoff.to {
        return "continuing from a summary".into();
    }
    format!("handing off to {}", side_label(&handoff.to))
}

/// `handoff from → to`, or `handoff model` for one that starts the session
/// over on its own model, as `/handoff` does.
fn header(handoff: &ContextHandoff) -> ToolHeader {
    let to = side_label(&handoff.to);
    let moved = if handoff.from == handoff.to {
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
    // `Unknown`, or a runtime a newer daemon names, has no name to show.
    let runtime = agent_runtime::AgentRuntime::try_from(handoff.to.runtime)
        .map_or("the new runtime", agent_runtime::AgentRuntime::display_name);
    let (from, to) = (label(from), label(to));
    card.push_fact(meta(format!("{from} → {to}: {runtime} can't run {from}")));
}

fn meta(text: String) -> ToolFact {
    ToolFact::Meta { text }
}

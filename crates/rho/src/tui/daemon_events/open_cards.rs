//! The cards of a daemon session's open tool calls, kept because a call cut
//! off closes without one.

use std::collections::HashMap;

use rho_protocol::{
    display::{Presentation, ToolCard, ToolCardStatus},
    ToolCallId as WireCallId, ToolKind, ToolStatus,
};
use rho_sdk::ToolCallId;

use super::DaemonView;
use rho_other_agents::presentation::close_running_card;

/// Each open call's kind, which only its first update says, and its last
/// running card.
#[derive(Default)]
pub(super) struct OpenCards(HashMap<WireCallId, (ToolKind, ToolCard)>);

impl OpenCards {
    /// What an update does to the call's card.
    pub(super) fn update(
        &mut self,
        id: WireCallId,
        call: ToolCallId,
        kind: Option<ToolKind>,
        status: Option<ToolStatus>,
        display: Option<Presentation>,
    ) -> Option<DaemonView> {
        let closed = match status {
            Some(ToolStatus::Completed) => Some(ToolCardStatus::Ok),
            // A call that closes `failed` or `cancelled` without a display
            // was cut off.
            Some(ToolStatus::Failed | ToolStatus::Cancelled) => Some(ToolCardStatus::Interrupted),
            Some(ToolStatus::Pending | ToolStatus::InProgress) | None => None,
            // `Unknown`, or a status a newer daemon sends: still open.
            Some(_) => None,
        };
        match (closed, display) {
            (Some(_), Some(presentation)) => {
                self.0.remove(&id);
                Some(DaemonView::ToolFinished { call, presentation })
            }
            (Some(status), None) => {
                // Its last card, closed; a call never drawn has none.
                let (_, mut card) = self.0.remove(&id)?;
                close_running_card(&mut card, status);
                Some(DaemonView::ToolFinished {
                    call,
                    presentation: card.into(),
                })
            }
            (None, Some(Presentation::Card(card) | Presentation::SummaryCard(card))) => {
                let kind = kind
                    .or_else(|| self.0.get(&id).map(|(kind, _)| *kind))
                    .unwrap_or(ToolKind::Other);
                self.0.insert(id, (kind, card.clone()));
                Some(DaemonView::ToolRunning { call, kind, card })
            }
            // A running call carries a card; a notification is a final
            // presentation, shown once the call closes.
            (None, Some(Presentation::Notification(_))) => None,
            // Its title, input, or content changed, which its card already
            // shows.
            (None, None) => None,
        }
    }
}

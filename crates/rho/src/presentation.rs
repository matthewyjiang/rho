//! Host-owned builders for the transcript presentations of
//! [`rho_protocol::display`], which journals, rendering and the daemon share.

use rho_protocol::display::{
    NotificationCard, NotificationDelivery, NotificationPreview, NotificationTone,
    NotificationVisibility, ToolCard, ToolCardStatus, ToolFact,
};

pub(crate) mod checklist;
pub(crate) mod compaction;
pub(crate) mod diff;
pub(crate) mod label;
pub(crate) mod number;
pub(crate) mod tool_output;
pub(crate) mod view_model_event;
pub(crate) mod workflow;

/// Closes a call's last running `card` as `status`, for a call that ended
/// without a card of its own. The "no timeout" fact goes: it was there for
/// the clock.
pub(crate) fn close_running_card(card: &mut ToolCard, status: ToolCardStatus) {
    card.status = status;
    card.facts
        .retain(|fact| !matches!(fact, ToolFact::Timeout { seconds: None }));
}

/// Incoming parent text, with delivery details supplied by the runtime owner.
pub(crate) fn parent_message_card(
    body: String,
    delivery: NotificationDelivery,
    detail: String,
) -> NotificationCard {
    NotificationCard {
        title: "Message from parent".into(),
        sender: "parent".into(),
        recipient: "agent".into(),
        delivery,
        tone: NotificationTone::Neutral,
        preview: NotificationPreview::Full,
        visibility: NotificationVisibility::Conversation,
        reference: None,
        subtitle: None,
        body,
        output: None,
        details: vec![detail],
    }
}

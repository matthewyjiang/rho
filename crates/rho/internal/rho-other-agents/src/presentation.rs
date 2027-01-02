use rho_protocol::display::{
    NotificationCard, NotificationDelivery, NotificationPreview, NotificationTone,
    NotificationVisibility, ToolCard, ToolCardStatus, ToolFact,
};

/// Closes a call's last running `card` as `status`, for a call that ended
/// without a card of its own. The "no timeout" fact goes: it was there for
/// the clock.
pub fn close_running_card(card: &mut ToolCard, status: ToolCardStatus) {
    card.status = status;
    card.facts
        .retain(|fact| !matches!(fact, ToolFact::Timeout { seconds: None }));
}

/// Incoming parent text, with delivery details supplied by the runtime owner.
pub fn parent_message_card(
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

pub mod age;
pub mod diff;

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

pub mod diff;

/// How long before `now` something changed, such as `2h ago`.
pub fn format_updated_ago(updated_at: u64, now: u64) -> String {
    let age_secs = now.saturating_sub(updated_at);
    if age_secs < 60 {
        return format!("{age_secs}s ago");
    }
    let minutes = age_secs / 60;
    if minutes < 60 {
        return format!("{minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 48 {
        return format!("{hours}h ago");
    }
    let days = hours / 24;
    format!("{days}d ago")
}

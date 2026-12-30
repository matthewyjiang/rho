//! A user message the person did not write, as the transcript shows it:
//! one another session sent, or one rho wrote, by the origin the daemon
//! sends beside it ([`MessageOrigin`]).

use rho_protocol::{
    display::{
        NotificationCard, NotificationDelivery, NotificationPreview, NotificationTone,
        NotificationVisibility,
    },
    DiscordMessage, MessageOrigin, RhoNotice,
};

use super::daemon_events::DaemonView;
use rho_sessions::presentation::label::short_id;
use rho_sessions::{app::RESUME_NOTICE, session::discord_line, title::placeholder};

/// Who wrote a message the person did not, as its card names them.
struct Sender {
    /// Ahead of the message's first line in the card's title.
    name: String,
    /// The line the expanded card shows first.
    from: String,
}

/// What stands for the messages a turn didn't read.
pub(super) const OLDER_LEFT_OUT: &str = "(older messages left out)";

impl Sender {
    /// `None` for a kind a newer daemon sends: not the person's, naming no
    /// sender.
    fn of(origin: &MessageOrigin) -> Option<Self> {
        match origin {
            MessageOrigin::Session {
                id, title, machine, ..
            } => Some(Self {
                name: title
                    .as_deref()
                    .and_then(placeholder)
                    .unwrap_or_else(|| format!("session {}", short_id(id.as_str()))),
                // Another machine's session by its qualified id, as the
                // model's copy of the message names it.
                from: match machine {
                    Some(machine) => format!("from session {machine}:{id}"),
                    None => format!("from session {id}"),
                },
            }),
            MessageOrigin::Discord {
                account,
                name,
                channel,
                messages,
                approved,
                ..
            } => Some(Self {
                name: format!("{name} in #{channel}"),
                from: match messages.last() {
                    _ if *approved => {
                        format!("asked for by {name} on Discord ({account}), approved by you")
                    }
                    // A bot can ask too, but then the message has its own name.
                    Some(task) if task.bot && task.name != *name => {
                        format!("asked for by {name} on Discord")
                    }
                    _ => format!("from {name} on Discord ({account})"),
                },
            }),
            // A notification, or a notice a newer daemon sends: rho's.
            MessageOrigin::Rho { .. } => Some(Self {
                name: "rho".to_owned(),
                from: "from rho".to_owned(),
            }),
            _ => None,
        }
    }
}

/// The name of whoever wrote a message as `origin` says, as its card has it.
pub(super) fn sender_name(origin: &MessageOrigin) -> Option<String> {
    Sender::of(origin).map(|sender| sender.name)
}

/// The view of a message `sender` wrote on Discord, which ends `messages`, or
/// of the task of approved work they asked for: what those say in place of
/// what the model gets.
fn discord_view(
    sender: Option<Sender>,
    messages: &[DiscordMessage],
    older_left_out: bool,
) -> DaemonView {
    let asked = messages.last().map_or("", |asked| &asked.text);
    let lines = messages.iter().map(discord_line);
    let left_out = older_left_out.then(|| OLDER_LEFT_OUT.to_owned());
    let body: Vec<_> = left_out.into_iter().chain(lines).collect();
    card(sender, asked, body.join("\n"))
}

/// The view of user message `text`, written by `origin`: the person's row
/// with no origin; the notice live clients see for rho's restart turn;
/// otherwise a card titled `<sender> · <first line>`, its first line alone
/// for a kind this rho does not know, which expands to who wrote it and the
/// whole text. A replay cannot tell a steer from a prompt, so neither does
/// the card.
pub(super) fn user_view(text: String, origin: Option<&MessageOrigin>) -> DaemonView {
    let sender = match origin {
        None => return DaemonView::User(text),
        Some(MessageOrigin::Rho {
            notice: RhoNotice::Restart,
            ..
        }) => return DaemonView::Notice(RESUME_NOTICE.to_owned()),
        Some(
            origin @ MessageOrigin::Discord {
                messages,
                older_left_out,
                ..
            },
        ) => return discord_view(Sender::of(origin), messages, *older_left_out),
        Some(origin) => Sender::of(origin),
    };
    card(sender, &text.clone(), text)
}

/// A card titled by `sender` and the first line of `text`, over `body`.
fn card(sender: Option<Sender>, text: &str, body: String) -> DaemonView {
    let first = placeholder(text).unwrap_or_default();
    let (title, subtitle) = match sender {
        Some(Sender { name, from }) => (format!("{name} · {first}"), Some(from)),
        None => (first, None),
    };
    // The line card shows only the title, subtitle and body.
    DaemonView::LineCard(Box::new(NotificationCard {
        title,
        sender: String::new(),
        recipient: String::new(),
        delivery: NotificationDelivery::Received,
        tone: NotificationTone::Neutral,
        preview: NotificationPreview::Full,
        visibility: NotificationVisibility::Conversation,
        reference: None,
        subtitle,
        body,
        output: None,
        details: Vec::new(),
    }))
}

#[cfg(test)]
#[path = "sent_message_tests.rs"]
mod tests;

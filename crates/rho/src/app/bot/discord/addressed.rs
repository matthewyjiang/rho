//! Whether a message @s the bot.

use super::super::ids::{AccountId, RoleId};
use super::wire::Message;

/// An ordinary message, and a reply. The other types are Discord's own
/// notices, as of a pin or a new thread.
const WRITTEN: [u8; 2] = [0, 19];

/// Whether a person wrote `message`, by a hand and not a webhook.
pub(in crate::app::bot) fn by_person(message: &Message) -> bool {
    !message.author.bot && message.webhook_id.is_none() && WRITTEN.contains(&message.kind)
}

/// Whether `message` @s the bot `me`, whose own role on its server is
/// `role`. An @ counts when it is typed and Discord delivers it as one: a
/// reply's ping is only delivered, and one a bot was not allowed only typed.
/// Discord offers the bot's role under the same name, so a person's counts
/// too; for who may not @ roles, `mention_roles` stays empty, so by the text.
/// An edit never comes here, and a webhook can take any name.
pub(in crate::app::bot) fn addresses(
    message: &Message,
    me: AccountId,
    role: Option<RoleId>,
) -> bool {
    if message.author.id == me || message.webhook_id.is_some() || !WRITTEN.contains(&message.kind) {
        return false;
    }
    let text = &message.content;
    let typed = text.contains(&format!("<@{me}>")) || text.contains(&format!("<@!{me}>"));
    let delivered = message.mentions.iter().any(|account| account.id == me);
    let by_role =
        !message.author.bot && role.is_some_and(|role| text.contains(&format!("<@&{role}>")));
    (typed && delivered) || by_role
}

#[cfg(test)]
#[path = "addressed_tests.rs"]
mod tests;

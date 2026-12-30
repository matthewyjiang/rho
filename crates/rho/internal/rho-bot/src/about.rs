//! A reply keeps its own text. For a reaction Rho supplies both texts.

use rho_protocol::{AboutAct, AboutAuthor, PromptAbout, SearchLocation};

pub const CHAT_REACT: &str = "Put one emoji on your owner's latest message. It is enough for thanks, an ok or news that asks nothing. A question or a request needs words.";

pub(crate) fn standard_emoji(emoji: &str) -> Result<&str, String> {
    let emoji = emoji.trim();
    // A server's own is `name:id`, and each standard one has more than ASCII.
    if emoji.is_ascii() || emoji.contains(':') {
        return Err("That is no standard emoji. Give one as it is, such as 👍.".to_owned());
    }
    Ok(emoji)
}

/// Text before a reply, or in place of the input for a reaction.
pub enum AboutText {
    Reply { before: String },
    Reaction { display: String, model: String },
}

impl AboutText {
    pub fn of(about: &PromptAbout) -> Result<Self, String> {
        let (id, whose) = match (&about.message, about.author) {
            (SearchLocation::ToolCall { id }, AboutAuthor::Bot) => (id.as_str(), "your"),
            (SearchLocation::Message { id }, AboutAuthor::Person) => (id.as_str(), "their own"),
            _ => return Err("Give the original message and its author.".into()),
        };
        // The longest of 1,407 bot posts had 3,604 characters.
        let quote = match about.text.char_indices().nth(8_000) {
            Some((end, _)) => format!(
                "{}\n[Message {id} cut at 8,000 characters.]",
                &about.text[..end]
            ),
            None => about.text.clone(),
        };
        let quoted = serde_json::json!(quote);
        if about.act == AboutAct::Reply {
            return Ok(Self::Reply {
                before: format!("Your owner replied to {whose} message: {quoted}\n\nTheir reply:"),
            });
        }
        if about.author != AboutAuthor::Bot {
            return Err("You can only react to a bot message.".into());
        }
        let (emoji, removed) = match &about.act {
            AboutAct::Reaction { emoji } => (standard_emoji(emoji)?, false),
            AboutAct::ReactionRemoved { emoji } => (standard_emoji(emoji)?, true),
            _ => return Err("Unknown reaction.".into()),
        };
        let mut line: String = about
            .text
            .chars()
            .take_while(|c| !matches!(c, '\n' | '\r'))
            .take(80)
            .collect();
        if line.len() < about.text.len() {
            line.push('…');
        }
        Ok(if removed {
            Self::Reaction {
                display: format!("Took back {emoji} from \"{line}\""),
                model: format!("Your owner took back {emoji} from your message: {quoted}"),
            }
        } else {
            Self::Reaction {
                display: format!("{emoji} to \"{line}\""),
                model: format!("Your owner reacted with {emoji} to your message: {quoted}"),
            }
        })
    }
}

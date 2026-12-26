//! Host-owned display records, kept separate from provider history.
//!
//! Session storage currently carries display messages in the model's Message
//! container. Only the codec below uses that container; presenters keep typed
//! rows, and real human prompts remain separate User messages.
//! This private storage adapter can be replaced by typed host records without
//! changing the public SDK Message enum or waiting for a major SDK release.

use rho_sdk::model::Message;
use serde::{Deserialize, Serialize};

use rho_protocol::{
    display::{NotificationCard, NotificationInfo},
    AgentRuntime, CompactionCounts, ContextHandoff, HandoffSide,
};

const PREFIX: &str = "[rho boundary transcript v1]";
const FAMILY: &str = "[rho boundary transcript ";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum DisplayRow {
    /// Saved as `Message`; the name predates non-agent notifications.
    #[serde(rename = "Message")]
    Notification(Box<NotificationRow>),
    Notice(String),
    /// A compaction of the session's context, where it happened, with its
    /// context before and after. A load projects it from the compaction's
    /// node; it is never saved, so no saved record holds it.
    Compaction(CompactionCounts),
    /// A handoff: a compaction that moved the session onto another model,
    /// projected from its node as [`Self::Compaction`] is, so never saved.
    Handoff {
        counts: CompactionCounts,
        handoff: ContextHandoff,
    },
    /// The compaction before it moved the session to its agent's current
    /// instructions, projected from its node as [`Self::Compaction`] is, so
    /// never saved.
    InstructionsUpdated,
}

/// A notification card as a transcript saves it: the card, with its typed
/// side flat beside the card's own fields, where `NotificationCard` will
/// hold them at the next protocol major. A card saved before rho typed them
/// reads back with none, and an older rho reads a newer card, ignoring them.
// NEXT_MAJOR(rho-protocol): save NotificationCard alone once it holds NotificationInfo's fields, and remove NotificationRow.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct NotificationRow {
    #[serde(flatten)]
    pub(crate) card: NotificationCard,
    #[serde(flatten)]
    pub(crate) info: Option<NotificationInfo>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct DisplayTranscript(pub(crate) Vec<DisplayRow>);

impl DisplayTranscript {
    pub(crate) fn display_message(&self) -> Message {
        Message::System(format!(
            "{PREFIX}\n{}",
            serde_json::to_string(self).expect("display rows contain only serializable data")
        ))
    }

    /// Unknown or damaged display records stay visible as a recoverable notice.
    /// Ordinary system text is not interpreted as host display metadata.
    pub(crate) fn from_display(text: &str) -> Option<Self> {
        if !text.starts_with(FAMILY) {
            return None;
        }
        // JSON accepts both LF and CRLF whitespace after the version marker.
        Some(text.strip_prefix(PREFIX)
            .and_then(|body| serde_json::from_str(body).ok())
            .unwrap_or_else(|| Self(vec![DisplayRow::Notice(
                "could not restore notification display: unsupported or malformed saved record; the original record remains in the session file".into(),
            )])))
    }

    /// Plain projection for hosts without expandable message-card rendering.
    pub(crate) fn plain_text(&self) -> String {
        self.0
            .iter()
            .map(|row| match row {
                DisplayRow::Notification(row) => {
                    let card = &row.card;
                    format!("{}\n{}\n{}", card.title, subtitle(card), card.plain_body())
                }
                DisplayRow::Notice(text) => text.clone(),
                DisplayRow::Compaction(counts) => {
                    format!(
                        "{COMPACTION_TITLE}\n{}",
                        compaction_lines(counts).join("\n")
                    )
                }
                DisplayRow::Handoff { counts, handoff } => {
                    format!(
                        "{HANDOFF_TITLE}\n{}",
                        handoff_lines(counts, handoff).join("\n")
                    )
                }
                DisplayRow::InstructionsUpdated => INSTRUCTIONS_UPDATED.to_owned(),
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

impl DisplayRow {
    /// Text for hosts that show each row as its own titled card.
    /// A notice is titled by its first line.
    pub(crate) fn card_text(&self) -> CardText<'_> {
        match self {
            Self::Notification(row) => {
                let card = &row.card;
                let subtitle = subtitle(card);
                CardText {
                    title: &card.title,
                    markdown: format!("{subtitle}\n{}", card.markdown_body()),
                    plain: format!("{subtitle}\n{}", card.plain_body()),
                }
            }
            Self::Notice(text) => match text.split_once('\n') {
                Some((title, rest)) => CardText {
                    title,
                    markdown: rest.to_owned(),
                    plain: rest.to_owned(),
                },
                None => CardText {
                    title: text,
                    markdown: String::new(),
                    plain: String::new(),
                },
            },
            Self::Compaction(counts) => {
                let lines = compaction_lines(counts);
                CardText {
                    title: COMPACTION_TITLE,
                    // Markdown joins single line breaks into one line.
                    markdown: lines.join("\n\n"),
                    plain: lines.join("\n"),
                }
            }
            Self::Handoff { counts, handoff } => {
                let lines = handoff_lines(counts, handoff);
                CardText {
                    title: HANDOFF_TITLE,
                    markdown: lines.join("\n\n"),
                    plain: lines.join("\n"),
                }
            }
            Self::InstructionsUpdated => CardText {
                title: INSTRUCTIONS_UPDATED,
                markdown: String::new(),
                plain: String::new(),
            },
        }
    }
}

/// How a handoff row is titled where it shows as text.
pub(crate) const HANDOFF_TITLE: &str = "Handed off context";

/// A handoff's sides on one line, then its compaction's counts.
fn handoff_lines(counts: &CompactionCounts, handoff: &ContextHandoff) -> Vec<String> {
    let mut lines = vec![format!(
        "{} → {}",
        side_label(&handoff.from),
        side_label(&handoff.to)
    )];
    lines.extend(compaction_lines(counts));
    lines
}

/// A handoff side by its model, or by its runtime when rho does not know
/// the model.
pub(crate) fn side_label(side: &HandoffSide) -> String {
    match (&side.model, side.runtime) {
        (Some(model), _) => format!("{}/{}", model.provider, model.model),
        (None, AgentRuntime::ClaudeCli) => "Claude Code".to_owned(),
        (None, AgentRuntime::Antigravity) => "Antigravity".to_owned(),
        (None, AgentRuntime::Devin) => "Devin".to_owned(),
        (None, AgentRuntime::Kiro) => "Kiro".to_owned(),
        // Rho always knows its model; an unknown runtime is a newer rho's.
        (None, _) => "another model".to_owned(),
    }
}

/// The line that says a compaction moved the session to its agent's current
/// instructions, live and in a replay.
pub(crate) const INSTRUCTIONS_UPDATED: &str = "Instructions updated";

/// How a compaction row is titled where it shows as text.
pub(crate) const COMPACTION_TITLE: &str = "Compacted context";

/// A compaction's counts, a line each: messages, tokens, and its cost when
/// the session priced it.
fn compaction_lines(counts: &CompactionCounts) -> Vec<String> {
    let mut lines = vec![
        format!(
            "{} → {} messages",
            counts.previous_messages, counts.current_messages
        ),
        format!(
            "{} → {} estimated tokens",
            counts.previous_tokens, counts.current_tokens
        ),
    ];
    lines.extend(
        counts
            .cost_usd_micros
            .map(|micros| format!("${:.6} compaction cost", micros as f64 / 1_000_000.0)),
    );
    lines
}

/// One row's card title with its body in both host forms.
pub(crate) struct CardText<'a> {
    pub(crate) title: &'a str,
    /// For hosts that render markdown.
    pub(crate) markdown: String,
    /// For hosts that show text as is.
    pub(crate) plain: String,
}

/// The card's subtitle, or its routing line when it has none.
fn subtitle(card: &NotificationCard) -> String {
    card.subtitle.clone().unwrap_or_else(|| {
        let reference = card
            .reference
            .as_deref()
            .map(|id| format!(" · {id}"))
            .unwrap_or_default();
        format!("{} → {}{reference}", card.sender, card.recipient)
    })
}

#[cfg(test)]
#[path = "display_transcript_tests.rs"]
mod tests;

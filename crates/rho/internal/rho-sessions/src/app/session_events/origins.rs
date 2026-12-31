//! Who wrote the user messages a session shows, when the person did not:
//! the origin saved with a row, or, for a row saved before origins were,
//! what rho's own messages are.

use rho_protocol::{MessageOrigin, RhoNotice};
use rho_sdk::model::{ContentBlock, SemanticMessage};

use crate::{app::session_runtime::IMPLEMENT_PLAN, session::tree::ProjectedMessage};

/// What the model reads as the turn that continues an interrupted one
/// begins, as an approved plan's implementation turn begins with the
/// host's message. The session saves it as the turn's user message, rho's
/// ([`RhoNotice::Restart`]); live, clients see [`RESUME_NOTICE`] instead.
pub const RESUME_NOTE: &str =
    "The rho daemon restarted and interrupted your previous turn. Continue where you left off. \
     A tool call the restart interrupted may have partly run; check its effects before \
     repeating it.";

/// What clients following the session are told as the continuing turn
/// begins.
pub const RESUME_NOTICE: &str = "rho daemon restarted mid-turn; continuing the interrupted turn";

/// [`RESUME_NOTE`] for a turn a switch to another runtime cut short while it
/// waited to retry a request, on either side of the switch.
pub const SWITCH_NOTE: &str =
    "Your previous turn was waiting to retry a model request when a switch to another model \
     ended it. Continue where it left off.";

/// [`RESUME_NOTICE`] for that turn.
pub const SWITCH_NOTICE: &str = "continuing the turn the model switch interrupted";

/// Who wrote `message`, a saved user row, when the person did not: the
/// origin `saved` with it, else, for a row saved before origins were, rho
/// for a background input, which only rho writes, and for the restart
/// note, matched exactly. Any other row is the person's, even one an agent
/// labelled by hand.
pub(super) fn replayed_origin(
    message: &SemanticMessage<'_>,
    saved: Option<&MessageOrigin>,
) -> Option<MessageOrigin> {
    if let Some(saved) = saved {
        return Some(saved.clone());
    }
    match message {
        SemanticMessage::BoundaryInput(_) => Some(MessageOrigin::rho(RhoNotice::Notification)),
        SemanticMessage::User([ContentBlock::Text(text)]) if text == RESUME_NOTE => {
            Some(MessageOrigin::rho(RhoNotice::Restart))
        }
        _ => None,
    }
}

/// Whether `message` is the note a turn that continues an interrupted one
/// starts with.
pub(crate) fn is_resume_note(message: &SemanticMessage<'_>) -> bool {
    matches!(message, SemanticMessage::User([ContentBlock::Text(text)])
        if text == RESUME_NOTE || text == SWITCH_NOTE)
}

/// The prompts at the end of `rows` that no model reply follows, oldest
/// first, as they were written: what a session's model failed to answer.
/// Rho's own are none.
pub fn unanswered_prompts(rows: &[ProjectedMessage]) -> Vec<&[ContentBlock]> {
    let answered = rows.iter().rposition(|row| {
        matches!(
            row.message.semantic(),
            SemanticMessage::Assistant(_)
                | SemanticMessage::EnrichedAssistant(_)
                | SemanticMessage::AbortedAssistant(_)
        )
    });
    rows[answered.map_or(0, |reply| reply + 1)..]
        .iter()
        .filter(|row| row.in_turn)
        .filter_map(|row| match row.message.semantic() {
            message @ SemanticMessage::User(blocks) => {
                let origin = replayed_origin(&message, row.message_origin.as_ref());
                (!matches!(origin, Some(MessageOrigin::Rho { .. }))).then_some(blocks)
            }
            _ => None,
        })
        .collect()
}

/// The blocks of `row` when the person wrote it, as far as its file says: a
/// user message a turn saved, with no origin. What is added between turns,
/// as a shell command's output, is no message of theirs, nor is what rho
/// starts an approved plan's implementation with, which it saves with no
/// origin.
pub(super) fn persons_blocks(row: &ProjectedMessage) -> Option<&[ContentBlock]> {
    let message = row.message.semantic();
    let theirs = row.in_turn && replayed_origin(&message, row.message_origin.as_ref()).is_none();
    match message {
        SemanticMessage::User([ContentBlock::Text(text)]) if text == IMPLEMENT_PLAN => None,
        SemanticMessage::User(blocks) => theirs.then_some(blocks),
        _ => None,
    }
}

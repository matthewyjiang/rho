//! A session's conversation as text for another agent, such as the advisor.
//!
//! Providers only reuse what they cached when a request starts like an earlier
//! one, so the conversation comes in pieces that stay as they are while the
//! session grows. Only the last piece still grows. When the whole gets too
//! long, a large part of the middle goes at once, and then nothing moves until
//! it is too long again.
//!
//! The pieces follow from the history alone: the same history gives the same
//! pieces, also after a restart.

mod render;

use rho_sdk::model::Message;

/// How much of a conversation is given, in bytes of rendered text. Single
/// messages have limits of their own, see [`render`].
#[derive(Clone, Copy)]
struct Limits {
    /// A piece is complete once it has this many.
    piece: usize,
    /// The opening of the session that always stays.
    opening: usize,
    /// With more than this in complete pieces, the middle is left out.
    full: usize,
    /// How much of the recent pieces is left then.
    recent: usize,
}

/// Replayed on saved sessions: larger `recent` sends more on every call and
/// leaves the middle out more often. Anthropic finds a cached piece at most 20
/// blocks back, and `full` is about 15 pieces.
const LIMITS: Limits = Limits {
    piece: 8_000,
    opening: 24_000,
    full: 120_000,
    recent: 48_000,
};

/// `history` as pieces of text, to send in this order as blocks of one
/// message.
///
/// For a longer history of the same session, every piece but the last comes
/// out the same, except when more of the middle was left out in between.
pub(crate) fn pieces(history: &[Message]) -> Vec<String> {
    pieces_within(history, LIMITS)
}

fn pieces_within(history: &[Message], limits: Limits) -> Vec<String> {
    let mut header = String::new();
    let messages = match history {
        [Message::System(prompt), messages @ ..] => {
            header.push_str("# Executor system prompt\n\n");
            render::push_system_prompt(&mut header, prompt);
            header.push_str("\n\n");
            messages
        }
        messages => messages,
    };
    header.push_str("# Session transcript\n");
    if messages.is_empty() {
        header.push_str("\nThe session has no messages yet.\n");
        return vec![header];
    }

    let mut complete = CompletePieces::default();
    let mut growing = String::new();
    for message in messages {
        render::push_message(&mut growing, message);
        if growing.len() >= limits.piece {
            complete.push(std::mem::take(&mut growing), limits);
        }
    }

    let mut pieces = vec![header];
    pieces.append(&mut complete.opening);
    if complete.left_out_bytes > 0 {
        pieces.push(format!(
            "\n[... {} bytes of the middle of the session left out ...]\n",
            complete.left_out_bytes
        ));
    }
    pieces.append(&mut complete.recent);
    if !growing.is_empty() {
        pieces.push(growing);
    }
    pieces
}

/// The complete pieces that are given, and how much is missing between them.
///
/// The growing piece never counts here. It would move the cut depending on
/// where in it a call happened.
#[derive(Default)]
struct CompletePieces {
    opening: Vec<String>,
    left_out_bytes: usize,
    recent: Vec<String>,
}

impl CompletePieces {
    fn push(&mut self, piece: String, limits: Limits) {
        let opening_bytes = bytes(&self.opening);
        // The first piece holds the original request, so it stays at any size.
        let opens = self.opening.is_empty()
            || (self.recent.is_empty() && opening_bytes + piece.len() <= limits.opening);
        if opens {
            self.opening.push(piece);
            return;
        }
        self.recent.push(piece);
        let mut recent_bytes = bytes(&self.recent);
        if opening_bytes + recent_bytes <= limits.full {
            return;
        }
        let mut dropped = 0;
        while recent_bytes > limits.recent && dropped + 1 < self.recent.len() {
            recent_bytes -= self.recent[dropped].len();
            self.left_out_bytes += self.recent[dropped].len();
            dropped += 1;
        }
        self.recent.drain(..dropped);
    }
}

fn bytes(pieces: &[String]) -> usize {
    pieces.iter().map(String::len).sum()
}

#[cfg(test)]
#[path = "conversation_tests.rs"]
mod tests;

//! A bounded history of confirmed text from this load. Replaying raw transcript
//! rows would admit older unmarked inputs and host commands' synthetic replies.
use std::collections::VecDeque;

use rho_protocol::{ContentBlock, MessageId, SessionEvent};
use serde::Serialize;

use super::super::guest::MAX_TEXT;
use super::{Feed, FeedEvent};

#[derive(Default)]
pub(super) struct History {
    pending: Option<String>,
    last_reply: Option<MessageId>,
    messages: VecDeque<Line>,
    bytes: usize,
    truncated: bool,
}

#[derive(Serialize)]
pub(in crate::app::daemon_host::sessions) struct Snapshot {
    messages: VecDeque<Line>,
    writable: bool,
    truncated: bool,
}

#[derive(Clone, Serialize)]
struct Line {
    role: Role,
    text: String,
}
#[derive(Clone, Serialize)]
enum Role {
    User,
    Assistant,
}

impl History {
    fn record(&mut self, event: &FeedEvent) {
        match &event.event {
            SessionEvent::UserMessage {
                content,
                steer: None,
                ..
            } => {
                let Some(text) = self.pending.take() else {
                    return;
                };
                if event.origin.is_some() || plain(content) != Some(&text) {
                    return;
                }
                self.last_reply = None;
                self.push(Role::User, text);
            }
            SessionEvent::AgentMessageChunk { message, text } if !text.is_empty() => {
                if let Some(line) = self
                    .messages
                    .back_mut()
                    .filter(|_| self.last_reply.as_ref() == Some(message))
                {
                    line.text.push_str(text);
                    self.bytes += text.len();
                } else {
                    self.last_reply = Some(message.clone());
                    self.push(Role::Assistant, text.clone());
                }
            }
            _ => return,
        }
        while self.bytes > MAX_TEXT {
            self.truncated = true;
            let Some(first) = self.messages.front_mut() else {
                break;
            };
            let excess = self.bytes - MAX_TEXT;
            let cut = first.text.ceil_char_boundary(excess.min(first.text.len()));
            self.bytes -= cut;
            if cut == first.text.len() {
                self.bytes -= size_of::<Line>();
                self.messages.pop_front();
            } else {
                first.text.drain(..cut);
            }
        }
    }

    fn push(&mut self, role: Role, text: String) {
        self.bytes += text.len() + size_of::<Line>();
        self.messages.push_back(Line { role, text });
    }
}

fn plain(content: &[ContentBlock]) -> Option<&str> {
    match content {
        [ContentBlock::Text { text }] if !text.is_empty() => Some(text),
        _ => None,
    }
}

impl Feed {
    pub(in crate::app::daemon_host::sessions) fn person_prompt(&self, content: &[ContentBlock]) {
        self.state().guest.pending = plain(content)
            .filter(|text| text.len() <= MAX_TEXT + "Guest: ".len())
            .map(str::to_owned);
    }

    /// Only the runtime's actual insertions and model deltas take this path.
    pub(in crate::app::daemon_host::sessions) fn publish_conversation(
        &self,
        events: Vec<FeedEvent>,
    ) {
        let mut state = self.state();
        for event in events {
            state.guest.record(&event);
            state.push(event);
        }
    }

    pub(in crate::app::daemon_host::sessions) fn guest_snapshot(&self, writable: bool) -> Snapshot {
        let state = self.state();
        Snapshot {
            messages: state.guest.messages.clone(),
            writable,
            truncated: state.guest.truncated,
        }
    }
}

#[cfg(test)]
#[path = "feed_guest_tests.rs"]
mod tests;

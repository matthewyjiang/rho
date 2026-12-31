//! A session's events as plain text, for `read`: who said what, which tools
//! ran, where the context was compacted, and how turns that did not answer
//! ended. Reasoning, usage, and display cards are left out; a reader who
//! needs them attaches.

use std::collections::HashMap;

use rho_protocol::{
    AnswerStop, CompactionStatus, ContentBlock, MessageId, SessionEvent, ToolCallId, ToolStatus,
    TurnOutcome,
};

use rho_sessions::app::headless_host::CUT_OFF;
use rho_sessions::{tools::message_channel::TOOL_NAME, usage::CONTENT_FILTERED};

/// The text a session's events build, block by block.
#[derive(Default)]
pub(super) struct Transcript {
    blocks: Vec<Block>,
    /// Where each tool call's block is, so its updates land on it.
    tools: HashMap<ToolCallId, usize>,
}

enum Block {
    User {
        message: MessageId,
        text: String,
    },
    Agent {
        message: MessageId,
        text: String,
    },
    Tool {
        title: String,
        status: Option<ToolStatus>,
    },
    /// What a bot's `message_channel` sent.
    Posted {
        id: ToolCallId,
        text: String,
    },
    Note(String),
}

impl Transcript {
    pub(super) fn push(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::UserMessage {
                message, content, ..
            } => self.blocks.push(Block::User {
                message: message.clone(),
                text: content_text(content),
            }),
            SessionEvent::AgentMessageChunk { message, text } => match self.blocks.last_mut() {
                Some(Block::Agent {
                    message: last,
                    text: so_far,
                }) if last == message => so_far.push_str(text),
                _ => self.blocks.push(Block::Agent {
                    message: message.clone(),
                    text: text.clone(),
                }),
            },
            SessionEvent::ToolCall(update) => {
                let at = match self.tools.get(&update.id) {
                    Some(&at) => at,
                    None => {
                        self.blocks.push(Block::Tool {
                            title: update.id.to_string(),
                            status: None,
                        });
                        self.tools.insert(update.id.clone(), self.blocks.len() - 1);
                        self.blocks.len() - 1
                    }
                };
                if let Block::Tool { title, status } = &mut self.blocks[at] {
                    if let Some(new) = &update.title {
                        title.clone_from(new);
                    }
                    if update.status.is_some() {
                        *status = update.status;
                    }
                    // Only a post that was sent comes with its text.
                    let input = update.raw_input.as_ref().filter(|_| title == TOOL_NAME);
                    if let Some(text) = input.and_then(|input| input.get("text")?.as_str()) {
                        self.blocks.push(Block::Posted {
                            id: update.id.clone(),
                            text: text.to_owned(),
                        });
                    }
                }
            }
            SessionEvent::InputRequested { request } => self.blocks.push(Block::Note(format!(
                "waiting for an answer to input request {}",
                request.id
            ))),
            SessionEvent::TurnEnded { outcome, .. } => {
                if let Some(note) = unanswered(outcome) {
                    self.blocks.push(Block::Note(note));
                }
            }
            SessionEvent::ResponseDiscarded => self.blocks.push(Block::Note(
                "the provider discarded the response; retrying".into(),
            )),
            // Live or replayed: a replay sends a compaction's end alone.
            SessionEvent::Compaction {
                status: CompactionStatus::Completed { counts },
                ..
            } => self
                .blocks
                .push(Block::Note(rho_sessions::compaction::counts_summary(
                    counts,
                ))),
            _ => {}
        }
    }

    /// The whole transcript.
    pub(super) fn text(&self) -> String {
        self.text_of(self.blocks.len())
    }

    /// The character the message starts at whose id is or ends in `id`.
    pub(super) fn start_of(&self, id: &str) -> Option<usize> {
        let at = self.blocks.iter().position(|block| match block {
            Block::User { message, .. } | Block::Agent { message, .. } => {
                message.as_str().ends_with(id)
            }
            Block::Posted { id: call, .. } => call.as_str().ends_with(id),
            Block::Tool { .. } | Block::Note(_) => false,
        })?;
        let gap = if at == 0 { 0 } else { GAP.len() };
        Some(self.text_of(at).chars().count() + gap)
    }

    pub(super) fn leave_out_posts(&mut self) {
        for block in &mut self.blocks {
            if let Block::Posted { text, .. } = block {
                text.clear();
            }
        }
    }

    /// Its first `count` blocks.
    fn text_of(&self, count: usize) -> String {
        let blocks: Vec<String> = self.blocks[..count]
            .iter()
            .map(|block| match block {
                Block::User { text, .. } => format!("[user]\n{text}"),
                Block::Agent { text, .. } => format!("[assistant]\n{text}"),
                Block::Tool { title, status } => match status {
                    Some(status) => format!("[tool] {title} ({})", status_name(*status)),
                    None => format!("[tool] {title}"),
                },
                Block::Posted { text, .. } => format!("[posted]\n{text}"),
                Block::Note(text) => format!("[{text}]"),
            })
            .collect();
        blocks.join(GAP)
    }
}

/// Between two blocks.
const GAP: &str = "\n\n";

/// A user message's text: its text blocks, and a placeholder for others.
fn content_text(content: &[ContentBlock]) -> String {
    content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => text.clone(),
            _ => "[attachment]".to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// How a turn that did not answer in full ended; `None` for a full answer,
/// whose text the transcript already holds.
fn unanswered(outcome: &TurnOutcome) -> Option<String> {
    match outcome {
        TurnOutcome::Answered { stop, .. } => match stop {
            AnswerStop::Refusal => Some(CONTENT_FILTERED.into()),
            AnswerStop::MaxTokens => Some(CUT_OFF.into()),
            _ => None,
        },
        TurnOutcome::MaxSteps { .. } => Some("the turn ran out of steps".into()),
        TurnOutcome::Cancelled => Some("the turn was cancelled".into()),
        TurnOutcome::TimedOut { timeout_ms } => {
            Some(format!("the turn timed out after {timeout_ms} ms"))
        }
        TurnOutcome::Failed { error } => Some(format!("the turn failed: {}", error.message)),
        _ => Some("the turn ended".into()),
    }
}

fn status_name(status: ToolStatus) -> &'static str {
    match status {
        ToolStatus::Pending => "pending",
        ToolStatus::InProgress => "running",
        ToolStatus::Completed => "completed",
        ToolStatus::Failed => "failed",
        ToolStatus::Cancelled => "cancelled",
        _ => "unknown",
    }
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;

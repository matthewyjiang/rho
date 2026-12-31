//! A prompt the session's file saved whose turn a dying daemon cut off
//! before the agent's journal had it. Clients see the journal, so without
//! this they would miss a message that is saved and never runs again.

use std::path::Path;

use rho_protocol::ContentBlock;
use rho_sdk::{model::Message, UserInput};

use super::{prompt_of, AcpTurns, ATTACHMENT_FILE_NAME, RESULT_FILE_NAME};
use crate::app::daemon_host::{jobs::JobRecord, sessions::prompt_keys::row_is_of};
use rho_other_agents::run_artifacts::{
    AttachmentEvent, AttachmentReader, AttachmentWriter, JournalStart,
};
use rho_sessions::session::tree::MessageKey;

impl AcpTurns {
    /// `job` as the session's file tells it, `saved` being the keys of its
    /// rows: a last turn whose prompt the file has began, and its prompt is
    /// put in the journal if it is not there.
    pub(in crate::app::daemon_host::sessions) fn journal_saved_prompt(
        &self,
        job: &JobRecord,
        saved: &[MessageKey],
    ) -> JobRecord {
        let mut job = job.clone();
        let Some(turn) = job.turn.as_mut().filter(|turn| !turn.began) else {
            return job;
        };
        if !saved.iter().any(|key| row_is_of(key, &turn.id)) {
            return job;
        }
        turn.began = true;
        if let Some(Message::User(blocks)) = self.history.last() {
            let prompt = UserInput::content(blocks.to_vec())
                .map_err(anyhow::Error::from)
                .and_then(|input| {
                    prompt_of(&input).map_err(|error| anyhow::anyhow!(error.message))
                });
            let added =
                prompt.and_then(|prompt| add(&self.artifacts, &prompt.to_attachment_event()));
            if let Err(error) = added {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_turns::unjournaled",
                    session = %self.id,
                    error = format!("{error:#}"),
                    "could not show the prompt of a turn the daemon's end cut off"
                );
            }
        }
        job
    }
}

/// Ends the journal in `artifacts` with `prompt`, unless its last prompt is
/// this one, perhaps with context before it, in a turn it left open.
fn add(artifacts: &Path, prompt: &AttachmentEvent) -> anyhow::Result<()> {
    let journal = artifacts.join(ATTACHMENT_FILE_NAME);
    let start = match journal.exists() {
        true => JournalStart::Continue,
        false => JournalStart::New,
    };
    let last = AttachmentReader::new(journal)
        .read_new()?
        .iter()
        .rev()
        .take_while(|event| !ends_turn(event))
        .find_map(text_of);
    if last.is_some_and(|last| last.ends_with(&text_of(prompt).unwrap_or_default())) {
        return Ok(());
    }
    AttachmentWriter::open(&artifacts.join(RESULT_FILE_NAME), start)?.write_event(prompt)
}

/// The text of `event`, if it is a prompt.
fn text_of(event: &AttachmentEvent) -> Option<String> {
    match event {
        AttachmentEvent::Prompt(text) => Some(text.clone()),
        AttachmentEvent::PromptContent(blocks) => {
            let texts = blocks.iter().filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            });
            Some(texts.collect::<Vec<_>>().join("\n"))
        }
        _ => None,
    }
}

fn ends_turn(event: &AttachmentEvent) -> bool {
    matches!(
        event,
        AttachmentEvent::Completed | AttachmentEvent::Cancelled | AttachmentEvent::Failed(_)
    )
}

#[cfg(test)]
#[path = "unjournaled_tests.rs"]
mod tests;

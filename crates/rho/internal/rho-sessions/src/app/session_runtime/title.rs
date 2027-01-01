//! Names sessions for their host, `/resume`, and `rho sessions`: once a
//! runtime saves the first prompt it runs, it asks its host to name the
//! session from that message, unless the session has a title. The title
//! agent then works beside the turn, so the name lands while a long first
//! turn still runs, and a turn that is cancelled or fails is named all the
//! same. If the title job fails, the next prompt asks again, always from
//! the first message in the transcript. Until the title lands, or if no
//! host runs the job, the session is listed by its first message.
//!
//! A daemon session an agent of another runtime runs is named the same
//! way, by rho's title agent, since its agent names none: the daemon asks
//! at the first prompt it saves while loaded (see
//! `daemon_host/sessions/acp_turns.rs`).
//!
//! The runtime only asks, with a [`SessionEvent::TitleRequested`]: the host
//! runs the job it carries, and shows the title it saves if the session is
//! still its own (the daemon, as a `title_changed` event, #1670, which
//! `rho acp` passes on as a `session_info_update`). The daemon titles
//! every session it runs, `rho run --detach` runs included: they are
//! listed and followed like any other. In-process headless hosts (`rho
//! run`, subagents, workflow nodes) drop the job rather than spend a model
//! call on every run.
//!
//! [`SessionEvent::TitleRequested`]: super::SessionEvent::TitleRequested

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use rho_sdk::{model::Message, UserInput};

use super::{model_scoped_config, SessionRuntime};
use crate::{
    app::title_agent::{generate_title, TitleRequest},
    config::Config,
    session::{NoSessionFound, Session as StoredSession},
};

/// What the title agent needs to name one session, and where the title is
/// saved.
pub struct TitleJob {
    request: TitleRequest,
    stored_id: String,
    asked: Arc<AtomicBool>,
}

/// Only a failed title job asks for another attempt. A host that ignores
/// the request, or a turn that ends while the job runs, leaves it alone.
#[derive(Default)]
pub struct TitleState {
    asked: Arc<AtomicBool>,
}

impl TitleState {
    pub fn asked(&self) -> bool {
        self.asked.load(Ordering::Relaxed)
    }

    pub fn request(&mut self, request: TitleRequest, stored_id: String) -> TitleJob {
        self.asked.store(true, Ordering::Relaxed);
        TitleJob {
            request,
            stored_id,
            asked: Arc::clone(&self.asked),
        }
    }
}

/// The first user message of `messages`, a session's, as its sender wrote
/// it, which names the session.
pub fn first_user_message<'a>(
    messages: impl IntoIterator<Item = &'a Message>,
) -> Option<&'a [rho_sdk::model::ContentBlock]> {
    messages.into_iter().find_map(|message| match message {
        Message::User(blocks) => Some(&**blocks),
        Message::System(_)
        | Message::Assistant(_)
        | Message::EnrichedAssistant(_)
        | Message::AbortedAssistant(_)
        | Message::ToolResult(_)
        | Message::CompactionSummary(_)
        | Message::ModelContext(_)
        | Message::BoundaryInput(_)
        | Message::ReasoningShift(_) => None,
    })
}

impl TitleJob {
    /// Generates and saves the title. Yields it only when this request
    /// saved it: a title someone else set first wins and is not resent, and
    /// a session deleted since its prompt gets none, so no model call names
    /// it.
    pub async fn generate(self) -> Option<String> {
        let Self {
            request,
            stored_id,
            asked,
        } = self;
        let cwd = request.cwd.clone();
        match StoredSession::title_is_set(&cwd, &stored_id) {
            Ok(true) => return None,
            Err(error) if error.is::<NoSessionFound>() => return None,
            // A title that could not be read is generated all the same; the
            // save keeps one set meanwhile.
            Ok(false) | Err(_) => {}
        }
        let title = generate_title(request).await;
        match title.and_then(|title| StoredSession::set_generated_title(&cwd, &stored_id, &title)) {
            Ok(saved) => saved.map(|update| update.title),
            // Deleted while the title agent worked.
            Err(error) if error.is::<NoSessionFound>() => None,
            Err(error) => {
                // Nothing else says why a session kept its first message
                // for a name, such as a title model nobody signed in to.
                asked.store(false, Ordering::Relaxed);
                tracing::warn!(target: "rho_coding_agent::app::session_runtime::title", session = %stored_id, error = %format!("{error:#}"), "could not title session");
                None
            }
        }
    }
}

impl SessionRuntime {
    /// The job that names the session, when the runtime has yet to ask for
    /// one on a session with a file, and `None` otherwise. `prompt` is the
    /// one a turn just saved, as the user sent it. The session is named
    /// from the first message its transcript shows: `prompt` in a new
    /// session, an earlier one when the session was reloaded untitled or
    /// the previous title attempt failed.
    pub(super) fn request_title(
        &mut self,
        process_config: &Config,
        prompt: &UserInput,
    ) -> Option<TitleJob> {
        let stored = self.storage.file()?;
        if self.title.asked() {
            return None;
        }
        // The first message as its sender wrote it, from the transcript the
        // session saved: `prompt` itself in a new session. The model's
        // history holds it with whatever context its client added.
        let input = stored
            .with_session_tree(|tree| tree.first_user_input())
            .unwrap_or_else(|error| {
                tracing::debug!(
                    target: "rho_coding_agent::app::session_runtime::title",
                    %error,
                    "could not read the session's first message"
                );
                None
            })
            .unwrap_or_else(|| crate::title::session_input(prompt.blocks()));
        Some(self.title.request(
            TitleRequest {
                session_host: self.build.host.session_host,
                config: model_scoped_config(&self.current_model(), process_config),
                config_path: self.build.launch.config_path.clone(),
                cwd: self.storage.cwd().to_path_buf(),
                added_dirs: self.added_dirs.clone(),
                environment: self.build.host.environment.clone(),
                session: self.built.session.id().clone(),
                input,
            },
            stored.id().to_owned(),
        ))
    }

    /// The title the session's file has saved, if any: none for a session
    /// not saved yet, or one whose title could not be read.
    pub fn stored_title(&self) -> Option<String> {
        let stored = self.storage.file()?;
        StoredSession::title(self.storage.cwd(), stored.id()).unwrap_or_else(|error| {
            tracing::debug!(target: "rho_coding_agent::app::session_runtime::title", %error, "could not read the session's title");
            None
        })
    }
}

#[cfg(test)]
#[path = "title_tests.rs"]
mod tests;

//! What the open list reads and asks for in the background. Each task ends
//! in an [`Update`], which wakes the loop that shows the list, so no key
//! waits on the daemon or on a file.

use crate::tui::daemon_failure::ask;
use std::{num::NonZeroU32, path::PathBuf, sync::Arc};

use rho_protocol::{
    methods::SessionListDetailed, DetailedSessionSummary, SessionId, SessionListParams,
};
use rho_providers::model::{ContentBlock, Message};
use tokio::sync::mpsc;

use crate::tui::{
    daemon_failure::DaemonFailure,
    listed_pull_requests::{self, Answered},
};
use rho_daemon_link::daemon_client::Daemon;

use super::keys::NewSession;

pub(super) type Updates = mpsc::UnboundedSender<Update>;

/// What a background task of the list has to say.
pub(super) enum Update {
    /// Saved sessions, newest first: the newest of them, or `all`.
    Saved {
        sessions: Vec<DetailedSessionSummary>,
        all: bool,
    },
    /// Why the saved sessions could not be read.
    SavedUnreadable(String),
    PullRequests(Answered),
    Preview {
        session: SessionId,
        preview: Preview,
    },
    /// The daemon changed a saved session as asked, so the list reads again.
    Changed,
    Deleted(SessionId),
    /// Why the daemon refused what was asked, or does it otherwise.
    Refused(String),
    /// An answer the daemon did not take, and why.
    NotAnswered {
        ask: super::Ask,
        why: String,
    },
    /// A message that did not reach its session, and why.
    NotSent {
        session: SessionId,
        text: String,
        why: String,
    },
    /// A session that did not start, and why.
    NotStarted {
        new: NewSession,
        why: String,
    },
}

/// The end of a session's conversation, from its file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Preview {
    /// When the session had last saved as its file was read, in Unix
    /// seconds: a later save makes the preview old.
    pub(super) saved_at: u64,
    pub(super) reply: Option<String>,
}

/// The daemon's largest page (`MAX_PAGE_SIZE` in its `sessions/catalog.rs`).
const PAGE: NonZeroU32 = NonZeroU32::new(1000).unwrap();

/// Reads every saved session. The `first` read shows the daemon's short
/// first page at once.
pub(super) fn read_saved(daemon: Arc<Daemon>, first: bool, updates: Updates) {
    tokio::spawn(async move {
        let update = match saved(&daemon, first, &updates).await {
            Ok(sessions) => Update::Saved {
                sessions,
                all: true,
            },
            Err(error) => Update::SavedUnreadable(error.brief()),
        };
        let _ = updates.send(update);
    });
}

async fn saved(
    daemon: &Daemon,
    first: bool,
    updates: &Updates,
) -> Result<Vec<DetailedSessionSummary>, DaemonFailure> {
    let mut sessions = Vec::new();
    let mut params = SessionListParams {
        cwd: None,
        cursor: None,
        limit: (!first).then_some(PAGE),
    };
    loop {
        let page = ask::<SessionListDetailed>(daemon, &params).await?;
        sessions.extend(page.sessions);
        let Some(cursor) = page.next_cursor else {
            return Ok(sessions);
        };
        if first && params.cursor.is_none() {
            let _ = updates.send(Update::Saved {
                sessions: sessions.clone(),
                all: false,
            });
        }
        params.cursor = Some(cursor);
        params.limit = Some(PAGE);
    }
}

/// Reads the pull requests of `sessions`.
pub(super) fn read_pull_requests(daemon: Arc<Daemon>, sessions: Vec<SessionId>, updates: Updates) {
    tokio::spawn(async move {
        // A list without pull requests is still a list.
        let answered = listed_pull_requests::read(&daemon, sessions).await;
        let _ = updates.send(Update::PullRequests(answered));
    });
}

/// Reads the end of `session`'s conversation from its file.
pub(super) fn read_preview(
    session: SessionId,
    workspace: PathBuf,
    saved_at: u64,
    updates: Updates,
) {
    tokio::task::spawn_blocking(move || {
        // A file that does not read leaves the pane without a reply; opening
        // the session says why.
        let reply = rho_sessions::session::Session::export_by_id(&workspace, session.as_str())
            .ok()
            .and_then(|export| {
                export
                    .messages
                    .iter()
                    .rev()
                    .find_map(|message| reply(&message.message))
            });
        let _ = updates.send(Update::Preview {
            session,
            preview: Preview { saved_at, reply },
        });
    });
}

/// What the assistant says in `message`, if it is one that says anything.
fn reply(message: &Message) -> Option<String> {
    let content = match message {
        Message::Assistant(content) => &content[..],
        Message::EnrichedAssistant(message) => &message.content,
        Message::AbortedAssistant(message) => &message.content,
        Message::System(_)
        | Message::User(_)
        | Message::ToolResult(_)
        | Message::CompactionSummary(_)
        | Message::ModelContext(_)
        | Message::BoundaryInput(_)
        | Message::ReasoningShift(_) => return None,
    };
    let text = content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.as_str()),
            ContentBlock::Image(_) | ContentBlock::ToolCall(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(text)
}

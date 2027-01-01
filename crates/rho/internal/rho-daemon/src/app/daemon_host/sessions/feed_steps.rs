//! A model reply has the same key live and on disk. Once the next request
//! starts, look for the previous reply in the saved tree. Everything before
//! it can move to the transcript; the buffer keeps the originals for cursors.

use rho_protocol::{Seq, SessionEvent};
use rho_sessions::{
    app::{session_events::ReplayTools, session_runtime::SessionTools},
    session::tree::MessageKey,
};

use super::{super::LoadedSession, FeedUsage};

pub(in crate::app::daemon_host::sessions) struct Steps {
    tools: ReplayTools,
    previous: Option<Request>,
}

struct Request {
    reply: MessageKey,
    after: Seq,
    usage: FeedUsage,
    state: Vec<SessionEvent>,
}

impl Steps {
    pub(in crate::app::daemon_host::sessions) fn new(tools: SessionTools<'_>) -> Self {
        Self {
            tools: ReplayTools::new(tools),
            previous: None,
        }
    }

    pub(in crate::app::daemon_host::sessions) async fn advance(&mut self, session: &LoadedSession) {
        let reply = session.live().next_reply();
        let next = reply.map(|reply| {
            let feed = session.feed.state();
            let mut state = Vec::new();
            if let Some(entries) = &feed.turn_plan {
                state.push(SessionEvent::Plan {
                    entries: entries.clone(),
                });
            }
            state.push(SessionEvent::State {
                state: feed.job,
                turn: feed.turn.clone(),
            });
            Request {
                reply,
                after: feed.last,
                usage: feed.usage,
                state,
            }
        });
        let Some(previous) = std::mem::replace(&mut self.previous, next) else {
            return;
        };
        let after = session.live().replayed_through();
        let rows = session
            .handle
            .saved_tree()
            .before_reply(after, previous.reply)
            .await;
        let rows = match rows {
            Ok(Some(rows)) if !rows.rows.is_empty() => rows,
            Ok(_) => return,
            Err(error) => {
                tracing::warn!(%error, "could not read saved steps; replaying live events");
                return;
            }
        };
        let saved = session.live().replay_step(&rows, &self.tools);
        let mut feed = session.feed.state();
        feed.transcript.push(saved);
        feed.turn_start = previous.after;
        feed.saved_usage = previous.usage;
        feed.step_state = previous.state;
        feed.turn_start_evicted = !feed.buffer.covers(previous.after, feed.last);
    }
}

#[cfg(test)]
#[path = "feed_steps_tests.rs"]
mod tests;

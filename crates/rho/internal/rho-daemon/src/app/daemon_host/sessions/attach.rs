//! Attaching to a session (`rho/session/attach`): following its events,
//! loading it first if the daemon has not, and continuing a turn the
//! restart that ran this daemon interrupted.

use std::sync::Arc;

use rho_protocol::{RpcError, SessionAttachAnswer, SessionAttachQuery, Subscription, Surfaces};

use super::{
    attach_response,
    feed::Attached,
    grant::{self, OpenWith},
    host_prompt,
    reopen::FirstTurn,
    setup,
    turn::TurnTask,
    LoadedSession, ResumeFrom, Sessions,
};
use rho_sessions::app::unix_ms;

impl Sessions {
    /// Subscribes a client to a session's events, resuming after its cursor
    /// when the session's feed still can, and continues the session's turn
    /// if the restart that ran this daemon interrupted it.
    pub(in crate::app::daemon_host) async fn attach(
        &self,
        query: SessionAttachQuery,
    ) -> Result<(SessionAttachAnswer, Subscription), RpcError> {
        self.refuse_when_stopping()?;
        let SessionAttachQuery {
            params,
            after_entry,
            known_surfaces,
            window,
            defer_tool_output,
            unattended,
            ..
        } = query;
        // Taken under the turn lock a prompt starts its turn under, so an
        // attach never sees the last turn's end once the job list says the
        // next turn runs, and the idle unload never takes a session a client
        // just attached to.
        // Applied only if this attach reopens the session: one the daemon
        // has loaded keeps the environment and setup it opened with.
        // Its grant is its environment's: an attach names none.
        let draws = params.setup.surfaces;
        // Applied to a loaded session too, from its next turn.
        let prompt = params
            .setup
            .system_prompt
            .as_ref()
            .map(setup::host_prompt)
            .transpose()?;
        let mut with = OpenWith::under(
            grant::asked(/*named*/ None, &params.environment)?,
            &params.environment,
            params.setup,
        )?;
        if unattended {
            with = with.watched_like(None);
        }
        // A turn the restart interrupted continues first, so the client
        // attaches to the turn that continues it.
        let (session, (resumed, attached)) = self
            .enter_session(
                &params.session,
                &with,
                FirstTurn::Daemon,
                |session, turn| {
                    let resumed = self.resume_interrupted(session, turn);
                    // Read from every attach, not only one that opens the
                    // session: a `ui` call waits for the user only while a
                    // client that draws surfaces follows the session.
                    let viewer = match draws {
                        Surfaces::Unsupported => None,
                        Surfaces::Drawn => session
                            .background
                            .surfaces()
                            .map(|surfaces| surfaces.viewer()),
                    };
                    let attached = session.feed.attach_viewer(
                        ResumeFrom {
                            after: params.after.as_ref(),
                            entry: after_entry.as_ref(),
                            known_surfaces: known_surfaces.as_ref(),
                            window,
                            deferral: defer_tool_output,
                        },
                        viewer,
                    );
                    // No client follows it once the daemon stops: the next
                    // one tells.
                    if !unattended && session.feed.followed() {
                        self.queues.tell_set_aside(session);
                    }
                    Ok((resumed, attached))
                },
            )
            .await?;
        self.pull_request_service().opened(&session.id, unix_ms());
        if let Some(prompt) = prompt {
            host_prompt::apply_when_free(&session, prompt, self.stopping.clone());
        }
        if let Some((turn, resume)) = resumed {
            // Spawned before anything awaits, as a prompt's turn is.
            TurnTask {
                session: Arc::clone(&session),
                turn,
                stopping: self.stopping.clone(),
                pull_requests: self.pull_requests.at_turn_end(),
            }
            .spawn_daemon(resume);
        } else {
            // It waited while that turn might continue.
            session.look_at_queue();
        }
        Ok(session.attach_response(attached))
    }
}

impl LoadedSession {
    /// The answer to a client that follows the session from `attached`, by
    /// an attach or an observe.
    pub(super) fn attach_response(
        &self,
        attached: Attached,
    ) -> (SessionAttachAnswer, Subscription) {
        let missing = self.environment.watch().reported();
        attach_response(&self.workspace, attached, missing)
    }
}

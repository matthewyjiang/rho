//! The session's commands read again from their files, so a prompt
//! template, skill, workflow or agent definition added since they were
//! listed is offered and runs. The daemon's session lists them
//! ([`rho_protocol::SESSION_COMMANDS_REFRESH`]), without waiting for its
//! turn; a draft lists them here, as it would open with them.

use std::future::Future;

use rho_protocol::{methods::SessionCommandsRefresh, SessionCommand, SessionCommandsRefreshParams};

use super::{DaemonSession, Following, LOST};
use crate::tui::{daemon_events::DaemonView, daemon_requests::on_attachment};

/// What a refresh of the session's commands answered: the list, or why
/// there is none.
pub(in crate::tui) type RefreshedCommands = Result<Vec<SessionCommand>, String>;

impl DaemonSession {
    /// Reads the session's commands again, for a task that outlives a borrow
    /// of the session. A read of the daemon's session waits out a daemon
    /// restart, as the session's other requests do, and fails once
    /// following ended.
    pub(in crate::tui) fn refresh_commands(
        &self,
    ) -> impl Future<Output = RefreshedCommands> + Send + 'static {
        let draft = matches!(self.following, Following::Draft(_)).then(|| self.launch.clone());
        let mut target = self.target.subscribe();
        async move {
            if let Some(launch) = draft {
                return Ok(launch.drafted_commands().await);
            }
            let answer = on_attachment(&mut target, |link, session| async move {
                link.request::<SessionCommandsRefresh>(&SessionCommandsRefreshParams::new(session))
                    .await
            })
            .await;
            match answer {
                Some((_, answer)) => answer
                    .map(|answer| answer.commands)
                    .map_err(|error| error.to_string()),
                None => Err(LOST.to_owned()),
            }
        }
    }

    /// Lists `commands` in a draft's options; the daemon's session tells its
    /// clients of its own.
    pub(in crate::tui) fn commands_refreshed(&mut self, commands: Vec<SessionCommand>) {
        if let Following::Draft(draft) = &mut self.following {
            if draft.options.set_commands(commands) {
                self.pending
                    .push(DaemonView::Options(Box::new(draft.options.options())));
            }
        }
    }
}

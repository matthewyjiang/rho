//! The session's commands read again from their files, so a prompt
//! template, skill, workflow or agent definition added since they were
//! listed is offered and runs. The daemon's session lists them
//! ([`rho_protocol::SESSION_COMMANDS_REFRESH`]), without waiting for its
//! turn; a draft lists them here, as it would open with them.

use crate::tui::daemon_failure::ask_on;
use std::future::Future;

use rho_protocol::{
    methods::SessionCommandsRefresh, ErrorCode, SessionCommand, SessionCommandsRefreshParams,
};

use super::{DaemonSession, Following, LOST};
use crate::tui::daemon_requests::on_attachment;
use rho_sessions::tools::mcp::prompt_command;

/// What a read of the session's commands answered.
#[derive(Debug)]
pub(in crate::tui) enum RefreshedCommands {
    /// The commands the session lists now.
    Listed(Vec<SessionCommand>),
    /// The daemon predates the read, so the list stays as it was.
    Unsupported,
    /// Why there is no list.
    Failed(String),
}

impl DaemonSession {
    /// Reads the session's commands again, for a task that outlives a borrow
    /// of the session. A read of the daemon's session waits out a daemon
    /// restart, as the session's other requests do, and fails once
    /// following ended.
    pub(in crate::tui) fn refresh_commands(
        &self,
    ) -> impl Future<Output = RefreshedCommands> + Send + 'static {
        let draft = match &self.following {
            Following::Draft(draft) => {
                Some((self.launch.clone(), draft.options.options().commands))
            }
            Following::Attached(_) => None,
        };
        let mut target = self.target.subscribe();
        async move {
            if let Some((launch, listed)) = draft {
                // A draft `/new` opened lists the MCP prompts of the session
                // it came from, whose servers it starts too; no file holds
                // them.
                let carried = listed
                    .into_iter()
                    .filter(|command| prompt_command::parse_command(&command.name).is_some());
                return match launch.drafted_commands().await {
                    Ok(commands) => {
                        RefreshedCommands::Listed(commands.into_iter().chain(carried).collect())
                    }
                    Err(error) => RefreshedCommands::Failed(error),
                };
            }
            let answer = on_attachment(&mut target, |link, session| async move {
                ask_on::<SessionCommandsRefresh>(&link, &SessionCommandsRefreshParams::new(session))
                    .await
            })
            .await;
            match answer {
                Some((_, Ok(answer))) => RefreshedCommands::Listed(answer.commands),
                Some((_, Err(error))) if error.error_code() == Some(ErrorCode::MethodNotFound) => {
                    RefreshedCommands::Unsupported
                }
                Some((_, Err(error))) => RefreshedCommands::Failed(error.to_string()),
                None => RefreshedCommands::Failed(LOST.to_owned()),
            }
        }
    }

    /// Keeps `commands` as a draft's, which it opens with; the daemon's
    /// session tells its clients of its own.
    pub(in crate::tui) fn commands_refreshed(&mut self, commands: &[SessionCommand]) {
        if let Following::Draft(draft) = &mut self.following {
            draft.options.set_commands(commands.to_vec());
        }
    }
}

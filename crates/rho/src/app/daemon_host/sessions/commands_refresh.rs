//! List a loaded session's command menu again from its files
//! ([`rho_protocol::SESSION_COMMANDS_REFRESH`]), without waiting for the turn
//! under way: a prompt template, skill, workflow or agent definition added
//! since the session's options were last listed joins its menu, and its
//! clients hear of it as an options change.

use std::sync::PoisonError;

use rho_protocol::{
    ErrorCode, RpcError, SessionCommandsRefreshParams, SessionCommandsRefreshResponse,
};

use super::{inspect, Sessions};

impl Sessions {
    pub(in crate::app::daemon_host) async fn refresh_commands(
        &self,
        params: SessionCommandsRefreshParams,
    ) -> Result<SessionCommandsRefreshResponse, RpcError> {
        self.refuse_when_stopping()?;
        let session = self
            .loaded_session(&params.session)
            .await?
            .ok_or_else(inspect::not_loaded)?;
        // An idle unload may have taken it since the lookup. Listing needs no
        // residency hold, since teardown does not change the files.
        drop(session.enter().ok_or_else(inspect::not_loaded)?);
        let menu = session
            .command_menu
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(menu) = menu else {
            // An agent of another runtime lists its own commands.
            return Ok(SessionCommandsRefreshResponse::new(
                session.feed.options().commands,
            ));
        };
        let config = session.config();
        let listing = menu.clone();
        // Discovery reads the disk.
        let commands = tokio::task::spawn_blocking(move || {
            listing.list(crate::paths::home_dir().as_deref(), &config)
        })
        .await
        .map_err(|error| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("could not list the session's commands: {error}"),
            )
        })?;
        let current = session
            .command_menu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Options listed since, from a newer menu, stand.
        if current.as_ref() == Some(&menu) {
            session.feed.update_commands(commands);
        }
        drop(current);
        Ok(SessionCommandsRefreshResponse::new(
            session.feed.options().commands,
        ))
    }
}

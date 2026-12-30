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
use rho_sessions::app::session_options::CommandMenu;

/// What a session of Rho's loop lists its command menu from, and which
/// listing its feed shows: each listing that reaches the feed bumps
/// `generation`, so one made before another reached it is dropped.
pub(super) struct CommandListing {
    menu: CommandMenu,
    generation: u64,
}

impl CommandListing {
    pub(super) fn new(menu: CommandMenu) -> Self {
        Self {
            menu,
            generation: 0,
        }
    }

    /// Takes `menu`, whose listing reaches the feed under the same lock.
    pub(super) fn relisted(&mut self, menu: CommandMenu) {
        self.menu = menu;
        self.generation += 1;
    }
}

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
        let listing = session
            .command_menu
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|listing| (listing.menu.clone(), listing.generation));
        let Some((menu, generation)) = listing else {
            // An agent of another runtime lists its own commands.
            return Ok(SessionCommandsRefreshResponse::new(
                session.feed.options().commands,
            ));
        };
        let config = session.config();
        // Discovery reads the disk.
        let commands = tokio::task::spawn_blocking(move || menu.list(&config))
            .await
            .map_err(|error| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("could not list the session's commands: {error}"),
                )
            })?;
        let mut current = session
            .command_menu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(current) = current
            .as_mut()
            .filter(|current| current.generation == generation)
        {
            current.generation += 1;
            session.feed.update_commands(commands);
        }
        drop(current);
        Ok(SessionCommandsRefreshResponse::new(
            session.feed.options().commands,
        ))
    }
}

//! The bot's private chat while a hook that blocks tools may be missing. Rho
//! opens no other session by itself then, but a question of the bot has to
//! reach its person, so the chat opens, with the warning. Until the hook is
//! right, no turn runs there that a person didn't start, nor any
//! request to a model between them.

use rho_protocol::{ErrorCode, PromptedBy, RpcError};

use super::{LoadedSession, Sessions};
use rho_bot::BotSession;
use rho_other_agents::paths::{home_dir, shown_folder};
use rho_sessions::hooks::HookConfigError;

/// `problem` as part of a sentence.
pub(super) fn wrong_hook(problem: &HookConfigError) -> String {
    let file = shown_folder(&problem.path, home_dir().as_deref());
    match &problem.hook_id {
        Some(id) => format!("the hook \"{id}\" in {file} is wrong"),
        None => format!("{file} is wrong"),
    }
}

impl LoadedSession {
    /// What may cost the session itself a blocking hook, if it is the private
    /// chat.
    pub(super) fn chat_misses(&self) -> Option<HookConfigError> {
        let missing = match &self.bot {
            Some(BotSession::Chat(_)) => self.environment.watch().own_missing(),
            Some(BotSession::Channel(_)) | None => return None,
        };
        missing.into_iter().find(HookConfigError::may_block)
    }

    /// Refuses a prompt of the private chat that no person is there for,
    /// while it misses a blocking hook. `unattended` as the client says.
    pub(super) fn check_chat_prompt(
        &self,
        by: PromptedBy,
        unattended: bool,
    ) -> Result<(), RpcError> {
        if by == PromptedBy::Person && !unattended {
            return Ok(());
        }
        match self.chat_misses() {
            None => Ok(()),
            Some(problem) => Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "Only a person can prompt the bot's chat while {}.",
                    wrong_hook(&problem)
                ),
            )),
        }
    }
}

impl Sessions {
    /// Reads the hooks of `session` again if it is the private chat and
    /// misses a blocking one, so it goes on once that is right.
    pub(super) async fn reload_chat_hooks(&self, session: &LoadedSession) {
        if session.chat_misses().is_none() {
            return;
        }
        let params = rho_protocol::SessionHooksReloadParams::new(
            super::super::wire::session_to_wire(session.id.clone()),
        );
        // It says why it can't, as in a turn, which loses nothing.
        if let Err(error) = self.reload_hooks(params).await {
            tracing::debug!(target: "rho_coding_agent::app::daemon_host::sessions::bot_hooks", %error, "could not read the hooks of the bot's chat again");
        }
    }
}

#[cfg(test)]
#[path = "bot_hooks_tests.rs"]
mod tests;

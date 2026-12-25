//! The machine's bot as its sessions see it (see `crate::app::bot`).

use std::{future::Future, path::Path, sync::Arc};

use rho_protocol::{ErrorCode, RpcError};

use super::{super::jobs::JobRegistry, errors::stopping, Sessions};
use crate::{
    agent::LEAD_AGENT_ID,
    app::bot::{self, Bots, Refused},
    credential_store::UntrackedCredentialStore,
};

/// The bot of the daemon at `rho_home`, whose sessions' jobs are `jobs`;
/// none, and nothing read of it, while the bot is off.
pub(super) fn open(rho_home: &Path, jobs: &Arc<JobRegistry>) -> Option<Bots> {
    if !bot::is_on() {
        return None;
    }
    let jobs = Arc::clone(jobs);
    let lead_name = move |folder: &Path| {
        let of_folder = jobs.list().into_iter().filter(|job| {
            job.agent
                .as_ref()
                .is_some_and(|agent| agent.id == LEAD_AGENT_ID)
                && crate::paths::same(&job.workspace, folder)
        });
        of_folder.filter_map(|job| job.title).next_back()
    };
    Some(Bots::open(
        &rho_home.join("daemon"),
        rho_home,
        Arc::new(UntrackedCredentialStore),
        Box::new(lead_name),
    ))
}

impl Sessions {
    /// The bot, or the answer of a daemon that has none to offer.
    pub(in crate::app::daemon_host) fn bot(&self) -> Result<&Bots, RpcError> {
        self.bot
            .as_ref()
            .ok_or_else(|| RpcError::new(ErrorCode::MethodNotFound, "this Rho has no bot"))
    }

    pub(in crate::app::daemon_host) fn has_bot(&self) -> bool {
        self.bot.is_some()
    }

    /// What `work` on the bot answers a request, unless the daemon stops
    /// meanwhile.
    pub(in crate::app::daemon_host) async fn answer_on_bot<T>(
        &self,
        work: impl Future<Output = Result<T, Refused>>,
    ) -> Result<T, RpcError> {
        let done = self.unless_stopping(work).await;
        Ok(done.ok_or_else(stopping)??)
    }

    /// Keeps the bot connected until the daemon starts stopping.
    pub(in crate::app::daemon_host) async fn run_bot(&self) {
        if let Some(bot) = &self.bot {
            bot.run(self.stopping.cancelled()).await;
        }
    }
}

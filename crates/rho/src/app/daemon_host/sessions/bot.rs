//! The machine's bot as its sessions see it (see `crate::app::bot`).

use std::{future::Future, path::Path, sync::Arc, time::Duration};

use rho_protocol::{ErrorCode, RpcError};

use super::{super::jobs::JobRegistry, engine::Engine, errors::stopping, ForgeRegistry, Sessions};
use crate::{
    agent::LEAD_AGENT_ID,
    app::bot::{self, Bots, ChannelSession, Refused},
    credential_store::UntrackedCredentialStore,
    quiet_compaction::AGENT_LIFETIME,
};

/// The bot of the daemon at `rho_home`, whose sessions' jobs are `jobs`;
/// none, and nothing read of it, while the bot is off.
fn open(rho_home: &Path, jobs: &Arc<JobRegistry>) -> Option<Bots> {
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

/// What `engine`'s session may do as one that answers in a channel.
pub(super) fn channel_of(engine: &Engine) -> Option<ChannelSession> {
    engine.as_rho()?.channel().cloned()
}

/// The shortest cache lifetime `engine`'s session is compacted under when
/// it is quiet; `None` for one that isn't. One that answers in a channel
/// lasts, so it is under each lifetime Rho knows.
pub(super) fn quiet_lifetime(engine: &Engine) -> Option<Duration> {
    let runtime = engine.as_rho()?;
    match runtime.channel() {
        Some(_) => Some(Duration::ZERO),
        None => runtime
            .agent_compacts_when_quiet()
            .then_some(AGENT_LIFETIME),
    }
}

impl Sessions {
    /// [`Self::with_bot`], with the bot saved in `rho_home`.
    pub(in crate::app::daemon_host) fn new(
        jobs: Arc<JobRegistry>,
        rho_home: &Path,
        forges: impl Into<ForgeRegistry>,
    ) -> Arc<Self> {
        let bot = open(rho_home, &jobs);
        Self::with_bot(jobs, rho_home, forges, bot)
    }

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

    /// Keeps the bot connected, and its channels answered, until the daemon
    /// starts stopping.
    pub(in crate::app::daemon_host) async fn run_bot(self: &Arc<Self>) {
        if let Some(bot) = &self.bot {
            tokio::join!(
                bot.run(self.stopping.cancelled()),
                self.answer_channels(bot),
            );
        }
    }
}

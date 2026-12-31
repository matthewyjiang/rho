//! The machine's bot as its sessions see it (see `rho_bot`).

use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use rho_protocol::{
    self as wire, ErrorCode, IdleWake, PermissionMode, RpcError, SecretAsks, SessionNewParams,
    SessionNewQuery, SessionRenameParams, SessionSetup, SignIn,
};

use super::{
    super::jobs::JobRegistry,
    engine::Engine,
    errors::stopping,
    grant::OpenWith,
    new::Opener,
    open::Opening,
    reopen::{parse_session, saved_workspace, FirstTurn},
    ForgeRegistry, LoadedSession, Sessions,
};
use rho_bot::paths::{bot_address, bot_place, BotPlace, BotRoot};
use rho_bot::{Asker, BotRegistry, BotSession, Bots, ChannelSession, Refused};
use rho_sessions::agent::{BOT_AGENT_ID, LEAD_AGENT_ID};
use rho_sessions::{
    app::session_runtime::SessionRuntime,
    caller_context::CallerContext,
    credential_store::UntrackedCredentialStore,
    hooks::{Presence, Watch},
};
use rho_sessions::{
    prompt::{HostPrompt, HostPromptMode},
    quiet_compaction::AGENT_LIFETIME,
    session::SessionOrigin,
    tools::channel_shell,
    workspace::{HooksSaid, ProjectTrust},
};

/// The bot's folders are no projects: its sessions trust no hooks there.
pub(super) const NO_HOOKS: HooksSaid = HooksSaid::Trust(ProjectTrust::Untrusted);

/// The bot of the daemon at `rho_home`, whose sessions' jobs are `jobs`.
fn open(rho_home: &Path, jobs: &Arc<JobRegistry>) -> Bots {
    let jobs = Arc::clone(jobs);
    let lead_name = move |folder: &Path| {
        let of_folder = jobs.list().into_iter().filter(|job| {
            job.agent
                .as_ref()
                .is_some_and(|agent| agent.id == LEAD_AGENT_ID)
                && rho_other_agents::paths::same(&job.workspace, folder)
        });
        of_folder.filter_map(|job| job.title).next_back()
    };
    Bots::open(
        &rho_other_agents::paths::daemon_state_dir(rho_home),
        rho_home,
        Arc::new(UntrackedCredentialStore),
        Box::new(lead_name),
        rho_bot::DiscordApi {
            hosts: rho_gateways::discord::Hosts::discord(),
            upgrade: rho_sessions::web_client::upgrade_builder,
            version: env!("RHO_APP_VERSION"),
        },
        crate::app::bot_links::identity,
        rho_sessions::app::unix_ms,
    )
}

/// `engine`'s session as one of the bot, if it is one.
pub(super) fn session_of(engine: &Engine) -> Option<BotSession> {
    engine.as_rho()?.bot().cloned()
}

/// The shortest cache lifetime `engine`'s session is compacted under when
/// it is quiet; `None` for one that isn't. One of the bot lasts,
/// so it is under each lifetime Rho knows.
pub(super) fn quiet_lifetime(engine: &Engine) -> Option<Duration> {
    let runtime = engine.as_rho()?;
    match runtime.bot() {
        Some(_) => Some(Duration::ZERO),
        None => runtime
            .agent_compacts_when_quiet()
            .then_some(AGENT_LIFETIME),
    }
}

pub(super) enum ChatInput<'a> {
    OwnerPrompt(Option<&'a wire::PromptAbout>),
    Other,
}

impl LoadedSession {
    /// Refuses every turn of a session of the bot whose place another took.
    pub(super) fn check_bot_place(&self) -> Result<(), RpcError> {
        match &self.bot {
            Some(bot) if !bot.is_current() => Err(RpcError::new(
                ErrorCode::InvalidParams,
                "This session is no longer the bot's. It can only be read.",
            )),
            _ => Ok(()),
        }
    }

    /// The session, if it answers in a channel of the bot, which limits it.
    pub(super) fn channel(&self) -> Option<&ChannelSession> {
        self.bot.as_ref()?.channel()
    }

    /// Has a turn on `runtime` that `asker` asked for hold to its place as it
    /// is now, if the session is one of the bot.
    pub(super) fn bot_turn_began(
        &self,
        runtime: &mut SessionRuntime,
        asker: Asker,
        input: ChatInput<'_>,
    ) -> anyhow::Result<()> {
        let Some(bot) = &self.bot else {
            return Ok(());
        };
        self.check_channel_model(&runtime.current_model().provider)
            .map_err(anyhow::Error::msg)?;
        bot.turn_began(asker);
        if let BotSession::Chat(chat) = bot {
            // A click or a resumed turn can be the person's without carrying
            // a message to react to. A pending click also needs an answer
            // when the only prompt is a reaction.
            match input {
                ChatInput::OwnerPrompt(about) => chat.owner_prompt(about),
                ChatInput::Other => {
                    if self.jobs.prompted_by(&self.job) == Some(wire::PromptedBy::Person) {
                        chat.owner_joined();
                    }
                }
            }
            if self
                .background
                .surfaces()
                .is_some_and(|surfaces| surfaces.has_action())
            {
                chat.owner_joined();
            }
        }
        let text = bot.turn_text(runtime.seen_files(), channel_shell::TOOL_NAME);
        runtime.set_host_prompt(HostPrompt {
            mode: HostPromptMode::Append,
            text,
        })
    }
}

impl Opening {
    /// Where the session this opens talks, if it is the bot's. A subagent of
    /// the private chat works in the chat's folder and is none; whatever is
    /// in a channel's is held to what the channel may.
    pub(super) fn bot_address(
        &self,
        rho_home: &Path,
    ) -> anyhow::Result<Option<(BotRoot, BotPlace)>> {
        let place = bot_address(self.cwd(), rho_home);
        let is_subagent = match self {
            Self::Saved(stored) => stored.origin()? == Some(SessionOrigin::Subagent),
            Self::New { .. } | Self::Fork(_) => false,
        };
        Ok(place.filter(|(_, place)| *place != BotPlace::Chat || !is_subagent))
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

    pub(in crate::app::daemon_host) fn bots(&self) -> &BotRegistry {
        &self.bots
    }

    /// Whether `folder` is the private chat's.
    pub(in crate::app::daemon_host) fn is_chat_folder(&self, folder: &Path) -> bool {
        bot_place(folder, &self.rho_home) == Some(BotPlace::Chat)
    }

    /// The folder session `id` works in; `SessionNotFound` for none here.
    pub(in crate::app::daemon_host) async fn folder_of(
        &self,
        id: &wire::SessionId,
    ) -> Result<PathBuf, RpcError> {
        let id = parse_session(id)?;
        let loaded = self.loaded().get(&id).cloned();
        match loaded {
            Some(session) => Ok(session.workspace.clone()),
            None => saved_workspace(&id).await,
        }
    }

    /// The session of the bot that talks in `place`, loaded: the one that
    /// did, or a new one, if that is gone or gives its place to another.
    /// `presence` says who sees what hooks it misses as it opens; in a
    /// channel's, nobody ever does (see `open_session`).
    pub(super) async fn bot_session(
        &self,
        bot: &Bots,
        place: BotPlace,
        presence: Presence,
    ) -> Result<Arc<LoadedSession>, RpcError> {
        self.refuse_when_stopping()?;
        // Before the lock: a login shell may be slow.
        let environment = self.login.environment().await;
        let setup = SessionSetup {
            idle_wake: IdleWake::Turn,
            ..SessionSetup::default()
        };
        let (setup, mode) = match place {
            BotPlace::Chat => {
                let setup = SessionSetup {
                    sign_in: SignIn::Later,
                    session_secret_asks: SecretAsks::Shown,
                    ..setup
                };
                (setup, None)
            }
            // What it may do is less than any mode; this one says so.
            BotPlace::Channel(_) => (setup, Some(PermissionMode::Plan)),
        };
        let _opening = bot.opening().await;
        if let Some(session) = bot.talks_in(place)? {
            let with = OpenWith {
                hooks: NO_HOOKS,
                watch: Watch::new(presence),
                ..OpenWith::under(CallerContext::ROOT, &environment, setup.clone())?
            };
            let session = wire::SessionId::new(session);
            match self.session(&session, &with, FirstTurn::Daemon).await {
                // It was deleted, or an earlier Rho never saved it.
                Err(error) if error.error_code() == Some(ErrorCode::SessionNotFound) => {}
                Ok(opened)
                    if opened.bot.as_ref().is_some_and(|owner| {
                        owner.owner().root() == bot.root() && owner.is_current()
                    }) =>
                {
                    return Ok(opened)
                }
                Ok(_) => return Err(Refused::OtherWork.into()),
                Err(error) => return Err(error),
            }
        }
        let folder = bot.folder_in(place);
        std::fs::create_dir_all(&folder)
            .map_err(|error| Refused::NotSaved(format!("{}: {error}", folder.display())))?;
        let mut query = SessionNewQuery::from(SessionNewParams {
            cwd: folder,
            environment,
            agent: Some(BOT_AGENT_ID.to_owned()),
            setup,
            parent: None,
            grant: None,
            worktree: false,
        });
        query.permission_mode = mode;
        query.unattended = presence == Presence::NobodyThere;
        // Boxed, as `open_new` is: opening keeps much on the stack.
        let opened = Box::pin(self.open_new_for(query, Opener::Bot(bot.root(), place))).await?;
        let id = parse_session(&opened.session)?;
        let session = self.loaded().get(&id).cloned().ok_or_else(stopping)?;
        // The bot's record names it from now on, so it has to be found, also
        // before anyone writes there.
        let saved = session.choice.ensure_file();
        saved.map_err(|error| Refused::NotSaved(format!("{error:#}")))?;
        bot.set_talks_in(place, &id)?;
        self.name_bot_session(bot, place, opened.session).await;
        Ok(session)
    }

    /// Saves the title of `session`, the one in `place`, as that is called
    /// now, unless it has that title.
    pub(super) async fn name_bot_session(
        &self,
        bot: &Bots,
        place: BotPlace,
        session: wire::SessionId,
    ) {
        let Ok(title) = bot.title_in(place) else {
            return;
        };
        let loaded = parse_session(&session).ok();
        let loaded = loaded.and_then(|id| self.loaded().get(&id).cloned());
        if loaded.is_some_and(|loaded| loaded.feed.title().as_ref() == Some(&title)) {
            return;
        }
        if let Err(error) = self.rename(SessionRenameParams { session, title }).await {
            tracing::debug!(target: "rho_coding_agent::app::daemon_host::sessions::bot", ?place, %error, "could not name a session of the bot");
        }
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

    /// Keeps the bot connected, its channels answered and what it asks
    /// open, and deletes what was removed of it, until the daemon starts stopping.
    pub(in crate::app::daemon_host) async fn run_bot(self: &Arc<Self>) {
        let mut changes = self.bots.subscribe();
        let mut tasks = tokio::task::JoinSet::new();
        let mut running = std::collections::HashMap::new();
        while !self.stopping.is_cancelled() {
            let bots: std::collections::HashMap<_, _> = self
                .bots
                .all()
                .into_iter()
                .map(|bot| (bot.root(), bot))
                .collect();
            running.retain(|root, task: &mut tokio::task::AbortHandle| {
                let present = bots.contains_key(root);
                if !present {
                    task.abort();
                }
                present && !task.is_finished()
            });
            for (root, bot) in bots {
                running.entry(root).or_insert_with(|| {
                    let sessions = Arc::clone(self);
                    tasks.spawn(async move { sessions.serve_bot(&bot).await })
                });
            }
            tokio::select! {
                () = self.stopping.cancelled() => break,
                _ = changes.changed() => {},
                Some(result) = tasks.join_next() => {
                    if let Some(error) = result.err().filter(|error| !error.is_cancelled()) {
                        tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::bot", %error, "bot services stopped");
                    }
                }
            }
        }
        while tasks.join_next().await.is_some() {}
    }

    async fn serve_bot(self: &Arc<Self>, bot: &Bots) {
        tokio::join!(
            bot.run(self.stopping.cancelled()),
            self.answer_channels(bot),
            self.show_bot_approvals(bot),
            self.follow_works(bot),
            self.finish_removals(bot),
        );
    }
}

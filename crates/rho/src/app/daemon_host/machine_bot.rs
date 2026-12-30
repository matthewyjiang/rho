//! `rho/bot/*`, answered by the machine's bot (`rho_bot`).

use std::sync::Arc;

use rho_protocol::{
    BotAddParams, BotChangeResponse, BotChannelCanReadParams, BotChannelLeadParams,
    BotChannelLeadResponse, BotChannelLevelParams, BotChannelOpenResponse, BotChannelParams,
    BotChannelWritersResponse, BotChannelsParams, BotChannelsResponse, BotDiscordAddParams,
    BotDiscordRemoveParams, BotEntry, BotGetParams, BotId, BotOpenParams, BotOpenResponse,
    BotRemoval, BotRemovalParams, BotRemoveParams, BotService, BotSetParams, BotSetResponse,
    BotState, BotWatch, ErrorCode, RpcError,
};

use super::machine::Machine;
use rho_bot::{id, BotRegistry, Bots, Part, Refused};

fn target(bots: &BotRegistry, id: Option<BotId>) -> Result<Bots, Refused> {
    let Some(id) = id else {
        return bots.single().cloned();
    };
    let parsed = rho_bot::canonical_id(id.as_str()).map_err(|_| Refused::UnknownBot)?;
    bots.get(parsed)
}

fn entry(bot: &Bots, state: BotState) -> BotEntry {
    BotEntry::new(
        BotId::new(bot.id().to_string()),
        state.bot,
        state.removal_waits,
    )
}

fn added(bot: &Bots, state: BotState, legacy: bool) -> BotState {
    let mut answer = if legacy {
        state.clone()
    } else {
        BotState::default()
    };
    answer.bots.push(entry(bot, state));
    answer
}

// A change between enumerating and reading the handles can make two bots
// look like one. Never offer that singleton to an unqualified command.
async fn roster(
    bots: &BotRegistry,
    changes: &mut tokio::sync::watch::Receiver<()>,
) -> Result<BotState, Refused> {
    loop {
        changes.borrow_and_update();
        let snapshot = snapshot(bots)?;
        if !changes.has_changed().unwrap_or(false) {
            return Ok(snapshot);
        }
        tokio::task::yield_now().await;
    }
}

fn snapshot(bots: &BotRegistry) -> Result<BotState, Refused> {
    let mut answer = BotState::default();
    for bot in bots.all() {
        let snapshot = bot.follow()?;
        let state = snapshot.borrow();
        if state.bot.is_some() || state.removal_waits.is_some() {
            answer.bots.push(entry(&bot, BotState::clone(&state)));
        }
    }
    // Never project a surviving namesake to a client that knew the first bot.
    match bots.single() {
        Ok(_) => {
            if let [only] = answer.bots.as_slice() {
                answer.bot.clone_from(&only.bot);
                answer.removal_waits.clone_from(&only.removal_waits);
            }
        }
        Err(Refused::ChooseBot) => {}
        Err(error) => return Err(error),
    }
    Ok(answer)
}

impl BotService for Machine {
    async fn get(&self, _: BotGetParams) -> Result<BotWatch, RpcError> {
        let bots = self.sessions()?.bots().clone();
        let mut changes = bots.subscribe();
        let (sender, receiver) =
            tokio::sync::watch::channel(Arc::new(roster(&bots, &mut changes).await?));
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = sender.closed() => break,
                    changed = changes.changed() => {
                        if changed.is_err() { break; }
                        let Ok(next) = roster(&bots, &mut changes).await else { break; };
                        sender.send_replace(Arc::new(next));
                    }
                }
            }
        });
        Ok(BotWatch::new(receiver))
    }

    async fn add(&self, params: BotAddParams) -> Result<BotState, RpcError> {
        let bot = self
            .sessions()?
            .bots()
            .create(&params.name, params.face, params.additional)?;
        let legacy = !params.additional;
        Ok(added(&bot, bot.shown(), legacy))
    }

    async fn set(&self, params: BotSetParams) -> Result<BotSetResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), params.bot_id)?;
        bot.set(params.name.as_deref(), params.face, params.place)?;
        // Moving the bot leaves its chat's title as the person has it.
        if params.name.is_some() {
            sessions.name_bot_chat(&bot).await;
        }
        Ok(BotSetResponse::default())
    }

    async fn open(&self, params: BotOpenParams) -> Result<BotOpenResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), params.bot_id)?;
        let session = sessions.open_bot_chat(&bot).await?;
        Ok(BotOpenResponse::new(session, bot.chat_folder()))
    }

    async fn add_discord(&self, params: BotDiscordAddParams) -> Result<BotState, RpcError> {
        let sessions = self.sessions()?;
        let bots = sessions.bots();
        let legacy = !params.create_only && params.bot_id.is_none();
        if params.create_only || (legacy && bots.single()?.shown().bot.is_none()) {
            let bot = bots.create_discord(&params.token).await?;
            return Ok(added(&bot, bot.shown(), legacy));
        }
        let bot = target(bots, params.bot_id)?;
        let state = bot.add_discord(&params.token).await?;
        Ok(added(&bot, state, legacy))
    }

    async fn removal(&self, params: BotRemovalParams) -> Result<BotRemoval, RpcError> {
        let part = Part::try_from(&params.part)?;
        Ok(target(self.sessions()?.bots(), params.bot_id)?
            .would_remove(part)
            .await?)
    }

    async fn remove_discord(
        &self,
        params: BotDiscordRemoveParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        sessions
            .remove_of_bot(&target(sessions.bots(), params.bot_id)?, Part::Discord)
            .await?;
        Ok(BotChangeResponse::default())
    }

    async fn remove(&self, params: BotRemoveParams) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        sessions
            .remove_of_bot(&target(sessions.bots(), params.bot_id)?, Part::Whole)
            .await?;
        Ok(BotChangeResponse::default())
    }

    async fn channels(&self, params: BotChannelsParams) -> Result<BotChannelsResponse, RpcError> {
        let sessions = self.sessions()?;
        let channels = sessions
            .answer_on_bot(target(sessions.bots(), params.bot_id)?.channels())
            .await?;
        Ok(BotChannelsResponse::new(channels))
    }

    async fn add_channel(&self, params: BotChannelParams) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), params.bot_id)?;
        let adding = bot.add_channel(id(&params.channel)?);
        sessions.answer_on_bot(adding).await?;
        Ok(BotChangeResponse::default())
    }

    async fn remove_channel(
        &self,
        params: BotChannelParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let part = Part::Channel(id(&params.channel)?);
        let sessions = self.sessions()?;
        sessions
            .remove_of_bot(&target(sessions.bots(), params.bot_id)?, part)
            .await?;
        Ok(BotChangeResponse::default())
    }

    async fn open_channel(
        &self,
        params: BotChannelParams,
    ) -> Result<BotChannelOpenResponse, RpcError> {
        let sessions = self.sessions()?;
        let session = sessions
            .open_bot_channel(
                &target(sessions.bots(), params.bot_id)?,
                id(&params.channel)?,
            )
            .await?;
        Ok(BotChannelOpenResponse::new(session))
    }

    async fn writers(
        &self,
        params: BotChannelParams,
    ) -> Result<BotChannelWritersResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), params.bot_id)?;
        let reading = bot.writers(id(&params.channel)?);
        let accounts = sessions.answer_on_bot(reading).await?;
        Ok(BotChannelWritersResponse::new(accounts))
    }

    async fn channel_lead(
        &self,
        params: BotChannelLeadParams,
    ) -> Result<BotChannelLeadResponse, RpcError> {
        self.sessions()?.channel_lead(params).await
    }

    async fn set_level(
        &self,
        params: BotChannelLevelParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), params.bot_id)?;
        let (channel, account) = (id(&params.channel)?, id(&params.account)?);
        let setting = bot.set_level(channel, account, params.level);
        sessions.answer_on_bot(setting).await?;
        Ok(BotChangeResponse::default())
    }

    async fn set_work_approval(
        &self,
        params: rho_protocol::BotChannelWorkApprovalParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), Some(params.bot_id))?;
        bot.set_work_approval(id(&params.channel)?, &params.revision, params.required)?;
        Ok(BotChangeResponse::default())
    }

    async fn set_post_approval(
        &self,
        params: rho_protocol::BotChannelWorkApprovalParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), Some(params.bot_id))?;
        bot.set_post_approval(id(&params.channel)?, &params.revision, params.required)?;
        Ok(BotChangeResponse::default())
    }

    async fn set_default_mode(
        &self,
        params: rho_protocol::BotChannelDefaultModeParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), Some(params.bot_id))?;
        bot.set_default_mode(id(&params.channel)?, params.mode)?;
        Ok(BotChangeResponse::default())
    }

    async fn set_web_access(
        &self,
        params: rho_protocol::BotChannelWebAccessParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), Some(params.bot_id))?;
        bot.set_web_access(id(&params.channel)?, params.allowed)?;
        Ok(BotChangeResponse::default())
    }

    async fn set_shell_access(
        &self,
        params: rho_protocol::BotChannelShellAccessParams,
    ) -> Result<rho_protocol::BotChannelShellAccessResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), Some(params.bot_id))?;
        let channel = id(&params.channel)?;
        if params.allowed == Some(false) {
            bot.take_shell_access(channel)?;
        }
        let link = bot.shell_link(channel)?;
        let unavailable = rho_tools::sandbox::unavailable().await;
        if params.allowed == Some(true) {
            if let Some(why) = unavailable {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("this machine can't run the bot's commands in a sandbox: {why}"),
                ));
            }
            bot.allow_shell_access(channel, &link)?;
        }
        Ok(rho_protocol::BotChannelShellAccessResponse::new(
            unavailable,
        ))
    }

    async fn set_can_read(
        &self,
        params: BotChannelCanReadParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = target(sessions.bots(), params.bot_id)?;
        let channel = id(&params.channel)?;
        match &params.machine {
            None => bot.set_can_read(channel, &params.path, params.allowed)?,
            Some(machine) => {
                let setting = bot.set_can_read_there(
                    channel,
                    machine,
                    &params.path,
                    params.allowed,
                    crate::app::bot_links::ask::<rho_protocol::methods::BotLinkedFolderAsked>,
                );
                setting.await?;
            }
        }
        Ok(BotChangeResponse::default())
    }
}

impl super::sessions::Sessions {
    pub(super) async fn channel_lead(
        &self,
        params: BotChannelLeadParams,
    ) -> Result<BotChannelLeadResponse, RpcError> {
        let lead = match params {
            BotChannelLeadParams::Status { bot_id, channel } => {
                target(self.bots(), Some(bot_id))?.lead(id(&channel)?)?
            }
            BotChannelLeadParams::Set {
                bot_id,
                channel,
                session,
            } => {
                let bot = target(self.bots(), Some(bot_id))?;
                let channel = id(&channel)?;
                self.check_lead(&session).await?;
                bot.set_lead(channel, Some(session.clone()))?;
                Some(session)
            }
            BotChannelLeadParams::Remove { bot_id, channel } => {
                let bot = target(self.bots(), Some(bot_id))?;
                bot.set_lead(id(&channel)?, /*lead*/ None)?;
                None
            }
            _ => {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "unknown lead action",
                ))
            }
        };
        Ok(BotChannelLeadResponse::new(lead))
    }
}

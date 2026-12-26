//! `rho/bot/*`, answered by the machine's bot (`crate::app::bot`).

use rho_protocol::{
    BotAddParams, BotChangeResponse, BotChannelCanReadParams, BotChannelLevelParams,
    BotChannelOpenResponse, BotChannelParams, BotChannelWritersResponse, BotChannelsParams,
    BotChannelsResponse, BotDiscordAddParams, BotDiscordRemoveParams, BotGetParams, BotOpenParams,
    BotOpenResponse, BotRemoval, BotRemovalParams, BotRemoveParams, BotService, BotSetParams,
    BotSetResponse, BotState, BotWatch, RpcError,
};

use super::machine::Machine;
use crate::app::bot::{id, Part};

impl BotService for Machine {
    async fn get(&self, _: BotGetParams) -> Result<BotWatch, RpcError> {
        Ok(BotWatch::new(self.sessions()?.bots().single()?.follow()?))
    }

    async fn add(&self, params: BotAddParams) -> Result<BotState, RpcError> {
        let bot =
            self.sessions()?
                .bots()
                .create(&params.name, params.face, /*additional*/ false)?;
        Ok(bot.shown())
    }

    async fn set(&self, params: BotSetParams) -> Result<BotSetResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = sessions.bots().single()?;
        bot.set(params.name.as_deref(), params.face)?;
        sessions.name_bot_chat(bot).await;
        Ok(BotSetResponse::default())
    }

    async fn open(&self, _: BotOpenParams) -> Result<BotOpenResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = sessions.bots().single()?;
        let session = sessions.open_bot_chat(bot).await?;
        Ok(BotOpenResponse::new(session, bot.chat_folder()))
    }

    async fn add_discord(&self, params: BotDiscordAddParams) -> Result<BotState, RpcError> {
        let sessions = self.sessions()?;
        let bots = sessions.bots();
        let bot = bots.single()?;
        if bot.shown().bot.is_none() {
            return Ok(bots.create_discord(&params.token).await?.shown());
        }
        Ok(bot.add_discord(&params.token).await?)
    }

    async fn removal(&self, params: BotRemovalParams) -> Result<BotRemoval, RpcError> {
        let part = Part::try_from(&params.part)?;
        Ok(self.sessions()?.bots().single()?.would_remove(part).await?)
    }

    async fn remove_discord(
        &self,
        _: BotDiscordRemoveParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        sessions
            .remove_of_bot(sessions.bots().single()?, Part::Discord)
            .await?;
        Ok(BotChangeResponse::default())
    }

    async fn remove(&self, _: BotRemoveParams) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        sessions
            .remove_of_bot(sessions.bots().single()?, Part::Whole)
            .await?;
        Ok(BotChangeResponse::default())
    }

    async fn channels(&self, _: BotChannelsParams) -> Result<BotChannelsResponse, RpcError> {
        let sessions = self.sessions()?;
        let channels = sessions
            .answer_on_bot(sessions.bots().single()?.channels())
            .await?;
        Ok(BotChannelsResponse::new(channels))
    }

    async fn add_channel(&self, params: BotChannelParams) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let adding = sessions.bots().single()?.add_channel(id(&params.channel)?);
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
            .remove_of_bot(sessions.bots().single()?, part)
            .await?;
        Ok(BotChangeResponse::default())
    }

    async fn open_channel(
        &self,
        params: BotChannelParams,
    ) -> Result<BotChannelOpenResponse, RpcError> {
        let sessions = self.sessions()?;
        let session = sessions
            .open_bot_channel(sessions.bots().single()?, id(&params.channel)?)
            .await?;
        Ok(BotChannelOpenResponse::new(session))
    }

    async fn writers(
        &self,
        params: BotChannelParams,
    ) -> Result<BotChannelWritersResponse, RpcError> {
        let sessions = self.sessions()?;
        let reading = sessions.bots().single()?.writers(id(&params.channel)?);
        let accounts = sessions.answer_on_bot(reading).await?;
        Ok(BotChannelWritersResponse::new(accounts))
    }

    async fn set_level(
        &self,
        params: BotChannelLevelParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = sessions.bots().single()?;
        let (channel, account) = (id(&params.channel)?, id(&params.account)?);
        let setting = bot.set_level(channel, account, params.level);
        sessions.answer_on_bot(setting).await?;
        Ok(BotChangeResponse::default())
    }

    async fn set_can_read(
        &self,
        params: BotChannelCanReadParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = sessions.bots().single()?;
        let channel = id(&params.channel)?;
        match &params.machine {
            None => bot.set_can_read(channel, &params.path, params.allowed)?,
            Some(machine) => {
                let setting =
                    bot.set_can_read_there(channel, machine, &params.path, params.allowed);
                setting.await?;
            }
        }
        Ok(BotChangeResponse::default())
    }
}

//! `rho/bot/*`, answered by the machine's bot (`crate::app::bot`).

use rho_protocol::{
    BotAddParams, BotChangeResponse, BotChannelCanReadParams, BotChannelLeadParams,
    BotChannelLeadResponse, BotChannelLevelParams, BotChannelOpenResponse, BotChannelParams,
    BotChannelWritersResponse, BotChannelsParams, BotChannelsResponse, BotDiscordAddParams,
    BotDiscordRemoveParams, BotGetParams, BotOpenParams, BotOpenResponse, BotRemoval,
    BotRemovalParams, BotRemoveParams, BotService, BotSetParams, BotSetResponse, BotState,
    BotWatch, ErrorCode, RpcError,
};

use super::machine::Machine;
use crate::app::bot::{id, Part};

impl BotService for Machine {
    async fn get(&self, _: BotGetParams) -> Result<BotWatch, RpcError> {
        Ok(BotWatch::new(self.sessions()?.bot().follow()?))
    }

    async fn add(&self, params: BotAddParams) -> Result<BotState, RpcError> {
        Ok(self.sessions()?.bot().add(&params.name, params.face)?)
    }

    async fn set(&self, params: BotSetParams) -> Result<BotSetResponse, RpcError> {
        let sessions = self.sessions()?;
        sessions.bot().set(params.name.as_deref(), params.face)?;
        sessions.name_bot_chat().await;
        Ok(BotSetResponse::default())
    }

    async fn open(&self, _: BotOpenParams) -> Result<BotOpenResponse, RpcError> {
        let sessions = self.sessions()?;
        let session = sessions.open_bot_chat().await?;
        Ok(BotOpenResponse::new(session, sessions.bot().chat_folder()))
    }

    async fn add_discord(&self, params: BotDiscordAddParams) -> Result<BotState, RpcError> {
        Ok(self.sessions()?.bot().add_discord(&params.token).await?)
    }

    async fn removal(&self, params: BotRemovalParams) -> Result<BotRemoval, RpcError> {
        let part = Part::try_from(&params.part)?;
        Ok(self.sessions()?.bot().would_remove(part).await?)
    }

    async fn remove_discord(
        &self,
        _: BotDiscordRemoveParams,
    ) -> Result<BotChangeResponse, RpcError> {
        self.sessions()?.remove_of_bot(Part::Discord).await?;
        Ok(BotChangeResponse::default())
    }

    async fn remove(&self, _: BotRemoveParams) -> Result<BotChangeResponse, RpcError> {
        self.sessions()?.remove_of_bot(Part::Whole).await?;
        Ok(BotChangeResponse::default())
    }

    async fn channels(&self, _: BotChannelsParams) -> Result<BotChannelsResponse, RpcError> {
        let sessions = self.sessions()?;
        let channels = sessions.answer_on_bot(sessions.bot().channels()).await?;
        Ok(BotChannelsResponse::new(channels))
    }

    async fn add_channel(&self, params: BotChannelParams) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let adding = sessions.bot().add_channel(id(&params.channel)?);
        sessions.answer_on_bot(adding).await?;
        Ok(BotChangeResponse::default())
    }

    async fn remove_channel(
        &self,
        params: BotChannelParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let part = Part::Channel(id(&params.channel)?);
        self.sessions()?.remove_of_bot(part).await?;
        Ok(BotChangeResponse::default())
    }

    async fn open_channel(
        &self,
        params: BotChannelParams,
    ) -> Result<BotChannelOpenResponse, RpcError> {
        let sessions = self.sessions()?;
        let session = sessions.open_bot_channel(id(&params.channel)?).await?;
        Ok(BotChannelOpenResponse::new(session))
    }

    async fn writers(
        &self,
        params: BotChannelParams,
    ) -> Result<BotChannelWritersResponse, RpcError> {
        let sessions = self.sessions()?;
        let reading = sessions.bot().writers(id(&params.channel)?);
        let accounts = sessions.answer_on_bot(reading).await?;
        Ok(BotChannelWritersResponse::new(accounts))
    }

    async fn channel_lead(
        &self,
        params: BotChannelLeadParams,
    ) -> Result<BotChannelLeadResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = sessions.bot();
        let lead = match params {
            BotChannelLeadParams::Status { channel } => bot.lead(id(&channel)?)?,
            BotChannelLeadParams::Set { channel, session } => {
                let channel = id(&channel)?;
                sessions.check_lead(&session).await?;
                bot.set_lead(channel, Some(session.clone()))?;
                Some(session)
            }
            BotChannelLeadParams::Remove { channel } => {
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

    async fn set_level(
        &self,
        params: BotChannelLevelParams,
    ) -> Result<BotChangeResponse, RpcError> {
        let sessions = self.sessions()?;
        let bot = sessions.bot();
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
        let bot = sessions.bot();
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

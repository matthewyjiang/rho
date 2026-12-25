//! `rho/bot/*`: the [`BotService`] that answers them, which
//! [`crate::HostService::bot`] hands out.

use std::{future::Future, sync::Arc};

use serde_json::Value;
use tokio::sync::watch;

use crate::methods::*;
use crate::{
    server_calls::{answer, Answer},
    server_codec::{decode_params, unsupported},
    ErrorCode, RpcError,
};

/// The machine's bot, published whole each time it changes.
/// [`BotService::get`] returns one; the connection answers with its current
/// state, then sends each later one that differs as a `rho/bot/changed`
/// notification.
pub struct BotWatch(pub(crate) watch::Receiver<Arc<BotState>>);

impl BotWatch {
    pub fn new(receiver: watch::Receiver<Arc<BotState>>) -> Self {
        Self(receiver)
    }
}

/// Keeps the machine's bot and its connection. Each method answers
/// [`crate::ErrorCode::MethodNotFound`] unless overridden; a daemon that
/// serves them all names [`DaemonFeature::Bot`].
pub trait BotService: Send + Sync {
    /// Answers `rho/bot/get`, and tells of later changes.
    fn get(&self, params: BotGetParams) -> impl Future<Output = Result<BotWatch, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_GET)
    }

    /// Handles `rho/bot/discord/add`: answers once Discord took the token.
    fn add_discord(
        &self,
        params: BotDiscordAddParams,
    ) -> impl Future<Output = Result<BotState, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_DISCORD_ADD)
    }

    /// Handles `rho/bot/remove`.
    fn remove(
        &self,
        params: BotRemoveParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_REMOVE)
    }

    /// Handles `rho/bot/channels`.
    fn channels(
        &self,
        params: BotChannelsParams,
    ) -> impl Future<Output = Result<BotChannelsResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNELS)
    }

    /// Handles `rho/bot/channel/add`.
    fn add_channel(
        &self,
        params: BotChannelParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_ADD)
    }

    /// Handles `rho/bot/channel/open`.
    fn open_channel(
        &self,
        params: BotChannelParams,
    ) -> impl Future<Output = Result<BotChannelOpenResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_OPEN)
    }

    /// Handles `rho/bot/channel/remove`.
    fn remove_channel(
        &self,
        params: BotChannelParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_REMOVE)
    }

    /// Handles `rho/bot/channel/writers`.
    fn writers(
        &self,
        params: BotChannelParams,
    ) -> impl Future<Output = Result<BotChannelWritersResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_WRITERS)
    }

    /// Handles `rho/bot/channel/level`.
    fn set_level(
        &self,
        params: BotChannelLevelParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_LEVEL)
    }

    /// Handles `rho/bot/channel/can_read`.
    fn set_can_read(
        &self,
        params: BotChannelCanReadParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_CAN_READ)
    }
}

/// A `rho/bot/*` request, other than `rho/bot/get`, whose params decoded.
pub(crate) enum BotCall {
    DiscordAdd(BotDiscordAddParams),
    Remove(BotRemoveParams),
    Channels(BotChannelsParams),
    ChannelAdd(BotChannelParams),
    ChannelOpen(BotChannelParams),
    ChannelRemove(BotChannelParams),
    ChannelWriters(BotChannelParams),
    ChannelLevel(BotChannelLevelParams),
    ChannelCanRead(BotChannelCanReadParams),
}

impl BotCall {
    /// What the name of each of its methods starts with.
    pub(crate) const PREFIX: &str = "rho/bot/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one the protocol does not define.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            BOT_DISCORD_ADD => decode_params::<BotDiscordAdd>(params).map(Self::DiscordAdd),
            BOT_REMOVE => decode_params::<BotRemove>(params).map(Self::Remove),
            BOT_CHANNELS => decode_params::<BotChannels>(params).map(Self::Channels),
            BOT_CHANNEL_ADD => decode_params::<BotChannelAdd>(params).map(Self::ChannelAdd),
            BOT_CHANNEL_OPEN => decode_params::<BotChannelOpen>(params).map(Self::ChannelOpen),
            BOT_CHANNEL_REMOVE => {
                decode_params::<BotChannelRemove>(params).map(Self::ChannelRemove)
            }
            BOT_CHANNEL_WRITERS => {
                decode_params::<BotChannelWriters>(params).map(Self::ChannelWriters)
            }
            BOT_CHANNEL_LEVEL => {
                decode_params::<BotChannelSetLevel>(params).map(Self::ChannelLevel)
            }
            BOT_CHANNEL_CAN_READ => {
                decode_params::<BotChannelCanRead>(params).map(Self::ChannelCanRead)
            }
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// The [`Answer`] to the call.
    pub(crate) fn run(self, service: &impl BotService) -> Answer<'_> {
        match self {
            Self::DiscordAdd(params) => answer::<BotDiscordAdd, _>(|| service.add_discord(params)),
            Self::Remove(params) => answer::<BotRemove, _>(|| service.remove(params)),
            Self::Channels(params) => answer::<BotChannels, _>(|| service.channels(params)),
            Self::ChannelAdd(params) => answer::<BotChannelAdd, _>(|| service.add_channel(params)),
            Self::ChannelOpen(params) => {
                answer::<BotChannelOpen, _>(|| service.open_channel(params))
            }
            Self::ChannelRemove(params) => {
                answer::<BotChannelRemove, _>(|| service.remove_channel(params))
            }
            Self::ChannelWriters(params) => {
                answer::<BotChannelWriters, _>(|| service.writers(params))
            }
            Self::ChannelLevel(params) => {
                answer::<BotChannelSetLevel, _>(|| service.set_level(params))
            }
            Self::ChannelCanRead(params) => {
                answer::<BotChannelCanRead, _>(|| service.set_can_read(params))
            }
        }
    }
}

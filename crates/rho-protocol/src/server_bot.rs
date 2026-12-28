//! `rho/bot/*`: the [`BotService`] that answers them, which
//! [`crate::HostService::bot`] hands out.

use std::{future::Future, sync::Arc};

use serde_json::Value;
use tokio::sync::watch;

use crate::methods::*;
use crate::{
    server_calls::{answer, refuse, Answer},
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

    /// Handles `rho/bot/add`.
    fn add(&self, params: BotAddParams) -> impl Future<Output = Result<BotState, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_ADD)
    }

    /// Handles `rho/bot/set`.
    fn set(
        &self,
        params: BotSetParams,
    ) -> impl Future<Output = Result<BotSetResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_SET)
    }

    /// Handles `rho/bot/open`.
    fn open(
        &self,
        params: BotOpenParams,
    ) -> impl Future<Output = Result<BotOpenResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_OPEN)
    }

    /// Handles `rho/bot/discord/add`: answers once Discord took the token.
    fn add_discord(
        &self,
        params: BotDiscordAddParams,
    ) -> impl Future<Output = Result<BotState, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_DISCORD_ADD)
    }

    /// Handles `rho/bot/removal`, and deletes nothing.
    fn removal(
        &self,
        params: BotRemovalParams,
    ) -> impl Future<Output = Result<BotRemoval, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_REMOVAL)
    }

    /// Handles `rho/bot/discord/remove`.
    fn remove_discord(
        &self,
        params: BotDiscordRemoveParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_DISCORD_REMOVE)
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

    /// Handles `rho/bot/channel/lead`.
    fn channel_lead(
        &self,
        params: BotChannelLeadParams,
    ) -> impl Future<Output = Result<BotChannelLeadResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_LEAD)
    }

    /// Handles `rho/bot/channel/level`.
    fn set_level(
        &self,
        params: BotChannelLevelParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_LEVEL)
    }

    /// Handles `rho/bot/channel/work_approval`.
    fn set_work_approval(
        &self,
        params: BotChannelWorkApprovalParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_WORK_APPROVAL)
    }

    /// Handles `rho/bot/channel/post_approval`.
    fn set_post_approval(
        &self,
        params: BotChannelWorkApprovalParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_POST_APPROVAL)
    }

    /// Handles `rho/bot/channel/default_mode`.
    fn set_default_mode(
        &self,
        params: BotChannelDefaultModeParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_DEFAULT_MODE)
    }

    /// Handles `rho/bot/channel/shell_access`.
    fn set_shell_access(
        &self,
        params: BotChannelShellAccessParams,
    ) -> impl Future<Output = Result<BotChannelShellAccessResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_SHELL_ACCESS)
    }

    /// Handles `rho/bot/channel/web_access`.
    fn set_web_access(
        &self,
        params: BotChannelWebAccessParams,
    ) -> impl Future<Output = Result<BotChangeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BOT_CHANNEL_WEB_ACCESS)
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
    Add(BotAddParams),
    Set(BotSetParams),
    Open(BotOpenParams),
    DiscordAdd(BotDiscordAddParams),
    Removal(BotRemovalParams),
    DiscordRemove(BotDiscordRemoveParams),
    Remove(BotRemoveParams),
    Channels(BotChannelsParams),
    ChannelAdd(BotChannelParams),
    ChannelOpen(BotChannelParams),
    ChannelRemove(BotChannelParams),
    ChannelWriters(BotChannelParams),
    ChannelLead(BotChannelLeadParams),
    ChannelLevel(BotChannelLevelParams),
    ChannelWorkApproval(BotChannelWorkApprovalParams),
    ChannelPostApproval(BotChannelWorkApprovalParams),
    ChannelDefaultMode(BotChannelDefaultModeParams),
    ChannelShellAccess(BotChannelShellAccessParams),
    ChannelWebAccess(BotChannelWebAccessParams),
    ChannelCanRead(BotChannelCanReadParams),
    /// A linked machine's, which [`crate::LinkedService`] answers.
    LinkedFolder(BotLinkedFolderParams),
    /// As [`Self::LinkedFolder`].
    LinkedRead(BotLinkedReadParams),
}

impl BotCall {
    /// What the name of each of its methods starts with.
    pub(crate) const PREFIX: &str = "rho/bot/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one the protocol does not define.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            BOT_ADD => decode_params::<BotAdd>(params).map(Self::Add),
            BOT_SET => decode_params::<BotSet>(params).map(Self::Set),
            BOT_OPEN => decode_params::<BotOpen>(params).map(Self::Open),
            BOT_DISCORD_ADD => {
                let params = decode_params::<BotDiscordAdd>(params)?;
                if params.create_only && params.bot_id.is_some() {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "choose either create_only or bot_id, not both",
                    ));
                }
                Ok(Self::DiscordAdd(params))
            }
            BOT_REMOVAL => decode_params::<BotRemovalRead>(params).map(Self::Removal),
            BOT_DISCORD_REMOVE => {
                decode_params::<BotDiscordRemove>(params).map(Self::DiscordRemove)
            }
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
            BOT_CHANNEL_LEAD => decode_params::<BotChannelLead>(params).map(Self::ChannelLead),
            BOT_CHANNEL_LEVEL => {
                decode_params::<BotChannelSetLevel>(params).map(Self::ChannelLevel)
            }
            BOT_CHANNEL_WORK_APPROVAL => {
                decode_params::<BotChannelSetWorkApproval>(params).map(Self::ChannelWorkApproval)
            }
            BOT_CHANNEL_POST_APPROVAL => {
                decode_params::<BotChannelSetPostApproval>(params).map(Self::ChannelPostApproval)
            }
            BOT_CHANNEL_DEFAULT_MODE => {
                decode_params::<BotChannelSetDefaultMode>(params).map(Self::ChannelDefaultMode)
            }
            BOT_CHANNEL_SHELL_ACCESS => {
                decode_params::<BotChannelSetShellAccess>(params).map(Self::ChannelShellAccess)
            }
            BOT_CHANNEL_WEB_ACCESS => {
                decode_params::<BotChannelSetWebAccess>(params).map(Self::ChannelWebAccess)
            }
            BOT_CHANNEL_CAN_READ => {
                decode_params::<BotChannelCanRead>(params).map(Self::ChannelCanRead)
            }
            BOT_LINKED_FOLDER => {
                decode_params::<BotLinkedFolderAsked>(params).map(Self::LinkedFolder)
            }
            BOT_LINKED_READ => decode_params::<BotLinkedRead>(params).map(Self::LinkedRead),
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// The [`Answer`] to the call.
    pub(crate) fn run(self, service: &impl BotService) -> Answer<'_> {
        match self {
            Self::Add(params) => answer::<BotAdd, _>(|| service.add(params)),
            Self::Set(params) => answer::<BotSet, _>(|| service.set(params)),
            Self::Open(params) => answer::<BotOpen, _>(|| service.open(params)),
            Self::DiscordAdd(params) => answer::<BotDiscordAdd, _>(|| service.add_discord(params)),
            Self::Removal(params) => answer::<BotRemovalRead, _>(|| service.removal(params)),
            Self::DiscordRemove(params) => {
                answer::<BotDiscordRemove, _>(|| service.remove_discord(params))
            }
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
            Self::ChannelLead(params) => {
                answer::<BotChannelLead, _>(|| service.channel_lead(params))
            }
            Self::ChannelLevel(params) => {
                answer::<BotChannelSetLevel, _>(|| service.set_level(params))
            }
            Self::ChannelWorkApproval(params) => {
                answer::<BotChannelSetWorkApproval, _>(|| service.set_work_approval(params))
            }
            Self::ChannelPostApproval(params) => {
                answer::<BotChannelSetPostApproval, _>(|| service.set_post_approval(params))
            }
            Self::ChannelDefaultMode(params) => {
                answer::<BotChannelSetDefaultMode, _>(|| service.set_default_mode(params))
            }
            Self::ChannelShellAccess(params) => {
                answer::<BotChannelSetShellAccess, _>(|| service.set_shell_access(params))
            }
            Self::ChannelWebAccess(params) => {
                answer::<BotChannelSetWebAccess, _>(|| service.set_web_access(params))
            }
            Self::ChannelCanRead(params) => {
                answer::<BotChannelCanRead, _>(|| service.set_can_read(params))
            }
            // A linked machine's never comes here: `ServiceCall::run_linked`
            // answers it.
            Self::LinkedFolder(_) => refuse(for_linked_machines(BOT_LINKED_FOLDER)),
            Self::LinkedRead(_) => refuse(for_linked_machines(BOT_LINKED_READ)),
        }
    }
}

/// The refusal of `method` to anyone but a linked machine.
fn for_linked_machines(method: &str) -> RpcError {
    RpcError::new(
        ErrorCode::InvalidRequest,
        format!("only a linked machine's own connection calls {method}"),
    )
}

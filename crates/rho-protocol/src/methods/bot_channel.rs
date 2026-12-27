//! What the owner of a bot sets for a channel: what needs approval, the mode
//! work runs in, and web access.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{bot::*, PermissionMode};

/// Whether each new work request, or each post of the private chat to the
/// channel, needs its own private owner decision.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): rename BotWorkApproval to BotApprovalSetting and BotChannelWorkApprovalParams to BotChannelApprovalParams, now posts use them too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotWorkApproval {
    pub required: bool,
    /// Opaque, valid only for this setting, bot, channel link and preference.
    pub revision: String,
}

impl BotWorkApproval {
    pub fn new(required: bool, revision: String) -> Self {
        Self { required, revision }
    }
}

/// Params of [`BOT_CHANNEL_WORK_APPROVAL`] and [`BOT_CHANNEL_POST_APPROVAL`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelWorkApprovalParams {
    pub bot_id: BotId,
    pub channel: String,
    /// The current revision from [`BotChannel::work_approval`] or
    /// [`BotChannel::post_approval`], whichever this changes.
    pub revision: String,
    pub required: bool,
}

impl BotChannelWorkApprovalParams {
    pub fn new(bot_id: BotId, channel: String, revision: String, required: bool) -> Self {
        Self {
            bot_id,
            channel,
            revision,
            required,
        }
    }
}

/// Params of [`BOT_CHANNEL_DEFAULT_MODE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelDefaultModeParams {
    pub bot_id: BotId,
    pub channel: String,
    /// The new [`BotChannel::default_mode`]. `plan`, in which no work starts,
    /// is refused.
    pub mode: PermissionMode,
}

impl BotChannelDefaultModeParams {
    pub fn new(bot_id: BotId, channel: String, mode: PermissionMode) -> Self {
        Self {
            bot_id,
            channel,
            mode,
        }
    }
}

/// Params of [`BOT_CHANNEL_WEB_ACCESS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct BotChannelWebAccessParams {
    pub bot_id: BotId,
    /// The channel's id.
    pub channel: String,
    /// Whether the bot may use the web there from now on.
    pub allowed: bool,
}

impl BotChannelWebAccessParams {
    /// Builds it from each of its fields.
    pub fn new(bot_id: BotId, channel: impl Into<String>, allowed: bool) -> Self {
        Self {
            bot_id,
            channel: channel.into(),
            allowed,
        }
    }
}

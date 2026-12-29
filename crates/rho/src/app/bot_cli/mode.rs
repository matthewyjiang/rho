//! `rho bot mode`: the mode that work started from a channel runs in.

use anyhow::Context as _;
use rho_protocol::{methods, BotChannel, BotChannelDefaultModeParams, PermissionMode as Wire};

use super::{added, Selected, RESTART};
use crate::cli::BotModeName;
use rho_other_agents::permission::PermissionMode;

impl From<BotModeName> for Wire {
    fn from(mode: BotModeName) -> Self {
        match mode {
            BotModeName::Supervised => Self::Supervised,
            BotModeName::AllowEdits => Self::AllowEdits,
            BotModeName::Auto => Self::Auto,
            BotModeName::Bypass => Self::Bypass,
        }
    }
}

/// Changes it to `mode`, if one is given, and says what it is.
pub(super) async fn run(
    client: &Selected<'_>,
    channel: &str,
    mode: Option<BotModeName>,
) -> anyhow::Result<String> {
    let mut channel = added(client, channel).await?;
    if let Some(mode) = mode {
        if channel.default_mode.is_none() {
            anyhow::bail!("the Rho that runs is older than this one; {RESTART}");
        }
        let bot = client.id.clone().context(RESTART)?;
        let params = BotChannelDefaultModeParams::new(bot, channel.id.clone(), mode.into());
        client
            .rpc
            .request::<methods::BotChannelSetDefaultMode>(&params)
            .await?;
        if mode == BotModeName::Bypass {
            eprintln!(
                "Work you ask for there now runs commands and changes files on this machine with nothing checking a step. Whoever takes over your Discord account can start it too, and what others write can mislead the bot."
            );
        }
        channel = added(client, &channel.id).await?;
    }
    Ok(line(&channel))
}

pub(super) fn line(channel: &BotChannel) -> String {
    // A daemon that doesn't say runs work in Auto.
    let mode = channel.default_mode.unwrap_or(Wire::Auto);
    let mode = PermissionMode::try_from(mode).map_or("unknown", PermissionMode::label);
    format!("Default mode  {mode}")
}

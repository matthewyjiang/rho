//! The mode that work started from a channel runs in.

use anyhow::Context as _;
use rho_protocol::{methods, BotChannel, BotChannelDefaultModeParams, PermissionMode as Wire};

use super::{added, Selected, RESTART};
use rho_other_agents::permission::PermissionMode;

/// What work from a channel can run in, the strictest first.
pub(super) const MODES: [Wire; 4] = [Wire::Supervised, Wire::AllowEdits, Wire::Auto, Wire::Bypass];

/// Changes it to `mode` in `channel` and says what it is.
pub(super) async fn set(
    client: &Selected<'_>,
    channel: &BotChannel,
    mode: Wire,
) -> anyhow::Result<String> {
    if channel.default_mode.is_none() {
        anyhow::bail!("the Rho that runs is older than this one; {RESTART}");
    }
    let bot = client.id.clone().context(RESTART)?;
    let params = BotChannelDefaultModeParams::new(bot, channel.id.clone(), mode);
    client
        .rpc
        .request::<methods::BotChannelSetDefaultMode>(&params)
        .await?;
    if mode == Wire::Bypass {
        eprintln!(
            "Work you ask for there now runs commands and changes files on this machine with nothing checking a step. Whoever takes over your Discord account can start it too, and what others write can mislead the bot."
        );
    }
    Ok(line(&added(client, &channel.id).await?))
}

pub(super) fn line(channel: &BotChannel) -> String {
    // A daemon that doesn't say runs work in Auto.
    let mode = channel.default_mode.unwrap_or(Wire::Auto);
    let mode = PermissionMode::try_from(mode).map_or("unknown", PermissionMode::label);
    format!("Default mode  {mode}")
}

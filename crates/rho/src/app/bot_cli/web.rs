//! Whether the bot may use the web in a channel.

use anyhow::Context as _;
use rho_protocol::{methods, BotChannel, BotChannelWebAccessParams};

use super::{added, Selected, RESTART};

/// Changes it to `allowed` in `channel` and says how it is.
pub(super) async fn set(
    client: &Selected<'_>,
    channel: &BotChannel,
    allowed: bool,
) -> anyhow::Result<&'static str> {
    let bot = client.id.clone().context(RESTART)?;
    channel
        .web_access
        .with_context(|| format!("the Rho that runs is older than this one; {RESTART}"))?;
    let params = BotChannelWebAccessParams::new(bot, &channel.id, allowed);
    client
        .rpc
        .request::<methods::BotChannelSetWebAccess>(&params)
        .await?;
    Ok(line(&added(client, &channel.id).await?))
}

pub(super) fn line(channel: &BotChannel) -> &'static str {
    match channel.web_access {
        Some(true) => "Web access  on",
        Some(false) | None => "Web access  off",
    }
}

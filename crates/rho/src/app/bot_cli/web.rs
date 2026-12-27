//! `rho bot web`: whether the bot may use the web in a channel.

use anyhow::Context as _;
use rho_protocol::{methods, BotChannel, BotChannelWebAccessParams};

use super::{added, Selected, RESTART};

/// Changes it to `allowed`, if that is given, and says how it is.
pub(super) async fn run(
    client: &Selected<'_>,
    channel: &str,
    allowed: Option<bool>,
) -> anyhow::Result<&'static str> {
    let mut channel = added(client, channel).await?;
    if let Some(allowed) = allowed {
        let bot = client.id.clone().context(RESTART)?;
        channel
            .web_access
            .with_context(|| format!("the Rho that runs is older than this one; {RESTART}"))?;
        let params = BotChannelWebAccessParams::new(bot, &channel.id, allowed);
        client
            .rpc
            .request::<methods::BotChannelSetWebAccess>(&params)
            .await?;
        channel = added(client, &channel.id).await?;
    }
    Ok(line(&channel))
}

pub(super) fn line(channel: &BotChannel) -> &'static str {
    match channel.web_access {
        Some(true) => "Web access  on",
        Some(false) | None => "Web access  off",
    }
}

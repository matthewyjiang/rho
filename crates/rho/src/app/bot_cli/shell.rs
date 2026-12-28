//! `rho bot shell`: whether the bot may run commands in a channel.

use anyhow::Context as _;
use rho_protocol::{methods, BotChannel, BotChannelShellAccessParams};

use super::{added, Selected, RESTART};

/// Changes it to `allowed`, if that is given, and says how it is and why this
/// machine can't, if it can't.
pub(super) async fn run(
    client: &Selected<'_>,
    channel: &str,
    allowed: Option<bool>,
) -> anyhow::Result<String> {
    let channel = added(client, channel).await?;
    channel
        .shell_access
        .with_context(|| format!("the Rho that runs is older than this one; {RESTART}"))?;
    let bot = client.id.clone().context(RESTART)?;
    let mut params = BotChannelShellAccessParams::new(bot, &channel.id);
    params.allowed = allowed;
    let answer = client
        .rpc
        .request::<methods::BotChannelSetShellAccess>(&params)
        .await?;
    if allowed == Some(true) {
        eprintln!(
            "Everyone who can ask there can now read all the Git history of the projects you share: also what was deleted or never pushed, stashes, and anything ever staged, even if it was never committed. They can also read what your account can of this machine's system settings in /etc and, on Linux, use the keys that the kernel keeps for your login session, and on Windows read the environment variables saved for your account."
        );
    }
    let mut said = line(&added(client, &channel.id).await?).to_owned();
    if let Some(why) = answer.unavailable {
        said += &format!("\nThis machine can't run the bot's commands in a sandbox: {why}");
    }
    Ok(said)
}

pub(super) fn line(channel: &BotChannel) -> &'static str {
    match channel.shell_access {
        Some(true) => "Shell access  on",
        Some(false) | None => "Shell access  off",
    }
}

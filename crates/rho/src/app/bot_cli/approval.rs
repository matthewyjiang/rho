//! What needs the owner's approval in a channel.

use anyhow::Context as _;
use rho_protocol::{methods, BotChannel, BotChannelWorkApprovalParams, BotWorkApproval};

use super::{added, Selected, RESTART};

/// What the owner approves.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Approval {
    /// Requests from people in the channel for work.
    Work,
    /// Posts there from the bot's Rho chat.
    Posts,
}

/// Changes `what` in `channel` and says how both settings are.
pub(super) async fn set(
    client: &Selected<'_>,
    channel: &BotChannel,
    what: Approval,
    required: bool,
) -> anyhow::Result<String> {
    let now = match what {
        Approval::Work => &channel.work_approval,
        Approval::Posts => &channel.post_approval,
    };
    let now = now
        .clone()
        .with_context(|| format!("the Rho that runs is older than this one; {RESTART}"))?;
    // Setting it anew would withdraw what waits.
    if now.required != required {
        let bot = client.id.clone().context(RESTART)?;
        let params =
            BotChannelWorkApprovalParams::new(bot, channel.id.clone(), now.revision, required);
        let rpc = client.rpc;
        let set = match what {
            Approval::Work => {
                rpc.request::<methods::BotChannelSetWorkApproval>(&params)
                    .await
            }
            Approval::Posts => {
                rpc.request::<methods::BotChannelSetPostApproval>(&params)
                    .await
            }
        };
        set?;
        if what == Approval::Posts && !required {
            eprintln!(
                "The bot now posts there without showing you first. What others write can mislead it, so it could post something wrong or private."
            );
        }
    }
    Ok(line(&added(client, &channel.id).await?))
}

/// Both settings of `channel`.
pub(super) fn line(channel: &BotChannel) -> String {
    // A daemon that doesn't say always asks.
    let shown = |setting: &Option<BotWorkApproval>| match setting {
        Some(setting) if !setting.required => "off",
        _ => "on",
    };
    format!(
        "Approval  work requests {}, posts {}",
        shown(&channel.work_approval),
        shown(&channel.post_approval)
    )
}

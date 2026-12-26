//! `rho bot approval`: what needs the owner's approval in a channel.

use anyhow::Context as _;
use rho_protocol::{methods, BotChannel, BotChannelWorkApprovalParams, BotWorkApproval};

use super::{added, Selected, RESTART};
use crate::cli::BotApprovalName;

/// Changes the setting `set` names, if it does, and says how both are.
pub(super) async fn run(
    client: &Selected<'_>,
    channel: &str,
    set: Option<(BotApprovalName, bool)>,
) -> anyhow::Result<String> {
    let mut channel = added(client, channel).await?;
    if let Some((what, required)) = set {
        change(client, &channel, what, required).await?;
        channel = added(client, &channel.id).await?;
    }
    Ok(line(&channel))
}

async fn change(
    client: &Selected<'_>,
    channel: &BotChannel,
    what: BotApprovalName,
    required: bool,
) -> anyhow::Result<()> {
    let now = match what {
        BotApprovalName::Work => &channel.work_approval,
        BotApprovalName::Posts => &channel.post_approval,
    };
    let now = now
        .clone()
        .with_context(|| format!("the Rho that runs is older than this one; {RESTART}"))?;
    // Setting it anew would withdraw what waits.
    if now.required == required {
        return Ok(());
    }
    let bot = client.id.clone().context(RESTART)?;
    let params = BotChannelWorkApprovalParams::new(bot, channel.id.clone(), now.revision, required);
    let rpc = client.rpc;
    let set = match what {
        BotApprovalName::Work => {
            rpc.request::<methods::BotChannelSetWorkApproval>(&params)
                .await
        }
        BotApprovalName::Posts => {
            rpc.request::<methods::BotChannelSetPostApproval>(&params)
                .await
        }
    };
    set?;
    if what == BotApprovalName::Posts && !required {
        eprintln!(
            "The bot now posts there without showing you first. What others write can mislead it, so it could post something wrong or private."
        );
    }
    Ok(())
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

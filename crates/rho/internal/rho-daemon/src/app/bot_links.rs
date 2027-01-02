use crate::app::mesh::{
    reach::MeshReach,
    supervisor::{LinkUnavailable, Links, PeerLink},
};
use rho_bot::{NoAnswer, NoStart, There, PATIENCE};
use rho_other_agents::permission::PermissionMode;
use rho_protocol::{
    methods, BotLinkedFolderParams, ClientError, DaemonFeature, DaemonId, DaemonIdentity, ErrorCode,
};
use std::path::Path;
fn links() -> Option<&'static Links> {
    MeshReach::get().map(|reach| &reach.links)
}

/// The live link to `machine`, whose Rho has the calls for a bot.
pub(crate) fn link_to(machine: &DaemonId) -> Result<PeerLink, NoAnswer> {
    // As it starts, this Rho doesn't know its links yet.
    let links = links().ok_or(NoAnswer::Away)?;
    let known = links.lookup(machine.as_str());
    let known = known.map_err(|_| NoAnswer::Away)?;
    known.ok_or(NoAnswer::Unlinked)?;
    let link = links.link(machine).map_err(|why| match why {
        LinkUnavailable::NotLinked(_) | LinkUnavailable::Unlinked { .. } => NoAnswer::Unlinked,
        LinkUnavailable::NeedsUpdate { .. } => NoAnswer::TooOld,
        LinkUnavailable::NeedsUpdateHere { .. } => NoAnswer::TooOldHere,
        LinkUnavailable::Connecting { .. }
        | LinkUnavailable::NotDialed { .. }
        | LinkUnavailable::Asleep { .. }
        | LinkUnavailable::Stopped { .. }
        | LinkUnavailable::Away { .. }
        | LinkUnavailable::Unreachable { .. }
        | LinkUnavailable::NotReadYet => NoAnswer::Away,
    })?;
    let features = link.client.daemon_features();
    if !features.contains(&DaemonFeature::LinkedBot) {
        return Err(NoAnswer::TooOld);
    }
    Ok(link)
}

pub(crate) fn identity(machine: &DaemonId) -> Option<DaemonIdentity> {
    links()?.find(machine.as_str())
}

pub(crate) fn linked(machine: &DaemonId) -> Result<(), NoAnswer> {
    link_to(machine).map(drop)
}

pub(crate) async fn link_for_work(
    there: &There,
    folder: &Path,
    mode: PermissionMode,
) -> Result<PeerLink, NoStart> {
    let params = BotLinkedFolderParams::new(folder);
    let asked = ask::<methods::BotLinkedFolderAsked>(&there.machine.id, &params).await;
    there.check_work(folder, mode, asked.map_err(NoStart::NoAnswer)?)?;
    link_to(&there.machine.id).map_err(NoStart::NoAnswer)
}
pub(crate) async fn ask<M: methods::Method>(
    machine: &DaemonId,
    params: &M::Params,
) -> Result<M::Result, NoAnswer> {
    let link = link_to(machine)?;
    match tokio::time::timeout(PATIENCE, link.client.request::<M>(params)).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(ClientError::Rpc { error, .. }))
            if error.error_code() == Some(ErrorCode::DaemonStopping) =>
        {
            Err(NoAnswer::Away)
        }
        Ok(Err(ClientError::Rpc { error, .. })) => {
            tracing::warn!(target: "rho_coding_agent::app::bot::there", %error, %machine, "a linked machine refused the bot's call");
            Err(NoAnswer::Refused(error.message))
        }
        Ok(Err(_)) => Err(NoAnswer::Away),
        Err(_) => Err(NoAnswer::TimedOut),
    }
}

//! `rho/forge/act`: commenting on, marking ready or draft, or merging a pull
//! request through the forge that serves its host, by its repository and in
//! no checkout.

use rho_protocol::{
    methods::{ForgeActParams, ForgeActResponse, ForgePullRequestAction, PullRequestId, FORGE_ACT},
    Caller, RpcError,
};

use super::{log_call, login, within_deadline, Machine};
use rho_pull_requests::provider::act::validate;
#[cfg(doc)]
use rho_pull_requests::ForgeRegistry;

/// Answers `rho/forge/act`: does the action through the forge that serves
/// the pull request's host ([`ForgeRegistry::serving`]). Refuses an
/// action or merge method this daemon doesn't know, or a head that isn't a
/// whole commit id, before anything runs, and fails when no forge serves the
/// host or its program is missing. An adapter does it as `ScriptForge::act`
/// says.
pub(super) async fn act(
    machine: &Machine,
    caller: Caller,
    params: ForgeActParams,
) -> Result<ForgeActResponse, RpcError> {
    let ForgeActParams {
        mut pull_request,
        action,
        seen,
        ..
    } = params;
    pull_request.host.make_ascii_lowercase();
    log_act(&caller, &pull_request, &action);
    // Only an adapter offers custom actions, which `gh` refuses.
    validate(&action)?;
    within_deadline(async {
        let login = login(machine).await;
        let forge = login.serving(machine.forges(), &pull_request.host).await?;
        forge.act(&login, &pull_request, action, seen).await
    })
    .await?;
    Ok(ForgeActResponse::default())
}

/// Logs a call: the pull request and what is done to it, never a comment's
/// text.
fn log_act(caller: &Caller, pull_request: &PullRequestId, action: &ForgePullRequestAction) {
    let shown = format!("{}/{pull_request}", pull_request.host);
    tracing::info_span!(target: "rho_coding_agent::app::daemon_host::machine_forge::act", "forge_act", pull_request = %shown, action = kind(action))
        .in_scope(|| log_call(caller, FORGE_ACT, []));
}

/// What `action` is, for the log.
fn kind(action: &ForgePullRequestAction) -> &'static str {
    match action {
        ForgePullRequestAction::Comment { .. } => "comment",
        ForgePullRequestAction::Ready => "ready",
        ForgePullRequestAction::Draft => "draft",
        ForgePullRequestAction::Merge { .. } => "merge",
        ForgePullRequestAction::Custom { .. } => "custom",
        _ => "unknown",
    }
}

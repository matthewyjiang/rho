//! `rho/forge/act` and `rho/forge/pull_request/act`: commenting on, marking ready or draft, or
//! merging a pull request with `gh pr`, the first with the `gh` that serves
//! its host and the second with the one it names, by its repository and in no
//! checkout, ported from rho-ui's `forge/gh_actions.rs` (its
//! `ACTION_SCRIPT` and `action_here`).

use rho_protocol::{
    methods::{
        ForgeActParams, ForgeActResponse, ForgePullRequestActParams, ForgePullRequestActResponse,
        ForgePullRequestAction, HostPath, PullRequestId, FORGE_ACT, FORGE_PULL_REQUEST_ACT,
    },
    Caller, RpcError,
};

use super::{absolute, log_call, login, within_deadline, Machine};
use rho_pull_requests::provider::act::{pr, run, validate};
#[cfg(doc)]
use rho_pull_requests::ForgeRegistry;

/// Answers `rho/forge/act`: does the action through the forge that serves
/// the pull request's host ([`ForgeRegistry::serving`]). Refuses what
/// [`act`] does before anything runs, and fails when no forge serves the
/// host or its program is missing. An adapter does it as
/// `ExternalForge::act` says.
pub(super) async fn act_by_host(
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
    log_act(&caller, FORGE_ACT, &pull_request, &action, None);
    // Only an adapter offers custom actions, which `gh` is refused below.
    validate(&action)?;
    within_deadline(async {
        let login = login(machine).await;
        let forge = login.serving(machine.forges(), &pull_request.host).await?;
        forge.act(&login, &pull_request, action, seen).await
    })
    .await?;
    Ok(ForgeActResponse::default())
}

/// Answers `rho/forge/pull_request/act`, through the `gh` it names. Refuses
/// an action or merge method this daemon doesn't know, or a head that isn't
/// a whole commit id, before `gh` runs.
pub(super) async fn act(
    machine: &Machine,
    caller: Caller,
    params: ForgePullRequestActParams,
) -> Result<ForgePullRequestActResponse, RpcError> {
    let ForgePullRequestActParams {
        gh,
        pull_request,
        action,
        ..
    } = params;
    log_act(
        &caller,
        FORGE_PULL_REQUEST_ACT,
        &pull_request,
        &action,
        Some(&gh),
    );
    let pr = pr(action)?;
    let gh = absolute(&gh)?;
    within_deadline(async {
        let environment = machine.login_environment().await;
        run(gh, &environment, &pull_request, pr).await
    })
    .await?;
    Ok(ForgePullRequestActResponse::default())
}

/// Logs a call of `method`: the pull request and what is done to it, never
/// a comment's text, and the `gh` it names, if any.
fn log_act(
    caller: &Caller,
    method: &str,
    pull_request: &PullRequestId,
    action: &ForgePullRequestAction,
    gh: Option<&HostPath>,
) {
    let shown = format!("{}/{pull_request}", pull_request.host);
    tracing::info_span!(target: "rho_coding_agent::app::daemon_host::machine_forge::act", "forge_act", pull_request = %shown, action = kind(action))
        .in_scope(|| log_call(caller, method, gh));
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

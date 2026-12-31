//! `rho/forge/artifacts`: the reports attached to a pull request, read
//! through the forge that serves its host. Only GitHub has them, in public
//! preview, and only its REST API gives them. The call is its own, so that a
//! host without them, or a slow answer, holds up nothing else of a pull
//! request.

use super::{log_call, login, within_deadline, Machine};
use crate::app::daemon_host::text_file::fitting;
use rho_protocol::{
    methods::{ForgeArtifactsParams, ForgeArtifactsResponse, FORGE_ARTIFACTS},
    Caller, RpcError,
};

/// Answers `rho/forge/artifacts`.
pub(super) async fn artifacts(
    machine: &Machine,
    caller: Caller,
    params: ForgeArtifactsParams,
) -> Result<ForgeArtifactsResponse, RpcError> {
    let ForgeArtifactsParams {
        mut pull_request, ..
    } = params;
    pull_request.host.make_ascii_lowercase();
    let shown = format!("{}/{pull_request}", pull_request.host);
    tracing::info_span!(target: "rho_coding_agent::app::daemon_host::machine_forge::artifacts", "forge_artifacts", pull_request = %shown)
        .in_scope(|| log_call(&caller, FORGE_ARTIFACTS, []));
    let artifacts = within_deadline(async {
        let login = login(machine).await;
        let forge = login.serving(machine.forges(), &pull_request.host).await?;
        forge.artifacts(&login, &pull_request).await
    })
    .await?;
    fitting(ForgeArtifactsResponse::new(artifacts), || {
        format!("The artifacts of {shown}")
    })
}

#[cfg(all(test, unix))]
#[path = "artifacts_tests.rs"]
mod tests;

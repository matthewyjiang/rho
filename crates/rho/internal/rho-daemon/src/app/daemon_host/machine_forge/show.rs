//! `rho/forge/show`: one pull request in full, by its ID, whether or not a
//! session has it linked.

use rho_protocol::{
    methods::{ForgeShowParams, PullRequestDetail, FORGE_SHOW},
    Caller, RpcError,
};

use super::{failed, log_call, within_deadline, Machine};
use crate::app::daemon_host::text_file::fitting;
use rho_pull_requests::PrId;
use rho_sessions::app::unix_ms;

/// Answers `rho/forge/show`.
pub(super) async fn show(
    machine: &Machine,
    caller: Caller,
    params: ForgeShowParams,
) -> Result<PullRequestDetail, RpcError> {
    let ForgeShowParams {
        mut pull_request, ..
    } = params;
    pull_request.host.make_ascii_lowercase();
    let shown = format!("{}/{pull_request}", pull_request.host);
    tracing::info_span!(target: "rho_coding_agent::app::daemon_host::machine_forge::show", "forge_show", pull_request = %shown)
        .in_scope(|| log_call(&caller, FORGE_SHOW, []));
    let sessions = machine.sessions()?;
    let pr = PrId::from(&pull_request);
    let read = within_deadline(async {
        let read = sessions.pull_request_service().read(&pr, unix_ms()).await;
        read.map_err(|error| failed(error.to_string()))
    })
    .await?;
    fitting(PullRequestDetail::from(&read), || {
        format!("The details of {shown}")
    })
}

#[cfg(test)]
#[path = "show_tests.rs"]
mod tests;

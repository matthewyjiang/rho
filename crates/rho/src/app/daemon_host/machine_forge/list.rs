//! `rho/forge/list`: each forge of the machine and whether it works. Every
//! forge is asked at once, each until the call's deadline, so one that is
//! slow or broken says so in its own entry.

use super::{log_call, out_of_time, Machine, FORGE_DEADLINE};
use crate::app::pull_requests::ForgeListing;
use rho_protocol::{
    methods::{ForgeListParams, ForgeListResponse, FORGE_LIST},
    Caller, RpcError,
};
use tokio::time::{timeout_at, Instant};

/// Answers `rho/forge/list`: github.com, then the hosts with an entry and
/// those the built-in `gh` holds a sign-in for, by host.
pub(super) async fn list(
    machine: &Machine,
    caller: Caller,
    _params: ForgeListParams,
) -> Result<ForgeListResponse, RpcError> {
    log_call(&caller, FORGE_LIST, []);
    let deadline = Instant::now() + FORGE_DEADLINE;
    let login = timeout_at(deadline, machine.login_environment_and_origin());
    let (environment, origin) = login.await.map_err(|_| out_of_time())?;
    let asked = ForgeListing {
        environment: &environment,
        origin,
        deadline,
    };
    let trusted = machine.forges().trusted().await;
    let forges = asked.list(&trusted).await;
    Ok(ForgeListResponse::new(forges))
}

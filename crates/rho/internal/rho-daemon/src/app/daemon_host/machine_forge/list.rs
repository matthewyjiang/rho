//! `rho/forge/list`: each forge of the machine and whether it works. Every
//! forge is asked at once, each until the call's deadline, so one that is
//! slow or broken says so in its own entry.

use super::{log_call, out_of_time, Machine, FORGE_DEADLINE};
use rho_protocol::{
    methods::{ForgeListParams, ForgeListResponse, FORGE_LIST},
    Caller, RpcError,
};
use rho_pull_requests::ForgeListing;
use tokio::time::{timeout_at, Instant};

/// Answers `rho/forge/list`: github.com, then the hosts rho and the
/// extensions that are on name, and the servers a program is signed in to, by
/// host. Only `gh` names all of those itself: others show once rho was asked
/// about them.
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
    let known = machine.forges().known().await;
    let forges = asked.list(&known).await;
    Ok(ForgeListResponse::new(forges))
}

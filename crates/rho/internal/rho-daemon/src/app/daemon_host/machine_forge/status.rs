use super::{host_path, log_call, within_deadline, Machine};
use rho_protocol::{
    methods::{ForgeStatusParams, GhFoundBy, GhStatus, FORGE_STATUS},
    Caller, RpcError,
};
use rho_pull_requests::{
    provider::status::{find, set_program, state_of, Accounts},
    ForgeProgram,
};

/// Answers `rho/forge/status`: the `gh` the person set, or the one a
/// terminal would find, and its state. An empty setting is as if absent.
pub(super) async fn status(
    machine: &Machine,
    caller: Caller,
    params: ForgeStatusParams,
) -> Result<GhStatus, RpcError> {
    let setting = params.gh.filter(|gh| !gh.is_empty());
    tracing::info_span!(target: "rho_coding_agent::app::daemon_host::machine_forge::status", "forge_status", gh = setting.as_deref())
        .in_scope(|| log_call(&caller, FORGE_STATUS, []));
    within_deadline(async {
        let (environment, origin) = machine.login_environment_and_origin().await;
        let (gh, found_by) = match setting {
            Some(setting) => (set_program(&setting, &environment), GhFoundBy::Setting),
            None => match find(ForgeProgram::gh(), &environment, origin).await? {
                Some(found) => found,
                None => return Ok(GhStatus::Missing),
            },
        };
        let path = host_path(&gh)?;
        let state = state_of(gh, &environment, Accounts::OfEveryHost).await?;
        Ok(GhStatus::Found {
            found_by,
            path,
            state,
        })
    })
    .await
}

pub mod child_env;
pub mod supervised_command;
pub mod system_path;
#[cfg(debug_assertions)]
pub mod test_owner;
pub mod user_login;
#[cfg(unix)]
pub mod user_scope;

/// A blocking task on the daemon's machine ended without returning a result.
pub fn host_work_stopped(error: tokio::task::JoinError) -> rho_protocol::RpcError {
    rho_protocol::RpcError::new(
        rho_protocol::ErrorCode::InternalError,
        format!("the work on the daemon's machine stopped: {error}"),
    )
}

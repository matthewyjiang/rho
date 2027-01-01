//! The credential store the daemon keeps provider credentials in:
//! `rho/daemon/status`'s `credential_store`, and `rho/auth/choose_store`
//! (#1662).
//!
//! The daemon may have started where the OS store cannot be reached, as a
//! daemon a client started from an SSH login has no session D-Bus for the
//! Secret Service. It keeps failing closed, as every rho process does: a
//! write to a store it cannot reach is refused with
//! `CredentialStoreUnavailable`, and nothing moves to the file store until a
//! client chooses it. The status says which store, what chose it, and why
//! it cannot be reached, so a client can offer that choice.

use rho_protocol::{
    AuthChooseStoreParams, AuthChooseStoreResponse, CredentialStoreStatus, EnvironmentOverride,
    ErrorCode, RpcError,
};
use rho_providers::credentials::{check_credential_store, CredentialError, CredentialStoreBackend};

use super::{
    auth::{self, credentials_changed},
    sessions::{session_environment, Sessions},
};
use rho_sessions::credential_store::{self, wire};

/// The store the daemon's environment and config select now, and whether
/// the daemon can reach it. `environment` is the daemon's parsed
/// `RHO_CREDENTIAL_STORE`. The check writes nothing, but the OS store's
/// first connection may wait on D-Bus, so it runs off the async workers.
pub(super) async fn status(environment: Option<CredentialStoreBackend>) -> CredentialStoreStatus {
    // A panic here is answered as an internal error, as any handler's is.
    tokio::task::spawn_blocking(move || current(environment))
        .await
        .unwrap_or_else(|error| panic!("the credential store check did not finish: {error}"))
}

/// Keeps provider credentials in `params.store` from now on, once it took a
/// temporary secret, and saves the choice in the daemon's config: the store
/// of every session whose client names none. Refused when the daemon's own
/// environment chooses the store, which wins over config, and when the
/// asking client's does, whose sessions the choice would not reach.
pub(super) async fn choose(
    params: AuthChooseStoreParams,
    environment: Option<CredentialStoreBackend>,
    sessions: &Sessions,
) -> Result<AuthChooseStoreResponse, RpcError> {
    let variable = credential_store::ENV_BACKEND;
    let overridden = |message: String| {
        let data = serde_json::to_value(EnvironmentOverride {
            variable: variable.to_owned(),
        })
        .expect("an environment override serializes");
        RpcError::new(ErrorCode::EnvironmentOverride, message).with_data(data)
    };
    if environment.is_some() {
        return Err(overridden(format!(
            "{variable} in the daemon's environment chooses its credential store; unset it there and restart the daemon to choose another"
        )));
    }
    let clients = session_environment(&params.environment)?;
    if clients
        .read(variable)
        .is_some_and(|store| !store.trim().is_empty())
    {
        return Err(overridden(format!(
            "{variable} in this client's environment chooses the credential store of its sessions; unset it there to use the daemon's"
        )));
    }
    let Some(backend) = wire::backend(params.store) else {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "unknown credential store; expected os or file",
        ));
    };
    let probe = auth::off_workers(move || credential_store::probe(backend)).await?;
    if !probe.available {
        return Err(RpcError::new(
            ErrorCode::CredentialStoreUnavailable,
            format!(
                "the daemon could not keep a credential in the {} store: {}",
                backend.as_str(),
                probe.detail
            ),
        ));
    }
    let internal = |error: String| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("could not save the credential store choice: {error}"),
        )
    };
    let settings = sessions.settings();
    settings
        .edit_agent(|config| config.credential_store = Some(backend))
        .await
        .map_err(|error| internal(error.message))?;
    let path = settings.agent_path().to_owned();
    let credential_store = auth::off_workers(move || {
        credential_store::activate_saved_backend(backend, &path).map(|()| current(environment))
    })
    .await?
    .map_err(|error| internal(format!("{error:#}")))?;
    tracing::info!(target: "rho_coding_agent::app::daemon_host::store", store = backend.as_str(), "chose the credential store");
    // The models each session may switch to follow the store.
    credentials_changed(sessions).await;
    Ok(AuthChooseStoreResponse { credential_store })
}

fn current(environment: Option<CredentialStoreBackend>) -> CredentialStoreStatus {
    let selection = credential_store::current_selection(environment);
    // Only why: the error's generic advice on choosing a store is the
    // client's to give.
    let unreachable = check_credential_store(selection.backend)
        .err()
        .map(|error| match error {
            CredentialError::StoreUnavailable(reason) => reason,
            error @ CredentialError::InvalidData(_) => error.to_string(),
        });
    wire::status(selection, unreachable)
}

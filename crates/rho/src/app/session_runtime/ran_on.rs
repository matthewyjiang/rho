//! The account a session runs on, kept in its file, so a reopen or a fork
//! goes on with it when nobody chose one: a new conversation may take
//! another account than this one did (see `config_auth.rs`).
//!
//! Every save records it, unlike the settings a host keeps
//! (`saved_settings.rs`), and it chooses nothing: the auth stays inferred,
//! so an auth config names wins, and the session still moves once its
//! account loses its credentials.

use std::sync::Arc;

use rho_providers::{credentials::CredentialStore, provider};
use rho_sdk::SessionSnapshot;

use crate::{
    config::{provider_auths_with_credentials, Config},
    session::Session as StoredSession,
};

/// The snapshot metadata key of the auth profile the session runs on, an id
/// and never a credential.
const RAN_ON_METADATA: &str = "rho.session.auth";

/// `snapshot` with `auth`, the profile its session runs on, in its metadata.
pub(super) fn decorate(auth: &str, snapshot: SessionSnapshot) -> SessionSnapshot {
    snapshot.with_metadata(RAN_ON_METADATA, auth)
}

/// Has `config`, which a session that goes on from `stored` opens with, keep
/// the account `stored` ran on, unless an auth was chosen. A file saved
/// before rho recorded it ran on the provider's default auth when that had
/// credentials, as rho picked one then.
pub(super) async fn keep(
    config: &mut Config,
    stored: &StoredSession,
    credentials: Arc<dyn CredentialStore>,
) -> anyhow::Result<()> {
    let Some(chosen) = &mut config.conversation_model else {
        return Ok(());
    };
    let Some(descriptor) = provider::provider_descriptor(&chosen.provider) else {
        return Ok(());
    };
    let ran_on = stored
        .session_metadata(RAN_ON_METADATA)?
        .unwrap_or_else(|| descriptor.default_auth().id.to_owned());
    let available = rho_other_agents::read_worker::read_off_workers(move || {
        provider_auths_with_credentials(descriptor.name, credentials.as_ref())
    })
    .await?;
    chosen.keep_inferred_auth(&ran_on, &available);
    Ok(())
}

#[cfg(test)]
#[path = "ran_on_tests.rs"]
mod tests;

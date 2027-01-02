use std::sync::Arc;

use super::{provider_has_credentials, CredentialStore, MemoryCredentialStore};
use crate::{
    auth::provider_credentials::{ApplicationCredentialSource, ProviderCredentialSource},
    model::registry::missing_credentials_error,
};

#[test]
fn a_blank_openrouter_oauth_key_is_no_credential() {
    let store = MemoryCredentialStore::default();

    store
        .set_secret("provider:openrouter:oauth-key", " \t")
        .unwrap();

    assert!(!provider_has_credentials(&store, "openrouter-oauth").unwrap());
}

#[test]
fn missing_openrouter_oauth_credentials_name_the_selected_login_profile() {
    let source = ApplicationCredentialSource::new(Arc::new(MemoryCredentialStore::default()));
    let error = match source
        .acquire(crate::provider::resolve_profile("openrouter-oauth", "openrouter-oauth").unwrap())
    {
        Ok(_) => panic!("credential acquisition unexpectedly succeeded"),
        Err(error) => error,
    };
    let refresh_error = missing_credentials_error("openrouter-oauth");

    for message in [error.to_string(), refresh_error.to_string()] {
        assert!(message.contains("/login openrouter-oauth"), "{message}");
        assert!(!message.contains("/login openrouter in"), "{message}");
    }
}

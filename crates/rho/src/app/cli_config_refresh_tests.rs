use std::sync::Mutex;

use rho_providers::{
    credentials::{CredentialError, CredentialResult, CredentialStore},
    model::provider_models::set_provider_models_cache_dir_for_tests,
    provider::OPENROUTER_OAUTH_KEY_ACCOUNT,
};

use crate::cli::Cli;
use rho_sessions::config::Config;

use super::refresh_model_cache;

fn test_cli() -> Cli {
    Cli {
        provider: None,
        model: None,
        config: None,
        auth: None,
        no_system_prompt: false,
        no_tools: false,
        no_subagents: false,
        add_dirs: Vec::new(),
        agent: None,
        reasoning: None,
        permission_mode: None,
        save: false,
        no_save: false,
        resume: None,
        continue_latest: false,
        prompt: None,
        minimal: false,
        command: None,
    }
}

#[derive(Default)]
struct RecordingStore {
    requested_accounts: Mutex<Vec<String>>,
}

impl CredentialStore for RecordingStore {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.requested_accounts.lock().unwrap().push(account.into());
        Err(CredentialError::StoreUnavailable(account.into()))
    }

    fn set_secret(&self, _account: &str, _secret: &str) -> CredentialResult<()> {
        unreachable!("refresh must not write credentials")
    }

    fn delete_secret(&self, _account: &str) -> CredentialResult<bool> {
        unreachable!("refresh must not delete credentials")
    }
}

#[tokio::test]
async fn cold_cache_refresh_uses_the_cli_auth_profile_credentials() {
    let cache = tempfile::tempdir().unwrap();
    set_provider_models_cache_dir_for_tests(Some(cache.path().into()));
    let store = RecordingStore::default();
    let cli = Cli {
        provider: Some("openrouter".into()),
        auth: Some("openrouter-oauth".into()),
        ..test_cli()
    };

    let error = match refresh_model_cache(&cli, &Config::default(), &store).await {
        Ok(_) => panic!("cold-cache refresh unexpectedly succeeded"),
        Err(error) => error,
    };
    set_provider_models_cache_dir_for_tests(None);

    assert!(error.to_string().contains(OPENROUTER_OAUTH_KEY_ACCOUNT));
    assert_eq!(
        *store.requested_accounts.lock().unwrap(),
        vec![OPENROUTER_OAUTH_KEY_ACCOUNT]
    );
}

// Covers: only an implicit model needs a provider list, even for a provider
// with a preferred id and even if the user types that exact id.
// Owner: CLI startup model refresh
#[test]
fn only_implicit_models_need_discovery() {
    let mistral = rho_providers::provider::provider_descriptor("mistral").unwrap();
    for (model, expected) in [
        (None, true),
        (Some("mistral-medium-latest"), false),
        (Some("mistral-small-latest"), false),
    ] {
        assert_eq!(
            super::needs_model_discovery(mistral, model),
            expected,
            "{model:?}"
        );
    }
}

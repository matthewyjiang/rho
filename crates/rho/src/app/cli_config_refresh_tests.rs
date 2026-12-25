use std::sync::Mutex;

use rho_providers::{
    credentials::{CredentialError, CredentialResult, CredentialStore},
    model::provider_models::set_provider_models_cache_dir_for_tests,
    provider::OPENROUTER_OAUTH_KEY_ACCOUNT,
};

use crate::{cli::Cli, config::Config};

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

// Covers: naming Bedrock before it is set up stops `rho` ahead of any session,
// so this failure names the shell command to sign in itself.
// Owner: CLI startup selection
#[tokio::test]
async fn naming_a_provider_that_awaits_its_login_names_the_shell_command() {
    // The refresh drops cached lists of hosts that await their login.
    let cache = tempfile::tempdir().unwrap();
    set_provider_models_cache_dir_for_tests(Some(cache.path().into()));
    let cli = Cli {
        provider: Some("aws-bedrock".into()),
        ..test_cli()
    };
    let refresh = refresh_model_cache(&cli, &Config::default(), &RecordingStore::default()).await;
    set_provider_models_cache_dir_for_tests(None);
    let error = refresh.err().expect("Bedrock is not set up");
    assert!(
        error.to_string().contains("`rho login aws-login`"),
        "{error}"
    );
}

// Covers: a provider with a descriptor default (Mistral, MiniMax, Meta) must
// still refresh an empty cache when the CLI names another model, or
// `rho --model mistral/mistral-small-latest run` fails as unavailable; naming
// the default, or an unlisted model against a fresh list, must not force a
// blocking refresh every run
// Owner: CLI startup model refresh
#[test]
fn named_models_need_discovery_unless_listed_or_the_provider_default() {
    let cache = tempfile::tempdir().unwrap();
    set_provider_models_cache_dir_for_tests(Some(cache.path().into()));
    let mistral = rho_providers::provider::provider_descriptor("mistral").unwrap();

    let decisions = [
        None,
        Some("mistral-medium-latest"),
        Some("mistral-small-latest"),
    ]
    .map(|model| (model, super::needs_model_discovery(mistral, model)));
    // A fresh list that lacks the model (typo, retired id) fails fast.
    rho_providers::model::provider_models::replace_cached_provider_models_for_tests("mistral", &[])
        .unwrap();
    let fresh = super::needs_model_discovery(mistral, Some("mistral-small-latest"));
    set_provider_models_cache_dir_for_tests(None);

    assert_eq!(
        decisions,
        [
            (None, false),
            (Some("mistral-medium-latest"), false),
            (Some("mistral-small-latest"), true),
        ]
    );
    assert!(!fresh);
}

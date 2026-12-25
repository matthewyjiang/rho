use pretty_assertions::assert_eq;
use rho_providers::credentials::{CredentialStore, MemoryCredentialStore};

use crate::config::Config;

// Covers: the auth picked among those with credentials (for a session
// whose config names none, and for a model list refresh) keeps the
// preferred auth when available, takes a stored key over keyless access,
// and otherwise an available mode.
// Owner: config auth origin.
#[test]
fn the_auth_with_credentials_follows_the_selection_rules() {
    /// Stands for the provider's default auth, as when config names none.
    const DEFAULT: &str = "";
    for (case, provider, preferred, available, expected) in [
        (
            "active available auth wins",
            "openrouter",
            "openrouter-oauth",
            &["openrouter-api-key", "openrouter-oauth"][..],
            "openrouter-oauth",
        ),
        (
            "stored key beats keyless",
            "ollama",
            "none",
            &["none", "ollama-api-key"][..],
            "ollama-api-key",
        ),
        (
            "a saved Bedrock key beats the AWS login anyone may have",
            "aws-bedrock",
            DEFAULT,
            &["aws-login", "aws-bedrock-api-key"][..],
            "aws-bedrock-api-key",
        ),
        (
            "Bedrock without a key takes the AWS login",
            "aws-bedrock",
            DEFAULT,
            &["aws-login"][..],
            "aws-login",
        ),
        (
            "falls back to an available mode",
            "openrouter",
            "openrouter-api-key",
            &["openrouter-oauth"][..],
            "openrouter-oauth",
        ),
    ] {
        let descriptor = rho_providers::provider::provider_descriptor(provider).unwrap();
        let preferred = match preferred {
            DEFAULT => descriptor.default_auth().id,
            auth => auth,
        };
        let available = available
            .iter()
            .map(|auth| auth.to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            super::provider_auth_with_credentials(descriptor, Some(preferred), &available),
            expected,
            "{case}"
        );
    }
}

// Covers: an internal agent whose entry names no auth runs on what its
// provider has credentials for, as a conversation does, not on the
// provider's default; an auth the entry names, or its retired provider
// name implies, is used as it is; and no save writes one it lacks.
// Owner: config auth origin.
#[test]
fn an_internal_agents_auth_follows_what_is_signed_in() {
    use rho_providers::provider::{
        AWS_BEDROCK_API_KEY_ACCOUNT as BEDROCK_KEY, OPENROUTER_OAUTH_KEY_ACCOUNT as OPENROUTER,
    };
    for (provider, named, saved, runs_on) in [
        ("aws-bedrock", None, None, "aws-login"),
        (
            "aws-bedrock",
            None,
            Some(BEDROCK_KEY),
            "aws-bedrock-api-key",
        ),
        (
            "aws-bedrock",
            Some("aws-login"),
            Some(BEDROCK_KEY),
            "aws-login",
        ),
        (
            "aws-bedrock",
            Some("aws-bedrock-api-key"),
            None,
            "aws-bedrock-api-key",
        ),
        ("openrouter", None, Some(OPENROUTER), "openrouter-oauth"),
        ("openrouter", None, None, "openrouter-api-key"),
        ("xai-oauth", None, None, "xai-oauth"),
    ] {
        let case = format!("{provider} {named:?} {saved:?}");
        let store = MemoryCredentialStore::default();
        if let Some(account) = saved {
            store.set_secret(account, "saved").unwrap();
        }
        let auth = named.map_or(String::new(), |auth| format!("auth = \"{auth}\"\n"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            format!(
                "[model]\nprovider = \"openai\"\nmodel = \"gpt-5.5\"\n\n[internal_agents.session-title]\nprovider = \"{provider}\"\nmodel = \"m\"\n{auth}"
            ),
        )
        .unwrap();
        let config = Config::load(Some(path)).unwrap();
        let title = crate::title::title_model_from_config(&config).unwrap();
        assert_eq!(title.auth_for(&store), runs_on, "{case}");

        let copy = dir.path().join("copy.toml");
        config.save(Some(copy.clone())).unwrap();
        let written: toml::Table = std::fs::read_to_string(copy).unwrap().parse().unwrap();
        let entry = &written["internal_agents"]["session-title"];
        let kept = named.or((provider == "xai-oauth").then_some("xai-oauth"));
        assert_eq!(
            entry.get("auth").and_then(|auth| auth.as_str()),
            kept,
            "{case}"
        );
    }
}

// Covers: an internal agent on the conversation's provider follows an auth
// chosen for the conversation, keyless included, even beside a saved key.
// Owner: config auth origin.
#[test]
fn an_internal_agent_follows_the_conversations_chosen_auth() {
    let store = MemoryCredentialStore::default();
    let key = rho_providers::provider::OLLAMA_API_KEY_ACCOUNT;
    store.set_secret(key, "saved").unwrap();
    for (chosen, runs_on) in [("auth = \"none\"\n", "none"), ("", "ollama-api-key")] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            format!(
                "[model]\nprovider = \"ollama\"\nmodel = \"a\"\n{chosen}\n[internal_agents.session-title]\nprovider = \"ollama\"\nmodel = \"b\"\n"
            ),
        )
        .unwrap();
        let config = Config::load(Some(path)).unwrap();
        let title = crate::title::title_model_from_config(&config).unwrap();
        assert_eq!(title.auth_for(&store), runs_on, "{chosen}");
    }
}

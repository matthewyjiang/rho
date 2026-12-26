use pretty_assertions::assert_eq;
use rho_providers::credentials::{CredentialStore, MemoryCredentialStore};

use crate::config::Config;

use super::{AuthOrigin, ConversationModel};

// Covers: which starting points keep an account nobody chose: a new
// conversation does not, a reopened one and an agent on its parent's do, but
// for an agent whose model the account's list leaves out; and a chosen auth
// never moves. A filled-in default taken for a choice keeps billing a key.
// Owner: config auth origin.
#[test]
fn an_inferred_auth_settles_by_where_the_conversation_starts() {
    #[derive(Clone, Copy)]
    enum Start {
        New,
        Reopened,
        Agent,
    }
    let (key, account) = ("xai-api-key", "xai-oauth");
    let both = [key.to_owned(), account.to_owned()];
    let (inferred, chosen) = (AuthOrigin::Inferred, AuthOrigin::Configured);
    for (case, start, model, auth, origin, expected) in [
        ("new", Start::New, "grok-4.7", key, inferred, account),
        ("new, chosen", Start::New, "grok-4.7", key, chosen, key),
        ("reopened", Start::Reopened, "grok-4.7", key, inferred, key),
        ("agent", Start::Agent, "grok-4.7", key, inferred, key),
        (
            "agent on the account",
            Start::Agent,
            "grok-4.7",
            account,
            inferred,
            account,
        ),
        (
            "agent on an unlisted model",
            Start::Agent,
            "grok-unlisted",
            account,
            inferred,
            key,
        ),
    ] {
        let mut settled = ConversationModel::new("xai", model, auth, origin);
        match start {
            Start::New => settled.settle_inferred_auth(&both),
            Start::Reopened => settled.keep_inferred_auth(auth, &both),
            Start::Agent => settled.settle_parents_auth(&both),
        }
        assert_eq!(
            settled,
            ConversationModel::new("xai", model, expected, origin),
            "{case}"
        );
    }

    // A saved key outranks the AWS login, but no model needs it.
    let (login, key) = ("aws-login", "aws-bedrock-api-key");
    let mut child = ConversationModel::new("aws-bedrock", "m", login, inferred);
    child.settle_parents_auth(&[key.to_owned(), login.to_owned()]);
    assert_eq!(child.auth, login, "agent of a parent on the AWS login");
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

// Covers: the auth config names for a provider is forgotten once a session
// runs on another one, so that switching back, or an agent on that provider,
// takes the account instead of the key someone chose.
// Owner: config auth origin.
#[test]
fn an_auth_the_file_names_outlives_a_move_to_another_provider() {
    for (named, expected) in [
        ("auth = \"xai-api-key\"\n", Some("xai-api-key")),
        ("", None),
    ] {
        let mut config = Config::parse_settings(&format!(
            "[model]\nprovider = \"xai\"\nmodel = \"grok-4.7\"\n{named}"
        ))
        .unwrap();
        config.set_conversation_model(
            "openai".into(),
            "gpt-5.5".into(),
            "api-key".into(),
            AuthOrigin::Configured,
        );
        assert_eq!(
            (config.named_auth("xai"), config.named_auth("openai")),
            (expected, Some("api-key"))
        );
    }
}

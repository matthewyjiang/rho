use super::*;
use crate::auth::account_token::AccountSignIn;
use crate::provider::{CODEX_TOKENS_ACCOUNT, GITHUB_COPILOT_TOKENS_ACCOUNT, XAI_TOKENS_ACCOUNT};

#[test]
fn token_debug_redacts_every_secret_field() {
    let codex = CodexTokens {
        access_token: "codex-access-secret".into(),
        refresh_token: Some("codex-refresh-secret".into()),
        id_token: Some("codex-id-secret".into()),
        account_id: Some("account".into()),
    };
    let xai = XaiTokens {
        access_token: "xai-access-secret".into(),
        refresh_token: Some("xai-refresh-secret".into()),
        expires_at_unix: Some(123),
        id_token: Some("xai-id-secret".into()),
    };

    let debug = format!("{codex:?} {xai:?}");
    for secret in [
        "codex-access-secret",
        "codex-refresh-secret",
        "codex-id-secret",
        "xai-access-secret",
        "xai-refresh-secret",
        "xai-id-secret",
    ] {
        assert!(!debug.contains(secret));
    }
    assert!(debug.contains("[REDACTED]"));
}

#[test]
fn web_search_api_keys_use_dedicated_accounts() {
    let store = MemoryCredentialStore::default();

    for (credential, key) in [
        (WebSearchCredential::OpenAi, "openai-search"),
        (WebSearchCredential::Exa, "exa-search"),
        (WebSearchCredential::Brave, "brave-search"),
        (WebSearchCredential::Firecrawl, "firecrawl-search"),
    ] {
        save_web_search_api_key(&store, credential, key).unwrap();
        assert_eq!(
            load_web_search_api_key(&store, credential)
                .unwrap()
                .as_deref(),
            Some(key)
        );
        assert!(delete_web_search_api_key(&store, credential).unwrap());
    }
}

#[test]
fn provider_api_keys_round_trip_through_memory_store() {
    let store = MemoryCredentialStore::default();

    for (provider, key) in [
        ("openai", "sk-test"),
        ("anthropic", "sk-ant-test"),
        ("openrouter", "sk-or-test"),
        ("xai", "xai-test"),
    ] {
        assert_eq!(load_provider_api_key(&store, provider).unwrap(), None);
        save_provider_api_key(&store, provider, key).unwrap();
        assert_eq!(
            load_provider_api_key(&store, provider).unwrap().as_deref(),
            Some(key)
        );
        assert!(delete_provider_credentials(&store, provider).unwrap());
        assert_eq!(load_provider_api_key(&store, provider).unwrap(), None);
    }
}

#[test]
fn malformed_oauth_tokens_are_not_available_auth() {
    let store = MemoryCredentialStore::default();
    store.set_secret(CODEX_TOKENS_ACCOUNT, "not-json").unwrap();
    store
        .set_secret(GITHUB_COPILOT_TOKENS_ACCOUNT, "not-json")
        .unwrap();
    store.set_secret(XAI_TOKENS_ACCOUNT, "not-json").unwrap();

    assert!(provider_has_stored_credentials(&store, "openai-codex").unwrap());
    assert!(provider_has_stored_credentials(&store, "github-copilot").unwrap());
    assert!(provider_has_stored_credentials(&store, "xai-oauth").unwrap());
    assert!(provider_has_credentials(&store, "openai-codex").is_err());
    assert!(provider_has_credentials(&store, "github-copilot").is_err());
    assert!(provider_has_credentials(&store, "xai-oauth").is_err());
}

fn meta_muse() -> &'static AccountSignIn {
    AccountSignIn::find("meta-muse").unwrap()
}

fn kimi_code() -> &'static AccountSignIn {
    AccountSignIn::find("kimi-oauth").unwrap()
}

// Covers: the error of a damaged sign-in says which one and where, and holds
// nothing that was stored.
// Owner: `load_sign_in`.
#[test]
fn a_damaged_sign_in_is_said_without_quoting_it() {
    type Load = fn(&dyn CredentialStore) -> Option<CredentialError>;
    // Each with a field that must be text, and one that must not be, or for
    // Codex, which has only text, the whole of it.
    let sign_ins: [(&str, &str, Load, &str, &str); 5] = [
        (
            "openai-codex",
            CODEX_TOKENS_ACCOUNT,
            |store| load_codex_tokens(store).err(),
            "access_token",
            "\n\"sEcret\"",
        ),
        (
            "kimi-oauth",
            "provider:kimi-code:tokens",
            |store| kimi_code().saved_tokens(store).err(),
            "access_token",
            "{\n\"expires_at_unix\": \"sEcret\"}",
        ),
        (
            "meta-muse",
            "provider:meta:muse",
            |store| meta_muse().saved_tokens(store).err(),
            "identity_token",
            "{\n\"api_key_expires_at_unix\": \"sEcret\"}",
        ),
        (
            "xai-oauth",
            XAI_TOKENS_ACCOUNT,
            |store| load_xai_tokens(store).err(),
            "access_token",
            "{\n\"expires_at_unix\": \"sEcret\"}",
        ),
        (
            "github-copilot",
            GITHUB_COPILOT_TOKENS_ACCOUNT,
            |store| load_github_copilot_tokens(store).err(),
            "github_access_token",
            "{\n\"github_expires_at_unix\": \"sEcret\"}",
        ),
    ];
    for (login, account, load, text, text_for_other) in sign_ins {
        assert!(
            provider::resolve_auth_mode(login).is_some()
                || provider::provider_descriptor(login).is_some(),
            "{login}"
        );
        for damaged in [
            text_for_other.to_owned(),
            format!("{{\n\"{text}\": 918273}}"),
            format!("{{\n\"{text}\": \"sEcret"),
        ] {
            let store = MemoryCredentialStore::default();
            store.set_secret(account, &damaged).unwrap();
            let error = load(&store).expect("a damaged sign-in does not load");
            assert!(matches!(error, CredentialError::InvalidData(_)), "{error}");
            let said = format!("{error} {error:?}");
            assert!(
                !said.contains("sEcret") && !said.contains("918273"),
                "{said}"
            );
            assert!(said.contains("line 2") && said.contains(login), "{said}");
        }
    }
}

#[test]
fn empty_oauth_tokens_are_not_available_auth() {
    let store = MemoryCredentialStore::default();
    save_xai_tokens(
        &store,
        &XaiTokens {
            access_token: "  ".into(),
            refresh_token: Some(String::new()),
            expires_at_unix: None,
            id_token: None,
        },
    )
    .unwrap();

    let (_, mode) = crate::provider::resolve_auth_mode("xai-oauth").unwrap();
    assert!(!auth_mode_has_credentials(&store, mode.auth_kind).unwrap());
    let available_stored_auth_modes = crate::provider::providers()
        .iter()
        .flat_map(|provider| provider.auth_modes())
        .filter(|mode| auth_mode_has_credentials(&store, mode.auth_kind).unwrap_or(false))
        .map(|mode| mode.id.to_string())
        .collect::<Vec<_>>();
    assert!(!available_stored_auth_modes.contains(&"xai-oauth".into()));
}

#[test]
fn codex_tokens_allow_missing_optional_fields() {
    let store = MemoryCredentialStore::default();
    store
        .set_secret(CODEX_TOKENS_ACCOUNT, r#"{"access_token":"access"}"#)
        .unwrap();

    assert_eq!(
        load_codex_tokens(&store).unwrap(),
        Some(CodexTokens {
            access_token: "access".into(),
            refresh_token: None,
            id_token: None,
            account_id: None,
        })
    );
}

#[test]
fn github_copilot_tokens_round_trip_with_cached_token_fields() {
    let store = MemoryCredentialStore::default();
    let tokens = GitHubCopilotTokens {
        github_access_token: "github-access".into(),
        github_refresh_token: Some("github-refresh".into()),
        github_expires_at_unix: Some(2_500),
        copilot_token: Some("copilot".into()),
        copilot_expires_at_unix: Some(2_000),
        copilot_refresh_after_unix: Some(1_500),
        copilot_token_endpoint: Some("https://api.github.com/copilot_internal/v2/token".into()),
        copilot_chat_endpoint: Some("https://api.githubcopilot.com/chat/completions".into()),
        copilot_models_endpoint: Some("https://api.githubcopilot.com/models".into()),
    };

    save_github_copilot_tokens(&store, &tokens).unwrap();

    assert_eq!(load_github_copilot_tokens(&store).unwrap(), Some(tokens));
    assert!(provider_has_credentials(&store, "github-copilot").unwrap());
    assert!(available_auth_modes(&store).contains(&"github-copilot".into()));
    assert!(delete_provider_credentials(&store, "github-copilot").unwrap());
    assert_eq!(load_github_copilot_tokens(&store).unwrap(), None);
}

#[test]
fn auth_env_override_requires_a_nonblank_value_for_that_mode() {
    for (auth, expected_env) in [
        ("xai-api-key", "XAI_API_KEY"),
        ("xai-oauth", "XAI_ACCESS_TOKEN"),
    ] {
        for (value, expected) in [(None, false), (Some(" \t\n "), false), (Some("key"), true)] {
            pretty_assertions::assert_eq!(
                auth_has_env_override_from(auth, |env_var| {
                    assert_eq!(env_var, expected_env);
                    value.map(str::to_owned)
                }),
                expected,
                "auth={auth}, value={value:?}",
            );
        }
    }
    assert!(!auth_has_env_override_from("unknown-auth", |_| {
        panic!("unknown auth must not look up an environment credential")
    }));
}

// Covers: an OAuth refresh that finishes after the sign-in it started from
// changed must not save: over a logout it would sign the user back in, over
// a new login it would restore the old session. A refresh of the sign-in
// still stored replaces it.
// Owner: credential store refresh write-back.
#[test]
fn refreshed_tokens_replace_only_the_sign_in_they_refreshed() {
    let tokens = |access: &str| CodexTokens {
        access_token: access.into(),
        refresh_token: Some(format!("{access}-refresh")),
        id_token: None,
        account_id: None,
    };
    for (meanwhile, expected) in [
        ("nothing", Some("refreshed")),
        ("logout", None),
        ("new login", Some("new")),
        ("logout, then a new login", Some("new")),
    ] {
        let store = MemoryCredentialStore::default();
        let first = tokens("first");
        save_codex_tokens(&store, &first).unwrap();
        match meanwhile {
            "logout" => {
                delete_auth_credentials(&store, "codex").unwrap();
            }
            "new login" => save_codex_tokens(&store, &tokens("new")).unwrap(),
            "logout, then a new login" => {
                delete_auth_credentials(&store, "codex").unwrap();
                save_codex_tokens(&store, &tokens("new")).unwrap();
            }
            _ => {}
        }
        save_refreshed_tokens(&store, CODEX_TOKENS_ACCOUNT, &first, &tokens("refreshed")).unwrap();
        assert_eq!(
            load_codex_tokens(&store)
                .unwrap()
                .map(|stored| stored.access_token),
            expected.map(String::from),
            "{meanwhile}"
        );
    }
}

// Covers: two sessions share one Copilot sign-in. One saves a fresh Copilot
// API token; the other then rotates the GitHub OAuth pair, which GitHub
// invalidates on use, so that rotation must still be saved or every later
// session needs a new sign-in.
// Owner: credential store refresh write-back.
#[test]
fn a_refresh_saves_over_another_sessions_cache_of_the_same_sign_in() {
    let signed_in = GitHubCopilotTokens {
        github_access_token: "github-access".into(),
        github_refresh_token: Some("github-refresh".into()),
        github_expires_at_unix: Some(100),
        copilot_token: None,
        copilot_expires_at_unix: None,
        copilot_refresh_after_unix: None,
        copilot_token_endpoint: None,
        copilot_chat_endpoint: None,
        copilot_models_endpoint: None,
    };
    let store = MemoryCredentialStore::default();
    save_github_copilot_tokens(&store, &signed_in).unwrap();
    let first_session = GitHubCopilotTokens {
        copilot_token: Some("copilot".into()),
        ..signed_in.clone()
    };
    save_refreshed_tokens(
        &store,
        GITHUB_COPILOT_TOKENS_ACCOUNT,
        &signed_in,
        &first_session,
    )
    .unwrap();
    let rotated = GitHubCopilotTokens {
        github_access_token: "github-access-2".into(),
        github_refresh_token: Some("github-refresh-2".into()),
        ..signed_in.clone()
    };
    save_refreshed_tokens(&store, GITHUB_COPILOT_TOKENS_ACCOUNT, &signed_in, &rotated).unwrap();
    assert_eq!(
        load_github_copilot_tokens(&store)
            .unwrap()
            .and_then(|stored| stored.github_refresh_token),
        Some("github-refresh-2".into())
    );
}

// Covers: late quota refreshes cannot restore a signed-out account or
// replace a new login. Both wrappers must address their own stored tokens.
// Owner: OAuth credential persistence.
#[test]
fn late_quota_rotations_only_replace_the_original_login() {
    let store = MemoryCredentialStore::default();
    let kimi = |name: &str| AccountTokens {
        access_token: name.into(),
        refresh_token: Some(format!("refresh-{name}")),
        expires_at_unix: None,
        token_type: "Bearer".into(),
        scope: String::new(),
        expires_in: None,
    };
    let xai = |name: &str| XaiTokens {
        access_token: name.into(),
        refresh_token: Some(format!("refresh-{name}")),
        expires_at_unix: None,
        id_token: None,
    };
    kimi_code().save(&store, &kimi("old")).unwrap();
    save_xai_tokens(&store, &xai("old")).unwrap();
    kimi_code()
        .save_renewed(&store, &kimi("old"), &kimi("next"))
        .unwrap();
    save_refreshed_xai_tokens(&store, &xai("old"), &xai("next")).unwrap();
    assert_eq!(
        kimi_code().saved_tokens(&store).unwrap(),
        Some(kimi("next"))
    );
    assert_eq!(load_xai_tokens(&store).unwrap(), Some(xai("next")));
    store.delete_secret(kimi_code().account).unwrap();
    save_xai_tokens(&store, &xai("other")).unwrap();
    kimi_code()
        .save_renewed(&store, &kimi("next"), &kimi("late"))
        .unwrap();
    save_refreshed_xai_tokens(&store, &xai("next"), &xai("late")).unwrap();
    assert_eq!(kimi_code().saved_tokens(&store).unwrap(), None);
    assert_eq!(load_xai_tokens(&store).unwrap(), Some(xai("other")));
}

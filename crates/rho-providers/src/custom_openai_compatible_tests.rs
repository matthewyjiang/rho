use super::super::{
    CatalogReasoningPolicy, OpenAiCompatibleApi, ProviderAuthKind, ProviderId, ProviderModelSource,
    ProviderRuntime, UnknownEffortPolicy,
};
use super::{
    custom_openai_compatible_provider, custom_openai_compatible_providers,
    custom_provider_registry_test_lock, install_custom_openai_compatible_providers,
    intern_custom_openai_compatible_providers, is_custom_provider_api_key_auth,
    reset_custom_openai_compatible_providers_for_tests, validate_custom_provider_name,
    CustomProviderSpec, CustomProviderThreadScope,
};
use crate::openai_compatible_dialect::OpenAiCompatibleDialect;
use crate::protocol::openai_chat::ChatToolCallPolicy;

fn restore_empty() {
    reset_custom_openai_compatible_providers_for_tests();
}

struct RestoreCustomProviders;

impl Drop for RestoreCustomProviders {
    fn drop(&mut self) {
        restore_empty();
    }
}

// Covers: custom names must not collide with built-ins or break /model provider/model
// Owner: provider registry
#[test]
fn custom_provider_names_reject_reserved_and_invalid_values() {
    for name in [
        "",
        "all",
        "claude-code",
        "antigravity",
        "devin",
        "openai",
        "openrouter-oauth",
        "Composer",
        "vllm/local",
        "1host",
    ] {
        assert!(
            validate_custom_provider_name(name).is_err(),
            "expected {name:?} to be rejected"
        );
    }
    validate_custom_provider_name("composer").unwrap();
    validate_custom_provider_name("vllm-local").unwrap();
}

// Covers: installed custom hosts resolve as OpenAI-compatible with optional API key
// Owner: provider registry
#[test]
fn install_custom_providers_makes_openai_compatible_hosts() {
    let _lock = custom_provider_registry_test_lock();
    restore_empty();
    let _restore = RestoreCustomProviders;
    install_custom_openai_compatible_providers(["composer", "vllm"]).unwrap();

    let composer = custom_openai_compatible_provider("composer").expect("composer");
    assert_eq!(composer.id, ProviderId::OpenAiCompatible);
    assert_eq!(composer.name, "composer");
    assert_eq!(composer.display_name, "composer");
    assert_eq!(
        composer.model_source,
        ProviderModelSource::CachedProviderModels
    );
    assert_eq!(
        composer.catalog_reasoning,
        CatalogReasoningPolicy::ExactAdvertised
    );
    assert!(composer.is_custom_openai_compatible());
    assert!(matches!(
        composer.runtime,
        ProviderRuntime::OpenAiCompatible {
            dialect: OpenAiCompatibleDialect::Custom,
            ..
        }
    ));
    assert_eq!(
        OpenAiCompatibleDialect::Custom.chat_tool_call_policy(),
        ChatToolCallPolicy::Lenient
    );
    assert!(!composer.is_keyless());
    assert!(composer.has_none_auth());
    assert_eq!(
        composer.unknown_effort(),
        UnknownEffortPolicy::SendRequested
    );
    assert!(matches!(
        composer.default_auth().auth_kind,
        ProviderAuthKind::None
    ));
    let api_key = composer
        .auth_mode("composer-api-key")
        .expect("custom hosts expose an optional API key mode");
    assert!(matches!(
        api_key.auth_kind,
        ProviderAuthKind::ApiKey { account, env_var, .. }
            if account == "provider:composer:api-key" && env_var == "RHO_COMPOSER_API_KEY"
    ));
    assert_eq!(
        crate::provider::resolve_auth_mode("composer-api-key")
            .map(|(descriptor, mode)| (descriptor.name, mode.id)),
        Some(("composer", "composer-api-key"))
    );
    let listed = crate::provider::providers();
    assert!(
        listed
            .iter()
            .any(|descriptor| descriptor.name == "composer")
            && listed.iter().any(|descriptor| descriptor.name == "vllm"),
        "each custom name must appear as its own provider"
    );
    assert_eq!(
        crate::provider::provider_descriptor("composer").map(|descriptor| descriptor.name),
        Some("composer")
    );
    assert_eq!(
        crate::provider::provider_descriptor("vllm").map(|descriptor| descriptor.name),
        Some("vllm")
    );
    assert_eq!(
        custom_openai_compatible_providers()
            .iter()
            .map(|descriptor| descriptor.name)
            .collect::<Vec<_>>(),
        ["composer", "vllm"]
    );
    let composer_group = crate::model::catalog::login_groups()
        .into_iter()
        .find(|group| group.id == "composer")
        .expect("installed custom hosts are login groups");
    assert_eq!(composer_group.methods.len(), 1);
    assert_eq!(composer_group.methods[0].target.auth, "composer-api-key");
    assert!(crate::model::catalog::login_groups()
        .iter()
        .any(|group| group.id == "vllm"));
    assert!(
        crate::model::catalog::login_targets()
            .iter()
            .any(|target| target.auth == "composer-api-key" && target.provider == "composer"),
        "installed custom hosts must be login targets for optional API keys"
    );

    restore_empty();
    assert!(custom_openai_compatible_provider("composer").is_none());
}

// Covers: a borrowed catalog slug becomes the host's models.dev upstream
// Owner: provider registry
#[test]
fn custom_host_catalog_slug_becomes_metadata_upstream() {
    let _lock = custom_provider_registry_test_lock();
    restore_empty();
    let _restore = RestoreCustomProviders;
    install_custom_openai_compatible_providers([
        CustomProviderSpec::new("cliproxyapi", Some("llmgateway")),
        // A blank slug borrows nothing.
        CustomProviderSpec::new("blank", Some("  ")),
        CustomProviderSpec::new("vllm", None),
    ])
    .unwrap();

    let borrowed = custom_openai_compatible_provider("cliproxyapi").unwrap();
    assert_eq!(borrowed.metadata_upstream, "llmgateway");
    assert_eq!(borrowed.name, "cliproxyapi");
    assert_eq!(
        custom_openai_compatible_provider("blank")
            .unwrap()
            .metadata_upstream,
        "blank"
    );
    assert_eq!(
        custom_openai_compatible_provider("vllm")
            .unwrap()
            .metadata_upstream,
        "vllm"
    );
    assert_eq!(
        borrowed.catalog_lookup(),
        crate::provider::CatalogLookupMode::Slug
    );
}

// Covers: repointing catalog must not keep serving the previously leaked slug
// Owner: provider registry
#[test]
fn custom_host_catalog_change_reinterns_the_descriptor() {
    let _lock = custom_provider_registry_test_lock();
    restore_empty();
    let _restore = RestoreCustomProviders;
    install_custom_openai_compatible_providers([CustomProviderSpec::new(
        "cliproxyapi",
        Some("llmgateway"),
    )])
    .unwrap();
    install_custom_openai_compatible_providers([CustomProviderSpec::new(
        "cliproxyapi",
        Some("openai-codex"),
    )])
    .unwrap();

    assert_eq!(
        custom_openai_compatible_provider("cliproxyapi")
            .unwrap()
            .metadata_upstream,
        "openai-codex"
    );
}

// Covers: catalog_mode = model-id must intern and re-intern independently of catalog
// Owner: provider registry
#[test]
fn custom_host_model_id_lookup_reinterns_the_descriptor() {
    let _lock = custom_provider_registry_test_lock();
    restore_empty();
    let _restore = RestoreCustomProviders;
    install_custom_openai_compatible_providers([CustomProviderSpec::new(
        "cliproxyapi",
        Some("llmgateway"),
    )])
    .unwrap();
    assert_eq!(
        custom_openai_compatible_provider("cliproxyapi")
            .unwrap()
            .catalog_lookup(),
        crate::provider::CatalogLookupMode::Slug
    );

    install_custom_openai_compatible_providers([CustomProviderSpec::new("cliproxyapi", None)
        .with_catalog_lookup(crate::provider::CatalogLookupMode::ModelId)])
    .unwrap();

    let host = custom_openai_compatible_provider("cliproxyapi").unwrap();
    assert_eq!(
        host.catalog_lookup(),
        crate::provider::CatalogLookupMode::ModelId
    );
    assert_eq!(host.metadata_upstream, "cliproxyapi");
}

// Covers: stale leaked descriptor after api flip
// Owner: provider registry
#[test]
fn custom_host_api_change_reinterns_the_descriptor() {
    let _lock = custom_provider_registry_test_lock();
    restore_empty();
    let _restore = RestoreCustomProviders;
    install_custom_openai_compatible_providers(["api-flip-host"]).unwrap();
    let chat = custom_openai_compatible_provider("api-flip-host").unwrap();
    assert_eq!(
        chat.openai_compatible_api(),
        OpenAiCompatibleApi::ChatCompletions
    );
    let chat_ptr = chat as *const _;
    let spec =
        CustomProviderSpec::new("api-flip-host", None).with_api(OpenAiCompatibleApi::Responses);
    intern_custom_openai_compatible_providers([spec]).unwrap();
    let pending = super::interned_custom_provider("api-flip-host").unwrap();
    assert_eq!(
        pending.openai_compatible_api(),
        OpenAiCompatibleApi::Responses
    );
    assert_eq!(
        custom_openai_compatible_provider("api-flip-host"),
        Some(chat)
    );

    install_custom_openai_compatible_providers([
        CustomProviderSpec::new("api-flip-host", None).with_api(OpenAiCompatibleApi::Responses)
    ])
    .unwrap();
    let responses = custom_openai_compatible_provider("api-flip-host").unwrap();
    assert_eq!(
        responses.openai_compatible_api(),
        OpenAiCompatibleApi::Responses
    );
    let responses_ptr = responses as *const _;
    assert_ne!(chat_ptr, responses_ptr);

    install_custom_openai_compatible_providers([
        CustomProviderSpec::new("api-flip-host", None).with_api(OpenAiCompatibleApi::Responses)
    ])
    .unwrap();
    assert_eq!(
        custom_openai_compatible_provider("api-flip-host").unwrap() as *const _,
        responses_ptr
    );
}

// Covers: a later config replaces the active custom provider set
// Owner: provider registry
#[test]
fn install_custom_providers_replaces_the_active_set() {
    let _lock = custom_provider_registry_test_lock();
    restore_empty();
    let _restore = RestoreCustomProviders;
    install_custom_openai_compatible_providers(["composer"]).unwrap();
    install_custom_openai_compatible_providers(["vllm"]).unwrap();

    assert!(custom_openai_compatible_provider("composer").is_none());
    assert!(custom_openai_compatible_provider("vllm").is_some());
    assert_eq!(
        custom_openai_compatible_providers()
            .iter()
            .map(|descriptor| descriptor.name)
            .collect::<Vec<_>>(),
        ["vllm"]
    );
    assert!(crate::provider::provider_descriptor("composer").is_none());
    assert!(crate::provider::provider_descriptor("vllm").is_some());
}

// Covers: a runtime overlay must not replace another runtime's process-wide names
// Owner: provider registry
#[test]
fn thread_scope_does_not_replace_process_active_providers() {
    let _lock = custom_provider_registry_test_lock();
    restore_empty();
    let _restore = RestoreCustomProviders;
    install_custom_openai_compatible_providers(["composer"]).unwrap();
    let overlay = intern_custom_openai_compatible_providers(["vllm"]).unwrap();
    {
        let _scope = CustomProviderThreadScope::enter(overlay);
        assert!(crate::provider::provider_descriptor("vllm").is_some());
        assert!(crate::provider::provider_descriptor("composer").is_none());
    }
    assert!(crate::provider::provider_descriptor("composer").is_some());
    assert!(crate::provider::provider_descriptor("vllm").is_none());
}

#[test]
fn custom_api_key_auth_ids_accept_valid_host_names_only() {
    assert!(is_custom_provider_api_key_auth("vllm-api-key"));
    assert!(is_custom_provider_api_key_auth("composer-api-key"));
    assert!(!is_custom_provider_api_key_auth("openai-api-key"));
    assert!(!is_custom_provider_api_key_auth("api-key"));
    assert!(!is_custom_provider_api_key_auth("vllm"));
}

// Covers: model discovery must use a stored key instead of probing anonymously
// Owner: provider registry
#[test]
fn discovery_auth_prefers_a_stored_key_over_the_keyless_default() {
    use crate::credentials::{CredentialStore, MemoryCredentialStore};

    let _lock = custom_provider_registry_test_lock();
    restore_empty();
    let _restore = RestoreCustomProviders;
    install_custom_openai_compatible_providers(["composer"]).unwrap();
    let descriptor = custom_openai_compatible_provider("composer").unwrap();

    let store = MemoryCredentialStore::default();
    assert_eq!(
        descriptor.discovery_auth(&store).id,
        "none",
        "a host with no stored key is probed anonymously"
    );

    store
        .set_secret("provider:composer:api-key", "composer-secret")
        .unwrap();
    assert_eq!(
        descriptor.discovery_auth(&store).id,
        "composer-api-key",
        "a stored key must be used so discovery does not 401"
    );
}

// Covers: custom-host env overrides must be stripped from child processes
// Owner: provider registry
#[test]
fn credential_env_vars_include_interned_custom_hosts() {
    let _lock = custom_provider_registry_test_lock();
    restore_empty();
    let _restore = RestoreCustomProviders;
    intern_custom_openai_compatible_providers(["envfilter-host"]).unwrap();
    assert!(
        crate::credential_env_vars()
            .iter()
            .any(|name| name == "RHO_ENVFILTER_HOST_API_KEY"),
        "interned custom hosts must appear in the child-process strip list"
    );
}

// Covers: a live RHO_*_API_KEY is stripped even before its host is interned
// Owner: provider registry
#[test]
fn credential_env_vars_include_live_rho_api_key_overrides() {
    let vars = crate::provider::credential_env_vars_from([
        "RHO_UNINTERNED_LIVE_API_KEY",
        "PATH",
        "RHO_AUDIT_API_KEY_7f3a",
    ]);
    for search_key in [
        "EXA_API_KEY",
        "BRAVE_SEARCH_API_KEY",
        "BRAVE_API_KEY",
        "FIRECRAWL_API_KEY",
    ] {
        assert!(
            vars.iter().any(|name| name == search_key),
            "search credentials must be stripped from subprocesses"
        );
    }
    assert!(
        vars.iter()
            .any(|name| name == "RHO_UNINTERNED_LIVE_API_KEY"),
        "currently set RHO_*_API_KEY overrides must be stripped before intern"
    );
    assert!(
        !vars
            .iter()
            .any(|name| name == "PATH" || name == "RHO_AUDIT_API_KEY_7f3a"),
        "non-override names must not be stripped"
    );
}

// Covers: an overlay cannot move a stored key between profiles or API paths.
// Owner: provider registry and credential resolution
#[test]
fn cliproxyapi_key_follows_endpoint_not_visible_name_or_wire() {
    use super::CliProxyApi;
    use crate::credentials::{load_provider_api_key, save_provider_api_key, MemoryCredentialStore};
    let _lock = custom_provider_registry_test_lock();
    let _restore = RestoreCustomProviders;
    let name = CliProxyApi::NAME;
    let store = MemoryCredentialStore::default();
    install_custom_openai_compatible_providers([name]).unwrap();
    save_provider_api_key(&store, name, "legacy").unwrap();
    let scope = |url: &str, api| {
        CliProxyApi {
            base_url: &url.parse().unwrap(),
            api,
        }
        .intern_with(std::iter::empty())
        .unwrap()
    };
    let a = scope("https://example.test/a/", OpenAiCompatibleApi::Responses);
    let b = scope("https://example.test/b", OpenAiCompatibleApi::Responses);
    let chat = scope(
        "https://example.test/a",
        OpenAiCompatibleApi::ChatCompletions,
    );
    let key = || load_provider_api_key(&store, name).unwrap();
    {
        let _a = CustomProviderThreadScope::enter(a);
        assert_eq!(key(), None);
        let auth = custom_openai_compatible_provider(name)
            .unwrap()
            .auth_modes()
            .find(|mode| mode.auth_kind != ProviderAuthKind::None)
            .unwrap()
            .id;
        assert!(is_custom_provider_api_key_auth(auth));
        save_provider_api_key(&store, auth, "profile").unwrap();
        {
            let _b = CustomProviderThreadScope::enter(b);
            assert!(save_provider_api_key(&store, auth, "stale").is_err());
            assert_eq!(key(), None);
        }
        let _chat = CustomProviderThreadScope::enter(chat);
        assert_eq!(key().as_deref(), Some("profile"));
    }
    assert_eq!(key().as_deref(), Some("legacy"));
}

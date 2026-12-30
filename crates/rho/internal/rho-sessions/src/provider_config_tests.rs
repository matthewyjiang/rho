use super::*;

// Covers: neither a late key answer nor rollback after refusal may replace another edit.
// Owner: provider profile persistence.
#[test]
fn cliproxyapi_edits_require_the_expected_profile() -> anyhow::Result<()> {
    let mut providers = ProviderConfigs::default();
    let mut first = ProxySetup::start(&providers)?.unwrap();
    first.set_base("https://host.example/first/v1")?;
    first.apply(&mut providers)?;
    let mut second = ProxySetup::start(&providers)?.unwrap();
    second.set_base("https://host.example/second/v1")?;
    second.apply(&mut providers)?;
    let current = providers.clone();
    assert!(first.restore(&mut providers).is_err());
    assert!(first.apply(&mut providers).is_err());
    pretty_assertions::assert_eq!(providers, current);
    Ok(())
}

#[test]
fn config_normalizes_provider_profiles_for_top_level_and_internal_models() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[model]\nprovider = \"openrouter-oauth\"\nmodel = \"anthropic/claude-sonnet-4\"\nauth = \"openrouter-api-key\"\n[internal_agents.session-title]\nprovider = \"openrouter\"\nmodel = \"anthropic/claude-sonnet-4\"\nauth = \"openrouter-oauth\"\n",
    )
    .unwrap();

    let config = Config::load(Some(path)).unwrap();

    assert_eq!(
        (
            config.expect_conversation_model().provider.as_str(),
            config.expect_conversation_model().auth.as_str()
        ),
        ("openrouter", "openrouter-oauth")
    );
    let title = config.internal_agent_model("session-title").unwrap();
    assert_eq!(
        (
            title.expect_rho().provider.as_str(),
            title.expect_rho().auth.as_str()
        ),
        ("openrouter", "openrouter-oauth")
    );
}

#[test]
fn config_canonicalizes_legacy_poolside_wire_model_ids() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[model]\nprovider = \"poolside\"\nmodel = \"poolside/laguna-m.1\"\nauth = \"poolside-api-key\"\n[internal_agents.session-title]\nprovider = \"poolside\"\nmodel = \"poolside/poolside/laguna-m.1\"\nauth = \"poolside-api-key\"\n",
    )
    .unwrap();

    let config = Config::load(Some(path)).unwrap();

    assert_eq!(config.expect_conversation_model().provider, "poolside");
    assert_eq!(config.expect_conversation_model().model, "laguna-m.1");
    let title = config.internal_agent_model("session-title").unwrap();
    assert_eq!(title.expect_rho().provider, "poolside");
    assert_eq!(title.expect_rho().model, "laguna-m.1");
}

// Covers: first-run config must not invent a default Ollama endpoint
// Owner: provider config
#[test]
fn default_config_omits_ollama_endpoint_until_login_or_explicit_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    Config::default().save(Some(path.clone())).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        !saved.contains("[providers.ollama]"),
        "first-run config must not write a default Ollama endpoint: {saved}"
    );

    let mut config = Config::default();
    config
        .providers
        .set_endpoint("ollama", rho_providers::provider::OLLAMA_API_BASE)
        .unwrap();
    config.save(Some(path.clone())).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(
        saved.contains("[providers.ollama]"),
        "explicit Ollama login must persist the endpoint: {saved}"
    );
    assert!(
        saved.contains(&format!(
            "base_url = \"{}\"",
            rho_providers::provider::OLLAMA_API_BASE
        )),
        "saved Ollama endpoint must keep the submitted URL: {saved}"
    );
}

// Covers: config load must use one validated endpoint write path
// Owner: provider config
#[test]
fn set_endpoint_updates_supported_providers_and_rejects_others() {
    let mut providers = ProviderConfigs::default();

    providers
        .set_endpoint("ollama", "http://10.0.0.5:11434/v1")
        .unwrap();
    assert_eq!(
        providers
            .ollama
            .as_ref()
            .expect("ollama endpoint")
            .base_url
            .as_str(),
        "http://10.0.0.5:11434/v1"
    );

    providers
        .set_endpoint("composer", "http://127.0.0.1:8787/v1")
        .unwrap();
    assert_eq!(
        providers.custom["composer"].base_url.as_str(),
        "http://127.0.0.1:8787/v1"
    );

    let unsupported = providers
        .set_endpoint("openai", "https://api.openai.com/v1")
        .unwrap_err();
    assert!(
        format!("{unsupported:#}").contains("conflicts with a built-in provider"),
        "{unsupported:#}"
    );

    let invalid = providers
        .set_endpoint("ollama", "file:///tmp/ollama")
        .unwrap_err();
    assert!(
        format!("{invalid:#}").contains("providers.ollama.base_url"),
        "{invalid:#}"
    );
}

// Covers: built-in hosts resolve their default API base with no config override
// Owner: provider config
#[test]
fn built_in_providers_resolve_default_endpoint_without_config() {
    let config = Config::default();

    for (provider, expected) in [
        (
            "qwen-token-plan",
            rho_providers::provider::QWEN_TOKEN_PLAN_API_BASE,
        ),
        ("meta", rho_providers::provider::META_API_BASE),
        ("minimax", rho_providers::provider::MINIMAX_API_BASE),
    ] {
        assert_eq!(
            config
                .resolved_provider_endpoint(provider)
                .unwrap()
                .as_str(),
            expected,
            "{provider}"
        );
    }
}

// Covers: user-defined OpenAI-compatible hosts keep their configured base URL
// Owner: provider config
#[test]
fn custom_openai_compatible_resolves_configured_endpoint() {
    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[model]\nprovider = \"composer\"\nmodel = \"composer-2.5\"\n[providers.custom.composer]\nbase_url = \"http://127.0.0.1:8787/v1\"\n",
    )
    .unwrap();

    let config = Config::load(Some(path)).unwrap();

    assert_eq!(config.expect_conversation_model().provider, "composer");
    assert_eq!(config.expect_conversation_model().auth, "none");
    assert_eq!(
        config
            .resolved_provider_endpoint("composer")
            .unwrap()
            .as_str(),
        "http://127.0.0.1:8787/v1"
    );
}

// Covers: a stored custom key must win over a saved `auth = "none"`, for the
// conversation at restart and for an internal agent at each run, while a host
// with no stored key stays keyless
// Owner: provider config
#[test]
fn custom_openai_compatible_promotes_stored_key_over_keyless() {
    use rho_providers::credentials::{CredentialStore, MemoryCredentialStore};

    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[model]\nprovider = \"composer\"\nmodel = \"composer-2.5\"\nauth = \"none\"\n[internal_agents.permission-classifier]\nprovider = \"composer\"\nmodel = \"judge\"\nauth = \"none\"\n[providers.custom.composer]\nbase_url = \"http://127.0.0.1:8787/v1\"\n",
    )
    .unwrap();

    let store = MemoryCredentialStore::default();
    let mut config = Config::load(Some(path)).unwrap();
    let classifier = config
        .internal_agent_model(crate::config::agent_keys::PERMISSION_CLASSIFIER_AGENT_ID)
        .unwrap()
        .expect_rho()
        .clone();
    assert!(!config.promote_stored_custom_auth(&store));
    assert_eq!(classifier.auth_for(&config.providers, &store), "none");

    store
        .set_secret("provider:composer:api-key", "composer-secret")
        .unwrap();
    assert!(config.promote_stored_custom_auth(&store));
    assert_eq!(config.expect_conversation_model().auth, "composer-api-key");
    assert_eq!(
        classifier.auth_for(&config.providers, &store),
        "composer-api-key"
    );
}

// Covers: an internal agent takes the stored key of its own config's
// CLIProxyAPI endpoint, whichever endpoint the process has active, so a
// session that saw the endpoint change neither misses its key nor asks for
// the other endpoint's
// Owner: provider config
#[test]
fn an_internal_agent_uses_the_key_of_its_own_endpoint() {
    use rho_providers::credentials::{save_provider_api_key, MemoryCredentialStore};

    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
    let config = |port: u16| {
        Config::parse_settings(&format!(
            "[internal_agents.permission-classifier]\nprovider = \"cliproxyapi\"\nmodel = \"judge\"\nauth = \"none\"\n[providers.cliproxyapi]\nbase_url = \"http://127.0.0.1:{port}/v1\"\n"
        ))
        .unwrap()
    };
    let (keyed, keyless) = (config(1), config(2));
    let store = MemoryCredentialStore::default();
    {
        let _scope = keyed.providers.thread_scope().unwrap();
        save_provider_api_key(&store, "cliproxyapi", "secret").unwrap();
    }
    let sends_key = |config: &Config| {
        config
            .internal_agent_model(crate::config::agent_keys::PERMISSION_CLASSIFIER_AGENT_ID)
            .unwrap()
            .expect_rho()
            .auth_for(&config.providers, &store)
            != "none"
    };
    for active in [&keyed, &keyless] {
        active.providers.activate().unwrap();
        assert_eq!((sends_key(&keyed), sends_key(&keyless)), (true, false));
    }
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: startup must not write keyed custom auth back to `none`
// Owner: provider config
#[test]
fn custom_openai_compatible_keeps_keyed_auth_when_store_is_empty() {
    use rho_providers::credentials::MemoryCredentialStore;

    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[model]\nprovider = \"composer\"\nmodel = \"composer-2.5\"\nauth = \"composer-api-key\"\n[providers.custom.composer]\nbase_url = \"http://127.0.0.1:8787/v1\"\n",
    )
    .unwrap();

    let store = MemoryCredentialStore::default();
    let mut config = Config::load(Some(path)).unwrap();
    assert_eq!(config.expect_conversation_model().auth, "composer-api-key");
    assert!(!config.promote_stored_custom_auth(&store));
    assert_eq!(config.expect_conversation_model().auth, "composer-api-key");
}

// Covers: endpoint updates change only their declared fields, so current and
// future provider options cannot be erased by an incomplete copy list.
// Owner: provider config
#[test]
fn endpoint_updates_preserve_unrelated_custom_options() {
    let mut providers = ProviderConfigs::default();
    let original = ProviderEndpointConfig {
        base_url: Url::parse("http://127.0.0.1:8317/v1").unwrap(),
        catalog: Some("llmgateway".into()),
        catalog_lookup: rho_providers::provider::CatalogLookupMode::Slug,
        api: rho_providers::provider::OpenAiCompatibleApi::Responses,
        edit_tool: Some(rho_tools::EditFormat::ApplyPatch),
        prompt_cache_ttl: Some(std::time::Duration::from_secs(3600)),
        request_compression: Some(rho_providers::providers::RequestCompression::Zstd),
        auth: Some(
            crate::credential_command::CredentialCommandConfig::new(vec!["~/bin/token".into()])
                .unwrap(),
        ),
    };
    providers
        .custom
        .insert("cliproxyapi".into(), original.clone());

    providers
        .set_endpoint("cliproxyapi", "http://127.0.0.1:8318/v1")
        .unwrap();
    let mut expected = original;
    expected.base_url = Url::parse("http://127.0.0.1:8318/v1").unwrap();
    assert_eq!(providers.custom["cliproxyapi"], expected);

    providers
        .set_custom_endpoint(
            "cliproxyapi",
            "http://127.0.0.1:8319/v1",
            rho_providers::provider::OpenAiCompatibleApi::ChatCompletions,
        )
        .unwrap();
    expected.base_url = Url::parse("http://127.0.0.1:8319/v1").unwrap();
    expected.api = rho_providers::provider::OpenAiCompatibleApi::ChatCompletions;
    assert_eq!(providers.custom["cliproxyapi"], expected);
}

// Covers: a custom provider can choose Auto's edit format without overriding a
// globally pinned edit preference, and the choice survives config persistence.
// Owner: provider config
#[test]
fn custom_provider_edit_tool_configures_auto_resolution() {
    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[model]\nprovider = \"vllm\"\nmodel = \"qwen2.5-coder\"\n[providers.custom.vllm]\nbase_url = \"http://127.0.0.1:8000/v1\"\nedit_tool = \"apply_patch\"\n[behavior]\nedit_tool = \"auto\"\n",
    )
    .unwrap();

    let mut config = Config::load(Some(path.clone())).unwrap();

    assert_eq!(
        config.resolved_edit_tool(),
        rho_tools::EditFormat::ApplyPatch
    );
    config.edit_tool = crate::config::EditTool::Pinned(rho_tools::EditFormat::StrReplace);
    assert_eq!(
        config.resolved_edit_tool(),
        rho_tools::EditFormat::StrReplace
    );

    config.save(Some(path.clone())).unwrap();
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(
        saved.contains("edit_tool = \"apply_patch\""),
        "saved config must keep the custom provider edit tool: {saved}"
    );
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: every custom endpoint option loads, interns into provider
// construction, and survives a settings write and reload, while an omitted
// api stays Chat Completions. A host with a credential command takes only
// that auth mode, and a selection saved as keyless moves to it.
// Owner: provider config
#[test]
fn custom_endpoint_options_load_intern_and_persist() {
    use rho_providers::provider::{
        interned_custom_provider, CatalogLookupMode, OpenAiCompatibleApi,
    };

    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[model]\nprovider = \"composer\"\nmodel = \"gpt-5.6\"\nauth = \"none\"\n[providers.custom.composer]\nbase_url = \"http://127.0.0.1:8787/v1\"\ncatalog_mode = \"model-id\"\nauth = { command = [\"~/bin/token\", \"--host\", \"composer\"] }\n[providers.custom.litellm]\nbase_url = \"http://127.0.0.1:4000/v1\"\napi = \"responses\"\ncatalog = \"llmgateway\"\nprompt_cache_ttl = \"1h\"\nrequest_compression = \"zstd\"\n",
    )
    .unwrap();

    let config = Config::load(Some(path.clone())).unwrap();

    let litellm = &config.providers.custom["litellm"];
    assert_eq!(
        (
            litellm.api,
            litellm.catalog.as_deref(),
            litellm.prompt_cache_ttl,
            litellm.request_compression,
        ),
        (
            OpenAiCompatibleApi::Responses,
            Some("llmgateway"),
            Some(std::time::Duration::from_secs(3600)),
            Some(rho_providers::providers::RequestCompression::Zstd),
        )
    );
    let composer = &config.providers.custom["composer"];
    assert_eq!(
        (
            composer.api,
            composer.catalog_lookup,
            composer.auth.as_ref().map(|auth| auth.command().to_vec()),
        ),
        (
            OpenAiCompatibleApi::ChatCompletions,
            CatalogLookupMode::ModelId,
            Some(vec![
                "~/bin/token".into(),
                "--host".into(),
                "composer".into()
            ]),
        )
    );
    assert_eq!(config.expect_conversation_model().auth, "composer-command");
    let litellm = interned_custom_provider("litellm").unwrap();
    let composer = interned_custom_provider("composer").unwrap();
    let auth_ids = |descriptor: &rho_providers::provider::ProviderDescriptor| {
        descriptor
            .auth_modes()
            .map(|mode| mode.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (
            litellm.openai_compatible_api(),
            composer.openai_compatible_api(),
            composer.catalog_lookup(),
            auth_ids(litellm),
            auth_ids(composer),
        ),
        (
            OpenAiCompatibleApi::Responses,
            OpenAiCompatibleApi::ChatCompletions,
            CatalogLookupMode::ModelId,
            vec!["none", "litellm-api-key"],
            vec!["composer-command"],
        )
    );

    config.save(Some(path.clone())).unwrap();
    let reloaded = Config::load(Some(path)).unwrap();
    assert_eq!(reloaded.providers, config.providers);
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
}

// Covers: invalid endpoint options fail config load naming the offending
// field, and Ollama refuses the custom-only options.
// Owner: provider config
#[test]
fn invalid_endpoint_options_name_the_offending_field() {
    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    let custom = "[providers.custom.cliproxy]\nbase_url = \"http://127.0.0.1:8317/v1\"\n";
    let ollama = "[providers.ollama]\nbase_url = \"http://127.0.0.1:11434/v1\"\n";
    let cases = [
        (
            "model-qualified catalog",
            format!("{custom}catalog = \"anthropic/claude-sonnet-4-5\"\n"),
            "providers.custom.cliproxy.catalog",
        ),
        (
            "comma catalog",
            format!("{custom}catalog = \"a,b\"\n"),
            "must not contain ','",
        ),
        (
            "unknown catalog_mode",
            format!("{custom}catalog_mode = \"owner-model\"\n"),
            "providers.custom.cliproxy.catalog_mode",
        ),
        (
            "catalog_mode with catalog",
            format!("{custom}catalog = \"llmgateway\"\ncatalog_mode = \"model-id\"\n"),
            "cannot be combined with catalog",
        ),
        (
            "unknown api",
            format!("{custom}api = \"websocket\"\n"),
            "providers.custom.cliproxy.api",
        ),
        (
            "zero prompt_cache_ttl",
            format!("{custom}prompt_cache_ttl = \"0s\"\n"),
            "providers.custom.cliproxy.prompt_cache_ttl",
        ),
        (
            "unknown request_compression",
            format!("{custom}request_compression = \"br\"\n"),
            "providers.custom.cliproxy.request_compression",
        ),
        (
            "ollama catalog",
            format!("{ollama}catalog = \"llmgateway\"\n"),
            "providers.ollama does not accept catalog",
        ),
        (
            "ollama catalog_mode",
            format!("{ollama}catalog_mode = \"model-id\"\n"),
            "providers.ollama does not accept catalog_mode",
        ),
        (
            "ollama api",
            format!("{ollama}api = \"responses\"\n"),
            "providers.ollama does not accept api",
        ),
        (
            "ollama request_compression",
            format!("{ollama}request_compression = \"zstd\"\n"),
            "providers.ollama does not accept request_compression",
        ),
        (
            "auth command without a program",
            format!("{custom}auth = {{ command = [] }}\n"),
            "providers.custom.cliproxy.auth",
        ),
        (
            "auth command run through a shell",
            format!("{custom}auth = {{ command = [\"token --host x\"] }}\n"),
            "providers.custom.cliproxy.auth",
        ),
        (
            "ollama auth",
            format!("{ollama}auth = {{ command = [\"token\"] }}\n"),
            "providers.ollama does not accept auth",
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    for (case, table, field) in cases {
        let path = dir.path().join("config.toml");
        std::fs::write(&path, table).unwrap();

        let error = Config::load(Some(path)).unwrap_err();

        assert!(format!("{error:#}").contains(field), "{case}: {error:#}");
    }
}

// Covers: an Ollama login is recorded in config with or without a key: a
// URL-less login records the default base without overwriting a chosen one,
// logout removes it, and providers without an endpoint login are untouched.
// Owner: provider config
#[test]
fn endpoint_login_is_recorded_and_forgotten_in_config() {
    use rho_providers::provider::{provider_descriptor, OLLAMA_API_BASE};
    let ollama = *provider_descriptor("ollama").unwrap();
    let openai = *provider_descriptor("openai").unwrap();
    let base_url = |configs: &ProviderConfigs| {
        configs
            .ollama
            .as_ref()
            .map(|endpoint| endpoint.base_url.to_string())
    };

    let mut configs = ProviderConfigs::default();
    assert!(configs.awaits_endpoint_login(ollama));
    assert!(!configs.awaits_endpoint_login(openai));
    assert!(!configs.record_login(openai).unwrap());
    assert!(configs.record_login(ollama).unwrap());
    assert_eq!(base_url(&configs).as_deref(), Some(OLLAMA_API_BASE));
    assert!(!configs.awaits_endpoint_login(ollama));

    let chosen = "http://10.0.0.5:11434/v1";
    configs.set_endpoint("ollama", chosen).unwrap();
    assert!(!configs.record_login(ollama).unwrap());
    assert_eq!(base_url(&configs).as_deref(), Some(chosen));

    assert!(!configs.forget_login(openai));
    assert!(configs.forget_login(ollama));
    assert!(configs.awaits_endpoint_login(ollama));
    assert!(!configs.forget_login(ollama));
}

// Covers: saving a profile must not create a custom host or change its wire defaults.
// Owner: provider config
#[test]
fn cliproxyapi_opt_in_and_custom_namesake_round_trip_separately() {
    use rho_providers::provider::{custom_provider_registry_test_lock, provider_descriptor};
    let _lock = custom_provider_registry_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let target = dir.path().join("saved.toml");
    let custom = "[providers.custom.cliproxyapi]\nbase_url = 'https://gateway.example/private/v1'\ncatalog = 'llmgateway'";
    let profile = "[providers.cliproxyapi]";
    let chat = "[providers.cliproxyapi]\nbase_url = 'https://gateway.example/private/v1'\napi = 'chat-completions'";
    for (table, url, wire, catalog) in [
        (
            custom,
            "https://gateway.example/private/v1",
            OpenAiCompatibleApi::ChatCompletions,
            "llmgateway",
        ),
        (
            profile,
            "http://127.0.0.1:8317/v1",
            OpenAiCompatibleApi::Responses,
            "cliproxyapi",
        ),
        (
            chat,
            "https://gateway.example/private/v1",
            OpenAiCompatibleApi::ChatCompletions,
            "cliproxyapi",
        ),
    ] {
        std::fs::write(
            &path,
            format!("[model.aliases]\npinned = 'cliproxyapi/team/alias'\n{table}\n"),
        )
        .unwrap();
        let config = Config::load(Some(path.clone())).unwrap();
        config.save(Some(target.clone())).unwrap();
        let saved = Config::load(Some(target.clone())).unwrap();
        assert_eq!(config.providers, saved.providers);
        assert_eq!(
            saved.providers.custom.contains_key("cliproxyapi"),
            table == custom
        );
        let _scope = saved.providers.thread_scope().unwrap();
        let descriptor = provider_descriptor("cliproxyapi").unwrap();
        assert_eq!(descriptor.openai_compatible_api(), wire);
        assert_eq!(descriptor.metadata_upstream, catalog);
        assert_eq!(
            saved
                .resolved_provider_endpoint("cliproxyapi")
                .unwrap()
                .as_str(),
            url
        );
    }
    for invalid in [
        custom,
        "api = ''",
        "api = 'anthropic-messages'",
        "base_url = 'https://key@example.com'",
        "api_key = 'secret'",
    ] {
        std::fs::write(&path, format!("{profile}\n{invalid}\n")).unwrap();
        assert!(Config::load(Some(path.clone())).is_err(), "{invalid}");
    }
}

// Covers: Bedrock stays off, and never contacts AWS, until its table exists;
// the table round-trips with or without a region and profile, a configured
// region picks the runtime endpoint, a configured profile reaches discovery,
// and a region or profile that cannot be one fails to load.
// Owner: provider config
#[test]
fn aws_bedrock_is_off_until_its_table_is_configured() {
    let bedrock = *rho_providers::provider::provider_descriptor("aws-bedrock").unwrap();
    let eu_west_1 = rho_providers::providers::bedrock_runtime_url("eu-west-1")
        .unwrap()
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let target = dir.path().join("saved.toml");
    let cases = [
        ("", Ok((true, None, None))),
        ("[providers.aws-bedrock]\n", Ok((false, None, None))),
        (
            "[providers.aws-bedrock]\nregion = 'eu-west-1'\nprofile = 'work'\n",
            Ok((false, Some(eu_west_1.as_str()), Some("work"))),
        ),
        (
            "[providers.aws-bedrock]\nprofile = '--debug'\n",
            Err("providers.aws-bedrock.profile"),
        ),
        (
            "[providers.aws-bedrock]\nregion = 'eu-west-1.example.test'\n",
            Err("providers.aws-bedrock.region"),
        ),
        (
            "[providers.aws-bedrock]\naws_secret_access_key = 'x'\n",
            Err("aws_secret_access_key"),
        ),
    ];
    for (table, expected) in cases {
        std::fs::write(&path, table).unwrap();
        let loaded = Config::load(Some(path.clone())).map(|config| {
            config.save(Some(target.clone())).unwrap();
            let saved = Config::load(Some(target.clone())).unwrap();
            assert_eq!(config.providers, saved.providers, "{table}");
            let endpoint = saved.resolved_provider_endpoint("aws-bedrock");
            let profile = match saved.provider_model_endpoint("aws-bedrock", endpoint.as_ref()) {
                rho_providers::model::provider_models::ProviderModelEndpoint::Bedrock {
                    profile,
                    ..
                } => profile.map(String::from),
                other => panic!("{table}: {other:?}"),
            };
            (
                saved.providers.awaits_endpoint_login(bedrock),
                endpoint.map(String::from),
                profile,
            )
        });
        match expected {
            Ok((off, endpoint, profile)) => assert_eq!(
                loaded.ok(),
                Some((off, endpoint.map(String::from), profile.map(String::from))),
                "{table}"
            ),
            Err(field) => {
                let error = loaded.unwrap_err();
                assert!(format!("{error:#}").contains(field), "{table}: {error:#}");
            }
        }
    }
}

// Covers: Bedrock's login record. An AWS login records its profile and
// region, an API key's region keeps that profile, a bad profile or region is refused, a long-lived
// config adopts the file's record, and logout forgets the table.
// Owner: provider config
#[test]
fn bedrock_login_is_recorded_in_its_table_and_forgotten_on_logout() {
    let bedrock = *rho_providers::provider::provider_descriptor("aws-bedrock").unwrap();
    let mut configs = ProviderConfigs::default();
    assert!(configs.awaits_endpoint_login(bedrock));
    assert_eq!(configs.bedrock_login(), None);

    // Each step, then the record it leaves.
    type Step = fn(&mut ProviderConfigs) -> bool;
    type Record = Option<(Option<&'static str>, Option<&'static str>)>;
    let steps: [(&str, Step, Record); 6] = [
        (
            "an AWS login records its profile and region",
            |configs| {
                configs
                    .set_bedrock_aws_login(Some("work"), "us-west-2")
                    .is_ok()
            },
            Some((Some("us-west-2"), Some("work"))),
        ),
        (
            "a recorded login is not recorded over",
            |configs| {
                !configs
                    .record_login(
                        *rho_providers::provider::provider_descriptor("aws-bedrock").unwrap(),
                    )
                    .unwrap()
            },
            Some((Some("us-west-2"), Some("work"))),
        ),
        (
            "an API key's region keeps the profile",
            |configs| configs.set_bedrock_region("eu-west-1").is_ok(),
            Some((Some("eu-west-1"), Some("work"))),
        ),
        (
            "a profile that reads as a flag is refused",
            |configs| {
                configs
                    .set_bedrock_aws_login(Some("--debug"), "us-west-2")
                    .is_err()
            },
            Some((Some("eu-west-1"), Some("work"))),
        ),
        (
            "a region that is not one is refused",
            |configs| {
                configs
                    .set_bedrock_region("eu-west-1.example.test")
                    .is_err()
            },
            Some((Some("eu-west-1"), Some("work"))),
        ),
        (
            "logout forgets the table",
            |configs| {
                configs.forget_login(
                    *rho_providers::provider::provider_descriptor("aws-bedrock").unwrap(),
                )
            },
            None,
        ),
    ];
    for (name, step, expected) in steps {
        assert!(step(&mut configs), "{name}");
        assert_eq!(configs.bedrock_login(), expected, "{name}");
        assert_eq!(
            configs.awaits_endpoint_login(bedrock),
            expected.is_none(),
            "{name}"
        );
    }
    assert!(!configs.forget_login(bedrock));

    let mut on_disk = ProviderConfigs::default();
    on_disk.set_bedrock_aws_login(None, "ap-south-1").unwrap();
    configs.adopt_login(on_disk, bedrock);
    assert_eq!(configs.bedrock_login(), Some((Some("ap-south-1"), None)));
    configs.adopt_login(ProviderConfigs::default(), bedrock);
    assert!(configs.awaits_endpoint_login(bedrock));
}

// Covers: CLIProxyAPI counts as an hour of prompt cache, under either table,
// unless its table says otherwise, which a save keeps; and a host nothing is
// known of has no lifetime, though Rho assumes one.
// Owner: provider config
#[test]
fn only_a_named_or_documented_prompt_cache_ttl_is_known() {
    use rho_providers::provider::custom_provider_registry_test_lock;
    use std::time::Duration;
    let _lock = custom_provider_registry_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    // Its own file: a save in place leaves an unchanged table as it was.
    let saved = dir.path().join("saved.toml");
    let custom = |name: &str| format!("[providers.custom.{name}]\nbase_url = 'http://h/v1'\n");
    let (five, hour) = (
        Some(Duration::from_secs(300)),
        Some(Duration::from_secs(3600)),
    );
    for (table, provider, known) in [
        ("[providers.cliproxyapi]\n".to_owned(), "cliproxyapi", hour),
        (
            "[providers.cliproxyapi]\nprompt_cache_ttl = '5m'\n".to_owned(),
            "cliproxyapi",
            five,
        ),
        (custom("cliproxyapi"), "cliproxyapi", hour),
        (
            custom("cliproxyapi") + "prompt_cache_ttl = '5m'\n",
            "cliproxyapi",
            five,
        ),
        (custom("vllm"), "vllm", None),
    ] {
        std::fs::write(&path, &table).unwrap();
        Config::load(Some(path.clone()))
            .unwrap()
            .save(Some(saved.clone()))
            .unwrap();
        let providers = Config::load(Some(saved.clone())).unwrap().providers;
        assert_eq!(
            (
                providers.prompt_cache_ttl(provider),
                providers.resolved_prompt_cache_ttl(provider),
            ),
            (
                known,
                known.unwrap_or(ProviderConfigs::DEFAULT_PROMPT_CACHE_TTL)
            ),
            "{table}"
        );
    }
}

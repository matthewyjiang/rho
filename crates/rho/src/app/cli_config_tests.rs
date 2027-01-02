use clap::Parser;
use std::time::{SystemTime, UNIX_EPOCH};

use {
    crate::cli::{Cli, Command, TriggersCommand},
    rho_providers::credentials::{
        save_github_copilot_tokens, GitHubCopilotTokens, MemoryCredentialStore,
    },
    rho_providers::model::{
        provider_models::{
            replace_cached_provider_models_for_tests, set_provider_models_cache_dir_for_tests,
            with_provider_models_cache_dir_for_tests, ProviderModel,
        },
        ReasoningCapabilities, ReasoningLevelSet,
    },
    rho_sessions::config::{AuthOrigin, Config},
};

use super::{apply_overrides, refresh_model_cache, validate};
use rho_sessions::app::agent_binding::settlement::normalize_reasoning;

/// Normalizes `config`'s persisted or default reasoning, as a launch
/// without `--reasoning` does.
fn normalize_persisted_reasoning(config: &mut Config) -> bool {
    normalize_reasoning(
        config,
        rho_providers::model::ReasoningRequestSource::PersistedOrDefault,
    )
    .expect("a persisted reasoning level is never refused")
}

pub(super) fn unique_cache_dir(name: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("test clock should be after Unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "rho-cli-config-{name}-{}-{nanos}",
        std::process::id()
    ))
}

fn with_cached_provider_models<T>(provider: &str, models: Vec<&str>, f: impl FnOnce() -> T) -> T {
    let cache_dir = unique_cache_dir(provider);
    let provider_models = models
        .into_iter()
        .map(|model| ProviderModel {
            provider: provider.into(),
            model: model.into(),
            display_name: model.into(),
            context_window: None,
            max_output_tokens: None,
            reasoning_capabilities: ReasoningCapabilities::Unknown,
        })
        .collect::<Vec<_>>();
    let result = with_provider_models_cache_dir_for_tests(cache_dir.clone(), || {
        replace_cached_provider_models_for_tests(provider, &provider_models).unwrap();
        f()
    });
    let _ = std::fs::remove_dir_all(cache_dir);
    result
}

fn aliases(pairs: &[(&str, &str)]) -> rho_sessions::model_aliases::ModelAliases {
    rho_sessions::model_aliases::ModelAliases::from_entries(
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    )
    .unwrap()
}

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

// Covers: --resume and --continue are rejected for non-interactive commands before prompt work starts
// Owner: cli config validation
#[test]
fn validate_cli_rejects_session_flags_with_non_interactive_commands() {
    let resume = || Cli {
        resume: Some(Some("session-id".into())),
        ..test_cli()
    };
    let continue_latest = || Cli {
        continue_latest: true,
        ..test_cli()
    };
    for (flags, expected) in [
        (resume as fn() -> Cli, "--resume is only supported"),
        (continue_latest, "--continue is only supported"),
    ] {
        for command in [
            Command::Run {
                stdin: true,
                output_file: None,
                output: crate::cli::OutputFormat::Text,
                max_steps: None,
                timeout: None,
                no_save: false,
                detach: false,
                worktree: false,
                prompt: Vec::new(),
            },
            Command::Update {
                check: false,
                json: false,
                beta: false,
                stable: false,
            },
        ] {
            let cli = Cli {
                command: Some(command),
                ..flags()
            };

            let err = validate(&cli).unwrap_err();
            assert!(err.to_string().contains(expected));
        }
    }
}

// Covers: --prompt must not start a headless command or accept blank text.
// Owner: cli config validation
#[test]
fn validate_cli_rejects_prompt_outside_interactive_session() {
    let with_command = Cli {
        prompt: Some("ship it".into()),
        command: Some(Command::Run {
            stdin: false,
            output_file: None,
            output: crate::cli::OutputFormat::Text,
            max_steps: None,
            timeout: None,
            no_save: false,
            detach: false,
            worktree: false,
            prompt: Vec::new(),
        }),
        ..test_cli()
    };
    let error = validate(&with_command).unwrap_err();
    assert!(error.to_string().contains("--prompt is only supported"));

    let blank = Cli {
        prompt: Some("   ".into()),
        ..test_cli()
    };
    let error = validate(&blank).unwrap_err();
    assert!(error.to_string().contains("--prompt requires non-empty"));
}

// Covers: --no-save must not silently run a subcommand that ignores its persistence policy.
// Owner: CLI config validation, after successful parsing.
#[test]
fn validate_cli_rejects_no_save_with_subcommands() {
    for command in [
        vec!["run", "ship it"],
        vec!["doctor"],
        vec!["acp"],
        vec!["sessions", "list"],
        vec!["update"],
    ] {
        let args = [vec!["rho", "--no-save"], command].concat();
        let mut cli = Cli::try_parse_from(&args).unwrap();
        assert!(validate(&cli).is_err(), "{args:?}");
        cli.no_save = false;
        assert!(validate(&cli).is_ok(), "{args:?} without --no-save");
    }
    for args in [
        vec!["rho", "--no-save"],
        vec!["rho", "--no-save", "--prompt", "ship it"],
    ] {
        let cli = Cli::try_parse_from(&args).unwrap();
        assert!(cli.no_save);
        assert!(validate(&cli).is_ok(), "{args:?}");
    }
}

// Covers: --provider/--model/--auth resolve to one provider, model, and auth:
// a qualified model picks its provider's auth, legacy provider ids normalize,
// a bare --provider takes the listed default, slash-containing
// model ids stay whole under an explicit provider, an unqualified model keeps
// the configured provider, and --auth wins (alone, it selects its provider).
// An auth --auth or a retired provider name such as `xai-oauth` names is
// chosen; one filled in for another provider is not, whatever the file chose.
// Owner: cli config overrides
#[test]
fn cli_selection_overrides_resolve_provider_model_and_auth() {
    let openrouter = Some(("openrouter", &["anthropic/claude-sonnet-4"][..]));
    struct Case<'a> {
        name: &'a str,
        cached: Option<(&'a str, &'a [&'a str])>,
        configured: Option<(&'a str, &'a str, &'a str)>,
        args: &'a [&'a str],
        /// provider, model, auth
        expected: [&'a str; 3],
        origin: AuthOrigin,
    }
    let cases = [
        Case {
            name: "qualified poolside model keeps its internal id",
            cached: Some(("poolside", &["laguna-m.1"][..])),
            configured: None,
            args: &["--model", "poolside/laguna-m.1"],
            expected: ["poolside", "laguna-m.1", "poolside-api-key"],
            origin: AuthOrigin::Inferred,
        },
        Case {
            name: "legacy xai-oauth provider normalizes to xai",
            cached: None,
            configured: None,
            args: &["--provider", "xai-oauth", "--model", "grok-4.7"],
            expected: ["xai", "grok-4.7", "xai-oauth"],
            origin: AuthOrigin::Configured,
        },
        Case {
            name: "qualified model selects its provider auth",
            cached: None,
            configured: None,
            args: &["--model", "openai-codex/gpt-5.6-sol"],
            expected: ["openai-codex", "gpt-5.6-sol", "codex"],
            origin: AuthOrigin::Inferred,
        },
        Case {
            name: "bare anthropic provider takes the listed default",
            cached: Some(("anthropic", &["claude-sonnet-4-5"][..])),
            configured: None,
            args: &["--provider", "anthropic"],
            expected: ["anthropic", "claude-sonnet-4-5", "anthropic-api-key"],
            origin: AuthOrigin::Inferred,
        },
        Case {
            name: "a key may serve an explicit id without listing it",
            cached: None,
            configured: None,
            args: &["--provider", "mistral", "--model", "private-model"],
            expected: ["mistral", "private-model", "mistral-api-key"],
            origin: AuthOrigin::Inferred,
        },
        Case {
            name: "legacy provider reference keeps its chosen auth for an unlisted id",
            cached: None,
            configured: None,
            args: &["--model", "openrouter-oauth/private-model"],
            expected: ["openrouter", "private-model", "openrouter-oauth"],
            origin: AuthOrigin::Configured,
        },
        Case {
            name: "bare provider keeps its saved model over the listed preference",
            cached: Some(("openai", &["gpt-6.2-astra", "gpt-5.5"][..])),
            configured: Some(("openai", "gpt-5.5", "api-key")),
            args: &["--provider", "openai"],
            expected: ["openai", "gpt-5.5", "api-key"],
            origin: AuthOrigin::Configured,
        },
        Case {
            name: "explicit provider keeps a slash-containing model id",
            cached: openrouter,
            configured: None,
            args: &[
                "--provider",
                "openrouter",
                "--model",
                "anthropic/claude-sonnet-4",
            ],
            expected: [
                "openrouter",
                "anthropic/claude-sonnet-4",
                "openrouter-api-key",
            ],
            origin: AuthOrigin::Inferred,
        },
        Case {
            name: "unqualified model keeps the configured provider",
            cached: None,
            configured: Some(("openai-codex", "gpt-5.5", "codex")),
            args: &["--model", "gpt-5.6-sol"],
            expected: ["openai-codex", "gpt-5.6-sol", "codex"],
            origin: AuthOrigin::Configured,
        },
        Case {
            name: "--auth wins over the model provider auth",
            cached: None,
            configured: None,
            args: &["--model", "openai-codex/gpt-5.6-sol", "--auth", "api-key"],
            expected: ["openai", "gpt-5.6-sol", "api-key"],
            origin: AuthOrigin::Configured,
        },
        Case {
            name: "--auth alone selects its provider",
            cached: openrouter,
            configured: None,
            args: &["--auth", "openrouter-oauth"],
            expected: [
                "openrouter",
                "anthropic/claude-sonnet-4",
                "openrouter-oauth",
            ],
            origin: AuthOrigin::Configured,
        },
        Case {
            name: "--auth profile matches an explicit provider",
            cached: openrouter,
            configured: None,
            args: &[
                "--provider",
                "openrouter",
                "--model",
                "anthropic/claude-sonnet-4",
                "--auth",
                "openrouter-oauth",
            ],
            expected: [
                "openrouter",
                "anthropic/claude-sonnet-4",
                "openrouter-oauth",
            ],
            origin: AuthOrigin::Configured,
        },
        Case {
            name: "another provider fills in its auth for want of --auth",
            cached: None,
            configured: Some(("openai", "gpt-5.5", "api-key")),
            args: &["--provider", "xai", "--model", "grok-4.7"],
            expected: ["xai", "grok-4.7", "xai-api-key"],
            origin: AuthOrigin::Inferred,
        },
    ];
    for Case {
        name,
        cached,
        configured,
        args,
        expected,
        origin,
    } in cases
    {
        let resolve = || {
            let mut cfg = Config::default();
            if let Some((provider, model, auth)) = configured {
                cfg.set_conversation_model(
                    provider.into(),
                    model.into(),
                    auth.into(),
                    AuthOrigin::Configured,
                );
            }
            let cli = Cli::try_parse_from([&["rho"][..], args].concat()).unwrap();
            apply_overrides(&mut cfg, &cli, &MemoryCredentialStore::default()).unwrap();
            let chosen = cfg.expect_conversation_model().clone();
            (
                [chosen.provider, chosen.model, chosen.auth],
                chosen.auth_origin,
            )
        };
        let resolved = match cached {
            Some((provider, models)) => {
                with_cached_provider_models(provider, models.to_vec(), resolve)
            }
            None => {
                let cache_dir = unique_cache_dir("selection-empty");
                let resolved = with_provider_models_cache_dir_for_tests(cache_dir.clone(), resolve);
                let _ = std::fs::remove_dir_all(cache_dir);
                resolved
            }
        };
        assert_eq!(
            resolved,
            (expected.map(String::from), origin),
            "{name}: {args:?}"
        );
    }
}

// Covers: identical override flags do not count as a config change for --save
// Owner: cli config overrides
#[test]
fn identical_cli_overrides_do_not_report_change() {
    let mut cfg = Config::default();
    cfg.normalize_provider_profiles().unwrap();
    let reasoning = cfg.reasoning;
    let cli = Cli {
        reasoning: Some(reasoning),
        ..test_cli()
    };

    assert!(!apply_overrides(&mut cfg, &cli, &MemoryCredentialStore::default()).unwrap());
    assert_eq!(cfg.reasoning, reasoning);
}

// Covers: --permission-mode overrides config for the invocation without counting as --save change
// Owner: cli config overrides
#[test]
fn cli_permission_mode_override_applies_without_reporting_change() {
    let mut cfg = Config::default();
    let cli = Cli::try_parse_from(["rho", "--permission-mode", "auto"]).unwrap();

    assert!(!apply_overrides(&mut cfg, &cli, &MemoryCredentialStore::default()).unwrap());
    assert_eq!(
        cfg.permission_mode,
        rho_other_agents::permission::PermissionMode::Auto
    );
}

// Covers: the manual escape for restricted keys must not hide typos or
// retired models when the provider actually supplied a model list.
// Owner: CLI overrides
#[test]
fn fresh_list_rejects_unlisted_cli_models() {
    use rho_providers::model::catalog::ModelSelectionError;
    with_cached_provider_models("mistral", vec!["listed"], || {
        for model in ["typo", "mistral-medium-latest"] {
            let cli =
                Cli::try_parse_from(["rho", "--provider", "mistral", "--model", model]).unwrap();
            let err = apply_overrides(
                &mut Config::default(),
                &cli,
                &MemoryCredentialStore::default(),
            )
            .unwrap_err();
            assert!(matches!(
                err.downcast_ref::<ModelSelectionError>(),
                Some(ModelSelectionError::UnavailableModel { model: rejected, .. }) if rejected == model
            ));
        }
    });
}

#[test]
fn cli_github_copilot_provider_override_requires_cached_default() {
    let cache_dir = unique_cache_dir("github-copilot-empty");
    with_provider_models_cache_dir_for_tests(cache_dir.clone(), || {
        let mut cfg = Config::default();
        let cli = Cli {
            provider: Some("github-copilot".into()),
            ..test_cli()
        };

        let err = apply_overrides(&mut cfg, &cli, &MemoryCredentialStore::default()).unwrap_err();

        assert!(err.to_string().contains("--model"));
    });
    let _ = std::fs::remove_dir_all(cache_dir);
}

#[tokio::test]
async fn cli_github_copilot_provider_override_refreshes_empty_cache() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let models_url = format!("http://{}/models", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 1024];
        let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer)
            .await
            .unwrap();
        let body = r#"{"data":[{"id":"copilot-api-model"}]}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        tokio::io::AsyncWriteExt::write_all(&mut stream, reply.as_bytes())
            .await
            .unwrap();
        tokio::io::AsyncWriteExt::shutdown(&mut stream)
            .await
            .unwrap();
    });
    let cache_dir = unique_cache_dir("github-copilot-refresh");
    let store = MemoryCredentialStore::default();
    save_github_copilot_tokens(
        &store,
        &GitHubCopilotTokens {
            github_access_token: "github".into(),
            github_refresh_token: None,
            github_expires_at_unix: None,
            copilot_token: Some("copilot-test-token".into()),
            copilot_expires_at_unix: Some(i64::MAX),
            copilot_refresh_after_unix: None,
            copilot_token_endpoint: None,
            copilot_chat_endpoint: None,
            copilot_models_endpoint: Some(models_url),
        },
    )
    .unwrap();
    set_provider_models_cache_dir_for_tests(Some(cache_dir.clone()));
    let mut cfg = Config::default();
    let cli = Cli {
        provider: Some("github-copilot".into()),
        ..test_cli()
    };

    let refresh = refresh_model_cache(&cli, &cfg, &store).await;
    refresh.unwrap();
    let error = apply_overrides(&mut cfg, &cli, &store).unwrap_err();
    set_provider_models_cache_dir_for_tests(None);
    let _ = std::fs::remove_dir_all(cache_dir);

    assert!(error.to_string().contains("copilot-api-model"));
    assert!(cfg.conversation_model.is_none());
}

// Covers: a decision-model host cannot become the conversation's provider,
// whether named by --provider, swapped in by --auth after a chat --model, or
// set in config, and the error names it rather than a missing model cache.
// Owner: app startup selection
#[test]
fn decision_model_host_is_refused_as_the_chat_provider() {
    let refused = "provider 'typesafe' serves decision models, not chat models";
    let cli_cases = [
        (
            "--provider",
            Cli {
                provider: Some("typesafe".into()),
                ..test_cli()
            },
        ),
        (
            "--auth after a chat --model",
            Cli {
                model: Some("openai-codex/gpt-5.6-sol".into()),
                auth: Some("typesafe-api-key".into()),
                ..test_cli()
            },
        ),
    ];
    for (name, cli) in cli_cases {
        let mut cfg = Config::default();

        let error = apply_overrides(&mut cfg, &cli, &MemoryCredentialStore::default()).unwrap_err();

        assert_eq!(format!("{error:#}"), refused, "{name}");
    }

    let error = Config::parse_settings(
        "[model]\nprovider = \"typesafe\"\nmodel = \"jev-latest\"\nauth = \"typesafe-api-key\"\n",
    )
    .unwrap_err();
    assert_eq!(
        format!("{error:#}"),
        format!("`model.provider`: {refused} (line 2, column 12)"),
        "config"
    );
}

#[test]
fn authenticated_kimi_capabilities_normalize_stored_reasoning_without_disabling_it() {
    let cache_dir = unique_cache_dir("kimi-normalization");
    with_provider_models_cache_dir_for_tests(cache_dir.clone(), || {
        replace_cached_provider_models_for_tests(
            "kimi-code",
            &[ProviderModel {
                provider: "kimi-code".into(),
                model: "k3".into(),
                display_name: "Kimi K3".into(),
                context_window: None,
                max_output_tokens: None,
                reasoning_capabilities: ReasoningCapabilities::Levels(ReasoningLevelSet::new(
                    vec![
                        rho_sdk::ReasoningLevel::Off,
                        rho_sdk::ReasoningLevel::Low,
                        rho_sdk::ReasoningLevel::High,
                        rho_sdk::ReasoningLevel::Max,
                    ],
                )),
            }],
        )
        .unwrap();
        let mut config = Config {
            reasoning: rho_sdk::ReasoningLevel::Medium,
            ..Config::with_model("kimi-code", "k3", "kimi-oauth")
        };

        assert!(normalize_persisted_reasoning(&mut config));
        assert_eq!(config.reasoning, rho_sdk::ReasoningLevel::High);

        config.reasoning = rho_sdk::ReasoningLevel::Off;
        assert!(!normalize_persisted_reasoning(&mut config));
        assert_eq!(config.reasoning, rho_sdk::ReasoningLevel::Off);
    });
    let _ = std::fs::remove_dir_all(cache_dir);
}

#[test]
fn explicit_kimi_reasoning_is_preserved_without_authenticated_capabilities() {
    let cache_dir = unique_cache_dir("kimi-explicit-unknown");
    with_provider_models_cache_dir_for_tests(cache_dir.clone(), || {
        replace_cached_provider_models_for_tests(
            "kimi-code",
            &[ProviderModel {
                provider: "kimi-code".into(),
                model: "k3".into(),
                display_name: "Kimi K3".into(),
                context_window: None,
                max_output_tokens: None,
                reasoning_capabilities: ReasoningCapabilities::Unknown,
            }],
        )
        .unwrap();
        let mut config = Config {
            reasoning: rho_sdk::ReasoningLevel::Low,
            ..Config::with_model("kimi-code", "k3", "kimi-oauth")
        };

        assert!(!normalize_reasoning(
            &mut config,
            rho_providers::model::ReasoningRequestSource::Explicit,
        )
        .unwrap());
        assert_eq!(config.reasoning, rho_sdk::ReasoningLevel::Low);
    });
    let _ = std::fs::remove_dir_all(cache_dir);
}

#[test]
fn explicit_known_unsupported_reasoning_is_rejected() {
    let cache_dir = unique_cache_dir("kimi-explicit-unsupported");
    with_provider_models_cache_dir_for_tests(cache_dir.clone(), || {
        replace_cached_provider_models_for_tests(
            "kimi-code",
            &[ProviderModel {
                provider: "kimi-code".into(),
                model: "k3".into(),
                display_name: "Kimi K3".into(),
                context_window: None,
                max_output_tokens: None,
                reasoning_capabilities: ReasoningCapabilities::Levels(ReasoningLevelSet::new(
                    vec![
                        rho_sdk::ReasoningLevel::Off,
                        rho_sdk::ReasoningLevel::Low,
                        rho_sdk::ReasoningLevel::High,
                        rho_sdk::ReasoningLevel::Max,
                    ],
                )),
            }],
        )
        .unwrap();
        let mut config = Config {
            reasoning: rho_sdk::ReasoningLevel::Medium,
            ..Config::with_model("kimi-code", "k3", "kimi-oauth")
        };

        let error = normalize_reasoning(
            &mut config,
            rho_providers::model::ReasoningRequestSource::Explicit,
        )
        .expect_err("known unsupported reasoning should fail");

        assert!(error
            .to_string()
            .contains("does not support reasoning level 'medium'"));
        assert_eq!(config.reasoning, rho_sdk::ReasoningLevel::Medium);
    });
    let _ = std::fs::remove_dir_all(cache_dir);
}

#[test]
fn not_configurable_models_retain_persisted_preference_and_reject_explicit_control() {
    let cache_dir = unique_cache_dir("kimi-not-configurable");
    with_provider_models_cache_dir_for_tests(cache_dir.clone(), || {
        replace_cached_provider_models_for_tests(
            "kimi-code",
            &[ProviderModel {
                provider: "kimi-code".into(),
                model: "fixed".into(),
                display_name: "Fixed".into(),
                context_window: None,
                max_output_tokens: None,
                reasoning_capabilities: ReasoningCapabilities::NotConfigurable,
            }],
        )
        .unwrap();
        let mut config = Config {
            reasoning: rho_sdk::ReasoningLevel::High,
            ..Config::with_model("kimi-code", "fixed", "kimi-oauth")
        };

        assert!(!normalize_persisted_reasoning(&mut config));
        assert_eq!(config.reasoning, rho_sdk::ReasoningLevel::High);
        let error = normalize_reasoning(
            &mut config,
            rho_providers::model::ReasoningRequestSource::Explicit,
        )
        .expect_err("fixed models should reject an explicit reasoning control");
        assert!(error
            .to_string()
            .contains("does not expose configurable reasoning"));
    });
    let _ = std::fs::remove_dir_all(cache_dir);
}

#[test]
fn cli_model_override_resolves_user_defined_alias() {
    with_cached_provider_models("anthropic", vec!["claude-sonnet-4-5"], || {
        let mut cfg = Config {
            model_aliases: aliases(&[("deep", "anthropic/claude-sonnet-4-5")]),
            ..Config::default()
        };
        let cli = Cli {
            model: Some("@deep".into()),
            ..test_cli()
        };

        let changed = apply_overrides(&mut cfg, &cli, &MemoryCredentialStore::default()).unwrap();

        assert!(changed);
        assert_eq!(cfg.expect_conversation_model().provider, "anthropic");
        assert_eq!(cfg.expect_conversation_model().model, "claude-sonnet-4-5");
        assert_eq!(cfg.current_model_alias(), Some("deep"));
    });
}

// Covers: selecting a keyed custom host from the CLI without --auth uses its
// stored key instead of the keyless default, like the TUI picker (#1477).
// Owner: cli config overrides
#[test]
fn cli_custom_host_selection_without_auth_prefers_stored_key() {
    use rho_providers::credentials::CredentialStore as _;

    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    struct RestoreCustomProviders;
    impl Drop for RestoreCustomProviders {
        fn drop(&mut self) {
            rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
        }
    }
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
    let _restore = RestoreCustomProviders;
    let keyed = MemoryCredentialStore::default();
    keyed
        .set_secret("provider:keyedhost:api-key", "sk-test")
        .unwrap();
    let keyless = MemoryCredentialStore::default();
    let mut base = Config::with_model("openai-codex", "gpt-5.5", "codex");
    base.providers
        .set_endpoint("keyedhost", "http://127.0.0.1:9/v1")
        .unwrap();
    base.providers.activate().unwrap();

    with_cached_provider_models("keyedhost", vec!["vendor/model-a"], || {
        for args in [
            &["--model", "keyedhost/vendor/model-a"][..],
            &["--provider", "keyedhost", "--model", "vendor/model-a"],
        ] {
            let cli = Cli::try_parse_from([&["rho"][..], args].concat()).unwrap();
            for (store, expected_auth) in [(&keyed, "keyedhost-api-key"), (&keyless, "none")] {
                let mut cfg = base.clone();

                apply_overrides(&mut cfg, &cli, store).unwrap();

                assert_eq!(
                    (
                        cfg.expect_conversation_model().provider.as_str(),
                        cfg.expect_conversation_model().model.as_str(),
                        cfg.expect_conversation_model().auth.as_str()
                    ),
                    ("keyedhost", "vendor/model-a", expected_auth),
                    "{args:?}"
                );
            }
        }

        // A keyed auth already configured for the host survives a reselection
        // even with no stored secret; it must not drop to `none`.
        let mut configured = base.clone();
        configured.set_conversation_model(
            "keyedhost".into(),
            "vendor/model-a".into(),
            "keyedhost-api-key".into(),
            AuthOrigin::Configured,
        );
        for args in [
            &["--model", "keyedhost/vendor/model-a"][..],
            &["--provider", "keyedhost", "--model", "vendor/model-a"],
            &["--provider", "keyedhost"],
        ] {
            let mut cfg = configured.clone();
            let cli = Cli::try_parse_from([&["rho"][..], args].concat()).unwrap();
            apply_overrides(&mut cfg, &cli, &keyless).unwrap();
            assert_eq!(
                cfg.expect_conversation_model().auth,
                "keyedhost-api-key",
                "{args:?}"
            );
        }
    });
}

// Covers: switching providers must neither reuse a sibling's saved model nor
// silently run the first shipped or fetched row when no preference is listed.
// Owner: CLI selection before launch and --save
#[test]
fn bare_provider_requires_a_choice_from_the_requested_list() {
    with_cached_provider_models(
        "openai",
        vec!["@fast", "bad\nrow", "a-first", "vendor/other"],
        || {
            for (from, from_auth, to, example) in [
                ("openai-codex", "codex", "openai", "vendor/other"),
                ("openai", "api-key", "openai-codex", "gpt-6.3-astra"),
                ("openai", "api-key", "xai", "grok-4.7"),
            ] {
                let mut cfg = Config::with_model(from, "gpt-5.5", from_auth);
                let saved = cfg.conversation_model.clone();
                let cli = Cli::try_parse_from(["rho", "--provider", to, "--save"]).unwrap();
                let error =
                    apply_overrides(&mut cfg, &cli, &MemoryCredentialStore::default()).unwrap_err();
                let choices = error.downcast_ref::<super::ModelChoices>().unwrap();
                assert_eq!(choices.provider.name, to);
                if to == "openai" {
                    assert_eq!(choices.models, ["a-first", "vendor/other"]);
                }
                let message = error.to_string();
                assert!(
                    message.contains("--model") && message.contains(example),
                    "{message}"
                );
                assert_eq!(cfg.conversation_model, saved, "{to}");
            }
        },
    );
}

// Covers: a configured auth with no credentials must not beat another mode of
// the same provider that has a stored key.
// Owner: cli config overrides
#[test]
fn cli_selection_prefers_stored_key_over_configured_auth_without_credentials() {
    use rho_providers::credentials::CredentialStore as _;

    let store = MemoryCredentialStore::default();
    store
        .set_secret("provider:xai:api-key", "xai-test")
        .unwrap();
    for args in [&["--model", "xai/grok-4.7"][..], &["--provider", "xai"]] {
        let mut cfg = Config::with_model("xai", "grok-4.7", "xai-oauth");
        let cli = Cli::try_parse_from([&["rho"][..], args].concat()).unwrap();

        apply_overrides(&mut cfg, &cli, &store).unwrap();

        assert_eq!(
            cfg.expect_conversation_model().auth,
            "xai-api-key",
            "{args:?}"
        );
    }
}

// Covers: `--provider` naming a different custom host must probe its
// required model list with the stored key, or a keyed host aborts startup.
// Owner: app startup
// Same process-wide registry lock as the fetch test below.
#[allow(clippy::await_holding_lock)]
#[tokio::test(flavor = "current_thread")]
async fn cli_custom_host_refresh_uses_stored_key() {
    use rho_providers::credentials::CredentialStore as _;

    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    struct RestoreCustomProviders;
    impl Drop for RestoreCustomProviders {
        fn drop(&mut self) {
            rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
        }
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_base = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 2048];
        let bytes = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer)
            .await
            .unwrap();
        let request = String::from_utf8_lossy(&buffer[..bytes]).to_ascii_lowercase();
        let body = r#"{"data":[{"id":"vendor/model-a"}]}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        tokio::io::AsyncWriteExt::write_all(&mut stream, reply.as_bytes())
            .await
            .unwrap();
        request.contains("authorization: bearer sk-test")
    });

    let cache_dir = unique_cache_dir("custom-host-keyed-refresh");
    set_provider_models_cache_dir_for_tests(Some(cache_dir.clone()));
    rho_providers::provider::reset_custom_openai_compatible_providers_for_tests();
    let _restore = RestoreCustomProviders;
    let mut cfg = Config::default();
    cfg.providers.set_endpoint("keyedhost", &api_base).unwrap();
    cfg.providers.activate().unwrap();
    let store = MemoryCredentialStore::default();
    store
        .set_secret("provider:keyedhost:api-key", "sk-test")
        .unwrap();
    let cli = Cli::try_parse_from(["rho", "--provider", "keyedhost"]).unwrap();

    let refresh = refresh_model_cache(&cli, &cfg, &store).await;
    let sent_key = server.await.unwrap();
    set_provider_models_cache_dir_for_tests(None);
    let _ = std::fs::remove_dir_all(cache_dir);

    refresh.unwrap();
    assert!(sent_key, "model-list refresh must send the stored key");
}

// Covers: `rho run --detach` refuses, by name, every flag that would change
// the config its session opens with, which the daemon cannot take; it takes
// `rho run`'s own options and the flags it passes to the daemon (`--agent`,
// `--add-dir`, `--no-*`), and a plain run takes them all.
// Owner: cli config validation
#[test]
fn validate_cli_refuses_session_flags_with_a_detached_run() {
    let refused = |args: &[&str]| {
        let cli = Cli::try_parse_from(args).unwrap();
        validate(&cli).err().map(|error| error.to_string())
    };
    let cases: [(&[&str], Option<&str>); 4] = [
        (
            &["rho", "run", "--detach", "--timeout", "5m", "--stdin", "go"],
            None,
        ),
        (&["rho", "--model", "m", "run", "go"], None),
        (
            &[
                "rho",
                "--model",
                "m",
                "--agent",
                "a",
                "--add-dir",
                "/x",
                "--no-tools",
                "--no-system-prompt",
                "--no-subagents",
                "run",
                "--detach",
                "go",
            ],
            Some("--model"),
        ),
        (
            &[
                "rho",
                "--provider",
                "p",
                "--config",
                "c.toml",
                "--auth",
                "api-key",
                "--reasoning",
                "high",
                "--permission-mode",
                "plan",
                "--save",
                "run",
                "--detach",
                "go",
            ],
            Some("--provider, --config, --auth, --reasoning, --permission-mode, --save"),
        ),
    ];
    let found: Vec<_> = cases.iter().map(|(args, _)| refused(args)).collect();
    let expected: Vec<_> = cases
        .iter()
        .map(|(_, flags)| {
            flags.map(|flags| {
                format!(
                    "rho run --detach does not take {flags}: the daemon opens the session with the workspace's config"
                )
            })
        })
        .collect();
    assert_eq!(found, expected);
}

// Covers: a trigger whose runs get another permission mode or agent than the
// flags beside `rho triggers` say, or `add` refusing its own `--agent`
// Owner: cli config validation
#[test]
fn validate_cli_refuses_session_flags_with_triggers() {
    let refused = |args: &str| {
        let cli = Cli::try_parse_from(args.split(' ')).unwrap();
        validate(&cli).err().map(|error| error.to_string())
    };
    let refusal = |flags: &str| {
        Some(format!(
            "rho triggers does not take {flags}: the sessions triggers open use the workspace's config"
        ))
    };
    for (args, expected) in [
        ("rho triggers", None),
        ("rho triggers add x hi --session ab", None),
        (
            "rho --permission-mode plan triggers add x hi",
            refusal("--permission-mode"),
        ),
        ("rho triggers list --agent a", refusal("--agent")),
        (
            "rho --no-tools --minimal triggers",
            refusal("--no-tools, --minimal"),
        ),
    ] {
        pretty_assertions::assert_eq!(refused(args), expected, "{args}");
    }
    for args in [
        "rho triggers add --agent a --permission-mode plan x hi",
        "rho --agent a triggers add --permission-mode plan x hi",
    ] {
        assert_eq!(refused(args), None, "{args}");
        let cli = Cli::try_parse_from(args.split(' ')).unwrap();
        let Some(Command::Triggers { command, .. }) = cli.command else {
            panic!("{args}");
        };
        let Some(TriggersCommand::Add {
            agent,
            permission_mode,
            ..
        }) = command
        else {
            panic!("{args}");
        };
        assert_eq!(agent.as_deref(), Some("a"), "{args}");
        assert_eq!(permission_mode, Some(rho_protocol::PermissionMode::Plan));
    }
}

// Covers: `rho login --config` and `rho acp --login --config` are
// refused, since the daemon saves under its own config and would ignore the
// file; plain `rho login` still runs.
// Owner: cli config validation
#[test]
fn validate_cli_refuses_config_with_a_daemon_login() {
    let refused = |args: &[&str]| {
        let cli = Cli::try_parse_from(args).unwrap();
        validate(&cli).err().map(|error| error.to_string())
    };
    pretty_assertions::assert_eq!(
        [
            refused(&["rho", "--config", "c.toml", "login", "openai-codex"]),
            refused(&["rho", "login", "openai-codex"]),
            refused(&["rho", "--config", "c.toml", "acp", "--login", "openai-codex"]),
        ],
        [
            Some(
                "rho login does not take --config: the rho daemon saves the credential under its own config"
                    .to_owned()
            ),
            None,
            Some(
                "rho acp does not take --config: its sessions run in the rho daemon, under its own config; choose the model and mode in the ACP host"
                    .to_owned()
            ),
        ]
    );
}

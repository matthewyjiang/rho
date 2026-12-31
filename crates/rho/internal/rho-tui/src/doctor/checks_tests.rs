use pretty_assertions::assert_eq;
use rho_providers::{
    credentials::{save_provider_api_key, CredentialStore, MemoryCredentialStore},
    model::provider_models::ProviderModelHealth,
    provider::{self, ProviderAuthKind},
};

use super::*;
use rho_other_agents::{
    ambient::PathOwner,
    antigravity_runtime::{
        auth::{AntigravityProbeError, AntigravityStatus},
        executable::AntigravityExecutableError,
    },
    claude_runtime::auth::ClaudeProbeSnapshot,
};
use rho_sessions::{
    plugins::{PluginOrigin, PluginReportEntry, PluginScope, PluginStatus},
    tools::mcp::{
        report::{ConnectedServerReport, McpLiveServerState},
        McpServerReport, McpSessionReport, McpTransportSummary,
    },
};

fn auth_check<'a>(checks: &'a [DoctorCheck], auth_mode: &str) -> Option<&'a DoctorCheck> {
    checks.iter().find(|check| {
        check.id
            == DoctorCheckId::ProviderAuth {
                auth_mode: auth_mode.into(),
            }
    })
}

// Covers: authentication rows come from the injected store and env-override
// hook only: a stored key is ok, the active auth mode warns when missing, and
// every other mode without credentials, optional or not, is omitted. A
// mismatched provider/auth pair warns on the mode runtime falls back to.
// Owner: pure unit (no process env)
#[test]
fn authentication_rows_show_signed_in_and_active_modes() {
    let store = MemoryCredentialStore::default();
    save_provider_api_key(&store, "openai", "sk-test").unwrap();

    let checks = authentication_checks(
        &store,
        "anthropic",
        "anthropic-api-key",
        &|_| false,
        &|_| false,
    );

    assert_eq!(
        auth_check(&checks, "api-key"),
        Some(&DoctorCheck::new(
            DoctorCheckId::ProviderAuth {
                auth_mode: "api-key".into()
            },
            "OpenAI API key",
            DoctorStatus::Ok,
            "authenticated",
        ))
    );
    assert_eq!(
        auth_check(&checks, "anthropic-api-key"),
        Some(
            &DoctorCheck::new(
                DoctorCheckId::ProviderAuth {
                    auth_mode: "anthropic-api-key".into()
                },
                "Anthropic API key",
                DoctorStatus::Warn,
                "missing",
            )
            .with_hint("run /login anthropic-api-key")
        )
    );

    let inactive = authentication_checks(&store, "openai", "api-key", &|_| false, &|_| false);
    assert_eq!(auth_check(&inactive, "anthropic-api-key"), None);

    let optional_host = provider::providers()
        .into_iter()
        .find(|descriptor| descriptor.has_none_auth() && !descriptor.is_keyless())
        .expect("a provider that runs with or without a key");
    let optional_mode = optional_host
        .auth_modes()
        .find(|mode| mode.auth_kind != ProviderAuthKind::None)
        .expect("keyed auth mode");
    assert_eq!(auth_check(&checks, optional_mode.id), None);

    let mismatched = authentication_checks(
        &MemoryCredentialStore::default(),
        "openai",
        "anthropic-api-key",
        &|_| false,
        &|_| false,
    );
    assert_eq!(
        auth_check(&mismatched, "api-key").map(|check| check.status),
        Some(DoctorStatus::Warn)
    );
    assert_eq!(auth_check(&mismatched, "anthropic-api-key"), None);

    let from_env = authentication_checks(
        &store,
        "openai",
        "api-key",
        &|mode| mode == "api-key",
        &|_| false,
    );
    assert_eq!(
        auth_check(&from_env, "api-key").map(|check| check.summary.as_str()),
        Some("authenticated via environment")
    );
}

// Covers: every Herdr socket state maps to one status.
// Owner: pure unit
#[test]
fn herdr_probe_maps_to_status() {
    for (probe, status) in [
        (HerdrProbe::NotConfigured, DoctorStatus::Info),
        (HerdrProbe::Reachable, DoctorStatus::Ok),
        (HerdrProbe::Unreachable, DoctorStatus::Fail),
        (HerdrProbe::Unknown, DoctorStatus::Warn),
    ] {
        assert_eq!(herdr_check(probe).status, status, "{probe:?}");
    }
}

// Covers: the active host fails or warns; unused configured hosts stay
// informational so a down custom endpoint cannot fail `rho doctor`.
// Owner: pure unit
#[test]
fn endpoint_health_maps_to_status() {
    let cases = [
        (
            ProviderModelHealth::ReachableWithModels { model_count: 3 },
            "ollama",
            DoctorStatus::Ok,
            "reachable, 3 models",
            None,
        ),
        (
            ProviderModelHealth::ReachableWithoutModels,
            "ollama",
            DoctorStatus::Warn,
            "no models",
            Some("the endpoint is reachable but has no installed models"),
        ),
        (
            ProviderModelHealth::Unreachable {
                error: "connection refused".into(),
            },
            "ollama",
            DoctorStatus::Fail,
            "unreachable",
            Some("connection refused"),
        ),
        (
            ProviderModelHealth::InvalidResponse {
                error: "HTTP 500".into(),
            },
            "ollama",
            DoctorStatus::Fail,
            "invalid response",
            Some("HTTP 500"),
        ),
        (
            ProviderModelHealth::Unreachable {
                error: "connection refused".into(),
            },
            "openai",
            DoctorStatus::Info,
            "unreachable",
            Some("connection refused"),
        ),
        (
            ProviderModelHealth::InvalidResponse {
                error: "HTTP 500".into(),
            },
            "openai",
            DoctorStatus::Info,
            "invalid response",
            Some("HTTP 500"),
        ),
        (
            ProviderModelHealth::ReachableWithoutModels,
            "openai",
            DoctorStatus::Info,
            "no models",
            Some("the endpoint is reachable but has no installed models"),
        ),
    ];
    for (health, active_provider, status, summary, hint) in cases {
        let check = endpoint_check("ollama", &health, active_provider);
        assert_eq!(check.label, "Ollama connection");
        assert_eq!(
            (check.status, check.summary.as_str(), check.hint.as_deref()),
            (status, summary, hint),
            "{health:?} active={active_provider}"
        );
    }
}

// Covers: Claude rows distinguish signed in, signed out, and a probe error.
// Owner: pure unit
#[test]
fn claude_rows_cover_signed_in_signed_out_and_error() {
    let signed_in = ClaudeProbeSnapshot {
        auth: Ok(serde_json::from_value(
            serde_json::json!({ "loggedIn": true, "email": "dev@example.com", "subscriptionType": "max" }),
        )
        .unwrap()),
        version: Ok("2.1.0 (Claude Code)".into()),
    };
    let rows = claude_checks(&signed_in);
    assert_eq!(
        rows,
        vec![
            DoctorCheck::new(
                DoctorCheckId::ClaudeAuth,
                CLAUDE_AUTH_LABEL,
                DoctorStatus::Ok,
                "signed in as dev@example.com (max)",
            ),
            DoctorCheck::new(
                DoctorCheckId::ClaudeBinary,
                CLAUDE_BINARY_LABEL,
                DoctorStatus::Ok,
                "2.1.0 (Claude Code)",
            ),
        ]
    );

    let signed_out = ClaudeProbeSnapshot {
        auth: Ok(serde_json::from_value(serde_json::json!({ "loggedIn": false })).unwrap()),
        version: Err("claude code: binary not found on PATH".into()),
    };
    let rows = claude_checks(&signed_out);
    assert_eq!(
        (
            rows[0].status,
            rows[0].summary.as_str(),
            rows[0].hint.as_deref()
        ),
        (
            DoctorStatus::Warn,
            "not signed in",
            Some("run /login claude-code")
        )
    );
    assert_eq!(
        (
            rows[1].status,
            rows[1].summary.as_str(),
            rows[1].hint.as_deref()
        ),
        (
            DoctorStatus::Warn,
            "unavailable",
            Some("claude code: binary not found on PATH")
        )
    );
}

// Covers: Antigravity is informational when absent or signed out, warns
// when an installed agy cannot serve runs, and is healthy when signed in.
// Owner: pure unit
#[test]
fn antigravity_row_reports_install_and_sign_in() {
    let status = |signed_in| {
        Ok(AntigravityStatus {
            version: "1.5.0".into(),
            signed_in,
        })
    };
    let cases = [
        (
            Err(AntigravityProbeError::Missing(
                AntigravityExecutableError::BinaryMissing {
                    searched: PathOwner::ThisProcess,
                },
            )),
            DoctorStatus::Info,
            "not installed",
        ),
        (
            Err(AntigravityProbeError::TooOld {
                version: "1.4.12".into(),
            }),
            DoctorStatus::Warn,
            "unavailable",
        ),
        (status(true), DoctorStatus::Ok, "agy 1.5.0 signed in"),
        (
            status(false),
            DoctorStatus::Info,
            "not signed in (run /login antigravity)",
        ),
    ];
    for (probe, status, summary) in cases {
        let check = antigravity_check(&probe);
        assert_eq!(check.id, DoctorCheckId::Antigravity);
        assert_eq!((check.status, check.summary.as_str()), (status, summary));
    }
}

// Covers: the MCP row follows the session summary: unconfigured is neutral,
// connected servers are healthy, a failed server degrades the row.
// Owner: pure unit
#[test]
fn mcp_row_follows_session_summary() {
    let unconfigured = mcp_check(&DoctorMcp::Summary(McpSessionReport::default().summary()));
    assert_eq!(
        (unconfigured.status, unconfigured.summary.as_str()),
        (DoctorStatus::Info, "not configured")
    );

    let connected = McpSessionReport {
        mode: McpLoadMode::Native,
        servers: vec![McpServerReport::connected(ConnectedServerReport {
            identity: "filesystem".into(),
            transport: McpTransportSummary::StreamableHttp {
                url: "https://example.com/mcp".into(),
            },
            tools: Vec::new(),
            instructions: None,
            live: McpLiveServerState::default(),
            filtered_out_count: 0,
            collision_skipped_count: 0,
        })],
    };
    let check = mcp_check(&DoctorMcp::Summary(connected.summary()));
    assert_eq!(
        (check.status, check.summary.as_str(), check.hint.as_deref()),
        (
            DoctorStatus::Ok,
            "connected",
            Some("1 connected server, 0 exported tools")
        )
    );

    let degraded = McpSessionReport {
        mode: McpLoadMode::Native,
        servers: vec![McpServerReport::failed(
            "filesystem",
            McpTransportSummary::StreamableHttp {
                url: "https://example.com/mcp".into(),
            },
            "connection refused",
        )],
    };
    let check = mcp_check(&DoctorMcp::Summary(degraded.summary()));
    assert_eq!(
        (check.status, check.summary.as_str(), check.hint.as_deref()),
        (
            DoctorStatus::Warn,
            "degraded",
            Some("1 server problem, 0 connected, 0 tools; run /mcp for details")
        )
    );
}

fn plugin(name: &str, status: PluginStatus) -> PluginReportEntry {
    PluginReportEntry {
        name: name.into(),
        version: None,
        description: None,
        root: format!("/plugins/{name}"),
        scope: PluginScope::User,
        path: Default::default(),
        origin: PluginOrigin::Install,
        link_target: None,
        enabled: status != PluginStatus::Disabled,
        state_path: Default::default(),
        git: None,
        status,
        rejection: None,
        problems: Vec::new(),
        skill_count: 1,
        mcp_server_count: 0,
        agent_file_count: 1,
        skill_names: vec!["hello".into()],
        mcp_server_names: Vec::new(),
        agent_files: vec!["auditor.md".into()],
    }
}

// Covers: the plugin row is neutral with no packages, healthy when every
// package loaded cleanly, and warns on a rejected package.
// Owner: pure unit
#[test]
fn plugins_row_flags_rejected_packages() {
    let none = plugins_check(&PluginLoadReport::default());
    assert_eq!(
        (none.status, none.summary.as_str()),
        (DoctorStatus::Info, "none discovered")
    );

    let clean = plugins_check(&PluginLoadReport {
        plugins: vec![plugin("hello", PluginStatus::Loaded)],
    });
    assert_eq!(
        (clean.status, clean.summary.as_str()),
        (DoctorStatus::Ok, "1 loaded")
    );

    let rejected = plugins_check(&PluginLoadReport {
        plugins: vec![
            plugin("hello", PluginStatus::Loaded),
            plugin("broken", PluginStatus::Rejected),
        ],
    });
    assert_eq!(
        (rejected.status, rejected.summary.as_str()),
        (DoctorStatus::Warn, "1 loaded, 1 rejected")
    );
}

// Covers: path rows verify writability on disk and always carry the path.
// Owner: filesystem unit
#[test]
fn path_check_reports_writability() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let sessions = dir.path().join("sessions");

    let writable = path_check(
        DoctorCheckId::ConfigPath,
        "Configuration",
        &config,
        PathKind::File,
    );
    assert_eq!(
        (
            writable.status,
            writable.summary.as_str(),
            writable.hint.as_deref()
        ),
        (
            DoctorStatus::Ok,
            "writable",
            Some(config.display().to_string().as_str())
        )
    );

    // A file where a directory is expected is not writable as a directory.
    std::fs::write(&sessions, b"not a dir").unwrap();
    let not_dir = path_check(
        DoctorCheckId::SessionRoot,
        "Sessions",
        &sessions,
        PathKind::Directory,
    );
    assert_eq!(
        (not_dir.status, not_dir.summary.as_str()),
        (DoctorStatus::Fail, "not writable")
    );
}

// Covers: the permission screen row names the allow threshold a decision
// model allows at, its default included, and fails on one out of range,
// since every screen call would then fail; a text model's row has no
// threshold. Runs on an empty model cache so no discovered model warns.
// Owner: permission screen doctor row
#[test]
fn permission_screen_row_reports_the_allow_threshold() {
    let cases = [
        (
            "typesafe",
            "jev-latest",
            None,
            DoctorStatus::Ok,
            "typesafe/jev-latest, allows at P(allow) 95%",
        ),
        (
            "typesafe",
            "jev-latest",
            Some(80),
            DoctorStatus::Ok,
            "typesafe/jev-latest, allows at P(allow) 80%",
        ),
        (
            "typesafe",
            "jev-latest",
            Some(101),
            DoctorStatus::Fail,
            "[internal_agents.permission-classifier-screen] allow_threshold_percent must be 50 to 100, got 101",
        ),
        ("openai", "gpt-5", Some(101), DoctorStatus::Ok, "openai/gpt-5"),
    ];
    let cache = tempfile::tempdir().unwrap();
    rho_providers::model::provider_models::with_provider_models_cache_dir_for_tests(
        cache.path().into(),
        || {
            for (provider, model, allow_threshold_percent, status, summary) in cases {
                let mut entry =
                    InternalAgentModelConfig::new(provider.into(), model.into(), "keyless".into());
                entry.expect_rho_mut().allow_threshold_percent = allow_threshold_percent;

                let check = permission_screen_check(&entry);

                assert_eq!(
                    (check.status, check.summary.as_str()),
                    (status, summary),
                    "{provider}/{model} {allow_threshold_percent:?}"
                );
            }
        },
    );
}

// Covers: a classifier with no usable credentials must warn, since Auto then
// denies all it reviews, and a keyless one must not pass as signed in.
// Owner: permission classifier doctor row
#[test]
fn a_classifier_row_follows_its_credentials() {
    let _lock = provider::custom_provider_registry_test_lock();
    let config = rho_sessions::config::Config::parse_settings(
        "[providers.custom.doctor-judge]\nbase_url = \"http://127.0.0.1:1/v1\"\n",
    )
    .unwrap();
    let store = MemoryCredentialStore::default();
    let status = |auth: &str| {
        let entry =
            InternalAgentModelConfig::new("doctor-judge".into(), "judge".into(), auth.into());
        permission_classifier_check(entry.expect_rho(), &config.providers, &store).status
    };

    assert_eq!(status("none"), DoctorStatus::Info);
    assert_eq!(status("doctor-judge-api-key"), DoctorStatus::Warn);
    store
        .set_secret("provider:doctor-judge:api-key", "secret")
        .unwrap();
    assert_eq!(status("none"), DoctorStatus::Ok);
}

// Covers: every unused model prompt file must be listed, and only a problem
// that stops sessions on the selected model may fail the report, since
// `rho doctor`'s exit status follows it.
// Owner: model prompt doctor row
#[test]
fn model_prompt_problems_fail_only_for_the_selected_model() {
    const VALID: &str = "---\nprovider: p\nmodel: m\n---\nbody";
    const BROKEN: &str = "---\nprovider: p\nmodel: m\n---\n";
    const NAMELESS: &str = "no frontmatter";
    let cases = [
        (vec![], "m", DoctorStatus::Info),
        (vec![("a.md", VALID)], "m", DoctorStatus::Ok),
        (vec![("a.md", BROKEN)], "m", DoctorStatus::Fail),
        (
            vec![("a.md", BROKEN), ("b.md", NAMELESS)],
            "other",
            DoctorStatus::Warn,
        ),
    ];
    for (files, model, status) in cases {
        let home = tempfile::tempdir().unwrap();
        let folder = rho_sessions::prompt::model_prompts::directory(home.path());
        std::fs::create_dir_all(&folder).unwrap();
        for (name, text) in &files {
            std::fs::write(folder.join(name), text).unwrap();
        }
        let selected = NamedModel {
            provider: "p".into(),
            model: model.into(),
        };

        let check = model_prompts_check(ModelPromptCatalog::read(home.path()), &selected);

        assert_eq!(check.status, status, "{files:?} on {model}");
        if check.status.is_issue() {
            let hint = check.hint.unwrap();
            for (name, _) in &files {
                assert!(hint.contains(name), "{name} in {hint}");
            }
        }
    }
}

// Covers: an AWS login, which stores nothing, shows as authenticated only
// once Bedrock is set up, and warns as missing when it is the active mode
// without that.
// Owner: pure unit (no process env)
#[test]
fn an_aws_login_counts_only_once_bedrock_is_set_up() {
    let store = MemoryCredentialStore::default();
    let status = |active: &str, set_up: bool| {
        let checks = authentication_checks(&store, "aws-bedrock", active, &|_| false, &|auth| {
            !set_up && auth == "aws-login"
        });
        auth_check(&checks, "aws-login").map(|check| (check.status, check.summary.clone()))
    };
    assert_eq!(status("aws-bedrock-api-key", false), None);
    assert_eq!(
        status("aws-login", false),
        Some((DoctorStatus::Warn, "missing".into()))
    );
    assert_eq!(
        status("aws-bedrock-api-key", true),
        Some((DoctorStatus::Ok, "authenticated".into()))
    );
}

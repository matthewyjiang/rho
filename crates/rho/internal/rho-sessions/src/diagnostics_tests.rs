use pretty_assertions::assert_eq;

use super::*;
use crate::config::{CompactionLevels, CompactionPercents};

#[test]
fn config_excludes_credentials_and_user_content() {
    let config = Config {
        favorite_models: vec!["private/favorite".into()],
        prompt_templates: [("private".into(), "secret template".into())]
            .into_iter()
            .collect(),
        ..Config::with_model("openai", "gpt-5.5", "secret-auth-mode")
    };
    let diagnostics = RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled);

    let response = diagnostics.response("config").unwrap();

    assert!(!response.contains("secret-auth-mode"));
    assert!(!response.contains("private/favorite"));
    assert!(!response.contains("secret template"));
    assert!(response.contains("max_output_bytes"));
}

#[test]
fn context_is_null_until_usage_is_observed() {
    let diagnostics = test_diagnostics("openai", "gpt-test");

    assert_eq!(diagnostics.response("context").unwrap(), "null");

    diagnostics.record_context(ContextUsage::estimated(123, Some(1_000)));
    let response: serde_json::Value =
        serde_json::from_str(&diagnostics.response("context").unwrap()).unwrap();
    assert_eq!(response["tokens"], 123);
    assert_eq!(response["context_window"], 1_000);
    assert_eq!(response["source"], "Estimated");

    diagnostics.update_identity("anthropic", "claude-test", ReasoningLevel::Low);
    assert_eq!(diagnostics.response("context").unwrap(), "null");
}

#[test]
fn rejects_unknown_actions_with_valid_choices() {
    let diagnostics = test_diagnostics("openai", "gpt-test");

    let error = diagnostics.response("everything").unwrap_err();

    // Wording is reviewed in PRs; assert the rejection routes to the shared
    // error that lists the valid actions.
    assert_eq!(error, unsupported_action_error("everything"));
}

#[test]
fn runtime_updates_do_not_replace_restart_only_config() {
    let config = Config {
        max_output_bytes: 4_096,
        ..Config::default()
    };
    let diagnostics = RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled);
    diagnostics.update_compaction_config(&CompactionConfig {
        auto_compact: true,
        levels: CompactionLevels::Own(CompactionPercents {
            threshold: 70,
            target: 40,
        }),
        summarizer: None,
    });

    let response: serde_json::Value =
        serde_json::from_str(&diagnostics.response("config").unwrap()).unwrap();

    assert_eq!(
        response,
        serde_json::json!({
            "max_output_bytes": 4_096,
            "auto_compact": true,
            "compact_threshold_percent": 70,
            "compact_target_percent": 40,
            "web_search_mode": "auto",
            "web_search_backend": "openai",
            "xai_image_generation": true,
            "enable_subagents": true,
            "agent_concurrency": 10,
            "advisor_mode": false,
            "codemode_mode": "on",
            "edit_tool": "auto",
            "rtk": true,
            "source": "live values used by this process; restart-only settings may differ from saved config"
        })
    );
}

// Covers: unfiltered `settings` lists every schema category, setting, and
// file-only table and tracks live compaction updates.
// Owner: runtime diagnostics settings view.
#[test]
fn settings_overview_covers_schema_and_tracks_compaction_updates() {
    let diagnostics = test_diagnostics("openai", "gpt-test");
    let schema = crate::config::agent_schema();

    let overview: serde_json::Value =
        serde_json::from_str(&diagnostics.response("settings").unwrap()).unwrap();
    let categories = overview["categories"].as_array().unwrap();
    assert_eq!(categories.len(), schema.schema.categories.len());

    let mut seen_keys = std::collections::BTreeSet::new();
    for category in categories {
        for key in category["settings"].as_object().unwrap().keys() {
            seen_keys.insert(key.clone());
        }
    }
    let expected_keys: std::collections::BTreeSet<_> = schema
        .schema
        .settings
        .iter()
        .map(|spec| spec.key.as_str().to_owned())
        .collect();
    assert_eq!(seen_keys, expected_keys);

    let file_only = overview["file_only"].as_array().unwrap();
    assert_eq!(file_only.len(), schema.schema.file_only.len());
    for entry in file_only {
        assert!(
            entry["docs"]
                .as_str()
                .unwrap()
                .starts_with("https://matthewyjiang.github.io/rho/"),
            "file_only docs must be absolute URLs: {entry}"
        );
    }

    // Automatic compaction starts as "automatic" and updates when compaction changes.
    let context = categories
        .iter()
        .find(|cat| cat["id"] == "context")
        .unwrap();
    assert_eq!(
        context["settings"]["compaction.compact_threshold_percent"],
        "automatic"
    );

    diagnostics.update_compaction_config(&CompactionConfig {
        auto_compact: false,
        levels: CompactionLevels::Own(CompactionPercents {
            threshold: 75,
            target: 35,
        }),
        summarizer: None,
    });
    let updated: serde_json::Value =
        serde_json::from_str(&diagnostics.settings_report(Some("context"), None).unwrap()).unwrap();
    let threshold = updated["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["key"] == "compaction.compact_threshold_percent")
        .unwrap();
    assert_eq!(threshold["default"], "automatic");
    assert_eq!(threshold["value"], 75);
    assert_eq!(threshold["applies"], "next_turn");
}

// Covers: filtering `settings` by category (id/label/invalid) and query
// (setting key, help text, choice value, and file-only tables).
// Owner: runtime diagnostics settings view.
#[test]
fn settings_filters_by_category_and_query() {
    let diagnostics = test_diagnostics("openai", "gpt-test");

    for (category, query, expected_setting, expected_file_only) in [
        (
            Some("agent"),
            None,
            Some("behavior.agent_concurrency"),
            None,
        ),
        (Some("Models"), None, Some("model.reasoning"), None),
        (
            None,
            Some("allow_edits"),
            Some("behavior.permission_mode"),
            None,
        ),
        (
            None,
            Some("mcp"),
            Some("web_search.exa.mcp_url"),
            Some("mcp"),
        ),
        (
            Some("tools"),
            Some("edit"),
            Some("behavior.edit_tool"),
            None,
        ),
    ] {
        let payload: serde_json::Value =
            serde_json::from_str(&diagnostics.settings_report(category, query).unwrap()).unwrap();
        if let Some(key) = expected_setting {
            let entry = payload["settings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["key"] == key)
                .unwrap_or_else(|| {
                    panic!("expected setting `{key}` for category={category:?} query={query:?}")
                });
            assert!(entry.get("allowed").is_some(), "missing allowed on {key}");
            assert!(entry.get("applies").is_some(), "missing applies on {key}");
        }
        if let Some(table) = expected_file_only {
            assert!(
                payload["file_only"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["key"] == table),
                "expected file_only `{table}` for query={query:?}"
            );
        }
    }

    let error = diagnostics
        .settings_report(Some("bogus"), None)
        .unwrap_err();
    assert!(error.contains("unknown settings category 'bogus'"));
    assert!(error.contains("models"));
}

// Covers: `settings` never exposes secrets from file-only tables, model auth,
// or credential-bearing URLs placed on an unvalidated Config.
// Owner: runtime diagnostics settings view.
#[test]
fn settings_never_exposes_secrets_or_file_only_values() {
    let doc = crate::config::ConfigDocument::parse(
        r#"
[model]
provider = "openai"
model = "gpt-5.6"
favorite_models = ["openai/secret-favorite"]

[model.aliases]
fast = "openai/secret-alias-model"

[internal_agents.advisor]
provider = "openai"
model = "gpt-5.6"

[providers.custom.corp]
base_url = "https://corp-secret-host.internal/v1"
auth = { command = ["echo", "secret-provider-token"] }

[mcp.servers.demo]
transport = "streamable_http"
url = "https://mcp-secret.internal/rpc"
headers = { Authorization = "Bearer secret-mcp-header" }

[openapi.demo]
spec = "https://openapi-secret.internal/spec.json"
headers = { "X-Api-Key" = "secret-openapi-key" }

[forges."git.secret.internal"]
command = ["forge-helper", "secret-forge-arg"]

[prompt_templates]
review = "secret-prompt-template-body"
"#,
    )
    .unwrap();
    let (mut config, _) = crate::config::resolve_document(&doc).unwrap();
    // Simulate arbitrary auth strings and an unvalidated credential-bearing URL.
    config.conversation_model.as_mut().unwrap().auth = "secret-auth-mode".into();
    if let Some(crate::config::InternalAgentTarget::Rho(rho)) = config
        .internal_agents
        .get_mut("advisor")
        .map(|entry| &mut entry.target)
    {
        rho.auth = "secret-advisor-auth".into();
    }
    config.web_search.openai.api_base_url =
        Some("https://user:secret-url-pass@search.example/v1?api_key=secret-url-query#frag".into());

    let diagnostics = RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled);

    let mut payloads = vec![diagnostics.settings_report(None, None).unwrap()];
    for category in crate::config::agent_schema().schema.categories {
        payloads.push(
            diagnostics
                .settings_report(Some(&category.id), None)
                .unwrap(),
        );
    }

    let secrets = [
        "secret-auth-mode",
        "secret-favorite",
        "secret-alias-model",
        "secret-advisor-auth",
        "corp-secret-host",
        "secret-provider-token",
        "mcp-secret.internal",
        "secret-mcp-header",
        "openapi-secret.internal",
        "secret-openapi-key",
        "git.secret.internal",
        "secret-forge-arg",
        "secret-prompt-template-body",
        "secret-url-pass",
        "secret-url-query",
    ];
    for payload in &payloads {
        for secret in secrets {
            assert!(
                !payload.contains(secret),
                "settings output leaked `{secret}`"
            );
        }
    }

    // The sanitized URL keeps its origin and path after stripping credentials and query.
    let tools_report = diagnostics
        .settings_report(Some("tools"), Some("openai"))
        .unwrap();
    assert!(tools_report.contains("https://search.example/v1"));
}

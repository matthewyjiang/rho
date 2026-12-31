use tempfile::TempDir;

use super::*;

#[tokio::test]
async fn advertises_valid_actions_and_rejects_unsupported_ones() {
    let dir = TempDir::new().unwrap();
    let config_path = dir.path().join("config.toml");
    let tool = Rho::new(
        crate::diagnostics::test_diagnostics("openai", "gpt-test"),
        crate::workspace::ProjectTrusts::UNTRUSTED,
    )
    .with_config_path(config_path.clone());
    let spec = tool.spec();
    assert_eq!(
        spec.input_schema["properties"]["action"]["enum"],
        serde_json::json!([
            "info",
            "context",
            "compaction",
            "prompt_sources",
            "tools",
            "hooks",
            "config",
            "settings",
            "agents"
        ])
    );

    let ctx = || ToolContext {
        cwd: std::env::current_dir().unwrap(),
        max_output_bytes: 12_000,
    };

    for (args, expected_fragment) in [
        (
            serde_json::json!({"action": "mutate"}),
            "unknown rho diagnostics action",
        ),
        (
            serde_json::json!({"action": "info", "category": "models"}),
            "only supported with action 'settings'",
        ),
        (
            serde_json::json!({"action": "config", "query": "compaction"}),
            "only supported with action 'settings'",
        ),
    ] {
        let error = tool.call(args, ctx(), "call-err".into()).await.unwrap_err();
        assert!(
            error.to_string().contains(expected_fragment),
            "error `{error}` should mention `{expected_fragment}`"
        );
    }

    // First call reads defaults when config.toml does not exist yet.
    let first = tool
        .call(
            serde_json::json!({"action": "settings", "category": "context"}),
            ctx(),
            "call-1".into(),
        )
        .await
        .unwrap();
    let payload: serde_json::Value = serde_json::from_str(&first.content).unwrap();
    let threshold = payload["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["key"] == "compaction.compact_threshold_percent")
        .unwrap();
    assert_eq!(threshold["value"], "automatic");
    assert_eq!(threshold["source"], "default");

    // Edit config.toml on disk and verify the same tool instance sees the new value.
    std::fs::write(
        &config_path,
        "[compaction]\ncompact_threshold_percent = 75\ncompact_target_percent = 35\n",
    )
    .unwrap();
    let second = tool
        .call(
            serde_json::json!({"action": "settings", "category": "context"}),
            ctx(),
            "call-2".into(),
        )
        .await
        .unwrap();
    let payload: serde_json::Value = serde_json::from_str(&second.content).unwrap();
    let threshold = payload["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["key"] == "compaction.compact_threshold_percent")
        .unwrap();
    assert_eq!(threshold["value"], 75);
    assert_eq!(threshold["source"], "global");
}

// Covers: `SdkRho` rereads the configured `config_path` between calls so a
// session sees edits made to `config.toml` after the tool was constructed.
// Owner: `rho` SDK tool.
#[test]
fn sdk_rho_settings_rereads_config_file_between_calls() {
    let dir = TempDir::new().unwrap();
    let config_path = dir.path().join("config.toml");
    let sdk_tool = SdkRho::new(crate::diagnostics::test_diagnostics("openai", "gpt-test"))
        .with_config_path(config_path.clone());

    let call = |args: serde_json::Value| {
        let parsed = parse_args(args).unwrap();
        let output = sdk_tool.execute(parsed, None).unwrap();
        serde_json::from_str::<serde_json::Value>(output.content()).unwrap()
    };

    let before = call(serde_json::json!({"action": "settings"}));
    assert_eq!(before["set_in_file"], serde_json::json!([]));

    std::fs::write(&config_path, "[behavior]\npermission_mode = \"plan\"\n").unwrap();
    let after = call(serde_json::json!({"action": "settings"}));
    assert_eq!(
        after["set_in_file"],
        serde_json::json!(["behavior.permission_mode"])
    );
    let agent_cat = after["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cat| cat["id"] == "agent")
        .unwrap();
    assert_eq!(agent_cat["settings"]["behavior.permission_mode"], "plan");
}

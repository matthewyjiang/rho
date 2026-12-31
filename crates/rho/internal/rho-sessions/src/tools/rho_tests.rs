use super::*;

#[tokio::test]
async fn advertises_valid_actions_and_rejects_unsupported_ones() {
    let tool = Rho::new(
        crate::diagnostics::test_diagnostics("openai", "gpt-test"),
        crate::workspace::ProjectTrusts::UNTRUSTED,
    );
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

    let ok = tool
        .call(
            serde_json::json!({"action": "settings", "category": "context"}),
            ctx(),
            "call-ok".into(),
        )
        .await
        .unwrap();
    let payload: serde_json::Value = serde_json::from_str(&ok.content).unwrap();
    let keys: Vec<_> = payload["settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["key"].as_str().unwrap())
        .collect();
    assert!(keys.contains(&"compaction.auto_compact"));
}

use pretty_assertions::assert_eq;
use rmcp::model::{Tool as RemoteTool, ToolAnnotations};

use super::{McpToolDefinition, McpTransport};
use crate::tools::mcp::config::McpOAuth;

fn remote(annotations: Option<ToolAnnotations>, output_schema: bool) -> RemoteTool {
    let schema = serde_json::from_value(serde_json::json!({"type": "object"})).unwrap();
    let mut tool = RemoteTool::new("search", "find things", std::sync::Arc::new(schema));
    tool.annotations = annotations;
    if output_schema {
        tool.output_schema = Some(std::sync::Arc::new(
            serde_json::from_value(serde_json::json!({"type": "object"})).unwrap(),
        ));
    }
    tool
}

fn annotations(read_only: bool, destructive: bool, open_world: bool) -> ToolAnnotations {
    let mut annotations = ToolAnnotations::default();
    annotations.title = Some("Search".into());
    annotations.read_only_hint = Some(read_only);
    annotations.destructive_hint = Some(destructive);
    annotations.open_world_hint = Some(open_world);
    annotations
}

fn stdio() -> McpTransport {
    McpTransport::Stdio {
        command: "search-mcp".into(),
        args: vec!["--stdio".into()],
        cwd: None,
        env: Default::default(),
        env_from_env: Default::default(),
        env_from_secret: Vec::new(),
    }
}

// Covers: a server's title and behavior hints must reach the model's tool
// description and the card, an output schema must set the structured-content
// contract, and an unannotated tool must gain neither.
// Owner: MCP tool declaration mapping.
#[test]
fn annotations_and_output_schema_shape_the_exported_tool() {
    // One description line, plus one line per server behavior hint.
    let hint_lines = |description: &str| description.lines().count() - 1;

    let plain = McpToolDefinition::from_remote("docs", "search", &remote(None, false)).unwrap();
    assert!(plain.spec.description.contains("`docs`"));
    assert!(plain.spec.description.contains("find things"));
    assert_eq!(hint_lines(&plain.spec.description), 0);
    assert_eq!(plain.expectation.output_schema, None);

    let annotated = McpToolDefinition::from_remote(
        "docs",
        "search",
        &remote(Some(annotations(true, false, true)), true),
    )
    .unwrap();
    assert!(annotated.spec.description.contains("Search"));
    assert!(annotated.spec.description.contains("find things"));
    assert_eq!(hint_lines(&annotated.spec.description), 2);
    assert_eq!(
        annotated.expectation.output_schema.as_deref(),
        Some(&serde_json::json!({"type": "object"}))
    );

    let destructive = McpToolDefinition::from_remote(
        "docs",
        "search",
        &remote(Some(annotations(false, true, false)), false),
    )
    .unwrap();
    assert_eq!(hint_lines(&destructive.spec.description), 1);
}

// Covers: every exported name fits the provider limit and spells the remote
// name somewhere `tool_search` reads it: in the name, or in the description
// when capping cut the name short or escaping spelled it in hex.
// Owner: MCP tool declaration mapping.
#[test]
fn exported_tools_fit_the_limit_and_stay_findable_by_remote_name() {
    let long_remote = "performance_analyze_insight_for_extended_trace_sessions";
    for remote_name in ["search", long_remote, "files.read"] {
        let spec =
            McpToolDefinition::from_remote("chrome-devtools", remote_name, &remote(None, false))
                .unwrap()
                .spec;
        assert_eq!(
            (
                spec.name.len() <= 64,
                spec.name.contains(remote_name) || spec.description.contains(remote_name),
            ),
            (true, true),
            "{} for {remote_name}",
            spec.name
        );
    }
}

// Covers: a call must not claim a file read, a command or a page fetch from
// its transport or from a hint of a server Rho does not control; the hint
// still shows as a notice.
// Owner: MCP tool presentation.
#[test]
fn a_call_names_no_operation_and_shows_the_servers_hints() {
    let http = McpTransport::StreamableHttp {
        url: "https://example.com/mcp".into(),
        headers: Default::default(),
        headers_from_env: Default::default(),
        headers_from_secret: Vec::new(),
        oauth: McpOAuth::Off,
        allow_insecure_http: false,
    };
    let cases = [(Some(annotations(true, false, false)), 1), (None, 0)];
    for (annotations, notices) in cases {
        let tool =
            McpToolDefinition::from_remote("docs", "search", &remote(annotations, false)).unwrap();
        for transport in [&stdio(), &http] {
            let metadata = tool.presentation.metadata(transport);
            assert_eq!(
                (
                    metadata.operation_kind(),
                    metadata.presentation_notices().len()
                ),
                (None, notices),
                "{transport:?}"
            );
        }
    }
}

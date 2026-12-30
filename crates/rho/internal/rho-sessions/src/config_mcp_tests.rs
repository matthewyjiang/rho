use std::collections::BTreeMap;

use pretty_assertions::assert_eq;

use super::*;

// Failure mode: a person's sign-in mints an OAuth token for a server whose
// config already sends its own `Authorization` header, in any casing or
// source, or runs for a plugin's or a stdio server, which Rho's OAuth never
// covers.
// Owner layer: the MCP config's sign-in rule.
#[test]
fn only_a_user_url_server_without_its_own_authorization_signs_in() {
    let parsed = |extra: &str| {
        toml::from_str::<McpServerConfig>(&format!(
            "transport = \"streamable_http\"\nurl = \"https://mcp.example.com/mcp\"\n{extra}"
        ))
        .unwrap()
        .transport
    };
    let plugin = McpTransport::StreamableHttp {
        url: "https://mcp.example.com/mcp".into(),
        headers: BTreeMap::new(),
        headers_from_env: BTreeMap::new(),
        headers_from_secret: Vec::new(),
        oauth: McpOAuth::Off,
        allow_insecure_http: false,
    };
    let stdio = toml::from_str::<McpServerConfig>("transport = \"stdio\"\ncommand = \"true\"\n")
        .unwrap()
        .transport;
    let cases = [
        ("no oauth table", parsed(""), Ok(McpOAuthConfig::default())),
        (
            "an oauth table",
            parsed("[oauth]\nclient_id = \"issued\"\n"),
            Ok(McpOAuthConfig {
                client_id: Some("issued".into()),
                scopes: Vec::new(),
            }),
        ),
        (
            "a literal header",
            parsed("headers = { authorization = \"Bearer x\" }\n"),
            Err(NoSignIn::OwnAuthorization),
        ),
        (
            "a header from the environment",
            parsed("headers_from_env = { Authorization = \"TOKEN\" }\n"),
            Err(NoSignIn::OwnAuthorization),
        ),
        (
            "a header from a stored secret",
            parsed("headers_from_secret = [\"AUTHORIZATION\"]\n"),
            Err(NoSignIn::OwnAuthorization),
        ),
        (
            "another header",
            parsed("headers_from_env = { X-Tenant = \"TENANT\" }\n"),
            Ok(McpOAuthConfig::default()),
        ),
        ("a plugin's server", plugin, Err(NoSignIn::NotOffered)),
        ("a stdio server", stdio, Err(NoSignIn::Stdio)),
    ];

    for (label, transport, expected) in cases {
        assert_eq!(
            transport.sign_in().map(|sign_in| sign_in.config),
            expected,
            "{label}"
        );
    }
}

// Failure mode: a tool counts as one that only reads without the user having
// said so, or a server marked whole leaves one out.
// Owner layer: the MCP config's marks.
#[test]
fn only_the_marked_tools_or_a_whole_server_only_read() {
    let marked = |list: &str| {
        let filter = toml::from_str::<McpToolFilter>(&format!("read_only = {list}\n")).unwrap();
        ["search", "write"].map(|name| filter.only_reads(name))
    };
    assert_eq!(
        [
            "[]",
            r#"["search", "gone"]"#,
            r#"["*"]"#,
            r#"["search", "*"]"#
        ]
        .map(marked),
        [[false, false], [true, false], [true, true], [true, true]]
    );
}

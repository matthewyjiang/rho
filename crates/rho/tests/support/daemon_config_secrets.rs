//! What rho says of a settings file it cannot read, through the real binary:
//! the file may hold a secret on the very line that is wrong, and what a
//! person needs is only where that is.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{AgentsList, ConfigGet, McpList, Method, SessionMcpReload},
    AgentsListParams, Client, ClientError, ConfigGetParams, ConfigNamespace, JobState,
    McpListParams, SessionId, SessionMcpReloadParams,
};
use serde_json::json;

use super::sessions::{files_holding, settled_job, through_codemode, Sandbox};

/// In files only this test writes; no real key.
const TOKEN: &str = "sk-MADEUP-7f3a";

/// The daemon's answer to a request as a client sees it, error or not.
async fn answer<M: Method>(client: &Client, params: &M::Params) -> String {
    match client.request::<M>(params).await {
        Ok(answer) => serde_json::to_string(&answer).unwrap(),
        Err(ClientError::Rpc { error, .. }) => serde_json::to_string(&error).unwrap(),
        Err(error) => panic!("the request failed outside the protocol: {error}"),
    }
}

/// Every answer that reads `config.toml`.
async fn answers(sandbox: &Sandbox, client: &Client, session: &SessionId) -> Vec<String> {
    let opened = sandbox
        .try_new_session(client, sandbox.client_environment())
        .await;
    vec![
        answer::<ConfigGet>(
            client,
            &ConfigGetParams {
                namespace: ConfigNamespace::Agent,
            },
        )
        .await,
        answer::<SessionMcpReload>(client, &SessionMcpReloadParams::new(session.clone())).await,
        answer::<McpList>(client, &McpListParams::default()).await,
        answer::<AgentsList>(client, &AgentsListParams::default()).await,
        opened.map_or_else(
            |error| serde_json::to_string(&error).unwrap(),
            |_| String::new(),
        ),
    ]
}

// Covers: a value of `config.toml` reaches no log, answer or saved
// conversation when its line does not parse, or holds a wrong value or a
// wrong type, though each still says which line it is; nor does one of a
// file the daemon starts on.
// Owner: settings file errors, end to end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_settings_file_is_never_quoted() {
    let server = "[mcp.servers.gh]\ntransport = \"stdio\"\ncommand = \"true\"\n";
    let cases = [
        // The table starts on line 12 of the file, after the fixture's own.
        (
            "a line that does not parse",
            format!("{server}env = {{ TOKEN = \"{TOKEN} }}\n"),
            "line 15",
        ),
        (
            "a wrong value",
            format!("edit_tool = \"{TOKEN}\"\n"),
            "line 12",
        ),
        (
            "a wrong type",
            format!("[providers.custom.mock]\nbase_url = [\"{TOKEN}\"]\n"),
            "line 13",
        ),
        (
            "a server that does not load",
            format!("{server}env = \"{TOKEN}\"\n"),
            "line 12",
        ),
    ];
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "");
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let root = sandbox.workspace.parent().unwrap();

    for (case, tables, line) in &cases {
        sandbox.set_config("bypass", tables);
        let said = answers(&sandbox, &client, &session).await;
        let reload = through_codemode("reload", "mcp_reload", json!({}));
        sandbox.prompt_tool_call(&client, &session, &reload).await;
        let turn = settled_job(&sandbox, &client, &session).await;

        assert_eq!(turn.state, JobState::Completed, "{case}");
        let quoting = said
            .iter()
            .filter(|answer| answer.contains(TOKEN))
            .collect::<Vec<_>>();
        assert_eq!(quoting, Vec::<&String>::new(), "{case}");
        // Proof that the search looks where the problem was told.
        assert!(
            said.iter().any(|answer| answer.contains(line)),
            "{case}: no answer names {line}: {said:#?}"
        );
    }

    sandbox.set_config("bypass", "");
    assert_eq!(
        files_holding(root, TOKEN),
        Vec::<std::path::PathBuf>::new(),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    // The conversation and the log do hold what was said of the file.
    assert!(!files_holding(root, "(line 15, column").is_empty());
}

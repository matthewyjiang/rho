//! What rho says of a settings file it cannot read, through the real binary:
//! the file may hold a secret on the very line that is wrong, and what a
//! person needs is only where that is.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        AgentsList, AgentsModelSet, ConfigGet, ConfigSet, ConfigTableGet, ConfigTableSet,
        ForgeList, HooksConfigGet, HooksList, McpConfigGet, McpConfigSet, McpList, Method,
        PluginsList, SessionMcpReload, SessionNew,
    },
    Client, ClientError, ConfigChangedParams, ConfigLayer, ConfigNamespace, ConfigTable,
    DaemonNotification, HooksConfigScope, JobState, McpServerChange, ModelSelection, Notifications,
    SessionId, SettingChange, SettingKey, SettingValue, TableChange,
};
use serde_json::{json, Value};

use super::sessions::{files_holding, settled_job, through_codemode, Sandbox, DEADLINE};

/// In files only this test writes; no real key.
const TOKEN: &str = "sk-MADEUP-7f3a";

/// The daemon's answer to a request as a client sees it, error or not.
async fn ask<M: Method>(client: &Client, params: Value) -> Value {
    let params = serde_json::from_value::<M::Params>(params).unwrap();
    match client.request::<M>(&params).await {
        Ok(answer) => serde_json::to_value(&answer).unwrap(),
        Err(ClientError::Rpc { error, .. }) => serde_json::to_value(&error).unwrap(),
        Err(error) => panic!("{} failed outside the protocol: {error}", M::NAME),
    }
}

/// Every answer that reads a settings file, by what was asked.
async fn reads(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
) -> Vec<(&'static str, Value)> {
    let agent = json!({"namespace": ConfigNamespace::Agent});
    let table = |table: ConfigTable| json!({"table": table});
    let open = json!({"cwd": sandbox.workspace, "environment": sandbox.client_environment()});
    let hooks = json!({"scope": HooksConfigScope::User});
    vec![
        ("settings", ask::<ConfigGet>(client, agent).await),
        (
            "providers",
            ask::<ConfigTableGet>(client, table(ConfigTable::Providers)).await,
        ),
        (
            "aliases",
            ask::<ConfigTableGet>(client, table(ConfigTable::ModelAliases)).await,
        ),
        (
            "forge entries",
            ask::<ConfigTableGet>(client, table(ConfigTable::Forges)).await,
        ),
        ("servers", ask::<McpConfigGet>(client, json!({})).await),
        ("MCP list", ask::<McpList>(client, json!({})).await),
        (
            "MCP reload",
            ask::<SessionMcpReload>(client, json!({"session": session})).await,
        ),
        ("agents", ask::<AgentsList>(client, json!({})).await),
        ("hooks", ask::<HooksList>(client, json!({})).await),
        ("hook entries", ask::<HooksConfigGet>(client, hooks).await),
        ("plugins", ask::<PluginsList>(client, json!({})).await),
        ("forges", ask::<ForgeList>(client, json!({})).await),
        ("new session", ask::<SessionNew>(client, open).await),
    ]
}

/// The answers to saves of what is not wrong, each against the revision
/// `reads` gives for it, or, for a file with none, one it is refused before.
async fn saves(client: &Client, reads: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let revision = |of: &str| {
        let (_, answer) = reads.iter().find(|(asked, _)| *asked == of).unwrap();
        answer.get("revision").cloned().unwrap_or(json!("none"))
    };
    let setting = json!({
        "namespace": ConfigNamespace::Agent,
        "layer": ConfigLayer::Global,
        "revision": revision("settings"),
        "changes": [SettingChange::Set {
            key: SettingKey::new("behavior.keep_cache_warm"),
            value: SettingValue::Bool(false),
        }],
    });
    let alias = json!({
        "table": ConfigTable::ModelAliases,
        "revision": revision("aliases"),
        "changes": [TableChange::Put { key: "deep".into(), value: json!("xai/grok-fixture") }],
    });
    let server = json!({
        "revision": revision("servers"),
        "changes": [McpServerChange::Put {
            identity: "other".into(),
            value: json!({"transport": "stdio", "command": "true"}),
            secrets: Vec::new(),
        }],
    });
    let model = json!({
        "id": "advisor",
        "model": ModelSelection::Rho {
            provider: "xai".into(),
            model: "grok-fixture".into(),
        },
    });
    vec![
        ("save a setting", ask::<ConfigSet>(client, setting).await),
        ("save an alias", ask::<ConfigTableSet>(client, alias).await),
        ("save a server", ask::<McpConfigSet>(client, server).await),
        (
            "save an agent's model",
            ask::<AgentsModelSet>(client, model).await,
        ),
    ]
}

/// The next settings notification with errors.
async fn told_of_errors(changes: &mut Notifications) -> ConfigChangedParams {
    loop {
        let told = tokio::time::timeout(DEADLINE, changes.recv())
            .await
            .expect("the daemon notifies")
            .expect("the connection stays open");
        match told {
            DaemonNotification::ConfigChanged(told) if !told.errors.is_empty() => return told,
            _ => {}
        }
    }
}

// Covers: a value of a settings file reaches no log, answer, notification or
// saved conversation when its line does not parse, or holds a wrong value or
// a wrong type, nor when a save of something else is refused for it. Each
// still says which line it is. Only a read of the very entry returns it.
// Owner: settings file errors, end to end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_settings_file_is_never_quoted() {
    struct Case {
        name: &'static str,
        /// From line 12 of the file, after the fixture's own.
        tables: String,
        line: &'static str,
        /// Whether the file still loads.
        loads: bool,
        /// The reads that return the entry holding the token.
        entry: &'static [&'static str],
    }
    let server = "[mcp.servers.gh]\ntransport = \"stdio\"\ncommand = \"true\"\n";
    let cases = [
        Case {
            name: "a line that does not parse",
            tables: format!("{server}env = {{ TOKEN = \"{TOKEN} }}\n"),
            line: "line 15",
            loads: false,
            entry: &[],
        },
        Case {
            name: "a wrong value",
            tables: format!("edit_tool = \"{TOKEN}\"\n"),
            line: "line 12",
            loads: false,
            entry: &[],
        },
        Case {
            name: "a wrong type",
            tables: format!("[providers.custom.mock]\nbase_url = [\"{TOKEN}\"]\n"),
            line: "line 13",
            loads: false,
            entry: &["providers"],
        },
        Case {
            name: "a forge that does not load",
            tables: format!("[forges]\n\"git.example.com\" = {{ gh = \"{TOKEN} x\" }}\n"),
            line: "line 13",
            loads: false,
            entry: &["forge entries"],
        },
        Case {
            name: "a server that does not load",
            tables: format!("{server}env = \"{TOKEN}\"\n"),
            line: "line 15",
            loads: true,
            entry: &[],
        },
    ];
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "");
    let hooks = sandbox.isolated.rho_home().join("hooks.toml");
    let plugins = sandbox.isolated.rho_home().join("plugins.toml");
    std::fs::write(&hooks, format!("version = 1\n[[hook]]\nid = \"{TOKEN}\n")).unwrap();
    std::fs::write(&plugins, format!("version = 1\nx = \"{TOKEN}\n")).unwrap();
    let client = sandbox.start_daemon("tool-call").await;
    let (reader, mut changes) = sandbox.connect_following().await;
    ask::<ConfigGet>(&reader, json!({"namespace": ConfigNamespace::Agent})).await;
    let session = sandbox.new_session(&client).await;
    let root = sandbox.workspace.parent().unwrap();

    for case in &cases {
        let name = case.name;
        sandbox.set_config("bypass", &case.tables);
        let read = reads(&sandbox, &client, &session).await;
        let reload = through_codemode("reload", "mcp_reload", json!({}));
        sandbox.prompt_tool_call(&client, &session, &reload).await;
        let turn = settled_job(&sandbox, &client, &session).await;
        assert_eq!(turn.state, JobState::Completed, "{name}");
        let mut saved = saves(&client, &read).await;
        if !case.loads {
            let told = told_of_errors(&mut changes).await;
            saved.push(("notification", serde_json::to_value(&told).unwrap()));
        }

        let holding = |said: &[(&'static str, Value)], text: &str| {
            said.iter()
                .filter(|(_, answer)| answer.to_string().contains(text))
                .map(|(asked, _)| *asked)
                .collect::<Vec<_>>()
        };
        assert_eq!(holding(&read, TOKEN), case.entry, "{name}: {read:#?}");
        assert_eq!(holding(&saved, TOKEN), Vec::<&str>::new(), "{name}");
        // Proof that the search looks where the problem was told.
        assert!(
            holding(&read, case.line).contains(&"MCP list"),
            "{name}: {read:#?}"
        );
        if !case.loads {
            assert_eq!(holding(&saved, case.line).len(), saved.len(), "{saved:#?}");
        }
        assert_eq!(
            holding(&read, "line 3,"),
            ["hooks", "hook entries"],
            "{name}: {read:#?}"
        );
    }

    sandbox.set_config("bypass", "");
    std::fs::remove_file(hooks).unwrap();
    // The daemon moved it as it started.
    std::fs::remove_file(sandbox.isolated.rho_home().join("state/plugins.toml")).unwrap();
    assert_eq!(
        files_holding(root, TOKEN),
        Vec::<String>::new(),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    // The conversation and the log do hold what was said of the file.
    assert!(!files_holding(root, "(line 15, column").is_empty());
}

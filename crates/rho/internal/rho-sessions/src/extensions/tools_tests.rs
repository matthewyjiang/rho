use std::{fs, path::Path, sync::Mutex};

use pretty_assertions::assert_eq;
use rho_sdk::{
    hooks::{HookDecision, HookGateFuture, PreToolUseGate, PreToolUseRequest},
    tool::ToolErrorKind,
    Error, ToolHost, ToolHostCall, Workspace,
};
use serde_json::{json, Value as Json};

use super::*;
use crate::{
    extensions::set_enabled, permission_policy::ModePolicy, tools::sdk_registry::AppToolSet,
};
use rho_other_agents::permission::PermissionMode;

const FILE: &str = r#"
extension(
    name = "Demo", version = "1", api = "experimental-1", description = "Two tools",
    runs = ["touch"],
    tools = [
        tool(name = "look", description = "d", arguments = {"at": text("Where")},
             run = look, access = Access.READ, loading = Loading.ALWAYS),
        tool(name = "change", description = "d", run = change),
    ],
)

def look(call):
    run(["touch", call.args.at], timeout = 5)
    return {"at": call.args.at}

def change(call):
    run(["touch", "changed"], timeout = 5)
"#;

/// Turns the file on, and lists its tools as a session does.
fn tools(home: &Path) -> Vec<ExtensionTools> {
    let dir = home.join("extensions");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("demo.star"), FILE).unwrap();
    let entries = inventory::inspect(home).unwrap();
    let entry = entries.iter().find(|it| it.id == "user/demo").unwrap();
    set_enabled(entry, /*enabled*/ true).unwrap();
    let session = Session {
        environment: rho_sdk::ProcessEnvironment::InheritAll.into(),
        secrets: SecretFilter::default(),
    };
    list(inventory::Active::new(home).current().unwrap(), &session)
}

/// Denies every call, and keeps what it saw of it.
#[derive(Clone, Default)]
struct Deny(Arc<Mutex<Vec<Json>>>);

impl PreToolUseGate for Deny {
    fn evaluate(&self, request: PreToolUseRequest) -> HookGateFuture<'_> {
        let envelope = serde_json::to_value(request.envelope()).unwrap();
        let seen = envelope["payload"]["capability"].clone();
        self.0.lock().unwrap().push(seen);
        Box::pin(std::future::ready(HookDecision::deny("no")))
    }
}

fn host(
    project: &Path,
    mode: PermissionMode,
    extensions: &[ExtensionTools],
) -> rho_sdk::ToolHostBuilder {
    let policy = ModePolicy::for_mode(mode, Default::default(), /*search_path*/ None).unwrap();
    let tools = extensions
        .iter()
        .flat_map(|it| it.always.iter().chain(&it.on_demand));
    let host = ToolHost::builder()
        .workspace(Workspace::new(project).unwrap())
        .workspace_policy(policy);
    tools.fold(host, |host, tool| host.tool_shared(tool.clone()))
}

// Covers: a tool that says it only reads running programs past a guard hook,
// as a tool without any capability request would.
// Owner: extension tools.
#[tokio::test]
async fn a_hook_stops_a_reading_tool_before_its_script_starts() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let tools = tools(&base);
    let hook = Deny::default();
    let host = host(&base, PermissionMode::Supervised, &tools)
        .pre_tool_gate_shared(Arc::new(hook.clone()))
        .build()
        .unwrap();
    let call = ToolHostCall::new("look", json!({"at": "seen"}));
    assert!(host.invoke(call).await.is_err());
    assert_eq!(
        *hook.0.lock().unwrap(),
        [json!({
            "operation": "use_tool", "name": "look", "access": "read",
            "arguments": r#"{"at":"seen"}"#,
        })]
    );
    assert!(!base.join("seen").exists());
}

// Covers: Plan mode running a tool that changes something or refusing one that
// only reads, and an edited file running without a new review.
// Owner: extension tools.
#[tokio::test]
async fn access_decides_in_plan_mode_and_an_edited_file_stops() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let tools = tools(&base);
    let host = host(&base, PermissionMode::Plan, &tools).build().unwrap();
    let kind = |error: Error| match error {
        Error::Tool(error) => error.kind(),
        other => panic!("{other}"),
    };
    let look = || host.invoke(ToolHostCall::new("look", json!({"at": "seen"})));
    assert_eq!(
        look().await.unwrap().structured_content(),
        Some(&json!({"at": "seen"}))
    );
    assert!(base.join("seen").exists());
    let change = host.invoke(ToolHostCall::new("change", json!({}))).await;
    assert_eq!(kind(change.unwrap_err()), ToolErrorKind::PolicyDenied);
    assert!(!base.join("changed").exists());

    fs::remove_file(base.join("seen")).unwrap();
    let file = base.join("extensions/demo.star");
    fs::write(&file, format!("{FILE}# edited\n")).unwrap();
    assert_eq!(kind(look().await.unwrap_err()), ToolErrorKind::Execution);
    assert!(!base.join("seen").exists());
}

// Covers: an extension taking over a tool of Rho's, or a session that can't
// open because Rho adds a tool of the same name later.
// Owner: tool inventory.
#[test]
fn rhos_own_tools_keep_their_names() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let mut set = AppToolSet::disabled();
    set.add_extension_tools(tools(&base));
    let own: Arc<dyn Tool> = Arc::new(ScriptTool {
        spec: ToolSpec {
            name: "look".into(),
            description: "Rho's".into(),
            input_schema: json!({"type": "object"}),
        },
        file: inventory::Active::new(&base).current().unwrap().remove(0),
        session: Session {
            environment: rho_sdk::ProcessEnvironment::Empty.into(),
            secrets: SecretFilter::default(),
        },
    });
    set.add_bundle(StaticToolBundle::new(vec![own.clone()]));
    let looks: Vec<_> = set
        .tools()
        .iter()
        .filter(|it| it.spec().name == "look")
        .collect();
    assert_eq!(looks.len(), 1);
    assert!(Arc::ptr_eq(looks[0], &own));
    assert!(set.contains("change"));
}

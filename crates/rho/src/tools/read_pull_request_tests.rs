use pretty_assertions::assert_eq;
use rho_sdk::{ToolHost, ToolHostCall, Workspace};

use crate::{
    agent::{AgentCapabilities, ToolCapability},
    app::pull_requests::{PullRequests, ScriptedForge},
    config::Config,
    diagnostics::RuntimeDiagnostics,
    git::test_git::git,
    permission::PermissionMode,
    tools::sdk_registry::{AppToolSet, ToolSetOptions},
};

// Covers: a user's own session that can't read a pull request of another
// repository, or in plan mode, or takes `#12` for another repository's; pays
// for the tool in its context; or gets it though its agent's tools leave it out
// Owner: the session's tool set
#[tokio::test]
async fn a_users_session_reads_any_pull_request_from_a_script() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("shop");
    std::fs::create_dir(&workspace).unwrap();
    git(&workspace, &["init", "--quiet"]);
    let url = "git@github.com:acme/shop.git";
    git(&workspace, &["remote", "add", "origin", url]);
    let forge = ScriptedForge::new();
    forge.set_open("acme/shop#12", &[], &["lint"]);
    forge.set_open("other/tool#3", &[], &["docs"]);
    let service = PullRequests::open(root.path(), forge);
    let config = Config::default();
    let tools_with = |capabilities| {
        let inbox = service.inbox(&rho_sdk::SessionId::new(), &workspace);
        let options = ToolSetOptions::new(capabilities).pull_requests(Some(inbox));
        AppToolSet::new(&config, RuntimeDiagnostics::new(&config), options)
    };

    let limited = AgentCapabilities::new([ToolCapability::ReadFile].into_iter().collect());
    assert!(!tools_with(limited).contains("read_pull_request"));
    let tools = tools_with(AgentCapabilities::all_host_tools());
    assert!(tools
        .specs()
        .iter()
        .all(|spec| spec.name != "read_pull_request"));

    let host = tools.tools().iter().cloned();
    let host = host.fold(ToolHost::builder(), |host, tool| host.tool_shared(tool));
    let plan = PermissionMode::Plan.workspace_policy(Default::default(), /*search_path*/ None);
    let host = host
        .workspace(Workspace::new(&workspace).unwrap())
        .workspace_policy(plan.unwrap())
        .build()
        .unwrap();
    let script = r##"
reads = call_tools([("read_pull_request", {"pull_request": name}) for name in ["#12", "other/tool#3"]])
result = [
    url in read["content"] and check in read["content"]
    for read, url, check in zip(reads, ["acme/shop/pull/12", "other/tool/pull/3"], ["lint", "docs"])
]
"##;
    let script = serde_json::json!({ "script": script });
    let read = host.invoke(ToolHostCall::new("codemode", script)).await;
    assert_eq!(read.unwrap().content(), "[true,true]");
}

// Covers: a session nothing wakes (ACP, `rho run --detach`, `idle_wake:
// never`) that can't link or read a pull request, or is offered a watch whose
// news would never start a turn
// Owner: the session's tool set
#[test]
fn a_session_nothing_wakes_has_every_pull_request_tool_but_the_watch() {
    let root = tempfile::tempdir().unwrap();
    let service = PullRequests::open(root.path(), ScriptedForge::new());
    let config = Config::default();
    let inbox = service.inbox(&rho_sdk::SessionId::new(), root.path());
    let options = ToolSetOptions::new(AgentCapabilities::all_host_tools())
        .pull_requests(Some(inbox.without_wakes()));
    let tools = AppToolSet::new(&config, RuntimeDiagnostics::new(&config), options);
    let mut names: Vec<_> = tools.tools().iter().map(|tool| tool.spec().name).collect();
    names.retain(|name| name.contains("pull_request"));
    names.sort();
    assert_eq!(
        names,
        [
            "link_pull_request",
            "list_session_pull_requests",
            "read_pull_request",
            "unlink_pull_request",
        ]
    );
}

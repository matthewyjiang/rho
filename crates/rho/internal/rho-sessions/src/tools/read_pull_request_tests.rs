use pretty_assertions::assert_eq;
use rho_sdk::{ToolHost, ToolHostCall, Workspace};

use crate::{
    agent::{AgentCapabilities, ToolCapability},
    config::Config,
    diagnostics::RuntimeDiagnostics,
    git::test_git::git,
    tools::sdk_registry::{AppToolSet, ToolSetOptions},
};
use rho_other_agents::permission::PermissionMode;
use rho_pull_requests::{PullRequests, ScriptedForge};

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
        AppToolSet::new(
            crate::tools::sdk_registry::test_host(),
            &config,
            RuntimeDiagnostics::new(&config, crate::usage::Ledger::Disabled),
            options,
        )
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
    let plan = crate::permission_policy::ModePolicy::for_mode(
        PermissionMode::Plan,
        Default::default(),
        /*search_path*/ None,
    );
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

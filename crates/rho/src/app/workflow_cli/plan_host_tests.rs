use pretty_assertions::assert_eq;

use super::{ensure_program_launchable, resolve_nodes_with_host, DiscoveringPlanHost};
use crate::{
    agent::{AgentCatalog, AgentCatalogSources, AgentSource},
    workflow::{
        test_support, CommandNode, HandleLaunch, Node, NodeExecution, WorkflowError,
        WorkspaceAccess,
    },
};

/// Built-ins plus a workflow agent, `claude`, on the Claude CLI runtime.
fn catalog() -> AgentCatalog {
    AgentCatalog::from_sources(AgentCatalogSources {
        workflow: vec![AgentSource::read(
            "agents/claude.md".into(),
            "---\ndescription: demo\nruntime: claude-cli\ntools: [Read]\n---\n".into(),
        )],
        ..Default::default()
    })
    .unwrap()
}

/// A node running the built-in Rho `reviewer` agent in process.
fn rho_agent(name: &str) -> Node {
    test_support::agent_node(name, &[], WorkspaceAccess::ReadOnly)
}

fn cli_agent(name: &str) -> Node {
    let mut node = rho_agent(name);
    let NodeExecution::Agent(agent) = &mut node.execution else {
        unreachable!("agent_node builds an agent node");
    };
    agent.agent = "claude".into();
    node
}

fn command(name: &str) -> Node {
    Node {
        execution: NodeExecution::Command(CommandNode::Direct {
            executable: "/bin/true".into(),
            arguments: Vec::new(),
            cwd: ".".into(),
            output: None,
        }),
        ..rho_agent(name)
    }
}

// Covers: planning rejects a workflow on a target that cannot launch frozen
// processes from verified handles when any node would launch one (a command
// or an external CLI agent), with the launch's own error, while a workflow
// of in-process Rho agents still plans there (#1736).
// Owner: workflow planning (plan-time launch check before node resolution).
#[test]
fn planning_rejects_process_nodes_only_where_they_cannot_launch() {
    use HandleLaunch::{Supported, Unsupported};
    let catalog = catalog();
    let cases = [
        (
            "rho agents only",
            vec![rho_agent("a"), rho_agent("b")],
            Unsupported,
            true,
        ),
        (
            "a command node",
            vec![rho_agent("a"), command("build")],
            Unsupported,
            false,
        ),
        (
            "a CLI agent node",
            vec![rho_agent("a"), cli_agent("claude")],
            Unsupported,
            false,
        ),
        (
            "process nodes where they launch",
            vec![command("build"), cli_agent("claude")],
            Supported,
            true,
        ),
    ];
    for (name, nodes, launch, plans) in cases {
        let program = test_support::workflow(nodes).program;

        let result = ensure_program_launchable(&program, &catalog, launch);

        let rejected_for_platform = result.as_ref().err().map(|error| {
            matches!(
                error.downcast_ref::<WorkflowError>(),
                Some(WorkflowError::UnsupportedPlatform)
            )
        });
        assert_eq!(
            rejected_for_platform,
            (!plans).then_some(true),
            "{name}: {:?}",
            result.err()
        );
    }
}

// Covers: planning freezes the auth the run's own credentials settle on, not
// the daemon's: a client's key frozen as another sign-in bills elsewhere.
// Owner: workflow planning.
#[test]
fn planning_freezes_the_auth_of_whoever_runs_it() {
    use rho_providers::credentials::{save_provider_api_key, MemoryCredentialStore};
    let workspace = tempfile::tempdir().unwrap();
    let store = MemoryCredentialStore::default();
    save_provider_api_key(&store, "aws-bedrock-api-key", "fixture-key").unwrap();
    let config = crate::config::Config::with_model("aws-bedrock", "m", "aws-login");
    let tools = crate::agent::AgentCapabilities::all_host_tools();
    let host = DiscoveringPlanHost {
        workspace: workspace.path(),
        config: &config,
        catalog: catalog(),
        available_tools: &tools,
        search_path: None,
        credentials: &store,
    };
    let program = test_support::workflow(vec![rho_agent("a")]).program;
    let launchable =
        ensure_program_launchable(&program, &host.catalog, HandleLaunch::Supported).unwrap();

    let nodes = resolve_nodes_with_host(launchable, &host).unwrap();

    let frozen = nodes
        .into_values()
        .map(|node| match node {
            crate::workflow::ResolvedNode::Agent(agent) => agent.auth_profile,
            other => panic!("expected an agent: {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(frozen, [Some("aws-bedrock-api-key".to_owned())]);
}

use pretty_assertions::assert_eq;

use super::{ensure_program_launchable, resolve_nodes_with_host, DiscoveringPlanHost};
use crate::agent::{AgentCatalog, AgentCatalogSources, AgentSource};
use rho_workflow::{
    test_support, CommandNode, HandleLaunch, Node, NodeExecution, WorkflowError, WorkspaceAccess,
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
            rho_workflow::ResolvedNode::Agent(agent) => agent.auth_profile,
            other => panic!("expected an agent: {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(frozen, [Some("aws-bedrock-api-key".to_owned())]);
}

/// Extracts every fenced `starlark` block that defines a complete workflow
/// (`def build(` and `WORKFLOW = define(`).
fn complete_starlark_examples(markdown: &str) -> Vec<String> {
    let mut examples = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some(lines) = &mut current {
            if trimmed == "```" {
                let block = lines.join("\n");
                if block.contains("def build(") && block.contains("WORKFLOW = define(") {
                    examples.push(block);
                }
                current = None;
            } else {
                lines.push(line);
            }
        } else if trimmed == "```starlark" {
            current = Some(Vec::new());
        }
    }
    examples
}

// Covers: complete workflow examples in the built-in authoring skill and docs
// must stay valid under the real Starlark planner, built-in agent catalog,
// and frozen graph validator.
// Owner: workflow planning (Starlark + built-in agent resolution).
#[test]
fn documented_workflow_examples_validate() {
    use std::{
        collections::BTreeMap,
        path::Path,
        sync::{atomic::AtomicBool, Arc},
    };

    use rho_providers::credentials::{save_provider_api_key, MemoryCredentialStore};
    use rho_workflow::{
        freeze_planned_workflow, planning_limits, CollectedSources, Digest, EvaluatedPlan,
        InputName, SourceFile, SourceManifest, StarlarkPlanner, WorkflowValue,
    };

    let skill = crate::skills::find_builtin("rho-workflow-authoring")
        .expect("rho-workflow-authoring built-in skill");
    let docs_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../docs/workflows/authoring.md");
    let docs = std::fs::read_to_string(&docs_path)
        .unwrap_or_else(|error| panic!("read {}: {error}", docs_path.display()));

    let workspace = tempfile::tempdir().unwrap();
    let bin_dir = tempfile::tempdir().unwrap();
    let cargo_stub = bin_dir
        .path()
        .join(if cfg!(windows) { "cargo.exe" } else { "cargo" });
    std::fs::write(&cargo_stub, b"stub").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cargo_stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let store = MemoryCredentialStore::default();
    save_provider_api_key(&store, "aws-bedrock-api-key", "fixture-key").unwrap();
    let config = crate::config::Config::with_model("aws-bedrock", "m", "aws-login");
    let tools = crate::agent::AgentCapabilities::all_host_tools();
    let host = DiscoveringPlanHost {
        workspace: workspace.path(),
        config: &config,
        catalog: AgentCatalog::from_sources(AgentCatalogSources::default()).unwrap(),
        available_tools: &tools,
        search_path: Some(bin_dir.path().as_os_str()),
        credentials: &store,
    };
    let limits = planning_limits().unwrap();
    let planner = StarlarkPlanner::new(&limits);

    for (label, markdown) in [
        ("rho-workflow-authoring/SKILL.md", skill.contents.as_str()),
        ("docs/workflows/authoring.md", docs.as_str()),
    ] {
        let examples = complete_starlark_examples(markdown);
        assert!(
            !examples.is_empty(),
            "{label} has no complete workflow examples"
        );
        for (index, source) in examples.into_iter().enumerate() {
            let mut inputs = BTreeMap::new();
            if source.contains("\"package\": input.string()") {
                inputs.insert(
                    InputName::new("package").unwrap(),
                    WorkflowValue::String("rho-coding-agent".to_owned()),
                );
            }
            let collected = CollectedSources {
                entry_label: "//workflow.star".to_owned(),
                sources: BTreeMap::from([("//workflow.star".to_owned(), source.clone())]),
                manifest: SourceManifest {
                    entry_label: "//workflow.star".to_owned(),
                    modules: BTreeMap::from([(
                        "//workflow.star".to_owned(),
                        SourceFile {
                            digest: Digest("sha256:test".to_owned()),
                            bytes: source.len() as u64,
                        },
                    )]),
                },
            };
            let planned = planner
                .plan_in_process_prototype(&collected, &inputs, Arc::new(AtomicBool::new(false)))
                .unwrap_or_else(|error| {
                    panic!("{label} example #{index} failed Starlark: {error}")
                });
            let launchable =
                ensure_program_launchable(&planned.program, &host.catalog, HandleLaunch::Supported)
                    .unwrap_or_else(|error| {
                        panic!("{label} example #{index} failed launch check: {error}")
                    });
            let resolved = resolve_nodes_with_host(launchable, &host).unwrap_or_else(|error| {
                panic!("{label} example #{index} failed node resolution: {error}")
            });
            let evaluated = EvaluatedPlan {
                program: planned.program,
                inputs: planned.inputs,
                evaluator_ticks: planned.ticks,
                evaluator_peak_heap_bytes: planned.peak_heap_bytes,
            };
            freeze_planned_workflow(collected, evaluated, resolved, &limits).unwrap_or_else(
                |error| panic!("{label} example #{index} failed workflow validation: {error}"),
            );
        }
    }
}

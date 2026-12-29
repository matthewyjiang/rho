use std::collections::BTreeMap;

use super::*;

pub(crate) fn runtime_limits() -> FrozenRuntimeLimits {
    FrozenRuntimeLimits {
        retained_output_per_stream_bytes: 1024 * 1024,
        retained_output_total_bytes: 2 * 1024 * 1024,
        rendered_template_bytes: 1024 * 1024,
        node_timeout_seconds: 24 * 60 * 60,
        prompt_expansion_bytes: 1024 * 1024,
        argv_expansion_bytes: 1024 * 1024,
        environment_expansion_bytes: 1024 * 1024,
    }
}

pub fn id(value: &str) -> NodeId {
    NodeId::new(value).unwrap()
}

pub fn agent_node(name: &str, needs: &[&str], access: WorkspaceAccess) -> Node {
    let id = id(name);
    Node {
        id: id.clone(),
        display_name: name.to_owned(),
        needs: needs.iter().map(|value| self::id(value)).collect(),
        condition: None,
        execution: NodeExecution::Agent(AgentNode {
            agent: "reviewer".to_owned(),
            prompt: Template(vec![TemplatePart::Literal {
                value: "review".to_owned(),
            }]),
            output: None,
        }),
        access,
        allow_failure: false,
        // Fixture bound only; tests must not wait on this wall clock.
        timeout_seconds: 5,
        max_output_bytes: 1024,
    }
}

pub fn workflow(nodes: Vec<Node>) -> FrozenWorkflow {
    let program = WorkflowProgram {
        name: WorkflowName::new("test").unwrap(),
        root: ScopeDefinition {
            parameters: BTreeMap::new(),
            nodes: nodes
                .into_iter()
                .map(|node| (node.id.clone(), node))
                .collect(),
            exports: BTreeMap::new(),
        },
    };
    let resolved_nodes = program
        .root
        .nodes
        .keys()
        .cloned()
        .map(|id| {
            (
                id,
                ResolvedNode::Agent(Box::new(ResolvedAgent {
                    options: Default::default(),
                    agent_id: "reviewer".to_owned(),
                    fingerprint: "fingerprint".to_owned(),
                    runtime: AgentRuntime::Rho,
                    source_origin: "builtin".to_owned(),
                    trust_required: false,
                    plugin_trust_required: false,
                    prompt_policy: "review".to_owned(),
                    provider: None,
                    model: None,
                    reasoning: None,
                    step_limit: 100,
                    capabilities: Default::default(),
                    permission_ceiling: "auto".to_owned(),
                    auth_profile: None,
                    fast: false,
                    executable: None,
                    executable_identity: None,
                    arguments: Vec::new(),
                })),
            )
        })
        .collect();
    let mut workflow = FrozenWorkflow {
        schema_version: FROZEN_WORKFLOW_SCHEMA_VERSION,
        planner: PlannerIdentity {
            name: "rho".to_owned(),
            format_version: 1,
            starlark_version: "0.14.2".to_owned(),
        },
        program_digest: Digest(String::new()),
        sources: SourceManifest {
            entry_label: "//workflow.star".to_owned(),
            modules: BTreeMap::from([(
                "//workflow.star".to_owned(),
                SourceFile {
                    digest: Digest(
                        "sha256:a5c059fd4fd0193f7778541d9f8baecd730bbb76a1b3ed86ca5a5eeea33085b6"
                            .to_owned(),
                    ),
                    bytes: "WORKFLOW = None".len() as u64,
                },
            )]),
        },
        inputs: BTreeMap::new(),
        program,
        resolved_nodes,
        scheduler: FrozenSchedulerSettings {
            max_parallel_nodes: 8,
            max_parallel_agents: 8,
            max_parallel_commands: 8,
        },
        runtime_limits: runtime_limits(),
    };
    workflow.program_digest = program_digest(&workflow).unwrap();
    workflow
}

pub fn state(workflow: &FrozenWorkflow) -> WorkflowState {
    let mut state = WorkflowState::new(workflow);
    state.lifecycle = RunLifecycle::Running;
    state
}

pub fn task_id(value: &str) -> TaskInstanceId {
    TaskInstanceId::root(id(value))
}

pub fn limits() -> PlanningLimits {
    PlanningLimits::from_values(PlanningLimitValues {
        total_source_bytes: 1_000_000,
        module_count: 100,
        module_depth: 20,
        evaluator_ticks: 1_000_000,
        evaluator_heap_bytes: 64_000_000,
        call_stack_depth: 100,
        string_bytes: 1_000_000,
        list_items: 10_000,
        dict_items: 10_000,
        input_depth: 20,
        input_bytes: 1_000_000,
        node_count: 1_000,
        edge_count: 10_000,
        condition_depth: 20,
        schema_depth: 20,
        schema_bytes: 1_000_000,
        graph_bytes: 10_000_000,
        worker_wall_millis: 10_000,
        retained_output_per_stream_bytes: 8 * 1024 * 1024,
        retained_output_total_bytes: 64 * 1024 * 1024,
        rendered_template_bytes: 4 * 1024 * 1024,
        node_timeout_seconds: 24 * 60 * 60,
        prompt_expansion_bytes: 8 * 1024 * 1024,
        argv_expansion_bytes: 8 * 1024 * 1024,
        // Schema v1 forbids command environment entries; one byte is the budget floor.
        environment_expansion_bytes: 1,
    })
    .unwrap()
}

pub fn create_plan(store: &WorkflowStore, graph: &FrozenWorkflow, workspace: String) -> StoredPlan {
    store
        .create_plan(
            graph,
            workspace,
            &BTreeMap::from([("//workflow.star".to_owned(), "WORKFLOW = None".to_owned())]),
        )
        .unwrap()
}

pub fn run_events(home: &std::path::Path, id: RunId) -> Vec<WorkflowEventRecord> {
    WorkflowStore::new(home).unwrap().read_events(id).unwrap()
}

pub use crate::{
    canonical::program_digest, secure_fs::write_file_beneath, service::workspace_identity,
};

pub fn consent_mut(run: &mut StoredRun) -> &mut PlanConsent {
    &mut run.manifest.consent
}

pub fn stored_run(graph: FrozenWorkflow) -> StoredRun {
    StoredRun {
        manifest: RunManifest {
            schema_version: RUN_MANIFEST_VERSION,
            run_id: RunId::fresh(),
            created_at_unix_nanos: 0,
            plan_id: PlanId::fresh(),
            program_digest: graph.program_digest.clone(),
            workspace_identity: "test-workspace".into(),
            consent: PlanConsent {
                program_digest: graph.program_digest.clone(),
                confirmed: true,
            },
            name: "test".into(),
            step_count: graph.program.root.nodes.len(),
        },
        state: RunStateRecord {
            schema_version: RUN_STATE_VERSION,
            last_event_sequence: 0,
            state: WorkflowState {
                lifecycle: RunLifecycle::Planned,
                ..state(&graph)
            },
        },
        graph,
    }
}

use super::{
    normalize_workflow, validate_runtime_budgets, validate_workflow, CollectedSources, Digest,
    FrozenSchedulerSettings, FrozenWorkflow, InputName, NodeId, PlannerIdentity,
    PlanningLimitValues, PlanningLimits, ResolvedNode, WorkflowProgram, WorkflowResult,
    WorkflowValue, FROZEN_WORKFLOW_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// The workflow freeze-policy test keeps this identity aligned with Cargo.toml.
const STARLARK_VERSION: &str = "0.14.3";

// Receipt: freeze-time workflow kind ceilings. Independent of
// behavior.agent_concurrency, which is the live delegated-agent slot cap.
const DEFAULT_PARALLEL_NODES: u32 = 4;
const DEFAULT_PARALLEL_AGENTS: u32 = 4;
const DEFAULT_PARALLEL_COMMANDS: u32 = 4;
const PLANNER_FORMAT_VERSION: u32 = 1;

pub(crate) struct PreparedPlan {
    pub(crate) sources: CollectedSources,
    pub(crate) workflow: FrozenWorkflow,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct EvaluatedPlan {
    pub(crate) program: WorkflowProgram,
    pub(crate) inputs: BTreeMap<InputName, WorkflowValue>,
    pub(crate) evaluator_ticks: u64,
    pub(crate) evaluator_peak_heap_bytes: u64,
}

pub(crate) fn planning_limits() -> WorkflowResult<PlanningLimits> {
    PlanningLimits::from_values(PlanningLimitValues::STANDARD)
}

pub(crate) fn freeze_planned_workflow(
    sources: CollectedSources,
    planned: EvaluatedPlan,
    resolved_nodes: BTreeMap<NodeId, ResolvedNode>,
    limits: &PlanningLimits,
) -> WorkflowResult<PreparedPlan> {
    // Authoritative freeze: normalize + validate exactly once before store/validate display.
    let workflow = normalize_workflow(FrozenWorkflow {
        schema_version: FROZEN_WORKFLOW_SCHEMA_VERSION,
        planner: PlannerIdentity {
            name: "rho".to_owned(),
            format_version: PLANNER_FORMAT_VERSION,
            starlark_version: STARLARK_VERSION.to_owned(),
        },
        program_digest: Digest(String::new()),
        sources: sources.manifest.clone(),
        inputs: planned.inputs,
        program: planned.program,
        resolved_nodes,
        scheduler: FrozenSchedulerSettings {
            max_parallel_nodes: DEFAULT_PARALLEL_NODES,
            max_parallel_agents: DEFAULT_PARALLEL_AGENTS,
            max_parallel_commands: DEFAULT_PARALLEL_COMMANDS,
        },
        runtime_limits: limits.frozen_runtime_limits(),
    })?;
    validate_workflow(&workflow)?;
    validate_runtime_budgets(&workflow, limits)?;
    Ok(PreparedPlan { sources, workflow })
}

#[cfg(test)]
#[path = "freeze_tests.rs"]
mod tests;

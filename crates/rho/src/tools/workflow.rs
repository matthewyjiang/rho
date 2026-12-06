//! Model-facing workflow orchestration tool.

use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};

use rho_sdk::tool::{
    OperationKind, PreparedToolInvocation, Tool, ToolContext, ToolError, ToolErrorKind,
    ToolInvocation, ToolMetadata, ToolOutput, ToolPreparationContext, ToolPrepareFuture,
    ToolSecurity,
};
use serde::Deserialize;

use crate::workflow::{ArtifactKind, ArtifactRef, NodeState, PlanId, RunId, RunLifecycle};

use super::{
    sdk_registry::{StaticToolBundle, ToolCaller},
    workflow_output::bounded_result,
};

pub(crate) const NAME: &str = "workflow";

pub(crate) fn sdk_bundle(
    service: Arc<dyn WorkflowToolService>,
    max_output_bytes: usize,
    caller: ToolCaller,
) -> StaticToolBundle {
    StaticToolBundle::script_only(
        vec![Arc::new(
            WorkflowTool::new(service, max_output_bytes).with_caller(caller),
        )],
        "`workflow`: validate, plan, run, inspect, cancel or resume a durable Starlark workflow",
    )
}

/// Typed operations accepted by the model-facing workflow tool.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum WorkflowToolRequest {
    Validate {
        file: String,
        #[serde(default)]
        inputs: BTreeMap<String, serde_json::Value>,
    },
    Plan {
        file: String,
        #[serde(default)]
        inputs: BTreeMap<String, serde_json::Value>,
    },
    Run {
        plan_id: PlanId,
    },
    /// Plan `file` and run it in one call; the launch-only plan is removed
    /// once the run owns its frozen graph. `/workflow:<name>` uses this.
    Start {
        file: String,
        #[serde(default)]
        inputs: BTreeMap<String, serde_json::Value>,
    },
    Status {
        run_id: RunId,
    },
    Cancel {
        run_id: RunId,
    },
    Resume {
        run_id: RunId,
        #[serde(default)]
        recover_uncertain: bool,
    },
}

impl WorkflowToolRequest {
    fn operation(&self) -> OperationKind {
        match self {
            Self::Validate { .. } | Self::Status { .. } => OperationKind::Read,
            Self::Plan { .. }
            | Self::Run { .. }
            | Self::Start { .. }
            | Self::Cancel { .. }
            | Self::Resume { .. } => OperationKind::Other("workflow".into()),
        }
    }
}

/// A bounded artifact pointer. Workflow tool results never contain artifact data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkflowArtifactSummary {
    pub(crate) kind: ArtifactKind,
    pub(crate) artifact: ArtifactRef,
}

/// Cancellation acknowledgement, mirrored because the owning
/// `CancellationState` lives in the application layer this contract sits above.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkflowCancellationStateSummary {
    Acknowledged,
    Pending,
    AlreadyCompleted,
}

impl WorkflowCancellationStateSummary {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Acknowledged => "acknowledged",
            Self::Pending => "pending",
            Self::AlreadyCompleted => "already_completed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkflowNodeSummary {
    pub(crate) node_id: String,
    pub(crate) state: NodeState,
    pub(crate) attempt: Option<u32>,
    pub(crate) artifacts: Vec<WorkflowArtifactSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkflowDiagnosticSummary {
    pub(crate) severity: String,
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) source: Option<String>,
    pub(crate) line: Option<u64>,
    pub(crate) column: Option<u64>,
}

/// Typed summaries returned by the shared workflow application service.
///
/// These are rendered to text for the model and are never serialized, so the
/// state fields carry the workflow domain enums directly rather than mirrors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WorkflowToolResult {
    Validate {
        valid: bool,
        diagnostics: Vec<WorkflowDiagnosticSummary>,
    },
    Plan {
        plan_id: String,
        program_digest: String,
        workflow_name: String,
        node_count: u64,
    },
    /// Shared by `run`, `start`, `status`, and `resume`: all report one run.
    Run {
        run_id: String,
        program_digest: String,
        state: RunLifecycle,
        nodes: Vec<WorkflowNodeSummary>,
        result: Option<crate::workflow::ScopeResult>,
    },
    Cancel {
        run_id: String,
        request_id: Option<String>,
        cancellation_state: WorkflowCancellationStateSummary,
        state: RunLifecycle,
    },
}

/// App service used by both the CLI adapter and this model-facing adapter.
///
/// The service owns source collection, planning, persistence,
/// running, cancellation, and resume. It must authorize each collected source
/// read through `context`. Run and resume use normal tool authorization and
/// record the frozen program digest; each node authorizes its own capabilities.
pub(crate) trait WorkflowToolService: Send + Sync {
    fn prepare(
        &self,
        _request: &WorkflowToolRequest,
    ) -> Result<Vec<rho_sdk::CapabilityRequest>, ToolError> {
        Ok(Vec::new())
    }

    fn execute<'a>(
        &'a self,
        request: WorkflowToolRequest,
        context: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<WorkflowToolResult, ToolError>> + Send + 'a>>;
}

pub(crate) struct WorkflowTool {
    service: Arc<dyn WorkflowToolService>,
    max_output_bytes: usize,
    /// Whose loop calls it, which decides how it says results arrive.
    caller: ToolCaller,
}

impl WorkflowTool {
    pub(crate) fn new(service: Arc<dyn WorkflowToolService>, max_output_bytes: usize) -> Self {
        Self {
            service,
            max_output_bytes: max_output_bytes.max(1),
            caller: ToolCaller::RhoLoop,
        }
    }

    /// Described for `caller`'s loop.
    fn with_caller(mut self, caller: ToolCaller) -> Self {
        self.caller = caller;
        self
    }
}

impl Tool for WorkflowTool {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        rho_sdk::model::ToolSpec {
            name: NAME.into(),
            description: format!("Validate, freeze, run, inspect, cancel, or resume a Rho workflow. Start plans a file and runs it in one call. Run, start, and resume run in the background and return immediately with a run id. {} Use status for a live check or after delivery, and cancel to stop. Results are bounded summaries; read artifacts separately.", match self.caller {
                ToolCaller::RhoLoop => "Completions arrive automatically at the next turn boundary (batched); do not poll in a loop.".to_owned(),
                ToolCaller::ExternalAgent(idle) => format!("Completions are delivered as results (batched). {} Do not poll in a loop.", idle.clause()),
            }),
            input_schema: workflow_schema(),
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([
            rho_sdk::CapabilityKind::Read,
            rho_sdk::CapabilityKind::Write,
            rho_sdk::CapabilityKind::Process,
        ])
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async move {
            let request: WorkflowToolRequest =
                serde_json::from_value(invocation.arguments().clone()).map_err(|error| {
                    ToolError::new(
                        ToolErrorKind::InvalidArguments,
                        format!("invalid workflow operation: {error}"),
                    )
                })?;
            let operation = request.operation();
            let capabilities = self.service.prepare(&request)?;
            let service = Arc::clone(&self.service);
            let max_output_bytes = self.max_output_bytes;
            Ok(PreparedToolInvocation::exclusive_with_capabilities(
                capabilities,
                ToolMetadata::new().operation(operation.clone()),
                move |context| {
                    Box::pin(async move {
                        let result = service.execute(request, &context).await?;
                        let content = bounded_result(&result, max_output_bytes)?;
                        Ok(ToolOutput::text(content)
                            .metadata(ToolMetadata::new().operation(operation)))
                    })
                },
            ))
        })
    }
}

fn workflow_schema() -> serde_json::Value {
    // Flat multi-action object: action enum + optional fields.
    // Per-action required fields are enforced by WorkflowToolRequest.
    serde_json::json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": ["validate", "plan", "run", "start", "status", "cancel", "resume"],
                "description": "validate/plan/start need file; run needs plan_id; status/cancel/resume need run_id."
            },
            "file": {
                "type": "string",
                "minLength": 1,
                "description": "Workflow source path for validate, plan, and start."
            },
            "inputs": {
                "type": "object",
                "description": "Explicit input values. Inputs are persisted and are not a secret store."
            },
            "plan_id": {
                "type": "string",
                "minLength": 1,
                "description": "Frozen plan id for run."
            },
            "run_id": {
                "type": "string",
                "minLength": 1,
                "description": "Run id for status, cancel, and resume."
            },
            "recover_uncertain": {
                "type": "boolean",
                "description": "Confirm no prior process remains before relaunching uncertain attempts."
            }
        },
        "required": ["action"],
        "additionalProperties": false
    })
}

#[cfg(test)]
#[path = "workflow_tests.rs"]
mod tests;

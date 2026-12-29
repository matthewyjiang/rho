//! Deterministic workflow planning, graph policy, and durable data primitives.

mod canonical;
mod condition;
pub mod driver;
mod durable;
mod error;
mod freeze;
mod ids;
mod instances;
mod layout;
mod migration;
mod model;
mod normalization;
mod planning_limits;
mod program;
mod scheduler;
mod schema;
mod scope_state;
mod secure_fs;
mod secure_fs_control;
mod secure_fs_directory;
mod secure_fs_opened;
mod secure_fs_shebang;
mod secure_fs_spawn;
#[cfg(windows)]
mod secure_fs_windows;
#[cfg(windows)]
pub use secure_fs_windows::windows_paths_match;
#[cfg(all(test, windows))]
#[path = "secure_fs_windows_tests.rs"]
mod secure_fs_windows_tests;
mod service;
mod starlark;
mod starlark_api;
mod starlark_diagnostics;
mod starlark_loader;
mod store;
mod transition;
mod validation;
mod value;
mod wire;

use canonical::program_digest;
use condition::{evaluate_condition, ConditionContext};
use durable::{apply_durable_event, derive_snapshot, DurableReplayState};
pub use error::{WorkflowError, WorkflowResult};
pub use ids::*;
pub use instances::{ScopeInstanceId, TaskInstanceId};
pub use layout::{attempt_directory, frozen_path, WorkflowLayout};
use migration::check_schema_version;
pub use model::*;
use normalization::normalize_workflow;
use planning_limits::FrozenRuntimeLimits;
pub use planning_limits::{Budget, PlanningLimitValues, PlanningLimits};
use program::{ExportName, ScopeDefinitionId};
pub use program::{ScopeDefinition, WorkflowProgram};
use scheduler::next_actions;
pub use schema::*;
use scope_state::validate_state_shape;
pub use scope_state::{ScopeResult, ScopeState, WorkflowState};
pub use secure_fs::{
    ensure_directory_beneath, freeze_directory_identity, freeze_executable_identity,
    freeze_opened_executable, open_executable, open_executable_candidate,
    open_private_file_beneath, read_resolved_utf8, verify_directory_identity,
    verify_executable_identity, ContentHash, OpenedExecutable, VerifiedExecutable, VerifiedPath,
};
use secure_fs::{read_source_beneath, write_file_beneath};
pub use secure_fs_directory::{
    open_verified_directory, open_verified_file_in_directory, opened_directory_names,
};
pub use secure_fs_shebang::ExecutableInterpreterRequest;
pub use secure_fs_spawn::{configure_handle_inheritance, verified_handle_path, HandleLaunch};

pub use freeze::{freeze_planned_workflow, planning_limits, EvaluatedPlan, PreparedPlan};
#[cfg(test)]
use service::workspace_identity;
pub use service::WorkflowService;
pub use starlark::StarlarkPlanner;
pub use starlark_diagnostics::Diagnostic;
pub use starlark_loader::{CollectedSources, SourceBytes, SourceCollector};
use store::RunMutationGuard;
pub use store::{
    Inventory, PlanInventory, PlanInventoryItem, RunInventory, RunInventoryItem, UnsupportedRecord,
    WorkflowStore,
};
use transition::{
    scope_result, validate_lifecycle_transition, validate_reset_transition, validate_transition,
    LifecycleTransition,
};
use validation::canonical_tool_is_mutating;
pub use validation::{validate_runtime_budgets, validate_workflow};
pub use value::WorkflowValue;
pub use wire::*;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

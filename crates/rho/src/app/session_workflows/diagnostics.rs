use rho_workflow::{Diagnostic, WorkflowError};

#[derive(Clone, Copy)]
enum DiagnosticAudience {
    LocalCli,
    Model,
}

pub(in crate::app) fn diagnostic_for_error(error: &anyhow::Error) -> Diagnostic {
    diagnostic_for_error_for(error, DiagnosticAudience::LocalCli)
}

pub(super) fn diagnostic_for_model_error(error: &anyhow::Error) -> Diagnostic {
    diagnostic_for_error_for(error, DiagnosticAudience::Model)
}

fn diagnostic_for_error_for(error: &anyhow::Error, audience: DiagnosticAudience) -> Diagnostic {
    if let Some(error) = error.downcast_ref::<WorkflowError>() {
        let code = match error {
            WorkflowError::InvalidId { .. } => "invalid_id",
            WorkflowError::BudgetExceeded { .. } => "budget_exceeded",
            WorkflowError::Cycle { .. } => "cycle",
            WorkflowError::MissingDependency { .. } => "missing_dependency",
            WorkflowError::NonAncestorReference { .. } => "non_ancestor_reference",
            WorkflowError::InvalidAccess { .. } => "invalid_access",
            WorkflowError::Schema { .. } => "schema",
            WorkflowError::Condition(_) => "condition",
            WorkflowError::IllegalTransition { .. } => "illegal_transition",
            WorkflowError::Scheduler(_) => "scheduler",
            WorkflowError::InvalidModuleLabel { .. } => "invalid_module_label",
            WorkflowError::SourceOutsideRoot { .. } => "source_outside_root",
            WorkflowError::SourceSymlink { .. } => "source_symlink",
            WorkflowError::ImportCycle { .. } => "import_cycle",
            WorkflowError::MissingWorkflow => "missing_workflow",
            WorkflowError::UnsupportedValue { .. } => "unsupported_value",
            WorkflowError::MissingInput(_) => "missing_input",
            WorkflowError::UnknownInput(_) => "unknown_input",
            WorkflowError::InvalidInput { .. } => "invalid_input",
            WorkflowError::Corrupt { .. } => "corrupt",
            WorkflowError::UnsupportedVersion { .. } => "unsupported_version",
            WorkflowError::UnsupportedRecord { .. } => "unsupported_record",
            WorkflowError::LiveRun { .. } => "live_run",
            WorkflowError::AmbiguousId { .. } => "ambiguous_id",
            WorkflowError::UnknownId(_) => "unknown_id",
            WorkflowError::UnsupportedPlatform => "unsupported_platform",
            WorkflowError::UntrustedDirectory(_) => "untrusted_directory",
            WorkflowError::Io(_) => "io",
            WorkflowError::Json(_) => "json",
            WorkflowError::Starlark(_) => "starlark",
        };
        let span = None;
        Diagnostic {
            code: code.to_owned(),
            message: workflow_error_message(error, audience),
            span,
        }
    } else if matches!(audience, DiagnosticAudience::Model) {
        if error
            .downcast_ref::<crate::agent::AgentCatalogError>()
            .is_some()
        {
            Diagnostic {
                code: "agent_catalog".to_owned(),
                message: "agent catalog is invalid at <redacted>".to_owned(),
                span: None,
            }
        } else {
            Diagnostic {
                code: "workflow_cli".to_owned(),
                message: "workflow operation failed".to_owned(),
                span: None,
            }
        }
    } else {
        Diagnostic {
            code: "workflow_cli".to_owned(),
            message: error.to_string(),
            span: None,
        }
    }
}

fn workflow_error_message(error: &WorkflowError, audience: DiagnosticAudience) -> String {
    if matches!(audience, DiagnosticAudience::Model) {
        return match error {
            WorkflowError::SourceOutsideRoot { .. } => {
                "workflow source path is outside module root: <redacted>".to_owned()
            }
            WorkflowError::SourceSymlink { .. } => {
                "workflow source path contains a symlink: <redacted>".to_owned()
            }
            WorkflowError::Corrupt { .. } => {
                // Corruption reasons can wrap lower-level errors whose text contains
                // paths. Treat the full reason as path-bearing rather than trying to
                // identify every host path syntax in arbitrary text.
                "workflow data is corrupt at <redacted>: <redacted>".to_owned()
            }
            WorkflowError::UntrustedDirectory(_) => {
                "workflow store boundary is not a trusted directory: <redacted>".to_owned()
            }
            // These variants contain only static labels, validated portable
            // identifiers, or measured numbers.
            WorkflowError::BudgetExceeded { .. }
            | WorkflowError::Cycle { .. }
            | WorkflowError::MissingDependency { .. }
            | WorkflowError::NonAncestorReference { .. }
            | WorkflowError::MissingWorkflow
            | WorkflowError::UnsupportedVersion { .. }
            | WorkflowError::LiveRun { .. }
            | WorkflowError::UnsupportedRecord { .. }
            | WorkflowError::UnsupportedPlatform => error.to_string(),
            WorkflowError::Starlark(_) => "workflow evaluation failed".to_owned(),
            // Keep these cases opaque. Their strings can contain source text,
            // lower-level diagnostics, or local paths.
            WorkflowError::InvalidId { .. }
            | WorkflowError::InvalidAccess { .. }
            | WorkflowError::Schema { .. }
            | WorkflowError::Condition(_)
            | WorkflowError::IllegalTransition { .. }
            | WorkflowError::Scheduler(_)
            | WorkflowError::InvalidModuleLabel { .. }
            | WorkflowError::ImportCycle { .. }
            | WorkflowError::UnsupportedValue { .. }
            | WorkflowError::MissingInput(_)
            | WorkflowError::UnknownInput(_)
            | WorkflowError::InvalidInput { .. }
            | WorkflowError::AmbiguousId { .. }
            | WorkflowError::UnknownId(_)
            | WorkflowError::Io(_)
            | WorkflowError::Json(_) => "workflow operation failed".to_owned(),
        };
    }
    error.to_string()
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::Deserialize;

use {
    crate::{diagnostics::RuntimeDiagnostics, workspace::ProjectTrusts},
    rho_sdk::tool::{
        OperationKind, PreparedToolInvocation, Tool as SdkTool, ToolError as SdkToolError,
        ToolErrorKind, ToolInvocation, ToolMetadata, ToolOutput, ToolPreparationContext,
        ToolPrepareFuture, ToolSecurity,
    },
    rho_tools::tool::{AppToolFuture, Tool, ToolContext, ToolError, ToolResult, ToolSpec},
};

/// The `rho` tool: `agents` rereads project/user agents under `project_trust`,
/// `settings` rereads `config_path` (or the default `config.toml`), and the
/// rest read the `diagnostics` snapshot.
pub(super) fn sdk_bundle(
    diagnostics: RuntimeDiagnostics,
    max_output_bytes: usize,
    project_trust: ProjectTrusts,
    config_path: Option<PathBuf>,
) -> super::sdk_registry::StaticToolBundle {
    super::sdk_registry::StaticToolBundle::script_only(
        vec![Arc::new(SdkRho::with_max_output_bytes(
            diagnostics,
            max_output_bytes,
            project_trust,
            config_path,
        ))],
        "`rho`: inspect the running harness: its identity, context use, compaction, prompt sources, tools, hooks, live session config, saved settings, and agent definitions",
    )
}

pub(super) struct SdkRho {
    diagnostics: RuntimeDiagnostics,
    max_output_bytes: usize,
    /// The session's project trust.
    project_trust: ProjectTrusts,
    /// The session's `config.toml` path, if explicitly configured.
    config_path: Option<PathBuf>,
}

impl SdkRho {
    #[cfg(test)]
    pub(super) fn new(diagnostics: RuntimeDiagnostics) -> Self {
        Self::with_max_output_bytes(
            diagnostics,
            rho_tools::DEFAULT_MAX_OUTPUT_BYTES,
            ProjectTrusts::UNTRUSTED,
            None,
        )
    }

    #[cfg(test)]
    pub(super) fn with_config_path(mut self, path: PathBuf) -> Self {
        self.config_path = Some(path);
        self
    }

    fn with_max_output_bytes(
        diagnostics: RuntimeDiagnostics,
        max_output_bytes: usize,
        project_trust: ProjectTrusts,
        config_path: Option<PathBuf>,
    ) -> Self {
        Self {
            diagnostics,
            max_output_bytes: max_output_bytes.max(1),
            project_trust,
            config_path,
        }
    }

    fn execute(&self, args: Args, cwd: Option<&Path>) -> Result<ToolOutput, SdkToolError> {
        respond(
            &self.diagnostics,
            &args,
            cwd,
            self.project_trust,
            self.config_path.as_deref(),
        )
        .map(|content| ToolOutput::text(rho_tools::tool::truncate(content, self.max_output_bytes)))
        .map_err(|message| SdkToolError::new(ToolErrorKind::InvalidArguments, message))
    }
}

impl SdkTool for SdkRho {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        Rho::new(self.diagnostics.clone(), self.project_trust).spec()
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([])
    }

    fn start_metadata(&self, _arguments: &serde_json::Value) -> ToolMetadata {
        metadata()
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        let args = parse_args(invocation.into_arguments());
        let cwd = context.workspace_root().map(Path::to_path_buf);
        Box::pin(async move {
            let args = args?;
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [],
                metadata(),
                move |_context| Box::pin(async move { self.execute(args, cwd.as_deref()) }),
            ))
        })
    }
}

/// Answers one action: `agents` from disk for `cwd`, project ones under
/// `project_trust`, `settings` by rereading `config_path` (or the default
/// `config.toml`) against `config_wire::agent_schema()`, and the rest from the
/// diagnostics snapshot.
fn respond(
    diagnostics: &RuntimeDiagnostics,
    args: &Args,
    cwd: Option<&Path>,
    project_trust: ProjectTrusts,
    config_path: Option<&Path>,
) -> Result<String, String> {
    validate_args(args)?;
    if args.action == crate::diagnostics::SETTINGS_ACTION {
        let path = match config_path {
            Some(path) => path.to_path_buf(),
            None => crate::config::Config::default_path().map_err(|error| error.to_string())?,
        };
        return crate::diagnostics::settings::render_file(
            &path,
            crate::diagnostics::settings::SettingsFilter {
                category: clean_filter(args.category.as_deref()),
                query: clean_filter(args.query.as_deref()),
            },
        );
    }
    if args.action != crate::diagnostics::AGENTS_ACTION {
        return diagnostics.response(&args.action);
    }
    let cwd = cwd.ok_or("rho agents action requires a workspace")?;
    let home = rho_other_agents::paths::home_dir();
    let report = crate::agent::check_agents(
        cwd,
        home.as_deref(),
        project_trust.agents,
        &crate::plugins::agent_tiers(cwd, home.as_deref(), project_trust),
    );
    serde_json::to_string_pretty(&report).map_err(|error| error.to_string())
}

fn clean_filter(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

fn validate_args(args: &Args) -> Result<(), String> {
    if !crate::diagnostics::supports_action(&args.action) {
        return Err(crate::diagnostics::unsupported_action_error(&args.action));
    }
    if args.action != crate::diagnostics::SETTINGS_ACTION
        && (args.category.is_some() || args.query.is_some())
    {
        return Err("category and query are only supported with action 'settings'".into());
    }
    Ok(())
}

fn metadata() -> ToolMetadata {
    ToolMetadata::new().operation(OperationKind::Read)
}

fn parse_args(arguments: serde_json::Value) -> Result<Args, SdkToolError> {
    let args: Args = serde_json::from_value(arguments)
        .map_err(|error| SdkToolError::new(ToolErrorKind::InvalidArguments, error.to_string()))?;
    validate_args(&args)
        .map_err(|message| SdkToolError::new(ToolErrorKind::InvalidArguments, message))?;
    Ok(args)
}

pub struct Rho {
    diagnostics: RuntimeDiagnostics,
    /// The session's project trust.
    project_trust: ProjectTrusts,
    /// The session's `config.toml` path, if explicitly configured.
    config_path: Option<PathBuf>,
}

impl Rho {
    pub fn new(diagnostics: RuntimeDiagnostics, project_trust: ProjectTrusts) -> Self {
        Self {
            diagnostics,
            project_trust,
            config_path: None,
        }
    }

    pub fn with_config_path(mut self, path: PathBuf) -> Self {
        self.config_path = Some(path);
        self
    }
}

#[derive(Deserialize)]
struct Args {
    action: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    query: Option<String>,
}

impl Tool for Rho {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "rho".into(),
            description: "Inspect the running Rho harness. Request only what you need: info returns this session's runtime identity; context returns token usage; compaction returns context accounting, thresholds, and the last automatic-compaction decisions; prompt_sources returns source paths and byte contributions without contents; tools returns available tool names; hooks returns sanitized hook configuration and activity; config returns sanitized live configuration this session is running on; settings rereads the saved config.toml and returns every agent setting from the schema with its saved value and whether the file sets it or uses the default (omit filters for a short list; pass category or query for descriptions, allowed values, defaults, source, and when changes apply; returns load errors if the file is invalid; a running session may still use older values until each setting's applies moment); agents rereads agent definition files and returns their save directories, each loaded agent's path, and any invalid file with its field and error."
                .into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "description": "Read-only diagnostics action",
                        "enum": crate::diagnostics::ACTIONS
                    },
                    "category": {
                        "type": "string",
                        "description": "For action 'settings': filter to one settings category id or label (e.g. models, agent, context, tools, git, notifications, providers)"
                    },
                    "query": {
                        "type": "string",
                        "description": "For action 'settings': case-insensitive search word matching setting keys, labels, descriptions, choices, or file-only tables"
                    }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
        }
    }

    fn call<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext,
        id: String,
    ) -> AppToolFuture<'a> {
        Box::pin(async move {
            let args: Args = serde_json::from_value(args)?;
            let content = respond(
                &self.diagnostics,
                &args,
                Some(&ctx.cwd),
                self.project_trust,
                self.config_path.as_deref(),
            )
            .map_err(ToolError::Message)?;
            Ok(ToolResult::succeeded(id, content))
        })
    }
}

#[cfg(test)]
#[path = "rho_tests.rs"]
mod tests;

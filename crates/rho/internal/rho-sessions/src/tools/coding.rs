use std::sync::Arc;

use crate::{
    agent::{AgentCapabilities, ToolCapability},
    config::Config,
};

use super::process::{ProcessManager, HAND_OVER_AFTER};

/// The coding tools `capabilities` name, those of `scripts_only` reached
/// only through `codemode`. The shell hands commands that take
/// long to `processes`; without them, as for an agent that couldn't poll or
/// stop one, each call blocks until its command ends.
pub(super) fn sdk_bundles(
    config: &Config,
    (capabilities, scripts_only): (&AgentCapabilities, &AgentCapabilities),
    process_environment: rho_tools::SharedProcessEnvironment,
    mutation_observer: Arc<dyn rho_tools::WorkspaceMutationObserver>,
    seen_files: rho_tools::SeenFiles,
    processes: Option<ProcessManager>,
    command_hooks: Option<Arc<dyn rho_tools::CommandHooks>>,
) -> Vec<super::sdk_registry::StaticToolBundle> {
    use super::sdk_registry::StaticToolBundle;
    use rho_tools::CodingToolKind;

    let max_output_bytes = config.max_output_bytes;
    let options = rho_tools::CodingToolOptions::new()
        .max_output_bytes(max_output_bytes)
        .edit_tool(config.resolved_edit_tool())
        .mutation_observer(Arc::clone(&mutation_observer))
        .seen_files(seen_files);
    let mut direct = Vec::new();
    let mut scripted = Vec::new();
    let mut add = |capability: &ToolCapability, tool| match scripts_only.contains(capability) {
        true => scripted.push(tool),
        false => direct.push(tool),
    };
    for (capability, kind) in [
        (ToolCapability::ListDir, CodingToolKind::ListDir),
        (ToolCapability::ReadFile, CodingToolKind::ReadFile),
        (ToolCapability::WriteFile, CodingToolKind::WriteFile),
        (ToolCapability::Edit, CodingToolKind::Edit),
        (ToolCapability::Grep, CodingToolKind::Grep),
        (ToolCapability::Glob, CodingToolKind::Glob),
    ] {
        if !capabilities.contains(&capability) {
            continue;
        }
        add(&capability, rho_tools::coding_tool(kind, options.clone()));
    }
    let shell = match cfg!(windows) {
        true => ToolCapability::Powershell,
        false => ToolCapability::Bash,
    };
    if cfg!(any(unix, windows)) && capabilities.contains(&shell) {
        let options = rho_tools::ShellToolOptions::new()
            .max_output_bytes(max_output_bytes)
            .environment(process_environment)
            .mutation_observer(mutation_observer)
            .rtk(config.rtk);
        let options = match command_hooks {
            Some(hooks) => options.command_hooks(hooks),
            None => options,
        };
        let tool = rho_tools::shell_tool(match processes {
            Some(processes) => options.long_commands(HAND_OVER_AFTER, Arc::new(processes)),
            None => options,
        });
        add(&shell, tool);
    }
    let mut bundles = vec![StaticToolBundle::new(direct)];
    if !scripted.is_empty() {
        let names: Vec<String> = scripted
            .iter()
            .map(|tool: &Arc<dyn rho_sdk::tool::Tool>| format!("`{}`", tool.spec().name))
            .collect();
        let summary = format!(
            "{}: files and commands inside a script, in plan mode only the reading tools your definition lists; outside a script, use your own tools",
            names.join(", ")
        );
        bundles.push(StaticToolBundle::script_only(scripted, summary));
    }
    bundles
}

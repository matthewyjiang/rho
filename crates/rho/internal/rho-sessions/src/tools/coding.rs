use std::sync::Arc;

use crate::{
    agent::{AgentCapabilities, ToolCapability},
    config::Config,
};

use super::process::{ProcessManager, HAND_OVER_AFTER};

/// The coding tools `capabilities` name. The shell hands commands that take
/// long to `processes`; without them, as for an agent that couldn't poll or
/// stop one, each call blocks until its command ends.
pub(super) fn sdk_bundle(
    config: &Config,
    capabilities: &AgentCapabilities,
    process_environment: rho_tools::SharedProcessEnvironment,
    mutation_observer: Arc<dyn rho_tools::WorkspaceMutationObserver>,
    seen_files: rho_tools::SeenFiles,
    processes: Option<ProcessManager>,
) -> super::sdk_registry::StaticToolBundle {
    use rho_tools::CodingToolKind;

    let max_output_bytes = config.max_output_bytes;
    let options = rho_tools::CodingToolOptions::new()
        .max_output_bytes(max_output_bytes)
        .edit_tool(config.resolved_edit_tool())
        .mutation_observer(Arc::clone(&mutation_observer))
        .seen_files(seen_files);
    let mut tools = Vec::new();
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
        tools.push(rho_tools::coding_tool(kind, options.clone()));
    }
    #[cfg(unix)]
    let shell_enabled = capabilities.contains(&ToolCapability::Bash);
    #[cfg(windows)]
    let shell_enabled = capabilities.contains(&ToolCapability::Powershell);
    #[cfg(not(any(unix, windows)))]
    let shell_enabled = false;
    if shell_enabled {
        let options = rho_tools::ShellToolOptions::new()
            .max_output_bytes(max_output_bytes)
            .environment(process_environment)
            .mutation_observer(mutation_observer)
            .rtk(config.rtk);
        tools.push(rho_tools::shell_tool(match processes {
            Some(processes) => options.long_commands(HAND_OVER_AFTER, Arc::new(processes)),
            None => options,
        }));
    }
    super::sdk_registry::StaticToolBundle::new(tools)
}

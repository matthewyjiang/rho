use std::{future::Future, pin::Pin, sync::Arc};

use rho_sdk::tool::Tool as SdkTool;

use super::sdk_registry::ToolBundle;

mod display;
mod exact;
mod handover;
#[cfg(unix)]
pub mod helper;
mod host;
mod manager;
mod notify;
mod output;
mod record;
pub(super) mod sdk_process;
mod stop;
mod supervisor;
mod tools;
mod types;

pub(crate) use exact::{ExactProcessExit, WorkflowCommandTool};
pub(crate) use handover::HAND_OVER_AFTER;
pub use manager::ProcessManager;
pub(crate) use notify::{notification_prompt, ProcessNotification};
pub(crate) use output::decode_header_value;
pub(crate) use tools::starts_process;
pub use tools::Process;
pub(super) use tools::ProcessArgs;
pub use tools::{KeepWarmOffer, STOP_GRACE};
pub use types::{
    CacheWarmRoute, HostProcessView, KeepWarm, KeptProcess, LiveProcessSummary, ProcessRole, Stream,
};
pub use types::{Chunk, ProcessLimits, Snapshot, State};

pub(super) struct SdkProcessBundle {
    tools: Vec<Arc<dyn SdkTool>>,
    manager: ProcessManager,
}

impl SdkProcessBundle {
    pub(super) fn manager_handle(&self) -> ProcessManager {
        self.manager.clone()
    }
}

impl ToolBundle for SdkProcessBundle {
    fn tools(&self) -> &[Arc<dyn SdkTool>] {
        &self.tools
    }

    fn shutdown(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.manager.shutdown())
    }
}

pub(super) fn sdk_bundle(
    max_output_bytes: usize,
    environment: rho_tools::SharedProcessEnvironment,
    mutation_observer: Arc<dyn rho_tools::WorkspaceMutationObserver>,
    keep_warm: KeepWarmOffer,
    hooks: Option<Arc<dyn rho_tools::CommandHooks>>,
    caller: super::sdk_registry::ToolCaller,
    text_filter: Arc<dyn rho_sdk::tool::ToolTextFilter>,
) -> SdkProcessBundle {
    let manager = ProcessManager::with_environment(
        ProcessLimits {
            max_bytes: max_output_bytes,
            ..ProcessLimits::default()
        },
        environment.clone(),
        text_filter,
    );
    let tools = vec![sdk_process::tool(
        Process::new(manager.clone())
            .with_keep_warm(keep_warm)
            .with_caller(caller),
        max_output_bytes,
        environment,
        mutation_observer,
        hooks,
    )];
    SdkProcessBundle { tools, manager }
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;

use super::{output, stop::Stopped, types::ProcessKind, *};
use rho_tools::tool::*;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

use crate::tools::sdk_registry::ToolCaller;

/// How long a stopped process may exit on its own before it is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(2);

/// How long an agent's stop waits for the end: the grace for the process, as
/// long again for output it left open, and a margin for the kill itself.
/// From kill to answer took under 4 ms with children or a flood of output, and
/// 0.35 s for a process holding 4 GiB, so 3 s covers about 35 GiB.
const STOP_WAIT: Duration = STOP_GRACE
    .saturating_mul(2)
    .saturating_add(Duration::from_secs(3));

/// Whether `process start` advertises `keep_warm`. Only a host that runs a
/// cache warmer offers it: the daemon, for a session whose turns end while a
/// process runs. Every other host keeps it hidden.
#[derive(Clone, Debug, Default)]
pub enum KeepWarmOffer {
    #[default]
    Hidden,
    /// Advertised while the route can warm, so the model is not told of an
    /// option its route cannot honor. Support follows the session's model, so
    /// the tool list changes only when a new model provider is installed.
    Offered(CacheWarmRoute),
}

#[derive(Clone)]
pub struct Process {
    manager: ProcessManager,
    keep_warm: KeepWarmOffer,
    /// Whose loop calls it, which decides how it says results arrive.
    caller: ToolCaller,
}

impl Process {
    pub fn new(manager: ProcessManager) -> Self {
        Self {
            manager,
            keep_warm: KeepWarmOffer::Hidden,
            caller: ToolCaller::RhoLoop,
        }
    }

    pub(crate) fn with_keep_warm(mut self, offer: KeepWarmOffer) -> Self {
        self.keep_warm = offer;
        self
    }

    /// Described for `caller`'s loop.
    pub(crate) fn with_caller(mut self, caller: ToolCaller) -> Self {
        self.caller = caller;
        self
    }

    /// The role a start asked for. A task's keep-warm hold is honored only
    /// when the option is offered and the bound model route can send a
    /// capped ping; [`ProcessArgs::parse`] already rejected one on a service.
    pub(super) fn role_for(&self, kind: ProcessKind, keep_warm: bool) -> ProcessRole {
        match kind {
            ProcessKind::Task => ProcessRole::Task {
                keep_warm: match (&self.keep_warm, keep_warm) {
                    (KeepWarmOffer::Offered(route), true) if route.is_supported() => KeepWarm::On,
                    (KeepWarmOffer::Offered(_), true) => KeepWarm::Unavailable,
                    (KeepWarmOffer::Offered(_) | KeepWarmOffer::Hidden, _) => KeepWarm::Off,
                },
            },
            ProcessKind::Service => ProcessRole::Service,
        }
    }

    pub(super) async fn start_execution(
        &self,
        execution: rho_sdk::ProcessExecution,
        title: Option<String>,
        role: ProcessRole,
    ) -> Result<Snapshot, String> {
        self.manager.start_execution(execution, title, role).await
    }

    /// Records that tool call `call` started process `process`.
    pub(super) fn record_starter(&self, process: &str, call: &str) {
        self.manager.record_starter(process, call);
    }
}

/// What `process` is, whoever calls it; its spec adds how results reach
/// its caller.
const DESCRIPTION: &str = "Manage a background process: start requires command; poll and stop require process_id. Start kind defaults to task, for work you wait on (builds, tests, training runs): ";

/// [`DESCRIPTION`]'s end for rho's own loop.
const RHO_LOOP_DELIVERY: &str = "its result is delivered when it exits, waking you if idle. Use kind service for dev servers, watchers, and anything you will not wait on: it never keeps you waiting or wakes you, and its exit result arrives with your next turn. Do not poll in a loop.";

const KEEP_WARM_DESCRIPTION: &str = " Set keep_warm on a task start only when you will end your turn and idle on it for more than about 5 minutes; Rho then sends small capped requests that keep the provider prompt cache warm until it exits. Not for quick commands, services, or while you keep working.";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum ProcessArgs {
    Start {
        command: String,
        title: Option<String>,
        timeout_seconds: Option<u64>,
        #[serde(default)]
        kind: ProcessKind,
        #[serde(default)]
        keep_warm: bool,
    },
    Poll {
        process_id: String,
        cursor: Option<u64>,
        #[serde(default)]
        wait_seconds: u64,
    },
    Stop {
        process_id: String,
    },
}

/// Whether a call to tool `name` with `arguments` starts a background
/// process, as a call to this tool with a start action does.
pub(crate) fn starts_process(name: &str, arguments: &serde_json::Value) -> bool {
    name == TOOL_NAME
        && matches!(
            ProcessArgs::deserialize(arguments),
            Ok(ProcessArgs::Start { .. })
        )
}

/// The name the process tool is called by.
const TOOL_NAME: &str = "process";

impl ProcessArgs {
    pub(super) fn parse(args: serde_json::Value) -> Result<Self, ToolError> {
        let args: Self = serde_json::from_value(args)?;
        match args {
            Self::Poll {
                wait_seconds: 31.., ..
            } => Err(ToolError::Message(
                "wait_seconds must be between 0 and 30".into(),
            )),
            Self::Start {
                kind: ProcessKind::Service,
                keep_warm: true,
                ..
            } => Err(ToolError::Message(
                "keep_warm applies only to kind task; a service is never waited on".into(),
            )),
            args => Ok(args),
        }
    }
}

impl Tool for Process {
    fn spec(&self) -> ToolSpec {
        let mut description = DESCRIPTION.to_owned();
        match self.caller {
            ToolCaller::RhoLoop => description.push_str(RHO_LOOP_DELIVERY),
            ToolCaller::ExternalAgent(idle) => {
                let delivery = format!("its result is delivered when it exits. Use kind service for dev servers, watchers, and anything you will not wait on: {}. {} To wait for a task within this turn, poll with wait_seconds; do not poll in a tight loop.", idle.service_clause(), idle.clause());
                description.push_str(&delivery);
            }
        }
        let mut input_schema = json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["start", "poll", "stop"]},
                "command": {"type": "string"},
                "title": {"type": "string", "description": "A few words on start, e.g. Build Rho UI."},
                "kind": {"type": "string", "enum": ["task", "service"]},
                "timeout_seconds": {"type": "integer", "minimum": 1},
                "process_id": {"type": "string"},
                "cursor": {"type": "integer", "minimum": 0},
                "wait_seconds": {"type": "integer", "minimum": 0, "maximum": 30}
            },
            "required": ["action"]
        });
        match &self.keep_warm {
            KeepWarmOffer::Offered(route) if route.is_supported() => {
                description.push_str(KEEP_WARM_DESCRIPTION);
                input_schema["properties"]["keep_warm"] = json!({"type": "boolean"});
            }
            KeepWarmOffer::Offered(_) | KeepWarmOffer::Hidden => {}
        }
        ToolSpec {
            name: TOOL_NAME.into(),
            description,
            input_schema,
        }
    }

    fn call<'a>(
        &'a self,
        args: serde_json::Value,
        context: ToolContext,
        id: String,
    ) -> AppToolFuture<'a> {
        Box::pin(async move { self.call_with_updates(args, context, id, &mut |_| {}).await })
    }

    fn call_with_updates<'a>(
        &'a self,
        args: serde_json::Value,
        context: ToolContext,
        id: String,
        on_update: &'a mut (dyn FnMut(Vec<String>) + Send),
    ) -> AppToolFuture<'a> {
        Box::pin(async move {
            self.execute(ProcessArgs::parse(args)?, context, on_update)
                .await
                .map(|run| run.into_result(id))
        })
    }
}

impl Process {
    pub(super) async fn execute(
        &self,
        args: ProcessArgs,
        context: ToolContext,
        on_update: &mut (dyn FnMut(Vec<String>) + Send),
    ) -> Result<rho_tools::Rendered<output::ProcessOutput>, ToolError> {
        match args {
            ProcessArgs::Start {
                command,
                title,
                timeout_seconds,
                kind,
                keep_warm,
            } => {
                let role = self.role_for(kind, keep_warm);
                let snapshot = self
                    .manager
                    .start_with_role(
                        command,
                        title,
                        &context.cwd,
                        timeout_seconds.map(Duration::from_secs),
                        role,
                    )
                    .await
                    .map_err(ToolError::Message)?;
                on_update(display::snapshot_progress_lines(&snapshot));
                Ok(output::render_start(snapshot, role))
            }
            ProcessArgs::Poll {
                process_id,
                cursor,
                wait_seconds,
            } => {
                let snapshot = self
                    .manager
                    .poll_bounded(
                        &process_id,
                        cursor,
                        Duration::from_secs(wait_seconds),
                        context.max_output_bytes,
                    )
                    .await
                    .map_err(ToolError::Message)?;
                on_update(display::snapshot_progress_lines(&snapshot));
                Ok(output::render_snapshot(snapshot))
            }
            ProcessArgs::Stop { process_id } => {
                let stopped = match self.manager.role(&process_id) {
                    // A service's exit wakes nothing, so there is no turn to
                    // save: it arrives with the next one.
                    Some(ProcessRole::Service) => self
                        .manager
                        .stop(&process_id, STOP_GRACE)
                        .await
                        .map(|()| Stopped::Requested),
                    Some(ProcessRole::Task { .. }) | None => {
                        self.manager
                            .stop_and_wait(
                                &process_id,
                                STOP_GRACE,
                                STOP_WAIT,
                                context.max_output_bytes,
                            )
                            .await
                    }
                }
                .map_err(ToolError::Message)?;
                on_update(match &stopped {
                    Stopped::Ended(end) => display::snapshot_progress_lines(&end.snapshot),
                    Stopped::Requested | Stopped::StillRunning(_) => {
                        vec![format!("stop requested: {process_id}")]
                    }
                });
                Ok(output::render_stop(process_id, stopped))
            }
        }
    }
}

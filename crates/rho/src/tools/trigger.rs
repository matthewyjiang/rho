//! The `trigger` tool: an agent's way to the daemon's triggers
//! (`app::triggers`), reached through `codemode`.
//!
//! A check asks for what running it through the shell tool would. Sending to
//! another session, or to new ones, asks for what the `sessions` tool's
//! `prompt` and `new` do, by the same rules. Either request says when the
//! trigger runs and its name, so that allowing the command or the prompt alone
//! never allows the trigger. The prompt is the text a session is sent; a check
//! sends none, so its reason ends with the prompt. Pausing or removing a
//! trigger that is none of this session's asks to act on its session, with
//! nothing to send.

use std::{path::PathBuf, sync::Arc};

use rho_protocol::{PermissionMode, SessionId, Trigger, TriggerTarget};
use rho_sdk::{
    model::ToolSpec,
    tool::{
        PreparedToolInvocation, Tool, ToolError, ToolErrorKind, ToolInvocation, ToolMetadata,
        ToolOutput, ToolPreparationContext, ToolPrepareFuture, ToolSecurity,
    },
    CapabilityKind, CapabilityRequest, CapabilitySource, SessionControlTarget, Workspace,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{sdk_registry::StaticToolBundle, sessions};
use crate::{
    agent::{AgentCapabilities, ToolCapability},
    app::triggers::{
        added, added_line, as_trigger, in_full, ran, time_of, when, Act, By, Refused, Saved,
        TriggerInbox,
    },
    config::Config,
    session_environment::SessionEnvironment,
};

const NAME: &str = "trigger";

// Its words are what a model searches the tools for; `search_tests.rs` holds
// them to it.
pub(super) const DESCRIPTION: &str = "\
Run a prompt in this session on a schedule, such as every hour or every day at 09:00, or when \
something happens, such as when CI fails: a recurring task, cron job, timer, reminder or poll, \
or a watch that polls anything a command can check.

`add` creates or replaces the trigger `name`, `run` runs it now, `pause`, `resume`, `remove`, \
and `list` shows them all.

With a `check`, only lines it did not print before are sent, with the prompt, and nothing when \
there are none. So have it print one line for each thing worth waking for, with an id in it, and \
exit 0. Repeating checks count setup output as seen. With `once`, the first result wins.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Add,
    List,
    Run,
    Pause,
    Resume,
    Remove,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    action: Action,
    name: Option<String>,
    prompt: Option<String>,
    every: Option<String>,
    at: Option<String>,
    once: Option<Once>,
    check: Option<String>,
    session: Option<String>,
    workspace: Option<PathBuf>,
    #[serde(default)]
    per_item: bool,
    agent: Option<String>,
    permission_mode: Option<PermissionMode>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum Once {
    First(bool),
    Timestamp(String),
}

/// A call whose arguments hold together.
enum Call {
    Add(Box<Trigger>),
    List,
    Run(Box<Saved>),
    Resume(Box<Saved>),
    Pause(Box<Trigger>),
    Remove(Box<Trigger>),
}

struct TriggerTool {
    inbox: TriggerInbox,
    /// Whether the agent runs commands of its own, so may have a check.
    may_check: bool,
    /// Whether it acts on other sessions.
    may_reach_sessions: bool,
    /// What the session's children see, its rights over sessions among it.
    environment: SessionEnvironment,
    max_output_bytes: usize,
}

/// The tool over one session's inbox, for an agent with `capabilities`, if
/// it has it.
pub(super) fn bundle(
    inbox: &TriggerInbox,
    capabilities: &AgentCapabilities,
    environment: &SessionEnvironment,
    config: &Config,
) -> Option<StaticToolBundle> {
    let has = |capability| capabilities.contains(&capability);
    has(ToolCapability::Triggers).then(|| {
        StaticToolBundle::script_only(
            vec![Arc::new(TriggerTool {
                inbox: inbox.clone(),
                may_check: [
                    ToolCapability::Process,
                    ToolCapability::Shell,
                    ToolCapability::Bash,
                    ToolCapability::Powershell,
                ]
                .into_iter()
                .any(has),
                may_reach_sessions: has(ToolCapability::Sessions),
                environment: environment.clone(),
                max_output_bytes: config.max_output_bytes,
            })],
            "`trigger`: run a prompt on a schedule, or when what a command prints changes, such as when CI fails",
        )
    })
}

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::new(ToolErrorKind::InvalidArguments, message)
}

fn refused(refused: Refused) -> ToolError {
    let kind = match refused {
        Refused::OwnSessionOnly | Refused::Rights(_) | Refused::LooserMode { .. } => {
            ToolErrorKind::PolicyDenied
        }
        Refused::Name
        | Refused::Once
        | Refused::AlreadyWaiting
        | Refused::NoPrompt
        | Refused::TooOften
        | Refused::DailyLimit
        | Refused::PersonSetsLimit
        | Refused::KeepsItsOwn(_)
        | Refused::ItemsInOneSession(_)
        | Refused::NoItems
        | Refused::NoRoom(_)
        | Refused::UnknownMode
        | Refused::Agent(_)
        | Refused::TimeOfDay(_)
        | Refused::UnknownKind
        | Refused::NotFound(_)
        | Refused::Changed(_)
        | Refused::Elsewhere { .. }
        | Refused::Triggered
        | Refused::UnknownSession(_)
        | Refused::Session(_)
        | Refused::Check(_)
        | Refused::Limit(_)
        | Refused::TriedLater { .. }
        | Refused::Unreadable(_)
        | Refused::NotSaved(_) => ToolErrorKind::Execution,
    };
    ToolError::new(kind, refused.to_string())
}

impl TriggerTool {
    /// The call `arguments` make. A folder they name follows the rules
    /// of `workspace`, the session's.
    fn parse(&self, arguments: Value, workspace: Option<&Workspace>) -> Result<Call, ToolError> {
        let arguments: Arguments =
            serde_json::from_value(arguments).map_err(|error| invalid(error.to_string()))?;
        if arguments.action == Action::List {
            return Ok(Call::List);
        }
        let name = arguments
            .name
            .clone()
            .ok_or_else(|| invalid("`name` says which trigger"))?;
        Ok(match arguments.action {
            Action::Add => Call::Add(Box::new(self.trigger(name, arguments, workspace)?)),
            Action::Run => Call::Run(Box::new(self.saved(&name)?)),
            Action::Resume => Call::Resume(Box::new(self.saved(&name)?)),
            Action::Pause => Call::Pause(Box::new(self.saved(&name)?.trigger)),
            Action::Remove => Call::Remove(Box::new(self.saved(&name)?.trigger)),
            Action::List => Call::List,
        })
    }

    fn saved(&self, name: &str) -> Result<Saved, ToolError> {
        self.inbox.triggers().get(name).map_err(refused)
    }

    fn trigger(
        &self,
        name: String,
        arguments: Arguments,
        workspace: Option<&Workspace>,
    ) -> Result<Trigger, ToolError> {
        let target =
            match (arguments.session, arguments.workspace) {
                (None, None) => TriggerTarget::Session {
                    session: self.inbox.session().clone(),
                },
                (Some(session), None) => TriggerTarget::Session {
                    session: SessionId::new(session),
                },
                // The daemon's own folder is no one's to be relative to.
                (None, Some(path)) if !path.is_absolute() => {
                    return Err(invalid("`workspace` is an absolute folder"))
                }
                // Resolved, so that what is approved is where it runs.
                (None, Some(path)) => {
                    if let Some(workspace) = workspace {
                        workspace
                            .resolve(&path)
                            .map_err(|error| invalid(error.to_string()))?;
                    }
                    TriggerTarget::Workspace {
                        path: crate::paths::canonicalize(&path)
                            .map_err(|error| invalid(format!("{}: {error}", path.display())))?,
                    }
                }
                (Some(_), Some(_)) => return Err(invalid(
                    "a trigger sends to one `session`, or to a new one in `workspace` each time",
                )),
            };
        let mut trigger = Trigger::new(name, arguments.prompt.unwrap_or_default(), target);
        let once = match &arguments.once {
            None => None,
            Some(Once::First(true)) => Some(None),
            Some(Once::Timestamp(at)) => Some(Some(at.as_str())),
            Some(Once::First(false)) => return Err(invalid("use `once: true` or omit `once`")),
        };
        trigger.when =
            time_of(arguments.every.as_deref(), arguments.at.as_deref(), once).map_err(invalid)?;
        trigger.check = arguments.check;
        trigger.per_item = arguments.per_item;
        (trigger.agent, trigger.permission_mode) = (arguments.agent, arguments.permission_mode);
        // One a person paused stays so.
        trigger.paused = self
            .saved(&trigger.name)
            .is_ok_and(|old| old.trigger.paused);
        Ok(trigger)
    }

    /// What `call` does on the agent's behalf, for the session's permissions
    /// to decide.
    async fn asks(&self, call: &Call) -> Result<Vec<CapabilityRequest>, ToolError> {
        match call {
            Call::List => Ok(Vec::new()),
            Call::Add(trigger) => {
                let (triggers, own) = (self.inbox.triggers(), self.inbox.session());
                let admitted = triggers.admit(trigger, By::Agent(own)).await;
                admitted.map_err(refused)?;
                self.asks_to_run(trigger, Some(own)).await
            }
            Call::Run(saved) | Call::Resume(saved) => {
                self.asks_to_run(&saved.trigger, saved.added_by.as_ref())
                    .await
            }
            Call::Pause(trigger) | Call::Remove(trigger) if self.inbox.owns(&trigger.name) => {
                Ok(Vec::new())
            }
            Call::Pause(trigger) => Ok(vec![self.asks_to_end(trigger, "Pause").await?]),
            Call::Remove(trigger) => Ok(vec![self.asks_to_end(trigger, "Remove").await?]),
        }
    }

    /// What a run of `trigger`, `added_by` a session's agent or a person,
    /// does: its check, and the session it goes to unless that is this one.
    async fn asks_to_run(
        &self,
        trigger: &Trigger,
        added_by: Option<&SessionId>,
    ) -> Result<Vec<CapabilityRequest>, ToolError> {
        let triggers = self.inbox.triggers();
        let folder = triggers.folder(&trigger.target).map_err(refused)?;
        let mut capabilities = Vec::new();
        if trigger.check.is_some() && !self.may_check {
            return Err(ToolError::new(
                ToolErrorKind::PolicyDenied,
                "this session may not run commands, so its triggers have no check",
            ));
        }
        let check = triggers.check_of(trigger, &folder, added_by).await;
        if let Some(execution) = check.map_err(refused)? {
            let source = CapabilitySource::built_in_tool(NAME);
            let check = CapabilityRequest::process(execution, source);
            capabilities.push(check.with_purpose(in_full(trigger)));
        }
        let own = self.inbox.session();
        if !matches!(&trigger.target, TriggerTarget::Session { session } if session == own) {
            capabilities.push(self.asks_to_reach(trigger).await?);
        }
        Ok(capabilities)
    }

    /// Sending to the other session, or the new ones, that `trigger` names.
    async fn asks_to_reach(&self, trigger: &Trigger) -> Result<CapabilityRequest, ToolError> {
        self.may_reach(Act::Run, trigger)?;
        let to = sessions::trigger_target(
            self.inbox.session(),
            &self.environment,
            &trigger.target,
            &trigger.prompt,
        );
        Ok(session_request(to.await?).with_purpose(as_trigger(trigger)))
    }

    /// Pausing or removing, as `verb` says, a `trigger` that is none of this
    /// session's.
    async fn asks_to_end(
        &self,
        trigger: &Trigger,
        verb: &str,
    ) -> Result<CapabilityRequest, ToolError> {
        self.may_reach(Act::End, trigger)?;
        let act = format!(
            "{verb} trigger `{}`. Nothing is sent or started.",
            trigger.name
        );
        let to = sessions::ended_trigger_target(
            self.inbox.session(),
            &self.environment,
            &trigger.target,
        );
        Ok(session_request(to.await?).with_purpose(act))
    }

    /// Refuses, before anyone is asked, what the triggers would.
    fn may_reach(&self, act: Act, trigger: &Trigger) -> Result<(), ToolError> {
        if !self.may_reach_sessions {
            return Err(ToolError::new(
                ToolErrorKind::PolicyDenied,
                "this session may not act on other sessions, nor on triggers that run there",
            ));
        }
        let by = By::Agent(self.inbox.session());
        let triggers = self.inbox.triggers();
        triggers.permit(by, act, &trigger.target).map_err(refused)
    }

    /// What `call` answers the model, and, for one that changed a trigger,
    /// what the transcript says.
    async fn run(&self, call: Call) -> Result<(String, Option<String>), Refused> {
        let triggers = self.inbox.triggers();
        let by = By::Agent(self.inbox.session());
        let done = |line: String| (line.clone(), Some(line));
        Ok(match call {
            Call::Add(trigger) => {
                let printed = triggers.save((*trigger).clone(), by).await?;
                (
                    added(&trigger, printed.as_deref()),
                    Some(added_line(&trigger)),
                )
            }
            Call::List => {
                triggers.readable()?;
                let listed = triggers.list().triggers;
                let listed = serde_json::to_string_pretty(&listed);
                (listed.unwrap_or_default(), None)
            }
            Call::Run(allowed) => (ran(&triggers.run_allowed(&allowed).await?), None),
            Call::Pause(trigger) => {
                triggers.pause(&trigger.name, /*paused*/ true, by)?;
                done(format!("Paused trigger {}", trigger.name))
            }
            Call::Resume(allowed) => {
                triggers.resume_allowed(&allowed, self.inbox.session())?;
                done(format!("Resumed trigger {}", allowed.trigger.name))
            }
            Call::Remove(trigger) => {
                triggers.remove(&trigger.name)?;
                done(format!("Removed trigger {}", trigger.name))
            }
        })
    }
}

/// Asks for what the `sessions` tool would to act on `to`.
fn session_request(to: SessionControlTarget) -> CapabilityRequest {
    CapabilityRequest::session_control(to, CapabilitySource::built_in_tool(NAME))
        .with_legacy_hook_source(CapabilitySource::built_in_tool(
            crate::session::search::TOOL_NAME,
        ))
}

/// What a call shows as it starts.
fn summary(call: &Call) -> String {
    match call {
        Call::Add(trigger) => {
            format!("add {} · {}", trigger.name, when(trigger.when.as_ref()))
        }
        Call::List => "list".into(),
        Call::Run(saved) => format!("run {}", saved.trigger.name),
        Call::Pause(trigger) => format!("pause {}", trigger.name),
        Call::Resume(saved) => format!("resume {}", saved.trigger.name),
        Call::Remove(trigger) => format!("remove {}", trigger.name),
    }
}

impl Tool for TriggerTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: DESCRIPTION.into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["add", "list", "run", "pause", "resume", "remove"],
                    },
                    "name": {
                        "type": "string",
                        "description": "Names the trigger, once on the machine. All but `list` need it.",
                    },
                    "prompt": {
                        "type": "string",
                        "description": "For `add`: what the session is told each time.",
                    },
                    "once": {
                        "anyOf": [{"type": "string"}, {"const": true}],
                        "description": "For `add`: deliver once at an RFC 3339 timestamp with offset, or use true with `every` and `check` for the first nonempty result. A timestamp with both starts checks then. Not with `at`.",
                    },
                    "every": {
                        "type": "string",
                        "description": "For `add`: how often it runs, such as `5m`, `1h` or `1day`; at most once a minute. With none of `once`, `every` or `at`, it runs only by `run`.",
                    },
                    "at": {
                        "type": "string",
                        "description": "For `add`: when it runs each day, by this machine's clock, such as `09:00`.",
                    },
                    "check": {
                        "type": "string",
                        "description": "For `add`: a shell command to run first, for up to 60 seconds, in the session's folder.",
                    },
                    "session": {
                        "type": "string",
                        "description": "For `add`: another session to send to, by its id. This one by default.",
                    },
                    "workspace": {
                        "type": "string",
                        "description": "For `add`: an absolute folder; each run gets a new session there, in place of `session`.",
                    },
                    "per_item": {
                        "type": "boolean",
                        "description": "For `add` with `workspace` and `check`: open one session for each item, not for each run. The first word of each line the check prints says which item it is, so `4211 build failed` and later `4211 passed` go to the same session. Not with `once`.",
                    },
                    "agent": {
                        "type": "string",
                        "description": "For `add` with `workspace`: the agent the new sessions run as, by its id.",
                    },
                    "permission_mode": {
                        "type": "string",
                        "enum": ["bypass", "auto", "allow_edits", "plan", "supervised"],
                        "description": "For `add` with `workspace`: the mode the new sessions open in, no more permissive than this session's.",
                    },
                },
                "required": ["action"],
                "additionalProperties": false,
            }),
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([CapabilityKind::Process, CapabilityKind::SessionControl])
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        Box::pin(async move {
            let call = self.parse(invocation.into_arguments(), context.workspace())?;
            let capabilities = self.asks(&call).await?;
            let summary = summary(&call);
            let metadata = ToolMetadata::new().command_summary(summary.clone());
            Ok(PreparedToolInvocation::exclusive_with_capabilities(
                capabilities,
                metadata,
                move |_context| {
                    Box::pin(async move {
                        let (text, notice) = self.run(call).await.map_err(refused)?;
                        let output = ToolOutput::text(rho_tools::tool::truncate(
                            text,
                            self.max_output_bytes,
                        ));
                        let metadata = ToolMetadata::new().command_summary(summary);
                        Ok(output.metadata(match notice {
                            Some(notice) => metadata.presentation_notice(notice),
                            None => metadata,
                        }))
                    })
                },
            ))
        })
    }
}

#[cfg(test)]
#[path = "trigger_tests.rs"]
mod tests;

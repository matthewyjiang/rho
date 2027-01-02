//! Rho's background work as ACP v2 background work.
//!
//! Each piece maps to the entity v2 lists it as:
//!
//! - a process the `process` tool started is a terminal, named by the
//!   process id;
//! - a workflow run is a tool call Rho starts itself (`rho-workflow-<run>`),
//!   since the `workflow` tool call that launched it already finished;
//! - a subagent is a child session, named by its own session id, or by its
//!   run id when a daemon before 3.10 gave its run none, as for a run on
//!   another runtime. A child with a session
//!   reports its state itself ([`super::subagents`]), so its finalization
//!   only withdraws the capability to cancel it.
//!
//! Each is announced (`terminal_update`, `tool_call_update`,
//! `subagent_update`) before the first `state_update` that lists it, with
//! the capability to cancel it, and finalized (exit status, final status,
//! idle) before the first one that no longer does. A terminal's output is
//! sent as the session's pump reads it ([`super::terminals`]). Rho reports background
//! work on every `state_update`, so each one carries the list, empty when
//! nothing runs.
//!
//! The daemon keeps listing work that ended until its model is given the
//! result; such work no longer runs, so it is finalized and left out here.

use std::{collections::BTreeMap, path::Path};

use agent_client_protocol::{schema::MaybeUndefined, v2::schema as v2};
use rho_protocol::{BackgroundItem, BackgroundStatus, BackgroundWork};

use super::{subagents::child_id, terminals};
use crate::Foreground;

/// The prefix of the tool calls Rho starts for its workflow runs.
const WORKFLOW_TOOL_CALL: &str = "rho-workflow-";

/// What v2 names a piece of background work by.
#[derive(Debug, PartialEq, Eq)]
enum Entity {
    Terminal(String),
    ToolCall(String),
    /// A subagent the daemon gave no session, by its run.
    Subagent(String),
    /// A subagent with a session, which reports its state itself.
    Child(String),
}

impl Entity {
    /// The entity of `item`, if v2 has one for it.
    fn of(item: &BackgroundItem) -> Option<Self> {
        match item {
            BackgroundItem::Process { id } => Some(Self::Terminal(id.clone())),
            BackgroundItem::Workflow { run } => {
                Some(Self::ToolCall(format!("{WORKFLOW_TOOL_CALL}{run}")))
            }
            BackgroundItem::Subagent {
                run,
                session: Some(session),
            } => Some(Self::Child(child_id(run, Some(session)))),
            BackgroundItem::Subagent { run, session: None } => {
                Some(Self::Subagent(child_id(run, None)))
            }
            // An item a newer daemon sends; this rho cannot name it.
            _ => None,
        }
    }

    fn listed(&self) -> v2::BackgroundWork {
        match self {
            Self::Terminal(id) => v2::BackgroundWork::Terminal(v2::BackgroundTerminal::new(&**id)),
            Self::ToolCall(id) => v2::BackgroundWork::ToolCall(v2::BackgroundToolCall::new(&**id)),
            Self::Subagent(id) | Self::Child(id) => {
                v2::BackgroundWork::Subagent(v2::BackgroundSubagent::new(&**id))
            }
        }
    }
}

/// The `state_update` of `foreground`, listing the running `work`, for a
/// state that repeats or changes within a turn: no stop reason.
pub(super) fn state(foreground: Foreground, work: &[BackgroundWork]) -> v2::SessionUpdate {
    let listed = listed(work);
    v2::SessionUpdate::StateUpdate(match foreground {
        Foreground::Running => {
            v2::StateUpdate::Running(v2::RunningStateUpdate::new().background(listed))
        }
        Foreground::RequiresAction => {
            v2::StateUpdate::RequiresAction(v2::RequiresActionStateUpdate::new().background(listed))
        }
        Foreground::Idle => v2::StateUpdate::Idle(v2::IdleStateUpdate::new().background(listed)),
    })
}

/// `idle`, with why foreground work stopped, listing the running `work`.
pub(super) fn idle_state(
    stop_reason: Option<v2::StopReason>,
    work: &[BackgroundWork],
) -> v2::SessionUpdate {
    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(
        v2::IdleStateUpdate::new()
            .stop_reason(stop_reason)
            .background(listed(work)),
    ))
}

/// The background list of a `state_update`: the running work.
fn listed(work: &[BackgroundWork]) -> Vec<v2::BackgroundWork> {
    work.iter()
        .filter(|work| work.status.is_running())
        .filter_map(|work| Entity::of(&work.item))
        .map(|entity| entity.listed())
        .collect()
}

/// What changed between two background lists.
#[derive(Debug, Default)]
pub(super) struct Changes {
    /// The updates that bring a host that saw the first list to the second.
    pub(super) updates: Vec<v2::SessionUpdate>,
    /// Each child with a session that stopped, by its ACP id, and how its
    /// run ended, which its relay reports ([`super::subagents`]).
    pub(super) children_ended: Vec<(String, BackgroundStatus)>,
}

/// What brings a host that saw `previous` to `current`: an announcement for
/// each piece that started running, a process with the session's
/// `workspace` as its directory, and the final state of each that stopped.
/// One that left the list without being seen to end is finalized as far as
/// the host can tell.
pub(super) fn changes(
    previous: &[BackgroundWork],
    current: &[BackgroundWork],
    workspace: &Path,
) -> Changes {
    let was_running = |item: &BackgroundItem| {
        previous
            .iter()
            .any(|work| work.item == *item && work.status.is_running())
    };
    let started = current
        .iter()
        .filter(|work| work.status.is_running() && !was_running(&work.item))
        .filter_map(|work| announcement(work, workspace, /*output*/ None));
    let stopped: Vec<BackgroundWork> = previous
        .iter()
        .filter(|work| work.status.is_running())
        .filter_map(
            |before| match current.iter().find(|work| work.item == before.item) {
                Some(now) if now.status.is_running() => None,
                Some(now) => Some(now.clone()),
                None => {
                    let mut gone = before.clone();
                    gone.status = BackgroundStatus::Unknown;
                    gone.exit_code = None;
                    Some(gone)
                }
            },
        )
        .collect();
    Changes {
        updates: started
            .chain(stopped.iter().filter_map(finalization))
            .collect(),
        children_ended: stopped
            .iter()
            .filter_map(|work| match Entity::of(&work.item)? {
                Entity::Child(id) => Some((id, work.status)),
                Entity::Terminal(_) | Entity::ToolCall(_) | Entity::Subagent(_) => None,
            })
            .collect(),
    }
}

/// The announcement of each piece of running `work`, which a resume sends
/// before its snapshot lists them: a process's with the `output` the
/// daemon retains of it, which replaces what the host kept.
pub(super) fn announcements(
    work: &[BackgroundWork],
    workspace: &Path,
    output: &BTreeMap<String, String>,
) -> Vec<v2::SessionUpdate> {
    work.iter()
        .filter(|work| work.status.is_running())
        .filter_map(|work| {
            let retained = match &work.item {
                BackgroundItem::Process { id } => output.get(id).map(String::as_str),
                _ => None,
            };
            announcement(work, workspace, retained)
        })
        .collect()
}

/// The update that announces `work`; a process runs in `workspace` and,
/// when given, has written `output`.
fn announcement(
    work: &BackgroundWork,
    workspace: &Path,
    output: Option<&str>,
) -> Option<v2::SessionUpdate> {
    Some(match Entity::of(&work.item)? {
        Entity::Terminal(id) => {
            v2::SessionUpdate::TerminalUpdate(terminals::announcement(id, work, workspace, output))
        }
        Entity::ToolCall(id) => v2::SessionUpdate::ToolCallUpdate(
            v2::ToolCallUpdate::new(id)
                .title(work.title.clone())
                .kind(v2::ToolKind::Other)
                .status(v2::ToolCallStatus::InProgress)
                .capabilities(
                    v2::ToolCallCapabilities::new().cancel(v2::ToolCallCancelCapabilities::new()),
                ),
        ),
        Entity::Subagent(id) | Entity::Child(id) => v2::SessionUpdate::SubagentUpdate(
            v2::SubagentUpdate::new(id)
                .title(work.title.clone())
                .state(v2::StateUpdate::Running(v2::RunningStateUpdate::new()))
                .capabilities(
                    v2::SubagentSessionCapabilities::new()
                        .cancel(v2::SessionCancelCapabilities::new()),
                ),
        ),
    })
}

/// The update that ends `work`, which stopped as its status says, and
/// withdraws the capability to cancel it. A status of
/// [`BackgroundStatus::Unknown`] says the host cannot tell how it ended.
fn finalization(work: &BackgroundWork) -> Option<v2::SessionUpdate> {
    Some(match Entity::of(&work.item)? {
        Entity::Terminal(id) => v2::SessionUpdate::TerminalUpdate(
            v2::TerminalUpdate::new(id)
                .exit_status(v2::TerminalExitStatus::new().exit_code(work.exit_code.map(i64::from)))
                .capabilities(MaybeUndefined::Null),
        ),
        Entity::ToolCall(id) => {
            let status = match work.status {
                BackgroundStatus::Failed => v2::ToolCallStatus::Failed,
                BackgroundStatus::Cancelled => v2::ToolCallStatus::Cancelled,
                // v2 has no status for a call that ended in a way the host
                // cannot tell; it did end, and claiming a failure would be
                // a guess.
                BackgroundStatus::Completed
                | BackgroundStatus::Lost
                | BackgroundStatus::Unknown
                | BackgroundStatus::Running => v2::ToolCallStatus::Completed,
                // A status a newer daemon sends.
                _ => v2::ToolCallStatus::Completed,
            };
            v2::SessionUpdate::ToolCallUpdate(
                v2::ToolCallUpdate::new(id)
                    .status(status)
                    .capabilities(MaybeUndefined::Null),
            )
        }
        // Its relay reports how it ended, on the child and the parent alike.
        Entity::Child(id) => v2::SessionUpdate::SubagentUpdate(
            v2::SubagentUpdate::new(id).capabilities(MaybeUndefined::Null),
        ),
        Entity::Subagent(id) => v2::SessionUpdate::SubagentUpdate(
            v2::SubagentUpdate::new(id)
                .state(subagent_idle(work.status))
                .capabilities(MaybeUndefined::Null),
        ),
    })
}

/// The `idle` of a subagent whose run ended as `status`.
pub(super) fn subagent_idle(status: BackgroundStatus) -> v2::StateUpdate {
    let stop_reason = match status {
        BackgroundStatus::Completed => Some(v2::StopReason::EndTurn),
        BackgroundStatus::Cancelled => Some(v2::StopReason::Cancelled),
        BackgroundStatus::Failed => Some(v2::StopReason::Error(v2::ErrorStopReason::new())),
        BackgroundStatus::Lost | BackgroundStatus::Unknown | BackgroundStatus::Running => None,
        // A status a newer daemon sends.
        _ => None,
    };
    v2::StateUpdate::Idle(v2::IdleStateUpdate::new().stop_reason(stop_reason))
}

/// The running piece of `work` that terminal `terminal_id` names.
pub(super) fn terminal(work: &[BackgroundWork], terminal_id: &str) -> Option<BackgroundItem> {
    running(work, &Entity::Terminal(terminal_id.to_owned()))
}

/// The running piece of `work` that tool call `tool_call_id` names.
pub(super) fn tool_call(work: &[BackgroundWork], tool_call_id: &str) -> Option<BackgroundItem> {
    running(work, &Entity::ToolCall(tool_call_id.to_owned()))
}

/// The running piece of `work` that child session `session_id` names.
pub(super) fn subagent(work: &[BackgroundWork], session_id: &str) -> Option<BackgroundItem> {
    running(work, &Entity::Child(session_id.to_owned()))
        .or_else(|| running(work, &Entity::Subagent(session_id.to_owned())))
}

fn running(work: &[BackgroundWork], entity: &Entity) -> Option<BackgroundItem> {
    work.iter()
        .filter(|work| work.status.is_running())
        .find(|work| Entity::of(&work.item).as_ref() == Some(entity))
        .map(|work| work.item.clone())
}

#[cfg(test)]
#[path = "background_tests.rs"]
mod tests;

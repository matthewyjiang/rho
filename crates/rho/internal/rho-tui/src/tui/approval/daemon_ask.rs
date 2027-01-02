//! A daemon session's approval ask as the approval prompt: its title,
//! details, and reason, drawn from the wire's operation.
//!
//! The wire carries what a person decides on, not the runtime's whole
//! request: a process's environment, output limit, and timeout stay in the
//! daemon, so its details show only what the ask says rather than guess.

use rho_protocol::{ApprovalAsk, ApprovalSource, BotAction, Operation, PathScope};
use rho_sdk::CapabilityKind;

use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::app::asked_act::asked_act;

use super::{
    render::{
        format_direct_invocation, sanitize_controls, session_control_details, title, title_doing,
        Actor, ApprovalDetails, ApprovalPrompt,
    },
    Offer,
};

impl ApprovalPrompt {
    /// The prompt for a daemon session's approval ask.
    pub(in crate::tui) fn of_daemon_ask(ask: &ApprovalAsk) -> Self {
        if let Operation::Bot(approval) = &ask.operation {
            let allow = match &approval.action {
                BotAction::StartWork(_) => "Start",
                _ => "Allow",
            };
            return Self {
                title: format!("{allow} this?"),
                details: ApprovalDetails {
                    primary: ask.reason.lines().map(sanitize_controls).collect(),
                    ..ApprovalDetails::default()
                },
                offer: Offer::Bot { allow },
            };
        }
        let actor = match &ask.source {
            ApprovalSource::BuiltInTool { name } => Actor::BuiltInTool(name),
            ApprovalSource::HostTool { name } => Actor::HostTool(name),
            ApprovalSource::Rho => Actor::Rho,
            ApprovalSource::ExternalAgent { runtime } => {
                Actor::ExternalAgent(match runtime.parse::<AgentRuntime>() {
                    Ok(known) => known.display_name(),
                    // One this rho does not know goes by its id.
                    Err(_) => runtime,
                })
            }
            // `Unknown`, or a source a newer daemon sends.
            _ => Actor::Rho,
        };
        let title = match &ask.operation {
            // An agent's own tool, which its details name.
            Operation::AgentTool { .. } => title_doing(actor, "use a tool"),
            operation => title(actor, kind(operation)),
        };
        let mut details = details(&ask.operation);
        details
            .primary
            .splice(0..0, ask.reason.trim().lines().map(sanitize_controls));
        Self {
            title,
            details,
            offer: Offer::Capability,
        }
    }
}

/// The capability `operation` asks for; `None` for one this rho cannot name.
fn kind(operation: &Operation) -> Option<CapabilityKind> {
    match operation {
        Operation::ReadPath { .. } => Some(CapabilityKind::Read),
        Operation::WritePath { .. } => Some(CapabilityKind::Write),
        Operation::DiscoverInstructions { .. } => Some(CapabilityKind::InstructionDiscovery),
        Operation::RunProcess { .. } => Some(CapabilityKind::Process),
        Operation::Network { .. } => Some(CapabilityKind::Network),
        Operation::LoadSkill { .. } => Some(CapabilityKind::Skill),
        Operation::ControlSession { .. } => Some(CapabilityKind::SessionControl),
        Operation::UseTool { .. } => Some(CapabilityKind::Tool),
        // Its title, not a capability, says what it does.
        Operation::AgentTool { .. } => None,
        // `Unknown`, or an operation a newer daemon sends.
        _ => None,
    }
}

fn details(operation: &Operation) -> ApprovalDetails {
    match operation {
        Operation::ReadPath { path, scope }
        | Operation::WritePath { path, scope }
        | Operation::DiscoverInstructions { path, scope } => ApprovalDetails {
            primary: vec![sanitize_controls(&path.to_string_lossy())],
            meta: vec![path_scope(scope)],
            sent: None,
        },
        Operation::RunProcess {
            program,
            args,
            shell_command,
            cwd,
        } => {
            let direct = format_direct_invocation(program, args);
            let mut meta = vec![format!("cwd {}", sanitize_controls(&cwd.to_string_lossy()))];
            let primary = match shell_command {
                Some(command) => {
                    meta.push(format!("via {direct}"));
                    sanitize_controls(command)
                }
                None => direct,
            };
            ApprovalDetails {
                primary: vec![primary],
                meta: vec![meta.join(" · ")],
                sent: None,
            }
        }
        Operation::Network { url } => ApprovalDetails {
            primary: vec![sanitize_controls(
                url.as_deref().unwrap_or("tool-managed network access"),
            )],
            ..ApprovalDetails::default()
        },
        Operation::LoadSkill { name, path } => ApprovalDetails {
            primary: vec![sanitize_controls(name)],
            meta: path
                .iter()
                .map(|path| format!("path {}", sanitize_controls(&path.to_string_lossy())))
                .collect(),
            sent: None,
        },
        Operation::ControlSession {
            action,
            session,
            workspace,
            text,
        } => session_control_details(
            &asked_act(*action, session.as_ref(), text.as_deref()),
            workspace,
            text.as_deref(),
        ),
        Operation::UseTool { arguments, .. } => ApprovalDetails {
            primary: arguments
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, value)| sanitize_controls(&format!("{name}: {value}")))
                .collect(),
            ..ApprovalDetails::default()
        },
        Operation::AgentTool { title } => ApprovalDetails {
            primary: vec![sanitize_controls(title)],
            ..ApprovalDetails::default()
        },
        // `Unknown`, or an operation a newer daemon sends: the title says
        // this rho cannot name it.
        _ => ApprovalDetails::default(),
    }
}

/// Where a path lies.
fn path_scope(scope: &PathScope) -> String {
    match scope {
        PathScope::Workspace => "scope primary workspace".into(),
        PathScope::GrantedRoot { root } => format!(
            "scope granted root {}",
            sanitize_controls(&root.to_string_lossy())
        ),
        PathScope::Unrestricted => "scope unrestricted filesystem".into(),
        // `Unknown`, or a scope a newer daemon sends.
        _ => "scope unspecified".into(),
    }
}

#[cfg(test)]
#[path = "daemon_ask_tests.rs"]
mod tests;

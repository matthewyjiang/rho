//! What an approval asks to do, in words, for every client that
//! says it: the terminal, `rho attach` and ACP hosts.

use rho_other_agents::control_chars::{escape_controls, LineBreaks};
use rho_protocol::{Operation, PathScope, SessionControlAction, SessionId};

/// `new session`, `prompt session s-1` or `cancel session s-1`. A request that
/// sends nothing, such as to pause another session's trigger, starts neither a
/// session nor a turn, so it reads `act on session s-1`, or `act on sessions`;
/// its reason says what is done.
pub fn asked_act(
    action: SessionControlAction,
    session: Option<&SessionId>,
    text: Option<&str>,
) -> String {
    use SessionControlAction::{Answer, New, Prompt, Steer};
    if let (SessionControlAction::Done, Some(session)) = (action, session) {
        return format!("mark session {session} done");
    }
    let sends_nothing = text.is_none() && matches!(action, New | Prompt | Steer | Answer);
    match (sends_nothing, session) {
        (true, Some(session)) => format!("act on session {}", session.as_str()),
        (true, None) => "act on sessions".to_owned(),
        (false, Some(session)) => format!("{} session {}", action.as_str(), session.as_str()),
        (false, None) => format!("{} session", action.as_str()),
    }
}

/// What `operation` does, whole, on one line: a command's line breaks are
/// shown as `\n`, so none of it can hide.
pub fn described_operation(operation: &Operation) -> String {
    let one_line = |text: &str| escape_controls(text, LineBreaks::Escape);
    let path = |verb: &str, path: &std::path::Path, scope: &PathScope| {
        let outside = match scope {
            PathScope::Unrestricted => " (outside the workspace)",
            // `PathScope` is non-exhaustive; a granted root is the user's.
            _ => "",
        };
        format!("{verb} {}{outside}", one_line(&path.to_string_lossy()))
    };
    match operation {
        Operation::ReadPath { path: at, scope } => path("read", at, scope),
        Operation::WritePath { path: at, scope } => path("write", at, scope),
        Operation::DiscoverInstructions { path: at, scope } => {
            path("discover instructions in", at, scope)
        }
        Operation::RunProcess {
            program,
            args,
            shell_command,
            cwd,
        } => {
            let command = match shell_command {
                Some(command) => command.clone(),
                None => std::iter::once(program.to_string_lossy().into_owned())
                    .chain(args.iter().cloned())
                    .collect::<Vec<_>>()
                    .join(" "),
            };
            format!(
                "run {} in {}",
                one_line(&command),
                one_line(&cwd.to_string_lossy())
            )
        }
        Operation::Network { url: Some(url) } => format!("access {}", one_line(url)),
        Operation::Network { url: None } => "access the network".to_owned(),
        Operation::LoadSkill { name, .. } => format!("load skill {}", one_line(name)),
        Operation::ControlSession {
            action,
            session,
            workspace,
            // The caller appends the text after the reason.
            text,
        } => format!(
            "{} in {}",
            one_line(&asked_act(*action, session.as_ref(), text.as_deref())),
            one_line(&workspace.to_string_lossy()),
        ),
        Operation::UseTool { name, arguments } => {
            format!(
                "use {} with {}",
                one_line(name),
                one_line(&arguments.to_string())
            )
        }
        Operation::AgentTool { title } => format!("use its tool: {}", one_line(title)),
        // `Operation` is non-exhaustive.
        _ => "do something this rho cannot name".to_owned(),
    }
}

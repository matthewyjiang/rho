use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{ApprovalAsk, ApprovalSource, Operation, SessionControlAction, SessionId};

use crate::tui::request_focus::RequestKeys;

use super::super::render::{approval_frame_for_position, ApprovalPrompt};

// Covers: a daemon session's session-control approval names the action, the
// session it acts on (none for one it starts), the session's workspace, how one
// it starts runs, and the text it would send, with control characters from the
// request made harmless (#1714). The text comes last: an agent writes it at any
// length, so anything below could be off the screen.
// Owner: TUI approval prompt for daemon asks.
#[test]
fn a_session_control_ask_names_its_target() {
    let ask = |action, session: Option<&str>, text: Option<&str>, reason: &str| ApprovalAsk {
        source: ApprovalSource::BuiltInTool {
            name: "sessions".into(),
        },
        operation: Operation::ControlSession {
            action,
            session: session.map(SessionId::new),
            workspace: PathBuf::from("/work/other\u{1b}[2J"),
            text: text.map(str::to_owned),
        },
        reason: reason.to_owned(),
    };
    let start = Some("run the\ntests");
    let title = "sessions wants to control another session";
    let workspace = r"workspace /work/other\u{1b}[2J";

    for (ask, expected) in [
        (
            ask(
                SessionControlAction::New,
                None,
                start,
                "In a new git worktree",
            ),
            vec![
                title,
                "new session",
                workspace,
                "In a new git worktree",
                r"run the\ntests",
            ],
        ),
        (
            ask(SessionControlAction::Cancel, Some("s-1"), None, ""),
            vec![title, "cancel session s-1", workspace],
        ),
        // Pausing another session's trigger sends nothing.
        (
            ask(SessionControlAction::New, None, None, "Pause it"),
            vec![title, "act on sessions", workspace, "Pause it"],
        ),
        (
            ask(SessionControlAction::Prompt, Some("s-1"), None, "Pause it"),
            vec![title, "act on session s-1", workspace, "Pause it"],
        ),
    ] {
        let prompt = ApprovalPrompt::of_daemon_ask(&ask);
        let frame = approval_frame_for_position(
            &prompt,
            /*active*/ None,
            /*detail_offset*/ 0,
            /*width*/ 80,
            /*viewport_height*/ 40,
            RequestKeys::Active,
        );
        let drawn: Vec<String> = frame.lines[..expected.len()]
            .iter()
            .map(|line| line.to_string().replace("reason ", ""))
            .collect();
        assert_eq!(drawn, expected);
        assert_eq!(prompt.summary(), expected);
    }
}

// Covers: an agent of another runtime's ask names its program as people know
// it, or by its id when this rho does not know it, and shows the tool call's
// title, with control characters made harmless.
// Owner: TUI approval prompt for daemon asks.
#[test]
fn an_external_agents_ask_names_its_program_and_its_tool_call() {
    for (runtime, title) in [
        ("claude-cli", "Claude Code wants to use a tool"),
        ("antigravity", "Antigravity wants to use a tool"),
        ("later\u{1b}[2J", r"later\u{1b}[2J wants to use a tool"),
    ] {
        let prompt = ApprovalPrompt::of_daemon_ask(&ApprovalAsk {
            source: ApprovalSource::ExternalAgent {
                runtime: runtime.into(),
            },
            operation: Operation::AgentTool {
                title: "rm -rf build\u{1b}[2J".into(),
            },
            reason: String::new(),
        });

        assert_eq!(
            prompt.summary(),
            [title, r"rm -rf build\u{1b}[2J"],
            "{runtime:?}"
        );
    }
}

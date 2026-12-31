use pretty_assertions::assert_eq;

use super::{Refused, RhoOnly};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::{app::session_runtime::LeftOut, session::SessionPersistence};

// Covers: an agent of another runtime is refused a session that holds what
// its runtime does not take, naming it, and runs one that holds none of it.
// Claude Code takes added directories, and nothing else of these.
// Owner: daemon sessions on another runtime.
#[test]
fn an_agent_is_refused_what_its_runtime_does_not_take() {
    let folder = tempfile::tempdir().unwrap();
    let none = || RhoOnly::NOTHING;
    let cases = [
        ("nothing", none(), None),
        (
            "left-out tools",
            RhoOnly {
                left_out: LeftOut {
                    tools: true,
                    ..LeftOut::default()
                },
                ..none()
            },
            Some(Refused::LeftOut),
        ),
        (
            "added directories",
            RhoOnly {
                added_dirs: vec![folder.path().to_owned()],
                ..none()
            },
            Some(Refused::AddedDirs),
        ),
        (
            "an added directory that is gone",
            RhoOnly {
                added_dirs: vec![folder.path().join("gone")],
                ..none()
            },
            None,
        ),
        (
            "client MCP servers",
            RhoOnly {
                client_mcp: true,
                ..none()
            },
            Some(Refused::ClientMcp),
        ),
        (
            "a client system prompt",
            RhoOnly {
                client_prompt: true,
                ..none()
            },
            Some(Refused::ClientPrompt),
        ),
        (
            "an unsaved session",
            RhoOnly {
                persistence: SessionPersistence::Ephemeral,
                ..none()
            },
            Some(Refused::Unsaved),
        ),
    ];
    for (name, held, expected) in cases {
        let on_claude = expected.filter(|refused| *refused != Refused::AddedDirs);
        assert_eq!(
            [
                AgentRuntime::ClaudeCli,
                AgentRuntime::Antigravity,
                AgentRuntime::Devin,
            ]
            .map(|runtime| held.refusal(runtime)),
            [on_claude, expected, expected],
            "{name}"
        );
    }
}

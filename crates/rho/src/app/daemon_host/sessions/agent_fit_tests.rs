use pretty_assertions::assert_eq;

use super::{Refused, RhoOnly};
use crate::{app::session_runtime::LeftOut, session::SessionPersistence};

// Covers: an agent of another runtime is refused a session that holds what
// only Rho's loop takes, naming it, and runs one that holds none of it.
// Owner: daemon sessions on another runtime.
#[test]
fn an_agent_is_refused_what_only_rhos_loop_takes() {
    let none = RhoOnly {
        left_out: LeftOut::default(),
        added_dirs: false,
        client_mcp: false,
        client_prompt: false,
        persistence: SessionPersistence::Saved,
    };
    let cases = [
        ("nothing", none, None),
        (
            "left-out tools",
            RhoOnly {
                left_out: LeftOut {
                    tools: true,
                    ..LeftOut::default()
                },
                ..none
            },
            Some(Refused::LeftOut),
        ),
        (
            "added directories",
            RhoOnly {
                added_dirs: true,
                ..none
            },
            Some(Refused::AddedDirs),
        ),
        (
            "client MCP servers",
            RhoOnly {
                client_mcp: true,
                ..none
            },
            Some(Refused::ClientMcp),
        ),
        (
            "a client system prompt",
            RhoOnly {
                client_prompt: true,
                ..none
            },
            Some(Refused::ClientPrompt),
        ),
        (
            "an unsaved session",
            RhoOnly {
                persistence: SessionPersistence::Ephemeral,
                ..none
            },
            Some(Refused::Unsaved),
        ),
    ];
    for (name, held, expected) in cases {
        assert_eq!(held.refusal(), expected, "{name}");
    }
}

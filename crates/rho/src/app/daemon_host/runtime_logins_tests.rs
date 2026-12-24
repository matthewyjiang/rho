//! Which links count as an agent's own, and the deadlines on an agent that
//! goes on without a word. Whole sign-ins are tested through the real
//! binary, in `tests/support/daemon_runtime_login.rs`.

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::{executable::write_program, process_tree::process_is_running};

/// `runtime`'s login, whose program, `name`, runs `body`, and the
/// environment it is found in.
fn login(
    dir: &TempDir,
    runtime: rho_protocol::AgentRuntime,
    name: &str,
    body: &str,
) -> (AgentLogin, Ambient) {
    write_program(&dir.path().join(name), &format!("#!/bin/sh\n{body}\n"));
    let path = format!("{}:/usr/bin:/bin", dir.path().display());
    let environment = Ambient::client(&[("PATH", &path)]);
    let login = AgentLogin::find(runtime, &environment).expect("the program is there");
    (login, environment)
}

// Covers: only an https link to the agent's own service, or to a name under
// it, is passed on to a client, which opens it: not one to a host that only
// looks like it, in the name, the user or the path, nor one on a port.
// Owner: runtime logins (links).
#[test]
fn only_a_link_to_the_agents_own_service_counts() {
    use rho_protocol::AgentRuntime::{Antigravity, ClaudeCli};

    let dir = TempDir::new().unwrap();
    let (claude, _) = login(&dir, ClaudeCli, "claude-agent-acp", "");
    let (agy, _) = login(&dir, Antigravity, "agy", "");
    let cases = [
        (
            &claude,
            "visit: https://claude.com/a?b=c",
            Some("https://claude.com/a?b=c"),
        ),
        (&claude, "https://claude.ai/a", Some("https://claude.ai/a")),
        (
            &claude,
            "https://console.anthropic.com/a",
            Some("https://console.anthropic.com/a"),
        ),
        (
            &claude,
            "https://example.com/ https://claude.ai/a",
            Some("https://claude.ai/a"),
        ),
        (
            &claude,
            "\u{1b}[4m https://CLAUDE.ai/a\u{1b}[0m",
            Some("https://claude.ai/a"),
        ),
        (&claude, "http://claude.ai/a", None),
        (&claude, "https://claude.ai.example.com/a", None),
        (&claude, "https://notclaude.ai/a", None),
        (&claude, "https://claude.ai@example.com/a", None),
        (&claude, "https://user@claude.ai/a", None),
        (&claude, "https://claude.ai:8443/a", None),
        (&claude, "https://example.com/https://claude.ai/a", None),
        (&claude, "https://example.com\\@claude.ai/a", None),
        (&claude, "https://accounts.google.com/a", None),
        (
            &agy,
            "https://accounts.google.com/a",
            Some("https://accounts.google.com/a"),
        ),
        (&agy, "https://google.com/a", None),
        (&agy, "https://claude.ai/a", None),
    ];
    for (login, line, link) in cases {
        assert_eq!(login.link_in(line).as_deref(), link, "{line}");
    }
}

/// What the test waits for of an agent that says nothing more.
#[derive(Clone, Copy, Debug)]
enum Waits {
    ForLink,
    ForAnswer,
}

// Covers: an agent that never prints a link, and one that takes a code and
// goes on without a word, each run into a deadline, and ending them leaves
// no process.
// Owner: runtime logins (deadlines).
#[tokio::test]
async fn a_silent_agent_runs_into_its_deadline() {
    for (waits, failure) in [
        (Waits::ForLink, Failure::NoLink),
        (Waits::ForAnswer, Failure::NoAnswer),
    ] {
        let dir = TempDir::new().unwrap();
        let (login, environment) = login(
            &dir,
            rho_protocol::AgentRuntime::Antigravity,
            "agy",
            "echo $$\nexec tail -f /dev/null",
        );
        let mut agent = Agent::start(&login, &environment).unwrap();
        let Next::Printed(pid) = agent.next().await else {
            panic!("the agent ended before it printed its process id");
        };
        let pid: i32 = pid.trim().parse().unwrap();

        // From here on only the deadline can end the wait.
        tokio::time::pause();
        let ended = match waits {
            Waits::ForLink => agent.link(&login).await.map(drop),
            Waits::ForAnswer => agent.answer(&login, "code").await.map(drop),
        };
        tokio::time::resume();
        let ran = process_is_running(pid);
        agent.end().await;

        assert_eq!(
            (ended, ran, process_is_running(pid)),
            (Err(failure), true, false),
            "{waits:?}"
        );
    }
}

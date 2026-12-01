//! The agent asks for a secret an MCP server reads: the masked prompt takes
//! it without ever painting it, and the tool says the daemon stored it.

use std::fs;

use anyhow::{ensure, Context, Result};

use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
};

use super::{SETTLE, STARTUP, STREAM};

/// What the person types; it must never reach the terminal.
const SECRET: &str = "tok-pty";

/// `mcp_request_secret` is deferred behind tool search, so the first turn
/// loads it and the second calls it.
const LOAD_TOOL: &str =
    r#"fixture tools call {"tool":"tool_search","arguments":{"query":"mcp_request_secret"}}"#;
const ASK_SECRET: &str = r#"fixture tools call {"tool":"mcp_request_secret","arguments":{"server":"probe","name":"TOKEN","reason":"the probe server reads TOKEN"}}"#;

/// A stdio MCP server that answers only what connecting needs.
const SERVER: &str = r#"
import json, sys

def answer(method, params):
    if method == "initialize":
        return {
            "protocolVersion": params["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "secret-probe", "version": "1"},
        }
    if method == "tools/list":
        return {"tools": []}
    if method == "ping":
        return {}
    return None

for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message or "method" not in message:
        continue
    reply = {"jsonrpc": "2.0", "id": message["id"]}
    result = answer(message["method"], message.get("params") or {})
    if result is None:
        reply["error"] = {"code": -32601, "message": "method not found"}
    else:
        reply["result"] = result
    sys.stdout.write(json.dumps(reply) + "\n")
    sys.stdout.flush()
"#;

fn setup_probe_server(home: &IsolatedHome) -> Result<()> {
    let server = home.home.join("mcp-secret-probe.py");
    fs::write(&server, SERVER).context("write the MCP probe server")?;
    let existing = fs::read_to_string(&home.config_path).context("read isolated config")?;
    fs::write(
        &home.config_path,
        format!(
            "{existing}\n[mcp.servers.probe]\ntransport = \"stdio\"\ncommand = \"python3\"\nargs = [{:?}]\nenv_from_secret = [\"TOKEN\"]\n",
            server.display().to_string()
        ),
    )
    .context("append the MCP probe server to isolated config")?;
    Ok(())
}

fn answer_secret(harness: &mut PtyHarness) -> Result<()> {
    harness.set_phase("load_tool");
    harness.submit_text(LOAD_TOOL)?;
    harness.wait_for_text("tools calls complete: 1", STREAM)?;

    harness.set_phase("open_prompt");
    harness.submit_text(ASK_SECRET)?;
    harness.wait_for_text("Secret for probe", STREAM)?;
    // The reason gets its own row; the echoed prompt only quotes it in JSON.
    harness.wait_for_screen("the agent's reason", SETTLE, |screen| {
        screen
            .contents()
            .lines()
            .any(|line| line.trim() == "the probe server reads TOKEN")
    })?;
    harness.wait_for_text("Esc decline", SETTLE)?;
    // The agent may have written the config, so the prompt says what
    // receives the secret.
    harness.wait_for_text("TOKEN goes to the process `python3", SETTLE)?;

    // A blank Enter sends nothing and says the field needs a value.
    harness.set_phase("refuse_blank");
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("TOKEN must not be empty", SETTLE)?;

    // One dot per character, typed or pasted, and the notice clears once
    // typing starts.
    harness.set_phase("type_masked");
    let (typed, pasted) = SECRET.split_at(3);
    harness.type_text(typed)?;
    harness.paste(pasted)?;
    let dots = "•".repeat(SECRET.chars().count());
    harness.wait_for_screen("masked secret", SETTLE, |screen| {
        screen.contains_text(&dots) && screen.contains_text("enter TOKEN")
    })?;
    ensure_secret_unpainted(harness)?;

    harness.set_phase("store");
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_text("stored TOKEN for probe", STREAM)?;
    harness.wait_for_text_gone("Secret for probe", SETTLE)?;
    ensure_secret_unpainted(harness)
}

/// The secret never reached the terminal: not on screen, and not anywhere
/// in what rho wrote, scrolled-off rows included.
fn ensure_secret_unpainted(harness: &mut PtyHarness) -> Result<()> {
    ensure!(
        !harness.screen().contents().contains(SECRET),
        "the secret is on screen:\n{}",
        harness.screen().contents()
    );
    ensure!(
        harness.raw_sequence_occurrences(SECRET.as_bytes()) == 0,
        "rho wrote the secret to the terminal"
    );
    Ok(())
}

// Covers: a daemon secret ask opens a masked prompt titled for its server,
// saying what receives the secret, with the agent's reason; a blank Enter
// is refused; typed and pasted characters show only as dots; Enter answers
// it, and the tool reports the secret stored without the value ever
// reaching the terminal.
// Owner: interactive TUI as a daemon client. Unit tests cover the key and
// reply logic only.
const MCP_REQUEST_SECRET_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Custom(answer_secret),
    Step::ExitCommand,
];

pub(super) const MCP_REQUEST_SECRET_SCENARIO: Scenario = Scenario::new(
    "mcp_request_secret",
    "Type a secret an MCP server reads into the masked prompt the agent opens",
    PtySize {
        rows: 30,
        cols: 120,
    },
    MCP_REQUEST_SECRET_STEPS,
    /* smoke */ false,
)
.with_setup(setup_probe_server);

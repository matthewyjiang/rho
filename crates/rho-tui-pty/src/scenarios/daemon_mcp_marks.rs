//! `/mcp`: marking which tools of an MCP server only read, during a turn,
//! in the config of the daemon that runs the session.

use std::fs;

use anyhow::{ensure, Context, Result};

use super::{daemon_resume::write_daemon_config, SETTLE, STARTUP, STREAM};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "daemon_mcp_marks",
    "Mark tools of an MCP server as only reading in /mcp, one by one and all at once",
    PtySize {
        rows: 30,
        cols: 120,
    },
    &[],
    /*smoke*/ false,
);

/// A stdio MCP server of three tools: one says it only reads, one says it
/// can change things, one says nothing.
const SERVER: &str = r#"import json, sys
def tool(name, hint):
    extra = {} if hint is None else {"annotations": {"readOnlyHint": hint}}
    return {"name": name, "inputSchema": {"type": "object"}, **extra}
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message.get("method")
    if method == "initialize":
        result = {"protocolVersion": message["params"]["protocolVersion"],
                  "capabilities": {"tools": {}},
                  "serverInfo": {"name": "tracker", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [tool("find_issue", True), tool("close_issue", False), tool("list_labels", None)]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#;

/// Waits until the row of `name` reads `mark`.
fn wait_for_mark(harness: &mut PtyHarness, name: &str, mark: &str) -> Result<()> {
    harness.wait_for_screen(&format!("{name} {mark}"), SETTLE, |screen| {
        screen.contents().lines().any(|line| {
            let mut words = line.split_whitespace().skip_while(|word| *word != name);
            words.next().is_some() && words.next() == Some(mark)
        })
    })
}

/// Waits until the config at `path` is as `met` wants. A mark shows before it
/// is saved.
fn wait_for_config(
    harness: &mut PtyHarness,
    path: &std::path::Path,
    what: &str,
    met: impl Fn(&str) -> bool,
) -> Result<()> {
    harness.wait_for_screen(what, SETTLE, |_| {
        fs::read_to_string(path).is_ok_and(|config| met(&config))
    })
}

// Covers: `/mcp` marks the tools a person chooses as only reading, and takes
// a mark back, in the daemon's config: nothing is marked by opening the page
// or by the server's own hints, and it all works during a turn.
// Owner: interactive TUI as a daemon client.
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    let server = home.home.join("mcp-marks-fixture.py");
    fs::write(&server, SERVER).context("write the MCP fixture server")?;
    let existing = fs::read_to_string(&home.config_path)?;
    let config = format!(
        "{existing}\n# My tracker.\n[mcp.servers.tracker]\ntransport = \"stdio\"\ncommand = \"python3\"\nargs = [\n  {:?}, # its script\n]\n",
        server.display().to_string()
    );
    fs::write(&home.config_path, &config)?;
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, SCENARIO.size)
        .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let mut harness = PtyHarness::spawn_named(&plan, SCENARIO.id)?;
    harness.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        harness.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = (|| -> Result<()> {
        harness.wait_for_text("Bypass ·", STARTUP)?;
        // The turn waits for the server, so it has connected by then.
        harness.submit_text("fixture gated reply")?;
        harness.wait_for_text("reply waiting for release", STREAM)?;

        harness.set_phase("the_hints_are_only_offered");
        harness.submit_text("/mcp")?;
        harness.wait_for_text("1 connected", SETTLE)?;
        harness.inject_key(&Key::Down)?;
        harness.wait_for_text("connected · 3 tools", SETTLE)?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("1 of 3 tools says it only reads. Mark it?", SETTLE)?;
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text("says it can change things", SETTLE)?;
        wait_for_mark(&mut harness, "find_issue", "off")?;
        ensure!(
            fs::read_to_string(&home.config_path)? == config,
            "opening the page changed the config"
        );

        harness.set_phase("mark_one_tool");
        harness.inject_key(&Key::Down)?;
        harness.inject_key(&Key::Enter)?;
        wait_for_mark(&mut harness, "find_issue", "on")?;
        wait_for_config(&mut harness, &home.config_path, "the saved mark", |saved| {
            saved.contains("read_only = [\"find_issue\"]")
        })?;
        // The cursor stayed, so the same key takes it back.
        harness.inject_key(&Key::Enter)?;
        wait_for_mark(&mut harness, "find_issue", "off")?;
        wait_for_config(
            &mut harness,
            &home.config_path,
            "the first config",
            |saved| saved == config,
        )?;

        harness.set_phase("mark_the_whole_server");
        harness.inject_key(&Key::Up)?;
        harness.inject_key(&Key::Enter)?;
        wait_for_mark(&mut harness, "close_issue", "on")?;
        wait_for_config(
            &mut harness,
            &home.config_path,
            "the whole server",
            |saved| saved.contains("read_only = [\"*\"]"),
        )?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text("3 tools · all only read", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text_gone("MCP servers", SETTLE)?;

        harness.set_phase("a_failed_read_cannot_turn_names_into_a_wildcard");
        let individual = format!(
            "{config}[mcp.servers.tracker.tools]\nread_only = [\"find_issue\", \"close_issue\", \"list_labels\"]\n"
        );
        fs::write(&home.config_path, &individual)?;
        harness.submit_text("/mcp")?;
        harness.wait_for_text("1 connected", SETTLE)?;
        harness.inject_key(&Key::Down)?;
        harness.wait_for_text("3 tools · all only read", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text_gone("MCP servers", SETTLE)?;
        fs::write(&home.config_path, "[")?;
        harness.submit_text("/mcp")?;
        harness.wait_for_text("could not read session MCP inventory", SETTLE)?;
        fs::write(&home.config_path, individual)?;

        super::release_fixture(&mut harness, ".rho-fixture-release-reply")?;
        harness.wait_for_text("reply completed after release", STREAM)?;
        harness.wait_for_text("Type a message", STREAM)?;
        ensure!(harness.quit_with_exit_command()? == 0, "the client failed");
        Ok(())
    })();
    if result.is_err() && harness.is_running() {
        let _ = harness.kill();
    }
    Ok(ScenarioOutcome {
        id: SCENARIO.id.into(),
        passed: result.is_ok(),
        message: result
            .err()
            .map(|error| format!("{error:#}"))
            .unwrap_or_default(),
        timing: harness.timing().clone(),
        artifact_dir: runner.artifact_root.clone(),
    })
}

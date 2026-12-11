//! `/mcp login`: signing an MCP server in with OAuth through the daemon
//! that runs the session, against a loopback server that is its own
//! authorization server, shaped as hosted MCP servers publish theirs.

use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
};

use anyhow::{bail, ensure, Context, Result};

use super::{daemon_resume::write_daemon_config, SETTLE, STARTUP, STREAM};
use crate::{
    artifacts::ArtifactWriter,
    env::{IsolatedHome, RhoLaunchPlan},
    fake_oauth_mcp::FakeOAuthMcp,
    harness::PtyHarness,
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "daemon_mcp_login",
    "Sign an MCP server in with OAuth from /mcp login, and only from there",
    // Wide enough that the authorization URL fits on one row.
    PtySize {
        rows: 30,
        cols: 400,
    },
    &[],
    /*smoke*/ false,
);

/// A GET of `url`, as a browser that follows no redirect makes it: the
/// status line and the `location` header, if any.
fn get(url: &str) -> Result<(String, Option<String>)> {
    let rest = url
        .strip_prefix("http://")
        .with_context(|| format!("not a plain HTTP URL: {url}"))?;
    let (address, target) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut stream = TcpStream::connect(address)?;
    write!(
        stream,
        "GET {target} HTTP/1.1\r\nhost: {address}\r\nconnection: close\r\n\r\n"
    )?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    let mut lines = response.lines();
    let status = lines.next().unwrap_or_default().to_owned();
    let location = lines.take_while(|line| !line.is_empty()).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("location")
            .then(|| value.trim().to_owned())
    });
    Ok((status, location))
}

/// The authorization URL the login prompt on `screen` shows.
fn authorization_url(screen: &str) -> Result<String> {
    screen
        .lines()
        .find_map(|line| {
            let start = line.find("http://127.0.0.1:")?;
            let url = line[start..].split_whitespace().next()?;
            url.contains("/authorize?").then(|| url.to_owned())
        })
        .context("the login prompt shows the authorization URL")
}

/// Approves the sign-in whose prompt `screen` shows, as a person opening
/// its URL in this machine's browser would: the fake approves at once and
/// sends the browser back to the daemon's own listener.
fn approve(screen: &str) -> Result<()> {
    let (status, back) = get(&authorization_url(screen)?)?;
    let back = back.with_context(|| format!("the fake redirected nowhere: {status}"))?;
    let (landed, _) = get(&back)?;
    if !landed.contains(" 200 ") {
        bail!("the daemon's listener answered {landed}");
    }
    Ok(())
}

// Covers: `/mcp login` is refused during a model turn, whose keys would
// miss its prompt. A server whose 401 points at OAuth metadata shows as
// needing a sign-in in `/mcp`, and nothing signs it in by itself: no client is
// registered and no authorization asked for until `/mcp login` names it.
// That command shows the daemon's prompt, and once the browser comes back
// to the daemon's listener, the session lists the server connected.
// Owner: interactive TUI as a daemon client.
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let home = IsolatedHome::new()?;
    write_daemon_config(&home)?;
    let fake = FakeOAuthMcp::start(home.path())?;
    let existing = fs::read_to_string(&home.config_path)?;
    fs::write(
        &home.config_path,
        format!(
            "{existing}\n[mcp.servers.upsy]\ntransport = \"streamable_http\"\nurl = {:?}\n",
            fake.url()
        ),
    )?;
    let plan = RhoLaunchPlan::matrix(&runner.binary, &home, SCENARIO.size)
        .with_env("OPENAI_API_KEY", "sk-test-matrix")
        // A remote shell: the TUI shows the login's URL and opens no browser.
        .with_env("SSH_CONNECTION", "pty");
    let mut harness = PtyHarness::spawn_named(&plan, SCENARIO.id)?;
    harness.enable_timing(runner.record_timing);
    if let Some(root) = &runner.artifact_root {
        harness.set_artifact_writer(ArtifactWriter::new(root));
    }
    let result = (|| -> Result<()> {
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        // Its prompt would take the composer, which a turn's keys miss.
        harness.set_phase("refused_during_a_turn");
        harness.submit_text("fixture gated reply")?;
        harness.wait_for_text("reply waiting for release", STREAM)?;
        harness.submit_text("/mcp login upsy")?;
        harness.wait_for_text(
            "/mcp login is unavailable while a model turn is running",
            SETTLE,
        )?;
        super::release_fixture(&mut harness, ".rho-fixture-release-reply")?;
        harness.wait_for_text("reply completed after release", STREAM)?;

        harness.set_phase("needs_sign_in");
        harness.submit_text("/mcp")?;
        // The inventory once the server settled; the list reopens until then.
        harness.wait_for_text("1 problem", STARTUP)?;
        harness.inject_key(&Key::Down)?;
        harness.wait_for_text("`upsy` needs a sign-in", SETTLE)?;
        harness.wait_for_text("/mcp login upsy", SETTLE)?;
        harness.inject_key(&Key::Esc)?;
        harness.wait_for_text_gone("MCP servers", SETTLE)?;
        let seen = fake.kinds()?;
        ensure!(seen.is_empty(), "a sign-in started by itself: {seen:?}");

        harness.set_phase("sign_in");
        harness.submit_text("/mcp login upsy")?;
        harness.wait_for_text("MCP server upsy login pending", STARTUP)?;
        harness.wait_for_text("c copy  Esc cancel", SETTLE)?;
        // A remote shell opens no browser, and only this machine's can
        // reach the daemon's listener.
        harness.wait_for_text(
            "open it in a browser on this machine, or forward port",
            SETTLE,
        )?;
        approve(&harness.screen().contents())?;
        harness.wait_for_text("signed in to MCP server upsy", STARTUP)?;

        harness.set_phase("connected");
        harness.submit_text("/mcp")?;
        harness.wait_for_text("1 connected", SETTLE)?;
        harness.inject_key(&Key::Down)?;
        // Its tool, which only a connected server lists.
        harness.wait_for_text("remember", SETTLE)?;
        let seen = fake.kinds()?;
        ensure!(
            seen == ["register", "authorize"],
            "the sign-in went otherwise: {seen:?}"
        );
        harness.inject_key(&Key::Esc)?;
        let code = harness.quit_with_exit_command()?;
        ensure!(code == 0, "the session exited with code {code}");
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

//! Planning workflows through the real `rho` binary on the target it runs on.
#![cfg(unix)]

use std::{
    path::Path,
    process::{Command, Output, Stdio},
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

const CONFIG: &str = r#"[model]
provider = "xai"
model = "grok-fixture"
auth = "xai-oauth"

[behavior]
permission_mode = "bypass"
"#;

const COMMAND_WORKFLOW: &str = r#"def build(inputs):
    return workflow(name = "command", nodes = [
        agent(
            name = "inspect",
            agent = "reviewer",
            prompt = "inspect the workspace",
            access = "mutating",
            timeout_seconds = 600,
            max_output_bytes = 100000,
        ),
        command(
            name = "build",
            argv = ["/bin/sh", "-c", "true"],
            cwd = ".",
            timeout_seconds = 10,
            max_output_bytes = 100,
        ),
    ])

WORKFLOW = define(inputs = {}, build = build)
"#;

const AGENT_WORKFLOW: &str = r#"def build(inputs):
    return workflow(name = "agent-only", nodes = [
        agent(
            name = "inspect",
            agent = "reviewer",
            prompt = "inspect the workspace",
            access = "mutating",
            timeout_seconds = 600,
            max_output_bytes = 100000,
        ),
    ])

WORKFLOW = define(inputs = {}, build = build)
"#;

#[cfg(any(target_os = "linux", target_os = "android"))]
const CLAUDE_WORKFLOW: &str = r#"def build(inputs):
    return workflow(name = "claude", nodes = [
        agent(
            name = "inspect",
            agent = "claude-reader",
            prompt = "inspect the workspace",
            access = "mutating",
            timeout_seconds = 600,
            max_output_bytes = 100000,
        ),
    ])

WORKFLOW = define(inputs = {}, build = build)
"#;

/// The error a frozen command launch gives where the OS adapter cannot launch
/// from verified handles.
const UNSUPPORTED_LAUNCH: &str = "frozen workflow process execution is unavailable on this platform because the OS adapter cannot launch the executable, interpreter, and working directory from verified handles";

// Covers: `rho workflow plan` rejects a workflow with a command node before
// approval on a target without handle-based launch, with the launch's own
// error, and freezes it where commands launch; a workflow of in-process Rho
// agents plans on every target (#1736).
// Owner: workflow planning (CLI plan path on the real target).
#[test]
fn planning_rejects_command_nodes_only_where_they_cannot_launch() {
    let handle_launch = cfg!(any(target_os = "linux", target_os = "android"));
    let cases = [
        ("command.star", COMMAND_WORKFLOW, handle_launch),
        ("agent.star", AGENT_WORKFLOW, true),
    ];
    for (file, source, plans) in cases {
        let root = TempDir::new().unwrap();
        std::fs::write(root.path().join("config.toml"), CONFIG).unwrap();
        std::fs::write(root.path().join(file), source).unwrap();

        let output = plan(root.path(), file);

        let stderr = String::from_utf8_lossy(&output.stderr);
        if plans {
            assert!(output.status.success(), "{file}: {stderr}");
        } else {
            assert_eq!(
                (output.status.success(), stderr.as_ref()),
                (false, format!("Error: {UNSUPPORTED_LAUNCH}\n").as_str()),
                "{file}"
            );
        }
    }
}

/// Runs `rho workflow plan <file>` in `root`, whose `.rho` is its rho home.
fn plan(root: &Path, file: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rho"))
        .current_dir(root)
        .env("HOME", root)
        .env("RHO_HOME", root.join(".rho"))
        // The system's folders alone, without the developer's own programs.
        .env("PATH", "/usr/bin:/bin")
        // Keep credential probes off the developer's session bus as well as HOME.
        .env("XDG_RUNTIME_DIR", root)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("HERDR_ENV")
        .env_remove("HERDR_SOCKET_PATH")
        .env_remove("HERDR_PANE_ID")
        .stdin(Stdio::null())
        .arg("--config")
        .arg(root.join("config.toml"))
        .args(["workflow", "plan", file])
        .output()
        .unwrap()
}

// Covers: the planner worker starts no thread per core. Each one's memory
// arena counts against the worker's address-space limit, so with 64 cores or
// more every plan failed with "memory allocation of N bytes failed".
// The runtime starts its threads before the worker reads its request, so
// counting them then fails without the fix on a machine of any size.
// Owner: workflow planning (the worker process).
#[cfg(target_os = "linux")]
#[test]
fn the_planner_worker_runs_on_one_thread() {
    use std::io::Write as _;

    // More than a pipe holds, so writing it ends only once the worker reads.
    const SENT: usize = 1024 * 1024;

    let mut worker = Command::new(env!("CARGO_BIN_EXE_rho"))
        .arg("__workflow_planner_worker")
        .env_clear()
        .env("RHO_WORKFLOW_PLANNER_WORKER", "a".repeat(64))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut request = worker.stdin.take().unwrap();
    // A request of twice that size, so the worker waits for the rest.
    let sent = request
        .write_all(&(2 * SENT as u64).to_be_bytes())
        .and_then(|()| request.write_all(&vec![b' '; SENT]));
    let tasks = format!("/proc/{}/task", worker.id());
    let threads = std::fs::read_dir(tasks).map(Iterator::count);
    worker.kill().unwrap();
    worker.wait().unwrap();

    sent.unwrap();
    assert_eq!(threads.unwrap(), 1);
}

// Covers: a workflow whose agent runs on Claude Code plans with rho's own
// copy of the adapter when none is on the PATH, as a session finds it, and
// is refused without either.
// Owner: workflow planning (finding executables).
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn a_claude_code_agent_plans_with_rhos_own_adapter() {
    use std::os::unix::fs::PermissionsExt;

    let root = TempDir::new().unwrap();
    let write = |path: &str, contents: &str| {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        path
    };
    write("config.toml", CONFIG);
    write("claude.star", CLAUDE_WORKFLOW);
    write(
        ".rho/agents/claude-reader.md",
        "---\ndescription: reads\nruntime: claude-cli\ntools: [Read]\n---\nRead.\n",
    );

    let missing = plan(root.path(), "claude.star");
    let adapter = write(
        ".rho/runtimes/claude-agent-acp/bin/claude-agent-acp",
        "#!/bin/sh\n",
    );
    std::fs::set_permissions(adapter, std::fs::Permissions::from_mode(0o755)).unwrap();
    let installed = plan(root.path(), "claude.star");

    assert_eq!(
        (missing.status.success(), installed.status.success()),
        (false, true),
        "missing: {}\ninstalled: {}",
        String::from_utf8_lossy(&missing.stderr),
        String::from_utf8_lossy(&installed.stderr),
    );
}

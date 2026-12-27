use crate::cancellation::RunCancellation;
use crate::long_command::HandOver;
use crate::shell_process::{self, ProcessSupervisor, ShellArgs};
use crate::tool::*;
use rho_sdk::{ProcessEnvironment, ProcessExecution, ProcessInvocation, ProcessOutputLimits};
use std::time::Duration;
use tokio::process::Command;

/// The application bash tool. It runs commands unchanged; agent hosts use
/// [`crate::shell_tool`], which adds authorization and the optional RTK rewrite
/// configured through [`crate::ShellToolOptions::rtk`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Bash;

impl Bash {
    pub const fn new() -> Self {
        Self
    }
}

/// The spec, for commands that end in their call or go to the host after
/// `hand_over_after`.
pub(crate) fn spec(hand_over_after: Option<Duration>) -> ToolSpec {
    shell_process::shell_tool_spec(
        "bash",
        "Runs a bash command with `bash -lc`",
        "`mktemp` or `mktemp -d`, never to a fixed path such as `/tmp/out.md`",
        hand_over_after,
    )
}

impl Tool for Bash {
    fn spec(&self) -> ToolSpec {
        spec(/*hand_over_after*/ None)
    }

    fn call<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext,
        id: String,
    ) -> AppToolFuture<'a> {
        Box::pin(async move { self.call_with_updates(args, ctx, id, &mut |_| {}).await })
    }

    fn call_with_updates<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext,
        id: String,
        on_update: &'a mut (dyn FnMut(Vec<String>) + Send),
    ) -> AppToolFuture<'a> {
        Box::pin(async move {
            self.call_with_updates_and_cancellation(
                args,
                ctx,
                id,
                RunCancellation::default(),
                on_update,
            )
            .await
        })
    }

    fn call_with_updates_and_cancellation<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext,
        id: String,
        cancellation: RunCancellation,
        on_update: &'a mut (dyn FnMut(Vec<String>) + Send),
    ) -> AppToolFuture<'a> {
        Box::pin(async move {
            let args = ShellArgs::parse(args)?;
            let timeout = args.timeout()?;
            let execution = ProcessExecution::new(
                &ctx.cwd,
                ProcessInvocation::shell_from_path("bash", vec!["-lc".into()], &args.command),
                ProcessEnvironment::InheritAll,
                ProcessOutputLimits::new(ctx.max_output_bytes, timeout),
            );
            Ok(
                execute_process(execution, cancellation, on_update, /*hand_over*/ None)
                    .await?
                    .into_result(id),
            )
        })
    }
}

pub(super) async fn execute_process(
    execution: ProcessExecution,
    cancellation: RunCancellation,
    on_update: &mut (dyn FnMut(Vec<String>) + Send),
    hand_over: Option<HandOver>,
) -> Result<crate::Rendered<shell_process::ShellOutcome>, ToolError> {
    shell_process::run::<ProcessGroupGuard>(execution, "bash", cancellation, on_update, hand_over)
        .await
}

pub(crate) struct ProcessGroupGuard {
    pid: Option<u32>,
}

impl ProcessSupervisor for ProcessGroupGuard {
    fn prepare(command: &mut Command) {
        crate::process_session::start_new_session(command.as_std_mut());
    }

    fn attach(child: &tokio::process::Child) -> Result<Self, ToolError> {
        Ok(Self { pid: child.id() })
    }

    fn kill(&mut self) {
        kill_process_group(self.pid.take());
    }

    fn let_go(mut self) {
        self.pid = None;
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(unix)]
fn kill_process_group(pid: Option<u32>) {
    let Some(pid) = pid.and_then(|pid| i32::try_from(pid).ok()) else {
        return;
    };
    // A negative PID targets the process group created by `start_new_session`.
    let _ = unsafe { libc::kill(-pid, libc::SIGKILL) };
}

#[cfg(all(test, unix))]
mod tests {
    use serde_json::json;

    use super::*;

    fn test_context() -> ToolContext {
        ToolContext {
            cwd: std::env::temp_dir(),
            max_output_bytes: 12000,
        }
    }

    #[tokio::test]
    async fn command_receives_eof_on_stdin() {
        // `read -t` bounds a bad inherited stdin so the test fails fast, while the
        // tool timeout stays loose enough for slow `bash -lc` startup under CI load.
        // Null stdin should make `read` return EOF immediately (not the timeout path).
        let result = Bash::new()
            .call(
                json!({
                    "command": "if read -r -t 2 value; then printf 'input:%s' \"$value\"; elif [ $? -gt 128 ]; then printf 'timeout'; else printf 'eof'; fi",
                    "timeout_seconds": 30
                }),
                test_context(),
                "call_1".into(),
            )
            .await
            .expect("command should not wait for terminal input");

        assert!(
            !result.is_failure(),
            "command should complete on closed stdin: {}",
            result.content
        );
        assert!(
            result.content.contains("eof"),
            "expected eof marker in output: {}",
            result.content
        );
        assert!(
            !result.content.contains("timeout"),
            "read timed out waiting for stdin instead of seeing EOF: {}",
            result.content
        );
    }

    // Covers: an agent command can take the TUI's terminal foreground and stop rho.
    // Owner: bash tool child isolation.
    #[tokio::test]
    async fn command_cannot_reach_the_host_terminal() {
        // Whether or not the test runs under a terminal, the command has none
        // to open, and runs in a process group of its own, which a kill of
        // the group reaches without reaching the host.
        // SAFETY: `getpgrp` takes nothing and cannot fail.
        let host_group = unsafe { libc::getpgrp() };
        let script = format!(
            "python3 -c 'import os\ntry:\n open(\"/dev/tty\")\n print(\"has-tty\")\nexcept OSError:\n print(\"no-tty\")\nprint(\"host-group\" if os.getpgid(0) == {host_group} else \"own-group\")'"
        );
        let result = Bash::new()
            .call(
                json!({ "command": script }),
                test_context(),
                "call_1".into(),
            )
            .await
            .unwrap();

        assert!(!result.is_failure(), "command failed: {}", result.content);
        assert!(
            result.content.contains("no-tty") && result.content.contains("own-group"),
            "command can reach the host terminal: {}",
            result.content
        );
    }

    #[tokio::test]
    async fn returns_lossy_output_for_non_utf8_bytes() {
        let result = Bash::new()
            .call(
                json!({"command": "printf 'ok\\xff'"}),
                test_context(),
                "call_1".into(),
            )
            .await
            .unwrap();

        assert!(!result.is_failure());
        assert!(result.content.contains("ok\u{FFFD}"));
    }

    // Kills `pid` on drop. Waiting stays in the test body so Drop stays non-blocking.
    struct KillOnDrop(i32);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }

    #[tokio::test]
    async fn timeout_returns_when_an_escaped_process_holds_the_output_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let pid_path = dir.path().join("escaped.pid");
        // Use Python os.setsid rather than setsid(1): the binary is Linux-only and
        // missing on macOS CI, while Python is present on both runner images.
        // Keep the script on one Rust string so indentation inside the Python
        // block is not eaten by `\` line continuations.
        // The escaped child publishes its pid atomically, and the shell waits for
        // it before sleeping, so the pid exists whenever the tool call times out.
        let command = "python3 -c 'import os,time\nif os.fork()==0:\n os.setsid()\n f=open(\"escaped.tmp\",\"w\")\n f.write(str(os.getpid()))\n f.close()\n os.replace(\"escaped.tmp\",\"escaped.pid\")\n time.sleep(300)'; while [ ! -e escaped.pid ]; do sleep 0.01; done; sleep 300";

        let result = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            Bash::new().call(
                json!({
                    "command": command,
                    // Tripwire for Python to fork on loaded runners; the
                    // timeout cleanup is what this test exercises.
                    "timeout_seconds": 5
                }),
                ToolContext {
                    cwd: dir.path().to_path_buf(),
                    max_output_bytes: 12_000,
                },
                "call_1".into(),
            ),
        )
        .await
        .expect("timeout arm blocked on the escaped process");

        let pid = std::fs::read_to_string(&pid_path)
            .expect("the shell waited for the escaped child's pid")
            .parse()
            .unwrap();
        let _kill_escaped = KillOnDrop(pid);

        let err = result.unwrap_err();
        assert!(err.to_string().contains("timed out after 5s"));
    }

    #[tokio::test]
    async fn inherit_except_scrubs_named_credentials_from_child_env() {
        const CREDENTIAL_VAR: &str = "RHO_TEST_PROVIDER_API_KEY";
        const MARKER_VAR: &str = "RHO_TEST_SAFE_ENV_MARKER";

        // Child-only overrides: do not mutate the test process environment.
        let mut command = tokio::process::Command::new("bash");
        command
            .args([
                "-lc",
                &format!(
                    "printf 'credential=%s;marker=%s' \"${{{CREDENTIAL_VAR}-}}\" \"${{{MARKER_VAR}-}}\""
                ),
            ])
            .env(CREDENTIAL_VAR, "secret-should-not-leak")
            .env(MARKER_VAR, "keep-me")
            .kill_on_drop(true);
        crate::apply_process_environment(
            &mut command,
            &ProcessEnvironment::inherit_except([CREDENTIAL_VAR]),
        )
        .expect("inherit_except must apply");

        let output = command.output().await.expect("scrubbed command should run");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "command should succeed: status={} stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            stdout, "credential=;marker=keep-me",
            "credential must be absent while non-sensitive vars remain"
        );
    }
}

#[cfg(all(test, unix))]
#[path = "bash_output_tests.rs"]
mod output_tests;

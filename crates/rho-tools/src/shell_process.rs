//! Shared shell-tool process runner.
//!
//! Platform tools supply only process-supervision policy (Unix process groups
//! versus Windows job objects). Argument shapes, stream collection, the run
//! loop, and result formatting live here so bash and PowerShell cannot drift.

use crate::cancellation::RunCancellation;
use crate::long_command::{
    split_still_running, still_running_line, CommandTree, HandOver, HandOverReason, LongCommand,
    LongCommandOutput, RecentReads,
};
use crate::long_text::{most_start, streams_within, LongText};
use crate::process_env::apply_process_environment;
use crate::process_stream::{read_pipe, StreamKind, StreamTail, FINAL_OUTPUT_GRACE};
use crate::shell_command_hooks;
use crate::tool::{ToolError, ToolSpec};
use rho_sdk::{
    tool::ProcessResult, ExecutableSelection, ProcessEnvironment, ProcessExecution,
    ProcessInvocation, ProcessOutputLimits,
};
use serde::Deserialize;
use std::{ffi::OsString, process::Stdio, time::Duration, time::Instant};
use tokio::process::Command;

const UPDATE_INTERVAL: Duration = Duration::from_millis(50);

/// Child environment variable carrying the parent process `PATH` into login shells.
pub const PARENT_PATH_VAR: &str = "RHO_PARENT_PATH";

/// Wraps a script for `bash -l` so login init cannot drop parent `PATH` entries.
///
/// `/etc/profile` on Debian resets `PATH` (macOS `path_helper` reorders it) before
/// user dotfiles run, so anything the launching shell added outside the login
/// chain (mise, nix, direnv, nvm) disappears inside `bash -lc`. The wrapper
/// re-prepends [`PARENT_PATH_VAR`] after login init; callers set that variable
/// from [`parent_path_for`] so environment policy still decides whether the child
/// sees the parent `PATH` at all. When the variable is unset the script leaves
/// `PATH` untouched. The prefix stays on the first line so bash error line numbers
/// still match the caller's command.
///
/// For daemon session commands, `RHO_PARENT_HOME` and `RHO_PARENT_RUNTIME_DIR`
/// together restore the serving daemon's routing after login initialization.
/// The wrapper consumes both before the caller's command runs.
pub fn login_shell_script(command: &str) -> String {
    // Session commands also carry the serving daemon's paths past login
    // files that set their own RHO_HOME. Keep path values out of argv.
    let restore_daemon = concat!(
        r#"if [[ -n "${RHO_PARENT_HOME-}" && -n "${RHO_PARENT_RUNTIME_DIR+x}" ]]; then "#,
        // Bash's nocasematch applies to [[ == ]], not to test.
        r#"builtin test "${RHO_HOME-}" = "$RHO_PARENT_HOME" || RHO_HOME="$RHO_PARENT_HOME" || exit 1; "#,
        r#"builtin test -n "${RHO_DAEMON_RUNTIME_DIR+x}" && "#,
        r#"builtin test "${RHO_DAEMON_RUNTIME_DIR-}" = "$RHO_PARENT_RUNTIME_DIR" || "#,
        r#"RHO_DAEMON_RUNTIME_DIR="$RHO_PARENT_RUNTIME_DIR" || exit 1; "#,
        "export RHO_HOME RHO_DAEMON_RUNTIME_DIR; ",
        "unset RHO_PARENT_HOME RHO_PARENT_RUNTIME_DIR; fi;",
    );
    format!("export PATH=\"${{{PARENT_PATH_VAR}:+${PARENT_PATH_VAR}:}}$PATH\"; {restore_daemon} {command}")
}

/// Returns the parent `PATH` when `environment` lets the child inherit it,
/// or the `PATH` an explicit environment sets.
///
/// `Empty` and `InheritListed` without `PATH` deliberately hide the parent path,
/// so re-exporting it through [`PARENT_PATH_VAR`] would bypass that policy.
pub fn parent_path_for(environment: &ProcessEnvironment) -> Option<OsString> {
    let inherits_path = match environment {
        // A login shell's init may reset `PATH`; the explicit one, such as a
        // daemon client's, is re-prepended as the parent's would be.
        ProcessEnvironment::Explicit { variables } => return variables.get("PATH").map(Into::into),
        ProcessEnvironment::Empty => false,
        ProcessEnvironment::InheritAll => true,
        ProcessEnvironment::InheritExcept { variable_names } => {
            !variable_names.iter().any(|name| name == "PATH")
        }
        ProcessEnvironment::InheritListed { variable_names } => {
            variable_names.iter().any(|name| name == "PATH")
        }
        _ => false,
    };
    inherits_path.then(|| std::env::var_os("PATH")).flatten()
}

/// Spec for a shell tool whose `launch` clause names how the command runs
/// and whose `scratch` clause how its commands make a temp file rather
/// than write a fixed path. A command goes to the host after
/// `hand_over_after`, or never. Execution rules shared by every shell live
/// here with [`ShellArgs`].
pub(crate) fn shell_tool_spec(
    name: &str,
    launch: &str,
    scratch: &str,
    hand_over_after: Option<Duration>,
) -> ToolSpec {
    let duration = match hand_over_after {
        None => "The call blocks until the command exits; there is no timeout unless `timeout_seconds` is set, and a timeout kills the whole process tree.".to_owned(),
        Some(after) => format!(
            "After {} a command goes on as a `process` task: the call returns the output so far and a `process_id`, and you hear when it ends. `timeout_seconds` kills the whole process tree.",
            crate::long_command::in_words(after)
        ),
    };
    let mut spec = ToolSpec {
        name: name.into(),
        description: format!(
            "{launch} in the session working directory and returns stdout, stderr, and the exit code when nonzero. \
Each call is a fresh process: `cd`, variables, and other shell state do not carry over to the next call. \
{duration} \
Write scratch files with {scratch}, which another session can overwrite. \
Output beyond the tool-output limit loses its middle."
        ),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "Command text to run."},
                "timeout_seconds": {"type": "integer", "minimum": 1, "description": "Kill the command after this many seconds. Omit for no limit."}
            },
            "required": ["command"]
        }),
    };
    if hand_over_after.is_some() {
        spec.input_schema["properties"]["title"] = serde_json::json!({
            "type": "string", "description": "Short name if backgrounded"
        });
    }
    spec
}

/// Arguments accepted by the application shell tools.
#[derive(Deserialize)]
pub(crate) struct ShellArgs {
    pub command: String,
    pub title: Option<String>,
    pub timeout_seconds: Option<u64>,
}

impl ShellArgs {
    pub(crate) fn parse(args: serde_json::Value) -> Result<Self, ToolError> {
        Ok(serde_json::from_value(args)?)
    }

    /// Returns the optional run timeout.
    ///
    /// `None` means no timeout. `Some(0)` is rejected so the app shell tools and
    /// the SDK adapter share one guard instead of spawning and immediately timing out.
    pub(crate) fn timeout(&self) -> Result<Option<Duration>, ToolError> {
        match self.timeout_seconds {
            None => Ok(None),
            Some(0) => Err(ToolError::Message(
                "timeout_seconds must be greater than zero".into(),
            )),
            Some(seconds) => Ok(Some(Duration::from_secs(seconds))),
        }
    }
}

/// Platform-specific child supervision (process groups, job objects).
///
/// `run` calls [`Self::kill`] on completion, cancellation, and timeout. Drop
/// implementations typically call `kill` again, so implementors must make
/// `kill` idempotent and safe under repeated invocation. `kill` must terminate
/// the full supervised tree (process group or job object), not only the direct
/// child, so background descendants cannot outlive the tool call.
pub(crate) trait ProcessSupervisor: Sized {
    fn prepare(command: &mut Command);

    fn attach(child: &tokio::process::Child) -> Result<Self, ToolError>;

    fn kill(&mut self);

    /// Gives the tree away without killing it.
    fn let_go(self) -> CommandTree;
}

/// What a shell call returned with: its command's end, or that it goes on in
/// the background. Retained stdout and stderr share the tool's
/// `max_output_bytes`; `truncated` reports dropped bytes.
///
/// `process` is the view lifecycle hooks read instead of parsing the
/// model-facing text. It adds the tail of each stream past the budget, so it is
/// not part of the script-facing structured content.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct ShellOutcome {
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    /// Process exit code; `None` when a signal terminated the command or it
    /// still runs.
    pub(crate) exit_code: Option<i32>,
    pub(crate) truncated: bool,
    pub(crate) wall_time_ms: u64,
    /// Set when the command goes on as a background process.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub(crate) still_running: Option<StillRunning>,
    /// `None` while the command still runs: hooks are told of an exit.
    #[serde(skip)]
    pub(crate) process: Option<ProcessResult>,
}

/// The background process a command goes on as.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub(crate) struct StillRunning {
    pub(crate) state: RunningState,
    pub(crate) process_id: String,
}

/// The state `process` gives a process that runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RunningState {
    Running,
}

/// How the text of a command that ran out of time starts.
pub(crate) const TIMED_OUT: &str = "command timed out";

/// Dropped output kept per stream: enough for the end the model reads, and to
/// fill one hook payload field ([`ShellOutcome::process`]) at its default bound.
fn stream_tail(max_output_bytes: usize) -> StreamTail {
    StreamTail::new(max_output_bytes.max(rho_sdk::hooks::DEFAULT_MAX_FIELD_BYTES))
}

/// Stands where output was left out. Nothing keeps a finished command's output.
fn left_out_note(bytes: usize) -> String {
    format!(
        "[{bytes} bytes left out here; to read them, write the output to a file and read a range]"
    )
}

/// Spawns `execution`, supervises it with `S`, and streams output updates.
/// With `hand_over`, a command that takes longer goes on at its host, and the
/// result says so.
pub(crate) async fn run<S: ProcessSupervisor>(
    execution: ProcessExecution,
    tool_name: &str,
    cancellation: RunCancellation,
    on_update: &mut (dyn FnMut(Vec<String>) + Send),
    hand_over: Option<HandOver>,
) -> Result<crate::Rendered<ShellOutcome>, ToolError> {
    let command = build_command(&execution, tool_name)?;
    let limits = execution.output_limits();
    run_command::<S>(command, &limits, cancellation, on_update, hand_over).await
}

/// [`run`] for a command that is ready to start, with its streams piped.
pub(crate) async fn run_command<S: ProcessSupervisor>(
    mut command: Command,
    limits: &ProcessOutputLimits,
    cancellation: RunCancellation,
    on_update: &mut (dyn FnMut(Vec<String>) + Send),
    hand_over: Option<HandOver>,
) -> Result<crate::Rendered<ShellOutcome>, ToolError> {
    S::prepare(&mut command);
    let mut child = crate::niceness::spawn(&mut command)?;
    let mut supervisor = match S::attach(&child) {
        Ok(supervisor) => supervisor,
        Err(error) => {
            // Windows children are still suspended if job assignment fails.
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(error);
        }
    };

    let start = Instant::now();
    let max_output_bytes = limits.max_output_bytes();
    let timeout = limits.timeout();
    let mut hand_over = hand_over;
    let mut transfer = Box::pin(HandOver::when(hand_over.as_ref(), timeout));
    let mut streams = StreamSession::attach(&mut child, max_output_bytes);
    if hand_over.is_some() {
        streams.recent = Some(RecentReads::new(max_output_bytes));
    }
    let mut timeout_sleep = Box::pin(tokio::time::sleep(timeout.unwrap_or(Duration::MAX)));
    let mut update_tick = tokio::time::interval(UPDATE_INTERVAL);
    update_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    update_tick.tick().await;

    let status = loop {
        tokio::select! {
            () = cancellation.cancelled() => {
                drop(transfer);
                supervisor.kill();
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(ToolError::Cancelled);
            }
            status = child.wait() => break Some(status?),
            chunk = streams.recv(), if streams.output_open => {
                streams.apply_chunk(chunk);
            }
            _ = update_tick.tick() => {
                if streams.dirty {
                    streams.dirty = false;
                    on_update(vec![running_content(&streams.stdout, &streams.stderr)]);
                }
            }
            reason = &mut transfer, if hand_over.is_some() => {
                // A command that has just ended, or was just cancelled, is
                // told as that.
                if let Some(status) = child.try_wait()? {
                    break Some(status);
                }
                if cancellation.is_cancelled() {
                    hand_over = None;
                    continue;
                }
                let deadline = timeout.map(|_| timeout_sleep.deadline());
                if deadline.is_some_and(|at| at <= tokio::time::Instant::now()) {
                    break None;
                }
                let Some(HandOver { rule, command, title, after }) = hand_over.take() else {
                    continue;
                };
                // The host needs these same notes with the eventual completion.
                // Keep ownership until the callback returns, counting the wait
                // against the command's timeout.
                let notes = if let Some(after) = after {
                    let result = crate::CommandResult::handed_over(streams.retained_bytes);
                    tokio::select! {
                        biased;
                        () = cancellation.cancelled() => {
                            supervisor.kill();
                            let _ = child.kill().await;
                            return Err(ToolError::Cancelled);
                        }
                        _ = &mut timeout_sleep, if timeout.is_some() => break None,
                        notes = shell_command_hooks::notes(after.as_ref(), result, max_output_bytes) => notes,
                    }
                } else {
                    None
                };
                // The callback itself may have used the last of the budget.
                if deadline.is_some_and(|at| at <= tokio::time::Instant::now()) {
                    break None;
                }
                // Nothing awaits from here on: the command has one owner.
                let (output, reads) = streams.hand_over();
                let command = LongCommand {
                    command,
                    title,
                    child,
                    #[cfg(windows)]
                    job: supervisor.let_go(),
                    started: start,
                    deadline,
                    timeout: deadline.map(|at| at.saturating_duration_since(tokio::time::Instant::now())),
                    output: reads,
                    note: notes.clone(),
                };
                #[cfg(unix)]
                supervisor.let_go();
                let process_id = rule.host.take_over(command);
                let run = still_running_result(
                    &output,
                    process_id,
                    reason,
                    start.elapsed(),
                    max_output_bytes,
                )?;
                return Ok(run.map_text(|text| shell_command_hooks::on_top(notes, text, max_output_bytes)));
            }
            _ = &mut timeout_sleep, if timeout.is_some() => break None,
        }
    };

    drop(transfer);
    supervisor.kill();
    if status.is_none() {
        let _ = child.kill().await;
    }
    let output = streams.finish().await;
    let Some(status) = status else {
        return Err(timeout_error(
            &LongText::captured(&output.stdout, &output.stdout_tail),
            &LongText::captured(&output.stderr, &output.stderr_tail),
            timeout.unwrap_or_default(),
            max_output_bytes,
        ));
    };
    let elapsed = start.elapsed();
    let process = ProcessResult::new(
        status.code(),
        joined(&output.stdout, &output.stdout_tail),
        joined(&output.stderr, &output.stderr_tail),
    )
    .with_truncated(output.stdout_tail.lost() + output.stderr_tail.lost() > 0);
    let outcome = ShellOutcome {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        exit_code: status.code(),
        truncated: output.truncated,
        wall_time_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        still_running: None,
        process: Some(process),
    };
    let room = crate::rendered::text_room(max_output_bytes, &outcome).map_err(encode_error)?;
    let result = finished_result(
        status,
        &LongText::captured(&output.stdout, &output.stdout_tail),
        &LongText::captured(&output.stderr, &output.stderr_tail),
        elapsed,
        room,
    );
    Ok(crate::Rendered::new(result, outcome).failed_if(!status.success()))
}

fn encode_error(error: serde_json::Error) -> ToolError {
    ToolError::Message(format!("could not encode the result: {error}"))
}

/// The result of a command that goes on as `process_id`, with its output so
/// far.
fn still_running_result(
    output: &CollectedOutput,
    process_id: String,
    reason: HandOverReason,
    elapsed: Duration,
    max_output_bytes: usize,
) -> Result<crate::Rendered<ShellOutcome>, ToolError> {
    let text = shell_output_within(
        &so_far(&output.stdout, &output.stdout_tail),
        &so_far(&output.stderr, &output.stderr_tail),
        ShellFooter::StillRunning {
            reason,
            elapsed,
            process_id: &process_id,
        },
        max_output_bytes,
    );
    let mut outcome = ShellOutcome {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        exit_code: None,
        truncated: output.truncated,
        wall_time_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        still_running: Some(StillRunning {
            state: RunningState::Running,
            process_id,
        }),
        process: None,
    };
    if crate::json_len(&outcome).map_err(encode_error)? > max_output_bytes {
        // Too long to keep whole. The text has the output, so a script loses
        // that rather than what the command became.
        outcome.stdout.clear();
        outcome.stderr.clear();
        outcome.truncated = true;
    }
    Ok(crate::Rendered::new(text, outcome))
}

/// The text of a stream that may go on in the middle of a character.
fn so_far(head: &[u8], tail: &StreamTail) -> LongText {
    let last = if tail.bytes().is_empty() {
        head
    } else {
        tail.bytes()
    };
    LongText::captured(head, tail).without_partial_end(last)
}

/// A stream's retained start followed by its kept tail. They are contiguous
/// unless the tail reports lost bytes, so one decode keeps characters whole.
fn joined(head: &[u8], tail: &StreamTail) -> String {
    String::from_utf8_lossy(&[head, tail.bytes()].concat()).into_owned()
}

/// A command for `executable` as the child will find it: on the `PATH` its
/// environment gives it, found here so std can start it with `posix_spawn`
/// rather than fork ([`crate::process_session::program_on_path`]).
pub fn program_command(executable: &std::path::Path, execution: &ProcessExecution) -> Command {
    #[cfg(unix)]
    {
        let path = crate::process_env::process_variable(execution.environment(), "PATH");
        let found = crate::process_session::program_on_path(
            executable.as_os_str(),
            path.as_deref(),
            execution.working_directory(),
        );
        if let Some(found) = found {
            use std::os::unix::process::CommandExt;
            let mut command = Command::new(found);
            command.as_std_mut().arg0(executable);
            return command;
        }
    }
    #[cfg(not(unix))]
    let _ = execution;
    Command::new(executable)
}

fn build_command(execution: &ProcessExecution, tool_name: &str) -> Result<Command, ToolError> {
    let ProcessInvocation::Shell {
        executable,
        selection: ExecutableSelection::SearchPath,
        arguments,
        command: shell_script,
    } = execution.invocation()
    else {
        return Err(ToolError::Message(format!(
            "{tool_name} received an unsupported process plan"
        )));
    };
    let mut command = program_command(executable, execution);
    let login_bash = executable == "bash" && arguments.iter().any(|arg| arg == "-lc");
    let script = if login_bash {
        login_shell_script(shell_script)
    } else {
        shell_script.clone()
    };
    command
        .args(arguments)
        .arg(script)
        .current_dir(execution.working_directory())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_process_environment(&mut command, execution.environment()).map_err(ToolError::Message)?;
    if login_bash {
        if let Some(path) = parent_path_for(execution.environment()) {
            command.env(PARENT_PATH_VAR, path);
        }
    }
    Ok(command)
}

/// In-flight chunk queue bound. Keeps producer backpressure without allowing
/// unbounded allocation between the OS pipes and the retained output budget.
const CHUNK_CHANNEL_CAPACITY: usize = 32;

/// Collects child stdout/stderr and owns reader teardown.
///
/// Retained stdout+stderr share `max_output_bytes`, but a stream that starts
/// after the other used it up still keeps the start a result can show
/// ([`most_start`]). Readers keep draining
/// the pipes after that budget is full so a noisy command cannot exhaust memory
/// before timeout or completion. `finish` is the only graceful shutdown path;
/// it returns with everything the command wrote.
/// Drop aborts any still-running readers so cancel/error returns cannot leak
/// tasks behind a live pipe writer.
struct StreamSession {
    chunk_rx: tokio::sync::mpsc::Receiver<(StreamKind, Vec<u8>)>,
    readers: Vec<tokio::task::JoinHandle<()>>,
    /// Has the readers take what their pipes hold, then end.
    last_read: RunCancellation,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// Last bytes past the retained budget.
    stdout_tail: StreamTail,
    stderr_tail: StreamTail,
    /// The newest reads, kept only for a command that may be handed over.
    recent: Option<RecentReads>,
    retained_bytes: usize,
    max_output_bytes: usize,
    /// Set once any output byte was dropped for the retained budget.
    truncated: bool,
    output_open: bool,
    dirty: bool,
}

struct CollectedOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stdout_tail: StreamTail,
    stderr_tail: StreamTail,
    truncated: bool,
}

impl StreamSession {
    fn attach(child: &mut tokio::process::Child, max_output_bytes: usize) -> Self {
        let (chunk_tx, chunk_rx) = tokio::sync::mpsc::channel(CHUNK_CHANNEL_CAPACITY);
        let last_read = RunCancellation::new();
        let mut readers = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            readers.push(tokio::spawn(read_pipe(
                StreamKind::Stdout,
                stdout,
                chunk_tx.clone(),
                last_read.clone(),
            )));
        }
        if let Some(stderr) = child.stderr.take() {
            readers.push(tokio::spawn(read_pipe(
                StreamKind::Stderr,
                stderr,
                chunk_tx,
                last_read.clone(),
            )));
        }
        Self {
            chunk_rx,
            readers,
            last_read,
            stdout: Vec::new(),
            stderr: Vec::new(),
            stdout_tail: stream_tail(max_output_bytes),
            stderr_tail: stream_tail(max_output_bytes),
            recent: None,
            retained_bytes: 0,
            max_output_bytes: max_output_bytes.max(1),
            truncated: false,
            output_open: true,
            dirty: false,
        }
    }

    fn recv(&mut self) -> impl std::future::Future<Output = Option<(StreamKind, Vec<u8>)>> + '_ {
        self.chunk_rx.recv()
    }

    fn apply_chunk(&mut self, chunk: Option<(StreamKind, Vec<u8>)>) {
        match chunk {
            Some((kind, bytes)) => {
                if let Some(recent) = &mut self.recent {
                    recent.push(kind, &bytes);
                }
                let remaining = self.max_output_bytes.saturating_sub(self.retained_bytes);
                let (retained, tail) = match kind {
                    StreamKind::Stdout => (&mut self.stdout, &mut self.stdout_tail),
                    StreamKind::Stderr => (&mut self.stderr, &mut self.stderr_tail),
                };
                let start = most_start(self.max_output_bytes).saturating_sub(retained.len());
                let take = bytes.len().min(remaining.max(start));
                self.truncated |= take < bytes.len();
                tail.push(&bytes[take..]);
                if take > 0 {
                    retained.extend_from_slice(&bytes[..take]);
                    self.retained_bytes += take;
                    self.dirty = true;
                }
            }
            None => self.output_open = false,
        }
    }

    async fn finish(mut self) -> CollectedOutput {
        let drain = async {
            while let Some(chunk) = self.chunk_rx.recv().await {
                self.apply_chunk(Some(chunk));
            }
        };
        let _ = tokio::time::timeout(FINAL_OUTPUT_GRACE, drain).await;
        // Something still holds a pipe open, or the readers got no turn yet.
        // No deadline here: each reader ends by itself now, once it runs.
        self.last_read.cancel();
        while let Some(chunk) = self.chunk_rx.recv().await {
            self.apply_chunk(Some(chunk));
        }
        self.collected()
    }

    /// Gives up the output: what was read as the result shows it, and as the
    /// command's next owner takes it, with the reads that follow. The readers
    /// go on.
    fn hand_over(mut self) -> (CollectedOutput, LongCommandOutput) {
        self.readers.clear();
        let (_, closed) = tokio::sync::mpsc::channel(1);
        let rest = std::mem::replace(&mut self.chunk_rx, closed);
        let recent = self.recent.take().unwrap_or_default();
        (self.collected(), recent.followed_by(rest))
    }

    fn collected(&mut self) -> CollectedOutput {
        CollectedOutput {
            stdout: std::mem::take(&mut self.stdout),
            stderr: std::mem::take(&mut self.stderr),
            stdout_tail: std::mem::take(&mut self.stdout_tail),
            stderr_tail: std::mem::take(&mut self.stderr_tail),
            truncated: self.truncated,
        }
    }

    fn abort_readers(&mut self) {
        for handle in self.readers.drain(..) {
            handle.abort();
        }
    }
}

impl Drop for StreamSession {
    fn drop(&mut self) {
        self.abort_readers();
    }
}

fn running_content(stdout: &[u8], stderr: &[u8]) -> String {
    format_shell_output(
        &String::from_utf8_lossy(stdout),
        &String::from_utf8_lossy(stderr),
        ShellFooter::Running,
    )
}

fn finished_result(
    status: std::process::ExitStatus,
    stdout: &LongText,
    stderr: &LongText,
    elapsed: Duration,
    max_output_bytes: usize,
) -> String {
    let exit_code = status
        .code()
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| "signal".into());
    finished_content(
        (!status.success()).then_some(exit_code.as_str()),
        stdout,
        stderr,
        elapsed,
        max_output_bytes,
    )
}

/// The model-facing text of a finished command. `exit` is the exit code or
/// signal of a command that did not succeed.
pub(crate) fn finished_content(
    exit: Option<&str>,
    stdout: &LongText,
    stderr: &LongText,
    elapsed: Duration,
    max_output_bytes: usize,
) -> String {
    shell_output_within(
        stdout,
        stderr,
        ShellFooter::Finished { elapsed, exit },
        max_output_bytes,
    )
}

pub(crate) fn timeout_error(
    stdout: &LongText,
    stderr: &LongText,
    timeout: Duration,
    max_output_bytes: usize,
) -> ToolError {
    let notice = format!("{TIMED_OUT} after {}s", timeout.as_secs());
    if stdout.is_empty() && stderr.is_empty() {
        return ToolError::Message(notice);
    }
    let room = max_output_bytes.saturating_sub(notice.len() + "\n\n".len());
    let streams = shell_output_within(stdout, stderr, ShellFooter::None, room);
    ToolError::Message(format!("{notice}\n\n{streams}"))
}

/// [`format_shell_output`] in at most `max` bytes. Only the streams are cut, as
/// [`streams_within`] does; labels and footer always stay.
fn shell_output_within(
    stdout: &LongText,
    stderr: &LongText,
    footer: ShellFooter<'_>,
    max: usize,
) -> String {
    let note = |bytes| {
        match footer {
        ShellFooter::StillRunning { .. } => format!(
            "[{bytes} bytes left out here; polling the process from cursor 0 reads the newest it keeps]"
        ),
        ShellFooter::None | ShellFooter::Running | ShellFooter::Finished { .. } => {
            left_out_note(bytes)
        }
    }
    };
    let filler = |stream: &LongText| if stream.is_empty() { "" } else { "x" };
    let (out, err) = (filler(stdout), filler(stderr));
    let envelope = format_shell_output(out, err, footer).len() - out.len() - err.len();
    let room = max.saturating_sub(envelope);
    let (stdout, stderr) = streams_within(stdout, stderr, room, note);
    format_shell_output(&stdout, &stderr, footer)
}

#[derive(Clone, Copy)]
enum ShellFooter<'a> {
    None,
    Running,
    Finished {
        elapsed: Duration,
        exit: Option<&'a str>,
    },
    /// The command goes on as `process_id`.
    StillRunning {
        reason: HandOverReason,
        elapsed: Duration,
        process_id: &'a str,
    },
}

fn format_elapsed(elapsed: Duration) -> String {
    format!("{:.1}s", elapsed.as_secs_f64())
}

fn format_shell_output(stdout: &str, stderr: &str, footer: ShellFooter<'_>) -> String {
    let mut sections = Vec::new();
    if !stdout.is_empty() {
        sections.push(format!("stdout:\n{stdout}"));
    }
    if !stderr.is_empty() {
        sections.push(format!("stderr:\n{stderr}"));
    }
    match footer {
        ShellFooter::None => {}
        ShellFooter::Running => sections.push("time: running".into()),
        ShellFooter::Finished {
            elapsed,
            exit: None,
        } => {
            sections.push(format!("time: {}", format_elapsed(elapsed)));
        }
        ShellFooter::Finished {
            elapsed,
            exit: Some(code),
        } => sections.push(format!(
            "time: {}  exit code: {code}",
            format_elapsed(elapsed)
        )),
        ShellFooter::StillRunning {
            reason,
            elapsed,
            process_id,
        } => {
            sections.push(still_running_line(reason, elapsed, process_id));
        }
    }
    sections.join("\n\n")
}

/// Structured view of the shell tool's stable output envelope.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ShellContent {
    pub notice: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i64>,
    /// Non-numeric exit token (for example `signal`) when no exit code is present.
    pub exit_status: Option<String>,
    /// How long the command ran, or had run when it went to the background.
    pub duration_ms: Option<u64>,
    /// The command had not ended: this is its progress, or, with a
    /// `duration_ms`, the result of a call that left it running.
    pub running: bool,
}

/// Parse output produced by this module into presentation fields.
pub fn parse_shell_content(content: &str) -> ShellContent {
    let mut parsed = ShellContent::default();
    if content.trim().is_empty() {
        return parsed;
    }

    // Model-only notes, including the structured data warning, hide the stream labels.
    let content = shell_command_hooks::without_notes(content);
    if let Some((output, after)) = split_still_running(content) {
        parsed.running = true;
        parsed.duration_ms = u64::try_from(after.as_millis()).ok();
        apply_shell_body(&mut parsed, output);
        return parsed;
    }
    let (notice, rest) = split_shell_notice(content);
    parsed.notice = notice;

    let (body, footer) = split_shell_footer(rest);
    apply_shell_footer(&mut parsed, footer);
    apply_shell_body(&mut parsed, body);
    parsed
}

fn split_shell_notice(content: &str) -> (Option<String>, &str) {
    if content.starts_with("stdout:\n")
        || content.starts_with("stderr:\n")
        || content.starts_with("exit code:")
        || content.starts_with("time:")
    {
        return (None, content);
    }
    if let Some((notice, _)) = content
        .split_once("\n\nstdout:\n")
        .or_else(|| content.split_once("\n\nstderr:\n"))
        .or_else(|| content.split_once("\n\nexit code:"))
    {
        return (Some(notice.to_string()), &content[notice.len() + 2..]);
    }
    if content.starts_with(TIMED_OUT) {
        if let Some((notice, rest)) = content.split_once("\n\n") {
            return (Some(notice.to_string()), rest);
        }
        return (Some(content.trim().to_string()), "");
    }
    (None, content)
}

fn split_shell_footer(rest: &str) -> (&str, Option<&str>) {
    if let Some((body, footer)) = rest.rsplit_once("\n\ntime:") {
        return (body, Some(footer.trim()));
    }
    if let Some((body, _)) = rest.rsplit_once("\n\nexit code:") {
        return (body, Some(&rest[body.len() + 2..]));
    }
    if let Some(footer) = rest.strip_prefix("time:") {
        return ("", Some(footer.trim()));
    }
    if rest.starts_with("exit code:") {
        return ("", Some(rest));
    }
    (rest, None)
}

fn apply_shell_footer(parsed: &mut ShellContent, footer: Option<&str>) {
    let Some(footer) = footer else {
        return;
    };
    if footer.starts_with("running") || footer == "time: running" {
        parsed.running = true;
        return;
    }
    let footer = footer.strip_prefix("time:").unwrap_or(footer).trim();
    parsed.duration_ms = footer
        .split_whitespace()
        .next()
        .and_then(|token| token.strip_suffix('s'))
        .and_then(|seconds| seconds.parse::<f64>().ok())
        .map(|seconds| (seconds * 1000.0).round() as u64);
    if let Some(raw) = footer
        .strip_prefix("exit code:")
        .or_else(|| footer.split("exit code:").nth(1))
        .map(str::trim)
        .filter(|code| !code.is_empty())
    {
        if let Ok(code) = raw.parse::<i64>() {
            parsed.exit_code = Some(code);
        } else {
            parsed.exit_status = Some(raw.to_string());
        }
    }
}

/// Splits `body` at its last `stderr:` label, as stdout may print one too.
/// Text without labels is stdout.
fn apply_shell_body(parsed: &mut ShellContent, body: &str) {
    let (stdout, stderr) = match body.strip_prefix("stderr:\n") {
        Some(stderr) => ("", stderr),
        None => {
            let body = body.strip_prefix("stdout:\n").unwrap_or(body);
            body.rsplit_once("\n\nstderr:\n").unwrap_or((body, ""))
        }
    };
    parsed.stdout = stdout.trim_end().to_string();
    parsed.stderr = stderr.trim_end().to_string();
}

#[cfg(test)]
#[path = "shell_process_tests.rs"]
mod tests;

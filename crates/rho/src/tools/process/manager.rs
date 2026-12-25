use super::{
    platform::ProcessTree,
    supervisor::supervise,
    types::{terminal, KeepWarm, ProcessLimits},
    Chunk, ProcessRole, Snapshot, State,
};
use rho_sdk::{ProcessExecution, ProcessInvocation, ProcessOutputLimits};
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, Notify};
use uuid::Uuid;

pub(super) type SharedRecord = Arc<Mutex<Record>>;
#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
pub(super) struct RetainedChunk {
    pub(super) chunk: Chunk,
    pub(super) byte_cost: usize,
}
pub(super) struct Record {
    pub(super) id: String,
    pub(super) command: String,
    pub(super) state: State,
    pub(super) started: Instant,
    pub(super) completed: Option<Instant>,
    pub(super) last_output_at: Option<Instant>,
    pub(super) chunks: VecDeque<RetainedChunk>,
    pub(super) bytes: usize,
    pub(super) next: u64,
    pub(super) exit_code: Option<i32>,
    /// The signal that ended it, on Unix.
    pub(super) signal: Option<i32>,
    pub(super) detail: Option<String>,
    pub(super) stop: Option<mpsc::UnboundedSender<Duration>>,
    /// The agent, a person or a host asked for its stop, not the shutdown
    /// of its session.
    pub(super) stop_asked: bool,
    pub(super) tree: Option<Arc<ProcessTree>>,
    pub(super) notify: Arc<Notify>,
    pub(super) observed: bool,
    pub(super) explicitly_observed: bool,
    /// The saved conversation has the exit: a daemon that ends now owes the
    /// agent nothing of it.
    pub(super) told: bool,
    /// Agent stops waiting to answer with the exit, which holds it back from
    /// every other delivery.
    pub(super) exit_claims: usize,
    /// The cursor up to which polls returned all output.
    pub(super) read_to: u64,
    /// Task or service; a task may also hold the prompt cache warm while live.
    pub(super) role: ProcessRole,
    /// The tool call that started it, when one did.
    pub(super) started_by: Option<String>,
}

impl Record {
    /// Finished, with a result not yet delivered to the parent (as a
    /// notification or through an agent poll). Drives both automatic delivery
    /// and the host rail row.
    pub(super) fn result_pending(&self) -> bool {
        terminal(self.state) && !self.observed && self.exit_claims == 0
    }

    /// The agent itself was answered with the exit, or its model took the
    /// notification, so nothing else tells it while the daemon runs.
    pub(super) fn mark_answered(&mut self) {
        self.observed = true;
        self.explicitly_observed = true;
    }

    /// Notes that a stop of the running process is asked for, and returns
    /// where to send it.
    pub(super) fn ask_stop(&mut self) -> Result<mpsc::UnboundedSender<Duration>, String> {
        if terminal(self.state) {
            return Err("process has exited".into());
        }
        let stop = self.stop.clone().ok_or("process is starting")?;
        self.stop_asked = true;
        Ok(stop)
    }

    /// Live, or finished with its result not yet delivered: a host rail row.
    fn on_rail(&self) -> bool {
        !terminal(self.state) || self.result_pending()
    }

    fn host_timing(&self) -> (u64, Option<u64>) {
        if terminal(self.state) {
            let elapsed = self
                .completed
                .map(|completed| completed.saturating_duration_since(self.started).as_secs())
                .unwrap_or_else(|| self.started.elapsed().as_secs());
            (elapsed, None)
        } else {
            (
                self.started.elapsed().as_secs(),
                self.last_output_at.map(|at| at.elapsed().as_secs()),
            )
        }
    }
}
struct Inner {
    records: HashMap<String, SharedRecord>,
    limits: ProcessLimits,
}
#[derive(Clone)]
pub struct ProcessManager {
    inner: Arc<Mutex<Inner>>,
    environment: rho_tools::SharedProcessEnvironment,
    pub(super) exited: Arc<Notify>,
    /// Fires as a process is registered, before it starts.
    started: Arc<Notify>,
    /// Fires once the saved conversation has the end of a process.
    told: Arc<Notify>,
    /// Masks text the host wants kept from the agent and the transcript,
    /// such as a session's secrets, in output that leaves other than as a
    /// tool result, which the runtime masks itself: finished processes'
    /// notifications and the host's peek.
    pub(super) text_filter: Arc<dyn rho_sdk::tool::ToolTextFilter>,
}

impl std::fmt::Debug for ProcessManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessManager").finish_non_exhaustive()
    }
}

impl ProcessManager {
    /// Creates a manager that inherits the full ambient environment.
    ///
    /// Prefer [`Self::with_environment`] at composition roots that need a
    /// stricter child-process policy.
    #[cfg(test)]
    pub fn new(limits: ProcessLimits) -> Self {
        Self::with_environment(
            limits,
            rho_sdk::ProcessEnvironment::InheritAll,
            Arc::new(crate::session_secrets::SecretFilter::default()),
        )
    }

    /// A manager whose processes start in `environment`, and whose output
    /// leaving other than as a tool result passes `text_filter`.
    pub fn with_environment(
        limits: ProcessLimits,
        environment: impl Into<rho_tools::SharedProcessEnvironment>,
        text_filter: Arc<dyn rho_sdk::tool::ToolTextFilter>,
    ) -> Self {
        let exited = Arc::new(Notify::new());
        Self {
            inner: Arc::new(Mutex::new(Inner {
                records: HashMap::new(),
                limits,
            })),
            environment: environment.into(),
            exited,
            started: Arc::new(Notify::new()),
            told: Arc::default(),
            text_filter,
        }
    }

    /// Starts a shell command as a task with no keep-warm hold. Only tests
    /// and the debug-only TUI fixture use this; production goes through
    /// [`Self::start_with_role`] or [`Self::start_execution`].
    #[cfg(any(test, debug_assertions))]
    pub async fn start(
        &self,
        command: String,
        cwd: &Path,
        timeout: Option<Duration>,
    ) -> Result<Snapshot, String> {
        let role = ProcessRole::Task {
            keep_warm: KeepWarm::Off,
        };
        self.start_with_role(command, cwd, timeout, role).await
    }

    /// [`Self::start`] as `role` says, for tests outside this module that
    /// need a service or a keep-warm task.
    #[cfg(test)]
    pub(crate) async fn start_as(
        &self,
        command: String,
        cwd: &Path,
        timeout: Option<Duration>,
        role: ProcessRole,
    ) -> Result<Snapshot, String> {
        self.start_with_role(command, cwd, timeout, role).await
    }

    /// Starts a shell command as `role` says: a task or a service, and
    /// whether a task holds the prompt cache warm while live.
    pub(super) async fn start_with_role(
        &self,
        command: String,
        cwd: &Path,
        timeout: Option<Duration>,
        role: ProcessRole,
    ) -> Result<Snapshot, String> {
        let label = command.clone();
        let execution = ProcessExecution::new(
            cwd,
            rho_tools::shell_invocation(command),
            self.environment.current(),
            ProcessOutputLimits::new(1, timeout),
        );
        // Keep the user-facing command, not the platform wrapper PowerShell
        // injects for UTF-8 and exit codes.
        self.spawn_execution(execution, label, role).await
    }

    /// Starts a process from an already authorized execution plan.
    pub(crate) async fn start_execution(
        &self,
        execution: ProcessExecution,
        role: ProcessRole,
    ) -> Result<Snapshot, String> {
        let command = record_command(execution.invocation())?;
        self.spawn_execution(execution, command, role).await
    }

    /// True while any live process asked to keep the prompt cache warm. The
    /// hold ends with the process (exit, stop, timeout, or failed start).
    pub(crate) fn has_keep_warm_hold(&self) -> bool {
        self.any_record(|record| {
            record.state.is_live()
                && matches!(
                    record.role,
                    ProcessRole::Task {
                        keep_warm: KeepWarm::On
                    }
                )
        })
    }

    async fn spawn_execution(
        &self,
        execution: ProcessExecution,
        command: String,
        role: ProcessRole,
    ) -> Result<Snapshot, String> {
        self.prune();
        // Build the spawn plan before registering a live record so setup failures
        // cannot leave a Starting entry with no completion.
        let mut cmd = command_from_execution(&execution)?;
        cmd.current_dir(execution.working_directory())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        super::prepare_child_command(&mut cmd);
        rho_tools::apply_process_environment(&mut cmd, execution.environment())?;
        if is_login_bash(&execution) {
            if let Some(path) = rho_tools::parent_path_for(execution.environment()) {
                cmd.env(rho_tools::PARENT_PATH_VAR, path);
            }
        }
        let timeout = execution.output_limits().timeout();

        let id = Uuid::new_v4().to_string();
        let notify = Arc::new(Notify::new());
        let rec = Arc::new(Mutex::new(Record {
            id: id.clone(),
            command,
            state: State::Starting,
            started: Instant::now(),
            completed: None,
            last_output_at: None,
            chunks: VecDeque::new(),
            bytes: 0,
            next: 0,
            exit_code: None,
            signal: None,
            detail: None,
            stop: None,
            tree: None,
            notify,
            observed: false,
            explicitly_observed: false,
            told: false,
            stop_asked: false,
            exit_claims: 0,
            read_to: 0,
            role,
            started_by: None,
        }));
        {
            let mut inner = self.inner.lock().unwrap();
            let live = inner
                .records
                .values()
                .filter(|record| !terminal(record.lock().unwrap().state))
                .count();
            if live >= inner.limits.max_live {
                return Err("live process limit reached".into());
            }
            inner.records.insert(id.clone(), rec.clone());
        }
        self.started.notify_waiters();
        match cmd.spawn() {
            Ok(mut child) => {
                let tree = match ProcessTree::attach(&child) {
                    Ok(tree) => Arc::new(tree),
                    Err(error) => {
                        let _ = child.start_kill();
                        mark_terminal(&rec, State::FailedToStart, Some(error), &self.exited);
                        return Ok(snapshot(&rec, 0));
                    }
                };
                let stdout = child.stdout.take().unwrap();
                let stderr = child.stderr.take().unwrap();
                let (tx, rx) = mpsc::channel(64);
                let (stop_tx, stop_rx) = mpsc::unbounded_channel();
                {
                    let mut r = rec.lock().unwrap();
                    r.state = State::Running;
                    r.stop = Some(stop_tx);
                    r.tree = Some(tree.clone());
                    r.notify.notify_waiters();
                }
                let limits = self.inner.lock().unwrap().limits.clone();
                tokio::spawn(supervise(
                    rec.clone(),
                    child,
                    stdout,
                    stderr,
                    tx,
                    rx,
                    stop_rx,
                    timeout,
                    limits,
                    tree,
                    self.exited.clone(),
                ));
                Ok(snapshot(&rec, 0))
            }
            Err(e) => {
                mark_terminal(
                    &rec,
                    State::FailedToStart,
                    Some(e.to_string()),
                    &self.exited,
                );
                Ok(snapshot(&rec, 0))
            }
        }
    }
    #[cfg(test)]
    pub async fn poll(
        &self,
        id: &str,
        cursor: Option<u64>,
        wait: Duration,
    ) -> Result<Snapshot, String> {
        self.poll_bounded(id, cursor, wait, usize::MAX).await
    }
    pub async fn poll_bounded(
        &self,
        id: &str,
        cursor: Option<u64>,
        wait: Duration,
        max_output_bytes: usize,
    ) -> Result<Snapshot, String> {
        let rec = self.get(id)?;
        let cursor = cursor.unwrap_or(0);
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let notified = {
                let r = rec.lock().unwrap();
                r.notify.clone().notified_owned()
            };
            let s = snapshot_bounded(&rec, cursor, max_output_bytes);
            if !s.chunks.is_empty() || terminal(s.state) || wait.is_zero() {
                acknowledge(&rec, &s);
                return Ok(s);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                let snapshot = snapshot_bounded(&rec, cursor, max_output_bytes);
                acknowledge(&rec, &snapshot);
                return Ok(snapshot);
            }
        }
    }
    /// Asks process `id` to stop, without waiting for its end, which is told
    /// as any exit: the stop of a person, a host or a service.
    pub async fn stop(&self, id: &str, grace: Duration) -> Result<(), String> {
        let tx = self.get(id)?.lock().unwrap().ask_stop()?;
        tx.send(grace).map_err(|_| "process already stopped".into())
    }
    /// Fires when any process becomes terminal. Subscribe before checking
    /// pending notifications so an exit during the wait is not lost.
    pub fn notified_owned(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        self.exited.clone().notified_owned()
    }

    /// Fires when a process is registered to start. Subscribe before
    /// reading the processes so one registered in between is not missed.
    pub(crate) fn started_owned(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        self.started.clone().notified_owned()
    }

    /// Fires once the saved conversation has a process's end, however the
    /// agent got it. Subscribe before reading the processes.
    pub(crate) fn told_owned(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        self.told.clone().notified_owned()
    }

    /// The conversation was saved with every answer the agent got so far:
    /// it is told of the ends among them, whatever becomes of the daemon.
    pub(crate) fn conversation_saved(&self) {
        let records: Vec<_> = self
            .inner
            .lock()
            .unwrap()
            .records
            .values()
            .cloned()
            .collect();
        let mut any = false;
        for record in records {
            let mut record = record.lock().unwrap();
            if record.explicitly_observed && !record.told {
                record.told = true;
                any = true;
            }
        }
        if any {
            self.told.notify_waiters();
        }
    }

    /// The model took `notifications`: the agent has these ends.
    pub(crate) fn delivered(&self, notifications: &[super::ProcessNotification]) {
        for notification in notifications {
            if let Ok(record) = self.get(&notification.process_id) {
                record.lock().unwrap().mark_answered();
            }
        }
    }

    /// True when a finished process is waiting to be delivered to the model.
    /// Running jobs are excluded: the idle loop sleeps on [`Self::notified_owned`].
    pub fn has_pending_notification(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .records
            .values()
            .any(|record| record.lock().unwrap().result_pending())
    }

    /// True while any process, task or service, is still running.
    pub(crate) fn has_live(&self) -> bool {
        self.any_record(|record| record.state.is_live())
    }

    /// True while any task is still running. Services never count: the
    /// session neither waits on them nor is woken by them.
    pub(crate) fn has_live_task(&self) -> bool {
        self.any_record(|record| record.role.is_task() && record.state.is_live())
    }

    /// True while a task started at or after `since` is still running.
    /// Headless hosts hold a prompt open only for tasks that prompt started,
    /// so a task from an earlier prompt does not pin every later one.
    pub(crate) fn has_live_task_started_since(&self, since: Instant) -> bool {
        self.any_record(|record| {
            record.role.is_task() && record.state.is_live() && record.started >= since
        })
    }

    /// True when a finished task's result waits for the model: what wakes
    /// an idle session. A finished service's result is still delivered (see
    /// [`Self::has_pending_notification`]) but wakes nothing.
    pub(crate) fn has_task_result(&self) -> bool {
        self.any_record(|record| record.role.is_task() && record.result_pending())
    }

    fn any_record(&self, predicate: impl Fn(&Record) -> bool) -> bool {
        self.inner
            .lock()
            .unwrap()
            .records
            .values()
            .any(|record| predicate(&record.lock().unwrap()))
    }

    /// Drains unobserved terminal processes, oldest first.
    pub fn take_notifications(&self) -> Vec<super::ProcessNotification> {
        let inner = self.inner.lock().unwrap();
        let mut notifications = inner
            .records
            .values()
            .filter_map(|record| {
                let mut record = record.lock().unwrap();
                if !record.result_pending() {
                    return None;
                }
                record.observed = true;
                Some((
                    record.started,
                    super::ProcessNotification {
                        process_id: record.id.clone(),
                        command: record.command.clone(),
                        state: record.state,
                        exit_code: record.exit_code,
                        // Masked whole, so a secret two reads split is
                        // masked too, then cut to the excerpt.
                        output: super::notify::excerpt_output(
                            self.text_filter
                                .filter(
                                    &record
                                        .chunks
                                        .iter()
                                        .map(|item| item.chunk.text.as_str())
                                        .collect::<String>(),
                                )
                                .into_owned(),
                            super::notify::output_excerpt_budget(),
                        ),
                        terminal_detail: record.detail.clone(),
                        elapsed: record
                            .completed
                            .unwrap_or_else(Instant::now)
                            .saturating_duration_since(record.started),
                    },
                ))
            })
            .collect::<Vec<_>>();
        notifications.sort_by(|(a_started, a), (b_started, b)| {
            a_started
                .cmp(b_started)
                .then_with(|| a.process_id.cmp(&b.process_id))
        });
        notifications
            .into_iter()
            .map(|(_, notification)| notification)
            .collect()
    }

    pub fn restore_notifications(&self, notifications: &[super::ProcessNotification]) {
        if notifications.is_empty() {
            return;
        }
        let inner = self.inner.lock().unwrap();
        for notification in notifications {
            let Some(record) = inner.records.get(&notification.process_id) else {
                continue;
            };
            let mut record = record.lock().unwrap();
            if terminal(record.state) && record.observed && !record.explicitly_observed {
                record.observed = false;
            }
        }
    }

    pub async fn shutdown(&self) {
        let records = self
            .inner
            .lock()
            .unwrap()
            .records
            .values()
            .cloned()
            .collect::<Vec<_>>();
        let requests = records
            .iter()
            .filter_map(|record| record.lock().unwrap().stop.clone())
            .collect::<Vec<_>>();
        for request in requests {
            let _ = request.send(Duration::ZERO);
        }
        for record in records {
            ended(&record).await;
        }
    }

    /// Live `Starting`/`Running` records plus terminal records whose result
    /// has not been delivered yet, oldest first.
    ///
    /// A terminal row leaves once its result is observed (notification card or
    /// agent poll), so the rail drops it in the same repaint that lands the
    /// result in the transcript.
    ///
    /// Host UI uses this to render the activity rail. It is not a tool action.
    pub(crate) fn live_summaries(&self) -> Vec<super::LiveProcessSummary> {
        self.summaries(Record::on_rail)
    }

    /// [`Self::live_summaries`] of tasks only: the processes a session
    /// waits on, never its services.
    pub(crate) fn task_summaries(&self) -> Vec<super::LiveProcessSummary> {
        self.summaries(|record| record.role.is_task() && record.on_rail())
    }

    /// Every process the manager still keeps, oldest first: those of
    /// [`Self::live_summaries`] and those whose result was delivered, until
    /// pruned. The daemon reads it to record each process's end, which a
    /// poll may deliver before the rail is read.
    pub(crate) fn kept_summaries(&self) -> Vec<super::KeptProcess> {
        self.started_summaries(|_| true)
    }

    /// The summaries of the records `wanted` keeps, oldest first.
    fn summaries(&self, wanted: impl Fn(&Record) -> bool) -> Vec<super::LiveProcessSummary> {
        let started = self.started_summaries(wanted).into_iter();
        started.map(|process| process.summary).collect()
    }

    /// [`Self::summaries`], each with what else the daemon records of it.
    fn started_summaries(&self, wanted: impl Fn(&Record) -> bool) -> Vec<super::KeptProcess> {
        let records = {
            let inner = self.inner.lock().unwrap();
            inner.records.values().cloned().collect::<Vec<_>>()
        };
        let mut live = records
            .into_iter()
            .filter_map(|record| {
                let record = record.lock().unwrap();
                if !wanted(&record) {
                    return None;
                }
                let is_terminal = terminal(record.state);
                let (elapsed_seconds, quiet_seconds) = record.host_timing();
                let exit_code = is_terminal.then_some(record.exit_code).flatten();
                Some(super::KeptProcess {
                    started: record.started,
                    role: record.role,
                    told: record.told,
                    stop_asked: record.stop_asked,
                    summary: super::LiveProcessSummary {
                        process_id: record.id.clone(),
                        command: record.command.clone(),
                        state: record.state,
                        elapsed_seconds,
                        quiet_seconds,
                        exit_code,
                    },
                })
            })
            .collect::<Vec<_>>();
        live.sort_by(|left, right| {
            let ids = (&left.summary.process_id, &right.summary.process_id);
            left.started
                .cmp(&right.started)
                .then_with(|| ids.0.cmp(ids.1))
        });
        live
    }

    /// Records that tool call `call` started process `process`, which
    /// [`Self::live_process_started_by`] answers.
    pub(crate) fn record_starter(&self, process: &str, call: &str) {
        if let Ok(record) = self.get(process) {
            record.lock().unwrap().started_by = Some(call.to_owned());
        }
    }

    /// The process tool call `call` started, running or not. `None` when
    /// more than one did: a provider may reuse a call id across turns, and
    /// no process is better than another call's.
    pub(crate) fn process_started_by(&self, call: &str) -> Option<String> {
        let records = self
            .inner
            .lock()
            .unwrap()
            .records
            .values()
            .cloned()
            .collect::<Vec<_>>();
        let mut started = records.into_iter().filter_map(|record| {
            let record = record.lock().unwrap();
            (record.started_by.as_deref() == Some(call)).then(|| record.id.clone())
        });
        let process = started.next()?;
        started.next().is_none().then_some(process)
    }

    /// What process `process` was started as; `None` once the manager
    /// has no record of it.
    pub(crate) fn role(&self, process: &str) -> Option<ProcessRole> {
        self.get(process)
            .ok()
            .map(|record| record.lock().unwrap().role)
    }

    /// Whether process `process` still runs.
    pub(crate) fn is_live(&self, process: &str) -> bool {
        self.get(process)
            .is_ok_and(|record| record.lock().unwrap().state.is_live())
    }

    /// Retained output from chunk `cursor` on for the host peek view; a host
    /// that keeps the earlier chunks itself passes where it left off.
    ///
    /// Host UI only. Unlike [`Self::poll_bounded`], this does not wait, mark a
    /// terminal process observed, or consume an agent-visible cursor.
    pub(crate) fn host_view_from(
        &self,
        id: &str,
        cursor: u64,
    ) -> Result<super::HostProcessView, String> {
        let rec = self.get(id)?;
        let mut snapshot = snapshot(&rec, cursor);
        // Chunk by chunk, as the host appends them: a secret two reads
        // split shows here unmasked, to the people the session's clients
        // show it to, never to the agent.
        for chunk in &mut snapshot.chunks {
            chunk.text = self.text_filter.filter(&chunk.text).into_owned();
        }
        let record = rec.lock().unwrap();
        let (elapsed_seconds, quiet_seconds) = record.host_timing();
        Ok(super::HostProcessView {
            snapshot,
            elapsed_seconds,
            quiet_seconds,
        })
    }

    pub(super) fn get(&self, id: &str) -> Result<SharedRecord, String> {
        self.inner
            .lock()
            .unwrap()
            .records
            .get(id)
            .cloned()
            .ok_or_else(|| "unknown process_id".into())
    }
    fn prune(&self) {
        let mut i = self.inner.lock().unwrap();
        let retention = i.limits.retention;
        i.records.retain(|_, r| {
            r.lock()
                .unwrap()
                .completed
                .is_none_or(|t| t.elapsed() < retention)
        });
        if i.records.len() > i.limits.max_records {
            let mut done = i
                .records
                .iter()
                .filter_map(|(k, r)| r.lock().unwrap().completed.map(|t| (k.clone(), t)))
                .collect::<Vec<_>>();
            done.sort_by_key(|x| x.1);
            for (k, _) in done
                .into_iter()
                .take(i.records.len() - i.limits.max_records)
            {
                i.records.remove(&k);
            }
        }
    }
}

fn record_command(invocation: &ProcessInvocation) -> Result<String, String> {
    if let Some(command) = invocation.shell_command() {
        return Ok(command.to_string());
    }
    match invocation {
        ProcessInvocation::Executable {
            executable,
            arguments,
            ..
        } => {
            let mut label = executable.display().to_string();
            for argument in arguments {
                label.push(' ');
                label.push_str(argument);
            }
            Ok(label)
        }
        _ => Err("unsupported process invocation".into()),
    }
}

/// Whether `execution` runs a login `bash -lc`, whose init may reset `PATH`.
fn is_login_bash(execution: &ProcessExecution) -> bool {
    matches!(
        execution.invocation(),
        ProcessInvocation::Shell { executable, arguments, .. }
            if executable == "bash" && arguments.iter().any(|argument| argument == "-lc")
    )
}

/// `executable` as the child will find it, on the `PATH` its environment
/// gives it, so that starting it doesn't fork this process
/// ([`rho_tools::process_session::program_on_path`]).
fn program_command(executable: &Path, execution: &ProcessExecution) -> tokio::process::Command {
    #[cfg(unix)]
    {
        let path = rho_tools::parent_path_for(execution.environment());
        let found = rho_tools::process_session::program_on_path(
            executable.as_os_str(),
            path.as_deref(),
            execution.working_directory(),
        );
        if let Some(found) = found {
            use std::os::unix::process::CommandExt;
            let mut command = tokio::process::Command::new(found);
            command.as_std_mut().arg0(executable);
            return command;
        }
    }
    #[cfg(not(unix))]
    let _ = execution;
    tokio::process::Command::new(executable)
}

fn command_from_execution(execution: &ProcessExecution) -> Result<tokio::process::Command, String> {
    match execution.invocation() {
        ProcessInvocation::Shell {
            executable,
            arguments,
            command,
            ..
        } => {
            let mut cmd = program_command(executable, execution);
            // As the shell tool runs it: login init may reset `PATH`, so the
            // parent's, or a daemon client's (#1659), is re-prepended.
            let script = if is_login_bash(execution) {
                rho_tools::login_shell_script(command)
            } else {
                command.clone()
            };
            cmd.args(arguments).arg(script);
            Ok(cmd)
        }
        ProcessInvocation::Executable {
            executable,
            arguments,
            ..
        } => {
            let mut cmd = program_command(executable, execution);
            cmd.args(arguments);
            Ok(cmd)
        }
        _ => Err("unsupported process invocation".into()),
    }
}

/// Resolves once the process has ended.
pub(super) async fn ended(record: &SharedRecord) {
    loop {
        // Subscribed under the lock its end is published under, so an end
        // after the look isn't missed.
        let changed = {
            let record = record.lock().unwrap();
            if terminal(record.state) {
                return;
            }
            record.notify.clone().notified_owned()
        };
        changed.await;
    }
}

fn mark_terminal(rec: &SharedRecord, state: State, detail: Option<String>, exited: &Notify) {
    let _delivery = crate::app::notification_delivery::lock();
    let mut record = rec.lock().unwrap();
    record.state = state;
    record.detail = detail;
    record.completed = Some(Instant::now());
    record.notify.notify_waiters();
    drop(record);
    exited.notify_waiters();
}

/// Notes what a poll answered with `snapshot` gave the agent: the output, and
/// the exit once the process ended.
fn acknowledge(rec: &SharedRecord, snapshot: &Snapshot) {
    let _delivery = crate::app::notification_delivery::lock();
    let mut record = rec.lock().unwrap();
    let start = snapshot
        .chunks
        .first()
        .map_or(snapshot.next_cursor, |chunk| chunk.cursor);
    // A poll that skipped output, or a chunk too big for it, leaves that
    // unread.
    if start <= record.read_to.max(snapshot.first_cursor) {
        record.read_to = record.read_to.max(snapshot.next_cursor);
    }
    if terminal(snapshot.state) {
        record.mark_answered();
    }
}

pub(super) fn snapshot(rec: &SharedRecord, cursor: u64) -> Snapshot {
    snapshot_bounded(rec, cursor, usize::MAX)
}
fn snapshot_bounded(rec: &SharedRecord, cursor: u64, max_output_bytes: usize) -> Snapshot {
    let r = rec.lock().unwrap();
    let first = r.chunks.front().map_or(r.next, |chunk| chunk.chunk.cursor);
    let requested = cursor.max(first);
    let mut snapshot = Snapshot {
        process_id: r.id.clone(),
        command: r.command.clone(),
        state: r.state,
        runtime_seconds: r
            .completed
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(r.started)
            .as_secs_f64(),
        first_cursor: first,
        next_cursor: 0,
        available_cursor: r.next,
        truncated: cursor < first,
        // Always budget the pending line, even on the final chunk.
        output_pending: true,
        chunks: Vec::new(),
        exit_code: r.exit_code,
        terminal_detail: r.detail.clone(),
    };
    let bounded = max_output_bytes != usize::MAX;
    // The header's next=0 contributes one digit; add any extra digits below.
    let mut bytes = if bounded {
        super::output::format_snapshot(&snapshot).len()
    } else {
        0
    };
    snapshot.next_cursor = requested;
    let (mut stdout, mut stderr) = (false, false);
    for retained in r
        .chunks
        .iter()
        .filter(|item| item.chunk.cursor >= requested)
    {
        let chunk = &retained.chunk;
        let next = chunk.cursor + 1;
        if bounded {
            if !chunk.text.is_empty() {
                // format_snapshot joins each stream's chunks without separators.
                // First output adds a blank line; each new stream adds \n<label>:\n.
                if !stdout && !stderr {
                    bytes += 1;
                }
                let seen = match chunk.stream {
                    super::Stream::Stdout => &mut stdout,
                    super::Stream::Stderr => &mut stderr,
                };
                if !*seen {
                    bytes += "\nstdout:\n".len(); // stderr has the same label length.
                    *seen = true;
                }
                bytes += chunk.text.len();
            }
            if bytes + next.ilog10() as usize > max_output_bytes {
                if snapshot.chunks.is_empty() {
                    // Consume an indivisible chunk so subsequent polls progress.
                    snapshot.next_cursor = next;
                }
                break;
            }
        }
        snapshot.chunks.push(chunk.clone());
        snapshot.next_cursor = next;
    }
    snapshot.output_pending = snapshot.next_cursor < snapshot.available_cursor;
    snapshot
}
impl Drop for Inner {
    fn drop(&mut self) {
        for record in self.records.values() {
            if let Some(tree) = record.lock().unwrap().tree.clone() {
                tree.kill();
            }
        }
    }
}

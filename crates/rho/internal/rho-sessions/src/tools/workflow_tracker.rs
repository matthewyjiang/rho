//! Parent-session tracking for background workflow runs.
//!
//! Mirrors delegated-agent notifications: start records a handle for the parent
//! session, finish stores a bounded terminal snapshot, and the host (the TUI,
//! or headless delegation for ACP and `rho run`) drains unobserved terminals at
//! the next turn boundary.

use std::{
    collections::{BTreeMap, HashMap},
    ops::{Bound, RangeBounds},
    sync::{Arc, Mutex},
    time::Instant,
};

use rho_protocol::display::{
    NotificationCard, NotificationDelivery, NotificationOutcome, NotificationPreview,
    NotificationSubject, NotificationTone, NotificationVisibility,
};

use crate::app::result_delivery::{oldest_first, ResultDelivery, SavedResults};
use crate::display_transcript::NotificationRow;
use crate::presentation::label::short_id;
use rho_workflow::driver::RuntimeEvent;
use rho_workflow::{
    NodeState, RunLifecycle, StoredRun, TaskInstanceId, WorkflowOutcome, WorkflowValue,
};

const MODEL_NOTIFICATION_BYTES: usize = 16 * 1024;
const RESULT_EXCERPT_BYTES: usize = 4 * 1024;
const NOTIFICATION_HEADER: &str = "[workflow notification]\n\nRun status:\n";
const NOTIFICATION_FOOTER: &str = "\n\nAny omitted details remain available through the workflow tool (`status`) or `/workflow`. This is an automated notification, not a user message. Fold the results into your ongoing work; do not poll in a loop.\n";
const START_CONTEXT_FOOTER: &str = "\nCompletion is delivered automatically when the run finishes. Use the workflow tool with action `status` or `cancel` on this run_id only when you need a live check or stop. Do not poll in a loop.\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowNodeLine {
    pub(crate) node_id: String,
    pub(crate) state: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowFinishedSnapshot {
    pub lifecycle: String,
    pub outcome: Option<WorkflowOutcome>,
    pub nodes: Vec<WorkflowNodeLine>,
    pub error: Option<String>,
    /// Compact validated outputs from terminal nodes, when present.
    pub outputs: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkflowNotification {
    pub(crate) run_id: String,
    pub(crate) workflow_name: String,
    pub(crate) program_digest: String,
    pub(crate) finished: WorkflowFinishedSnapshot,
}

/// One run's row on the workflow rail, held in memory: drawing never reads
/// the durable workflow store, whoever filled the row in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowRailSummary {
    pub run_id: String,
    pub workflow_name: String,
    pub lifecycle: RunLifecycle,
    pub outcome: Option<WorkflowOutcome>,
    pub failed: bool,
    pub completed_tasks: usize,
    pub total_tasks: usize,
    pub active_task: Option<String>,
    pub elapsed_seconds: u64,
}

/// Every task of `run` with its saved state, by task id.
fn stored_tasks(run: &StoredRun) -> BTreeMap<String, NodeState> {
    run.state
        .state
        .tasks()
        .map(|(id, state)| (id.to_string(), state.clone()))
        .collect()
}

/// How many of `tasks` reached a final state.
fn completed_tasks(tasks: &BTreeMap<String, NodeState>) -> usize {
    tasks
        .values()
        .filter(|state| state.terminal().is_some())
        .count()
}

/// The label of the first of `tasks` that is running.
fn active_task(tasks: &BTreeMap<String, NodeState>) -> Option<String> {
    tasks.iter().find_map(|(id, state)| {
        matches!(state, NodeState::Running { .. }).then(|| {
            id.parse::<TaskInstanceId>()
                .map_or_else(|_| id.clone(), |task| task.label())
        })
    })
}

impl WorkflowRailSummary {
    /// The row for `run` as its saved state has it, for a host that does
    /// not drive the run itself and so fills in whether the drive failed
    /// and how long it has gone.
    pub fn from_stored(run: &StoredRun) -> Self {
        let tasks = stored_tasks(run);
        Self {
            run_id: run.manifest.run_id.to_string(),
            workflow_name: run.graph.program.name.as_str().to_owned(),
            lifecycle: run.state.state.lifecycle,
            outcome: run.state.state.outcome(),
            failed: false,
            completed_tasks: completed_tasks(&tasks),
            total_tasks: tasks.len(),
            active_task: active_task(&tasks),
            elapsed_seconds: 0,
        }
    }

    pub fn is_live(&self) -> bool {
        !self.failed
            && matches!(
                self.lifecycle,
                RunLifecycle::Planned | RunLifecycle::Running | RunLifecycle::Cancelling
            )
    }

    pub fn is_failure(&self) -> bool {
        self.failed
            || self.lifecycle == RunLifecycle::NeedsRecovery
            || self
                .outcome
                .is_some_and(|outcome| outcome != WorkflowOutcome::Success)
    }
}

#[derive(Clone, Debug)]
struct WorkflowEntry {
    run_id: String,
    workflow_name: String,
    program_digest: String,
    session_id: Option<String>,
    started: Instant,
    finished_at: Option<Instant>,
    lifecycle: RunLifecycle,
    outcome: Option<WorkflowOutcome>,
    tasks: BTreeMap<String, NodeState>,
    finished: Option<WorkflowFinishedSnapshot>,
    terminal_revisions: (Bound<u64>, Bound<u64>),
    delivery: ResultDelivery,
    cancellation: Option<rho_sdk::CancellationToken>,
}

impl WorkflowEntry {
    /// It finished, and nobody has its result yet.
    fn result_waits(&self) -> bool {
        self.finished.is_some() && self.delivery.is_waiting()
    }
}

#[derive(Default)]
struct Inner {
    parent_session_id: Option<String>,
    runs: HashMap<String, WorkflowEntry>,
}

/// Shared registry of parent-owned background workflow runs.
#[derive(Clone, Default)]
pub struct WorkflowRunTracker {
    inner: Arc<Mutex<Inner>>,
    started: Arc<tokio::sync::Notify>,
    finished: Arc<tokio::sync::Notify>,
    told: Arc<tokio::sync::Notify>,
}

impl WorkflowRunTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bind_parent_session(&self, session_id: impl Into<String>) {
        self.inner
            .lock()
            .expect("workflow tracker lock")
            .parent_session_id = Some(session_id.into());
    }

    pub fn parent_session_id(&self) -> Option<String> {
        self.inner
            .lock()
            .expect("workflow tracker lock")
            .parent_session_id
            .clone()
    }

    /// Records a start, returning false if this tracker already owns its driver.
    /// A duplicate launch must not replace the original driver's delivery state.
    pub fn register_start(
        &self,
        run_id: impl Into<String>,
        workflow_name: impl Into<String>,
        program_digest: impl Into<String>,
        session_id: Option<String>,
    ) -> bool {
        self.register(
            run_id.into(),
            workflow_name.into(),
            program_digest.into(),
            session_id,
            Bound::Unbounded,
        )
    }

    pub(crate) fn register_stored(&self, run: &StoredRun, session_id: Option<String>) -> bool {
        let record = &run.state;
        // Resume reopens cancellation and recovery, but returns an already
        // completed non-cancelled result without writing another event.
        let first = if record.state.lifecycle == RunLifecycle::Completed
            && record.state.outcome() != Some(WorkflowOutcome::Cancellation)
        {
            Bound::Included(record.last_event_sequence)
        } else {
            Bound::Excluded(record.last_event_sequence)
        };
        self.register(
            run.manifest.run_id.to_string(),
            run.graph.program.name.as_str().to_owned(),
            run.manifest.program_digest.0.clone(),
            session_id,
            first,
        )
    }

    fn register(
        &self,
        run_id: String,
        workflow_name: String,
        program_digest: String,
        session_id: Option<String>,
        first: Bound<u64>,
    ) -> bool {
        let mut inner = self.inner.lock().expect("workflow tracker lock");
        let session_id = session_id.or_else(|| inner.parent_session_id.clone());
        if inner
            .runs
            .get(&run_id)
            .is_some_and(|entry| entry.finished.is_none())
        {
            return false;
        }
        inner.runs.insert(
            run_id.clone(),
            WorkflowEntry {
                run_id,
                workflow_name,
                program_digest,
                session_id,
                started: Instant::now(),
                finished_at: None,
                lifecycle: RunLifecycle::Planned,
                outcome: None,
                tasks: BTreeMap::new(),
                finished: None,
                terminal_revisions: (first, Bound::Unbounded),
                delivery: ResultDelivery::Waiting,
                cancellation: None,
            },
        );
        drop(inner);
        self.started.notify_waiters();
        true
    }

    /// Seed the rail with tasks completed before this drive.
    pub(crate) fn update_from_stored(&self, run: &StoredRun) {
        let mut inner = self.inner.lock().expect("workflow tracker lock");
        let Some(entry) = inner.runs.get_mut(&run.manifest.run_id.to_string()) else {
            return;
        };
        if entry.finished.is_some() {
            return;
        }
        entry.lifecycle = run.state.state.lifecycle;
        entry.outcome = run.state.state.outcome();
        entry.tasks = stored_tasks(run);
    }

    /// Apply transient node activity without filesystem reads. Late events from
    /// a drained driver cannot revive an already terminal notification.
    pub fn record_event(&self, run_id: &str, event: &RuntimeEvent) {
        let mut inner = self.inner.lock().expect("workflow tracker lock");
        let Some(entry) = inner.runs.get_mut(run_id) else {
            return;
        };
        if entry.finished.is_some() {
            return;
        }
        match event {
            RuntimeEvent::StateChanged { activity, .. } => {
                entry.lifecycle = activity.lifecycle;
                entry.outcome = activity.outcome;
                entry.tasks.clone_from(&activity.tasks);
            }
            RuntimeEvent::NodeProgress { .. } => {}
            RuntimeEvent::NodeStarted { node, attempt } => {
                if entry.lifecycle == RunLifecycle::Planned {
                    entry.lifecycle = RunLifecycle::Running;
                }
                entry
                    .tasks
                    .insert(node.to_string(), NodeState::Running { attempt: *attempt });
            }
            RuntimeEvent::NodeFinished { node, outcome } => {
                entry
                    .tasks
                    .insert(node.to_string(), NodeState::Terminal { outcome: *outcome });
            }
            RuntimeEvent::NeedsRecovery { .. } => entry.lifecycle = RunLifecycle::NeedsRecovery,
            RuntimeEvent::Completed { .. } => entry.lifecycle = RunLifecycle::Completed,
        }
    }

    /// Active and finished-undelivered rows belonging to this parent session.
    pub fn rail_summaries(&self, session_id: &str) -> Vec<WorkflowRailSummary> {
        let rows = self.summaries(session_id, |entry| {
            entry.finished.is_none() || entry.delivery.is_waiting()
        });
        rows.into_iter().map(|(_, row, _)| row).collect()
    }

    /// Every run of this parent session the tracker keeps, delivered or
    /// not, oldest first, each with when it last started: a resume runs a
    /// run again under its id, and whether the saved conversation has its
    /// result. The daemon reads it to record each run's end.
    pub fn kept_summaries(&self, session_id: &str) -> Vec<(Instant, WorkflowRailSummary, bool)> {
        self.summaries(session_id, |_| true)
    }

    /// The rows of this parent session's runs that `wanted` keeps, oldest
    /// first, each with when the run last started.
    fn summaries(
        &self,
        session_id: &str,
        wanted: impl Fn(&WorkflowEntry) -> bool,
    ) -> Vec<(Instant, WorkflowRailSummary, bool)> {
        let inner = self.inner.lock().expect("workflow tracker lock");
        let mut entries = inner
            .runs
            .values()
            .filter(|entry| entry.session_id.as_deref() == Some(session_id) && wanted(entry))
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| {
            a.started
                .cmp(&b.started)
                .then_with(|| a.run_id.cmp(&b.run_id))
        });
        entries
            .into_iter()
            .map(|entry| {
                (
                    entry.started,
                    WorkflowRailSummary {
                        run_id: entry.run_id.clone(),
                        workflow_name: entry.workflow_name.clone(),
                        lifecycle: entry.lifecycle,
                        outcome: entry.outcome,
                        failed: entry
                            .finished
                            .as_ref()
                            .is_some_and(|snapshot| snapshot.error.is_some()),
                        completed_tasks: completed_tasks(&entry.tasks),
                        total_tasks: entry.tasks.len(),
                        active_task: active_task(&entry.tasks),
                        elapsed_seconds: entry
                            .finished_at
                            .unwrap_or_else(Instant::now)
                            .duration_since(entry.started)
                            .as_secs(),
                    },
                    entry.delivery.is_saved(),
                )
            })
            .collect()
    }

    pub(crate) fn bind_driver(&self, id: &str, cancellation: rho_sdk::CancellationToken) {
        if let Some(run) = self
            .inner
            .lock()
            .expect("workflow tracker lock")
            .runs
            .get_mut(id)
        {
            run.cancellation = Some(cancellation);
        }
    }

    pub fn cancel_drivers(&self) {
        let inner = self.inner.lock().expect("workflow tracker lock");
        for token in inner
            .runs
            .values()
            .filter_map(|run| run.cancellation.as_ref())
        {
            token.cancel();
        }
    }

    pub async fn shutdown(&self) {
        self.cancel_drivers();
        loop {
            let finished = self.notified_owned();
            if self
                .inner
                .lock()
                .expect("workflow tracker lock")
                .runs
                .values()
                .all(|run| run.cancellation.is_none())
            {
                return;
            }
            finished.await;
        }
    }

    /// Stores the terminal snapshot. No-op when the run was never registered.
    pub fn mark_finished(&self, run_id: &str, finished: WorkflowFinishedSnapshot) {
        self.finish(run_id, finished, /*stored*/ None);
    }

    fn finish(&self, run_id: &str, finished: WorkflowFinishedSnapshot, stored: Option<&StoredRun>) {
        let saved = stored.map(|run| (run.state.last_event_sequence, stored_tasks(run)));
        let _delivery = crate::app::notification_delivery::lock();
        let mut inner = self.inner.lock().expect("workflow tracker lock");
        let Some(entry) = inner.runs.get_mut(run_id) else {
            return;
        };
        if let Some((revision, tasks)) = saved {
            entry.tasks = tasks;
            entry.outcome = finished.outcome;
            // A completion hook can append a journal event after the result
            // became readable, so the final sequence is an upper bound.
            entry.terminal_revisions.1 = Bound::Included(revision);
        } else {
            entry.outcome = finished.outcome.or(entry.outcome);
            if finished.error.is_some() {
                // Reading a graph result never acknowledges a driver error.
                entry.delivery = ResultDelivery::Waiting;
            }
        }
        entry.finished_at.get_or_insert_with(Instant::now);
        entry.lifecycle = match finished.lifecycle.as_str() {
            "planned" => RunLifecycle::Planned,
            "running" => RunLifecycle::Running,
            "cancelling" => RunLifecycle::Cancelling,
            "needs_recovery" => RunLifecycle::NeedsRecovery,
            "completed" => RunLifecycle::Completed,
            _ => entry.lifecycle,
        };
        entry.cancellation = None;
        entry.finished = Some(finished);
        drop(inner);
        self.finished.notify_waiters();
    }

    /// Fires when a run starts. Subscribe before reading the runs, so a
    /// start during the wait is not lost.
    pub fn started_owned(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        self.started.clone().notified_owned()
    }

    /// Fires when any run finishes. Subscribe before checking pending
    /// notifications so a finish during the wait is not lost.
    pub fn notified_owned(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        self.finished.clone().notified_owned()
    }

    pub fn mark_finished_from_stored(&self, run: &StoredRun) {
        self.finish(
            &run.manifest.run_id.to_string(),
            snapshot_from_stored(run),
            Some(run),
        );
    }

    pub fn mark_failed(&self, run_id: &str, error: impl Into<String>) {
        self.mark_finished(
            run_id,
            WorkflowFinishedSnapshot {
                lifecycle: "failed".into(),
                outcome: None,
                nodes: Vec::new(),
                error: Some(error.into()),
                outputs: Vec::new(),
            },
        );
    }

    /// Status can arrive before the driver publishes its result. Only the
    /// driver retires its cancellation token and declares the drive finished.
    pub(crate) fn observe_terminal(&self, run: &StoredRun) {
        // Confirmed recovery can journal NeedsRecovery before returning to
        // Running. If the driver stops there it reports a separate error.
        if run.state.state.lifecycle != RunLifecycle::Completed {
            return;
        }
        let _delivery = crate::app::notification_delivery::lock();
        let mut inner = self.inner.lock().expect("workflow tracker lock");
        let Some(entry) = inner.runs.get_mut(&run.manifest.run_id.to_string()) else {
            return;
        };
        if entry
            .terminal_revisions
            .contains(&run.state.last_event_sequence)
            && entry
                .finished
                .as_ref()
                .is_none_or(|result| result.error.is_none())
        {
            entry.delivery.answer();
        }
    }

    /// The agent was answered with run `run_id`'s result, if it ended, so
    /// automatic delivery does not repeat it.
    pub fn observe(&self, run_id: &str) {
        let _delivery = crate::app::notification_delivery::lock();
        let mut inner = self.inner.lock().expect("workflow tracker lock");
        let Some(entry) = inner.runs.get_mut(run_id) else {
            return;
        };
        if entry.finished.is_some() {
            entry.delivery.answer();
        }
    }

    pub fn has_active_or_pending_notification(&self, session_id: &str) -> bool {
        self.any_run(session_id, |entry| {
            entry.finished.is_none() || entry.delivery.is_waiting()
        })
    }

    /// Whether a run for the session is still live: the complement, among
    /// undelivered runs, of [`Self::has_pending_notification`].
    pub fn has_live(&self, session_id: &str) -> bool {
        self.any_run(session_id, |entry| entry.finished.is_none())
    }

    /// Whether a finished run for the session still awaits delivery.
    pub fn has_pending_notification(&self, session_id: &str) -> bool {
        self.any_run(session_id, WorkflowEntry::result_waits)
    }

    /// Whether a run for the session that started at or after `since` is
    /// still live. Headless prompts wait only for their own runs.
    pub fn has_live_started_since(&self, session_id: &str, since: Instant) -> bool {
        self.any_run(session_id, |entry| {
            entry.finished.is_none() && entry.started >= since
        })
    }

    fn any_run(&self, session_id: &str, wanted: impl Fn(&WorkflowEntry) -> bool) -> bool {
        self.inner
            .lock()
            .expect("workflow tracker lock")
            .runs
            .values()
            .any(|entry| entry.session_id.as_deref() == Some(session_id) && wanted(entry))
    }

    /// The runs of the session that finished and whose result has not been
    /// delivered yet.
    pub fn undelivered_runs(&self, session_id: &str) -> Vec<String> {
        self.inner
            .lock()
            .expect("workflow tracker lock")
            .runs
            .values()
            .filter(|entry| entry.session_id.as_deref() == Some(session_id) && entry.result_waits())
            .map(|entry| entry.run_id.clone())
            .collect()
    }

    /// Drains unobserved terminal runs for the session, oldest first.
    pub(crate) fn take_notifications(&self, session_id: &str) -> Vec<WorkflowNotification> {
        let mut inner = self.inner.lock().expect("workflow tracker lock");
        let taken = inner
            .runs
            .values_mut()
            .filter_map(|entry| {
                if entry.session_id.as_deref() != Some(session_id)
                    || !entry.delivery.is_waiting()
                    || entry.finished.is_none()
                {
                    return None;
                }
                entry.delivery.take();
                let finished = entry.finished.clone().expect("checked above");
                Some((
                    entry.started,
                    WorkflowNotification {
                        run_id: entry.run_id.clone(),
                        workflow_name: entry.workflow_name.clone(),
                        program_digest: entry.program_digest.clone(),
                        finished,
                    },
                ))
            })
            .collect::<Vec<_>>();
        oldest_first(taken, |notification| &notification.run_id)
    }

    /// Returns drained notifications so a failed turn setup can deliver them
    /// again.
    pub(crate) fn restore_notifications(&self, notifications: &[WorkflowNotification]) {
        if notifications.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().expect("workflow tracker lock");
        for notification in notifications {
            if let Some(entry) = inner.runs.get_mut(&notification.run_id) {
                entry.delivery.put_back();
            }
        }
    }

    /// The model took `notifications`: the agent has these results.
    pub(crate) fn delivered(&self, notifications: &[WorkflowNotification]) {
        let mut inner = self.inner.lock().expect("workflow tracker lock");
        for notification in notifications {
            if let Some(entry) = inner.runs.get_mut(&notification.run_id) {
                entry.delivery.notice();
            }
        }
    }

    /// The conversation was saved with `saved` of the results the agent got.
    pub(crate) fn conversation_saved(&self, saved: SavedResults) {
        let mut any = false;
        let mut inner = self.inner.lock().expect("workflow tracker lock");
        for entry in inner.runs.values_mut() {
            any |= entry.delivery.save(saved);
        }
        drop(inner);
        if any {
            self.told.notify_waiters();
        }
    }

    /// Fires once the saved conversation has a run's result. Subscribe
    /// before reading the runs.
    pub fn told_owned(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        self.told.clone().notified_owned()
    }
}

/// What a host starts in the background, as its notice says.
pub(crate) enum BackgroundStart<'a> {
    /// A workflow source, planned with its declared default inputs or with
    /// inputs given.
    Source { default_inputs: bool },
    /// The saved plan `plan_id`.
    Plan { plan_id: &'a str },
    /// A run that existed already.
    Resume,
}

/// The notice a host shows as it starts run `run_id` of `workflow_name` in
/// the background. The TUI and the daemon share it, so a hub start reads
/// the same whichever runs it.
pub(crate) fn starting_notice(
    start: &BackgroundStart<'_>,
    workflow_name: &str,
    run_id: &str,
) -> String {
    let run = short_id(run_id);
    let started = match start {
        BackgroundStart::Source { default_inputs } => {
            let inputs = if *default_inputs {
                " Default inputs."
            } else {
                ""
            };
            format!("Starting '{workflow_name}' in the background (run {run}).{inputs}")
        }
        BackgroundStart::Plan { plan_id } => format!(
            "Starting plan {} in the background (run {run}).",
            short_id(plan_id)
        ),
        BackgroundStart::Resume => format!("Resuming run {run} in the background."),
    };
    format!("{started} Completion is delivered automatically.")
}

pub(crate) fn start_context_prompts(
    run_id: &str,
    workflow_name: &str,
    program_digest: &str,
) -> (String, String) {
    let model = format!(
        "[workflow started]\n\nrun_id: {run_id}\nworkflow: {workflow_name}\nprogram_digest: {program_digest}\nstate: running\n{START_CONTEXT_FOOTER}"
    );
    let display = format!("workflow {workflow_name} started (run {run_id})");
    (model, display)
}

/// What the model reads of `notifications`.
pub(crate) fn notification_prompt(notifications: &[WorkflowNotification]) -> String {
    let body_budget = MODEL_NOTIFICATION_BYTES
        .saturating_sub(NOTIFICATION_HEADER.len() + NOTIFICATION_FOOTER.len());
    let mut body = crate::notification_format::join_budgeted_sections(
        notifications.iter().map(format_notification_summary),
        "\n\n",
        body_budget,
        |remaining| {
            format!("... {remaining} workflow status section(s) omitted; use workflow status")
        },
    );

    let mut outputs_section = String::new();
    for notification in notifications {
        for (name, value) in &notification.finished.outputs {
            let label = format!("\n\n{}/{}:\n", notification.run_id, name);
            if outputs_section.is_empty() {
                outputs_section.push_str("\n\nWorkflow exports:");
            }
            if body.len() + outputs_section.len() + label.len() >= body_budget {
                break;
            }
            outputs_section.push_str(&label);
            let available = (body_budget.saturating_sub(body.len() + outputs_section.len()))
                .min(RESULT_EXCERPT_BYTES);
            push_excerpt(&mut outputs_section, value, available);
        }
    }
    if body.len() + outputs_section.len() <= body_budget {
        body.push_str(&outputs_section);
    }

    format!("{NOTIFICATION_HEADER}{body}{NOTIFICATION_FOOTER}")
}

impl WorkflowNotification {
    /// The run's result as a card: how it ended, why, and what it exported.
    pub(crate) fn row(&self) -> NotificationRow {
        use NotificationOutcome as Outcome;
        let finished = &self.finished;
        let (label, tone, outcome) = match finished.outcome {
            Some(WorkflowOutcome::Success) => {
                ("Completed", NotificationTone::Success, Outcome::Completed)
            }
            Some(WorkflowOutcome::Failure) => ("Failed", NotificationTone::Error, Outcome::Failed),
            Some(WorkflowOutcome::Denial) => ("Denied", NotificationTone::Error, Outcome::Failed),
            Some(WorkflowOutcome::Blocked) => ("Blocked", NotificationTone::Error, Outcome::Failed),
            Some(WorkflowOutcome::Cancellation) => {
                ("Cancelled", NotificationTone::Neutral, Outcome::Cancelled)
            }
            // Its driver failed ([`WorkflowRunTracker::mark_failed`]).
            None if finished.lifecycle == "failed" => {
                ("Failed", NotificationTone::Error, Outcome::Failed)
            }
            // The run ended without saying how, as one that needs recovery.
            None => (
                "Interrupted",
                NotificationTone::Warning,
                Outcome::Interrupted,
            ),
        };
        let mut output = String::new();
        for (name, value) in &finished.outputs {
            if !output.is_empty() {
                output.push('\n');
            }
            let room = RESULT_EXCERPT_BYTES.saturating_sub(output.len() + name.len() + 2);
            if room == 0 {
                output.push_str(rho_sdk::ASCII_ELLIPSIS);
                break;
            }
            output.push_str(&format!("{name}: "));
            push_excerpt(&mut output, value, room);
        }
        let title = format!("{label} · {}", self.workflow_name);
        let subject = NotificationSubject::Workflow {
            run: self.run_id.clone(),
        };
        let card = NotificationCard {
            title,
            sender: "workflow".into(),
            recipient: "parent".into(),
            delivery: NotificationDelivery::Received,
            tone,
            preview: NotificationPreview::Truncated,
            visibility: NotificationVisibility::Conversation,
            reference: Some(self.run_id.clone()),
            subtitle: None,
            body: finished.error.clone().unwrap_or_default(),
            output: (!output.is_empty()).then_some(output),
            details: vec![format!("run: {}", self.run_id)],
        };
        NotificationRow::single(card, subject, outcome)
    }
}

fn format_notification_summary(notification: &WorkflowNotification) -> String {
    let mut lines = vec![format!(
        "workflow {} ({}): {}",
        notification.run_id, notification.workflow_name, notification.finished.lifecycle
    )];
    if let Some(outcome) = notification.finished.outcome {
        lines.push(format!("outcome: {}", outcome.as_str()));
    }
    lines.push(format!("program_digest: {}", notification.program_digest));
    if let Some(error) = &notification.finished.error {
        lines.push(format!("error: {error}"));
    }
    if !notification.finished.nodes.is_empty() {
        lines.push("nodes:".into());
        for node in &notification.finished.nodes {
            lines.push(format!("  {} · {}", node.node_id, node.state));
        }
    }
    lines.join("\n")
}

pub(crate) fn snapshot_from_stored(run: &StoredRun) -> WorkflowFinishedSnapshot {
    let lifecycle = run.state.state.lifecycle.as_str().into();
    let outcome = run.state.state.outcome();
    let nodes = run
        .state
        .state
        .tasks()
        .map(|(node_id, state)| WorkflowNodeLine {
            node_id: node_id.to_string(),
            state: state.as_str().into(),
        })
        .collect();
    let mut outputs = Vec::new();
    if let Some(result) = run.state.state.run_result() {
        for (name, value) in &result.outputs {
            if let Some(text) = compact_output(value) {
                outputs.push((name.clone(), text));
            }
        }
    }
    WorkflowFinishedSnapshot {
        lifecycle,
        outcome,
        nodes,
        error: None,
        outputs,
    }
}

fn compact_output(value: &WorkflowValue) -> Option<String> {
    serde_json::to_string(value).ok()
}

fn push_excerpt(body: &mut String, text: &str, budget: usize) {
    if budget == 0 {
        return;
    }
    if text.len() <= budget {
        body.push_str(text);
        return;
    }
    let keep = budget.saturating_sub(rho_sdk::ASCII_ELLIPSIS.len());
    let boundary = rho_sdk::floor_char_boundary(text, keep);
    body.push_str(&text[..boundary]);
    body.push_str(rho_sdk::ASCII_ELLIPSIS);
}

#[cfg(test)]
#[path = "workflow_tracker_tests.rs"]
mod tests;

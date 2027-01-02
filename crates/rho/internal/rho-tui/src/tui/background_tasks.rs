//! One owner for the interactive TUI's background tasks.
//!
//! A feature spawns a task with a [`TaskId`] and a wrapper that turns the
//! task's result (or join error) into a [`TaskOutput`]. The event loops only
//! ask [`BackgroundTasks`] whether anything is pending or finished, apply
//! finished outputs through one dispatch point, and cancel everything on
//! shutdown. Result handling stays in each feature's module.
//!
//! Adding a task: add a [`TaskId`] variant, a [`UiOutput`] or
//! [`SessionOutput`] variant, and its arm in the matching `apply_*` below.
//! `Ui` outputs apply in every loop (idle, running turn);
//! `Session` outputs may change the session and apply only in the idle loop.

use futures_util::{future::BoxFuture, FutureExt};
use tokio::task::{AbortHandle, JoinError, JoinHandle};

use super::{
    changelog_command::ChangelogFetchResult, limits_command::LimitsFetchResult, App,
    DefaultTerminal,
};
use crate::doctor::{DoctorProbeId, DoctorProbeOutcome};
use rho_daemon_link::machines_client::older::{NotUpdated, OlderMachine};

#[cfg(test)]
#[path = "background_tasks_tests.rs"]
mod tests;

/// Identity of a registered task, used to dedupe starts and cancel by feature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TaskId {
    CatalogHydrate,
    UpdateNotice,
    CustomModels,
    SyntaxWarmup,
    InteractiveLogin,
    SetupModels,
    Providers,
    ConnectProvider,
    /// Whether the CLI a login handed the terminal to is signed in.
    ExternalLoginCheck(super::external_login::ExternalLogin),
    /// An ask for the session's pull requests.
    PullRequests,
    /// `/pr` reading the pull request it shows.
    PullRequestShow,
    /// `/pr` reading the pull requests of the sessions under this one.
    PullRequestList,
    /// What the person asked for in `/pr`.
    PullRequestAct,
    UsageLimits(Option<rho_protocol::LimitsSectionId>),
    DoctorProbe(DoctorProbeId),
    InfoRuntimes,
    InfoTree,
    SpendLoad,
    /// The one read of the Diff panel.
    Diff,
    Changelog,
    /// Which transcript path mentions are workspace files.
    PathCheck,
    /// Work of the `/machines` pages.
    Machines(super::machines::MachinesTask),
    /// Looking for linked machines whose Rho is too old.
    OlderMachines,
    /// Updating Rho on one of them.
    MachineUpdate(rho_protocol::DaemonId),
}

/// A finished task's result, routed to its feature by the dispatch point.
pub(super) enum TaskOutput {
    /// Boxed for `clippy::large_enum_variant`: it can carry a session's pull
    /// requests.
    Ui(Box<UiOutput>),
    Session(SessionOutput),
}

/// Results that only touch overlays and chrome, safe during a running turn.
pub(super) enum UiOutput {
    PullRequests(Result<super::pull_requests::Asked, JoinError>),
    PullRequestShow(Result<super::pull_request_view::Shown, JoinError>),
    PullRequestList(Result<super::pull_request_view::ListRead, JoinError>),
    PullRequestAct(Result<Box<super::pull_request_view::Ended>, JoinError>),
    UsageLimits(Option<rho_protocol::LimitsSectionId>, LimitsFetchResult),
    DoctorProbe(DoctorProbeOutcome),
    InfoRuntimes(Result<Vec<String>, JoinError>),
    InfoTree(Result<anyhow::Result<rho_sessions::session::tree::SessionTreeFacts>, JoinError>),
    SpendLoad(super::spend_overlay::LoadResult),
    Diff(Result<super::diff_view::DiffRead, JoinError>),
    Changelog(Result<ChangelogFetchResult, JoinError>),
    PathCheck(Result<super::path_links::CheckedPaths, JoinError>),
    Machines(Box<super::machines::MachinesOutput>),
    OlderMachines(anyhow::Result<Vec<OlderMachine>>),
    MachineUpdated(Box<(OlderMachine, Result<String, NotUpdated>)>),
}

/// Results that may change the session; applied only when idle.
pub(super) enum SessionOutput {
    CatalogHydrate,
    UpdateNotice(Result<Option<String>, JoinError>),
    CustomModels,
    SyntaxWarmup,
    InteractiveLogin(Box<super::login_pending::FinishedInteractiveLogin>),
    SetupModels(Vec<rho_protocol::ModelListRefresh>),
    Providers(super::provider_setup::Loaded),
    ConnectedProvider(
        Result<rho_protocol::ProviderSetupResponse, super::provider_setup::SaveFailure>,
    ),
    ExternalLoginCheck(super::external_login::CheckedLogin),
}

impl From<UiOutput> for TaskOutput {
    fn from(output: UiOutput) -> Self {
        Self::Ui(Box::new(output))
    }
}

impl From<SessionOutput> for TaskOutput {
    fn from(output: SessionOutput) -> Self {
        Self::Session(output)
    }
}

/// What cancellation does with a running task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OnCancel {
    /// Abort and wait until the task has stopped, so its resources are gone.
    Await,
    /// Abort without waiting. `spawn_blocking` work ignores abort once it
    /// runs; waiting on it would stall the event loop, so it finishes
    /// unobserved.
    Detach,
    /// Never abort; stop observing and let it finish. For work that must not
    /// stop halfway, such as writing a cache file.
    RunToCompletion,
}

struct RunningTask {
    id: TaskId,
    abort: AbortHandle,
    on_cancel: OnCancel,
    /// The join handle mapped through the feature's wrapper.
    output: BoxFuture<'static, TaskOutput>,
}

/// Background tasks owned by the interactive app. See the module docs.
#[derive(Default)]
pub(super) struct BackgroundTasks {
    running: Vec<RunningTask>,
    /// Finished outputs not yet applied, for example `Session` outputs held
    /// while a turn runs.
    ready: Vec<(TaskId, TaskOutput)>,
}

impl BackgroundTasks {
    /// Adopt the tasks bootstrap started before the app existed.
    pub(super) fn from_startup(services: &mut super::ApplicationServices) -> Self {
        let mut tasks = Self::default();
        if let Some(handle) = services.pending_update_notice.take() {
            tasks.track(TaskId::UpdateNotice, handle, OnCancel::Await, |result| {
                SessionOutput::UpdateNotice(result).into()
            });
        }
        if let Some(handle) = services.pending_custom_models.take() {
            tasks.track(
                TaskId::CustomModels,
                handle,
                OnCancel::RunToCompletion,
                |_| SessionOutput::CustomModels.into(),
            );
        }
        if let Some(handle) = services.pending_syntax_warmup.take() {
            tasks.track(TaskId::SyntaxWarmup, handle, OnCancel::Detach, |_| {
                SessionOutput::SyntaxWarmup.into()
            });
        }
        tasks
    }

    pub(super) fn spawn<T: Send + 'static>(
        &mut self,
        id: TaskId,
        future: impl std::future::Future<Output = T> + Send + 'static,
        wrap: impl FnOnce(Result<T, JoinError>) -> TaskOutput + Send + 'static,
    ) {
        self.track(id, tokio::spawn(future), OnCancel::Await, wrap);
    }

    pub(super) fn spawn_blocking<T: Send + 'static>(
        &mut self,
        id: TaskId,
        work: impl FnOnce() -> T + Send + 'static,
        wrap: impl FnOnce(Result<T, JoinError>) -> TaskOutput + Send + 'static,
    ) {
        self.track(
            id,
            tokio::task::spawn_blocking(work),
            OnCancel::Detach,
            wrap,
        );
    }

    /// Register a task spawned elsewhere, such as startup work.
    pub(super) fn track<T: Send + 'static>(
        &mut self,
        id: TaskId,
        handle: JoinHandle<T>,
        on_cancel: OnCancel,
        wrap: impl FnOnce(Result<T, JoinError>) -> TaskOutput + Send + 'static,
    ) {
        self.running.push(RunningTask {
            id,
            abort: handle.abort_handle(),
            on_cancel,
            output: async move { wrap(handle.await) }.boxed(),
        });
    }

    /// Ids of running tasks and of finished outputs not yet applied.
    pub(super) fn ids(&self) -> impl Iterator<Item = &TaskId> {
        self.running
            .iter()
            .map(|task| &task.id)
            .chain(self.ready.iter().map(|(id, _)| id))
    }

    pub(super) fn contains(&self, matches: impl Fn(&TaskId) -> bool) -> bool {
        self.ids().any(matches)
    }

    /// Whether any task is running or waiting to be applied. The event loop
    /// uses fast ticks while this holds.
    pub(super) fn has_pending(&self) -> bool {
        !self.running.is_empty() || !self.ready.is_empty()
    }

    /// Whether a finished output is waiting for the dispatch point.
    pub(super) fn has_finished(&self) -> bool {
        !self.ready.is_empty() || self.running.iter().any(|task| task.abort.is_finished())
    }

    /// Take the oldest finished output that `accepts`; the rest stay queued.
    /// Callers apply one output before taking the next, so an apply that
    /// aborts other tasks also drops their already-finished outputs.
    pub(super) fn take_next_finished(
        &mut self,
        accepts: impl Fn(&TaskOutput) -> bool,
    ) -> Option<TaskOutput> {
        let mut index = 0;
        while index < self.running.len() {
            if let Some(output) = (&mut self.running[index].output).now_or_never() {
                let task = self.running.remove(index);
                self.ready.push((task.id, output));
            } else {
                index += 1;
            }
        }
        let index = self.ready.iter().position(|(_, output)| accepts(output))?;
        Some(self.ready.remove(index).1)
    }

    /// Drop matching tasks and their unapplied outputs without waiting.
    pub(super) fn abort(&mut self, matches: impl Fn(&TaskId) -> bool) {
        for task in self.remove(matches) {
            if task.on_cancel != OnCancel::RunToCompletion {
                task.abort.abort();
            }
        }
    }

    /// Drop matching tasks and wait for [`OnCancel::Await`] tasks to stop.
    pub(super) async fn cancel(&mut self, matches: impl Fn(&TaskId) -> bool) {
        for task in self.remove(matches) {
            match task.on_cancel {
                OnCancel::Await => {
                    task.abort.abort();
                    let _ = task.output.await;
                }
                OnCancel::Detach => task.abort.abort(),
                OnCancel::RunToCompletion => {}
            }
        }
    }

    pub(super) async fn cancel_all(&mut self) {
        self.cancel(|_| true).await;
    }

    fn remove(&mut self, matches: impl Fn(&TaskId) -> bool) -> Vec<RunningTask> {
        self.ready.retain(|(id, _)| !matches(id));
        let (removed, kept) = std::mem::take(&mut self.running)
            .into_iter()
            .partition(|task| matches(&task.id));
        self.running = kept;
        removed
    }
}

impl App {
    /// Whether background work finished and waits to be applied, which
    /// repaints. Work still in flight does not count: the idle loop ticks
    /// while it runs, and would repaint on every tick.
    pub(super) fn background_ready(&self) -> bool {
        self.tasks.has_finished() || self.prompt_history.load_finished()
    }

    /// Apply finished `Ui` outputs. Every loop calls this through
    /// `update_activity_panels`.
    pub(super) fn apply_finished_ui_tasks(&mut self) -> bool {
        let mut changed = false;
        while let Some(output) = self
            .tasks
            .take_next_finished(|output| matches!(output, TaskOutput::Ui(_)))
        {
            let TaskOutput::Ui(output) = output else {
                unreachable!("only Ui outputs are accepted");
            };
            changed |= self.apply_ui_output(*output);
        }
        changed
    }

    /// Idle-loop dispatch point: apply every finished output the session can
    /// take right now.
    pub(super) async fn apply_finished_tasks(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        let mut changed = false;
        while let Some(output) = self.tasks.take_next_finished(|_| true) {
            changed |= match output {
                TaskOutput::Ui(output) => self.apply_ui_output(*output),
                TaskOutput::Session(output) => self.apply_session_output(output, terminal).await?,
            };
        }
        Ok(changed)
    }

    /// Returns whether the screen changed.
    fn apply_ui_output(&mut self, output: UiOutput) -> bool {
        match output {
            UiOutput::PullRequests(result) => self.apply_pull_requests(result),
            UiOutput::PullRequestShow(result) => self.apply_pull_request_show(result),
            UiOutput::PullRequestList(result) => self.apply_pull_request_list(result),
            UiOutput::PullRequestAct(result) => self.apply_pull_request_act(result),
            UiOutput::UsageLimits(id, result) => self.apply_limits_fetch(id, result),
            UiOutput::DoctorProbe(outcome) => self.apply_doctor_probe(&outcome),
            UiOutput::InfoRuntimes(result) => self.apply_info_runtimes_result(result),
            UiOutput::InfoTree(result) => self.apply_info_tree_result(result),
            UiOutput::SpendLoad(result) => self.apply_spend_load(result),
            UiOutput::Diff(result) => self.apply_diff(result),
            UiOutput::Changelog(result) => self.apply_changelog_fetch(result),
            UiOutput::PathCheck(result) => self.apply_path_check(result),
            UiOutput::Machines(output) => self.apply_machines(*output),
            UiOutput::OlderMachines(read) => self.apply_older_machines(read),
            UiOutput::MachineUpdated(ended) => self.apply_machine_updated(&ended.0, ended.1),
        }
    }

    /// Returns whether the screen changed.
    async fn apply_session_output(
        &mut self,
        output: SessionOutput,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        match output {
            SessionOutput::CatalogHydrate => {
                self.refresh_catalog_chrome();
                Ok(true)
            }
            SessionOutput::UpdateNotice(result) => {
                if let Ok(Some(notice)) = result {
                    self.info.services.update_notice = Some(notice);
                }
                Ok(false)
            }
            SessionOutput::CustomModels => Ok(false),
            SessionOutput::SyntaxWarmup => {
                // Rebuild history once the dump is ready so a plain first
                // paint gets roles.
                self.chat.invalidate_from(0);
                Ok(true)
            }
            SessionOutput::ConnectedProvider(result) => {
                self.provider_connected(result, terminal).await?;
                Ok(true)
            }
            SessionOutput::Providers(loaded) => {
                self.providers_loaded(loaded, terminal).await?;
                Ok(true)
            }
            SessionOutput::SetupModels(lists) => {
                self.finish_setup_retry(lists);
                Ok(true)
            }
            SessionOutput::InteractiveLogin(finished) => {
                self.apply_interactive_login(*finished, terminal).await?;
                Ok(false)
            }
            SessionOutput::ExternalLoginCheck(checked) => {
                self.apply_external_login_check(checked);
                Ok(true)
            }
        }
    }
}

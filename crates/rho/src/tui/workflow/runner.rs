//! Owner adapter that bridges durable runs into the workflow TUI.
//!
//! Snapshot projection lives in `tui::workflow::snapshot`. This module only
//! owns event delivery, cancel, and worker lifecycle.

use std::{future::Future, pin::Pin, sync::Arc};

#[cfg(debug_assertions)]
use super::event_adapter::MatrixWorkflowStart;
use super::{
    snapshot, WorkflowAction, WorkflowEvent as TuiEvent, WorkflowEventAdapter, WorkflowProgress,
    WorkflowSession, WorkflowSnapshot,
};
use rho_workflow::driver::RecoveryDecision;
use rho_workflow::driver::RuntimeError;
use rho_workflow::driver::RuntimeEvent;
use rho_workflow::driver::WorkflowRunner;
use rho_workflow::{RunId, StoredRun, WorkflowStore};

/// Shows the debug matrix's workflow run instead of one from the store, when
/// the matrix asks for it. Says whether it did.
#[cfg(debug_assertions)]
pub(crate) async fn show_workflow_matrix(start: MatrixWorkflowStart) -> anyhow::Result<bool> {
    if std::env::var_os("RHO_TUI_TEST_MODE").as_deref() == Some(std::ffi::OsStr::new("matrix")) {
        super::run(super::event_adapter::matrix_adapter(start)).await?;
        return Ok(true);
    }
    Ok(false)
}

/// Drives a run and shows it on the workflow screen.
pub(crate) struct RunnerTuiAdapter {
    runner: Arc<WorkflowRunner>,
    store: WorkflowStore,
    rho_home: std::path::PathBuf,
    run_id: RunId,
    initial: WorkflowSnapshot,
    events: tokio::sync::mpsc::UnboundedReceiver<RuntimeEvent>,
    worker: Option<tokio::task::JoinHandle<Result<StoredRun, RuntimeError>>>,
}

impl RunnerTuiAdapter {
    pub(crate) fn start(
        runner: Arc<WorkflowRunner>,
        rho_home: std::path::PathBuf,
        run: StoredRun,
        recovery: RecoveryDecision,
    ) -> anyhow::Result<Self> {
        let run_id = run.manifest.run_id;
        let initial = snapshot::from_stored_run(&run);
        let store = WorkflowStore::new(&rho_home)?;
        let (sender, events) = tokio::sync::mpsc::unbounded_channel();
        let worker_runner = Arc::clone(&runner);
        let worker =
            tokio::spawn(async move { worker_runner.drive(run_id, recovery, Some(sender)).await });
        Ok(Self {
            runner,
            store,
            rho_home,
            run_id,
            initial,
            events,
            worker: Some(worker),
        })
    }

    /// Shows the run on the workflow screen until it ends or is left, then
    /// returns it as saved.
    pub(crate) async fn show(self) -> anyhow::Result<StoredRun> {
        let store = WorkflowStore::new(&self.rho_home)?;
        let run_id = self.run_id;
        super::run(Box::new(self)).await?;
        Ok(store.load_run(run_id)?)
    }

    fn load_snapshot(&self) -> anyhow::Result<WorkflowSnapshot> {
        Ok(snapshot::from_stored_run(
            &self.store.load_run(self.run_id)?,
        ))
    }

    async fn finish_worker(&mut self) -> anyhow::Result<()> {
        if let Some(worker) = self.worker.take() {
            worker
                .await
                .map_err(|error| anyhow::anyhow!("workflow runner task failed: {error}"))??;
        }
        Ok(())
    }
}

impl WorkflowEventAdapter for RunnerTuiAdapter {
    fn session(&self) -> WorkflowSession {
        WorkflowSession::Owner
    }

    fn initial_snapshot(&self) -> WorkflowSnapshot {
        self.initial.clone()
    }

    fn run_directory(&self) -> Option<std::path::PathBuf> {
        Some(rho_workflow::WorkflowLayout::new(&self.rho_home).run(self.run_id))
    }

    fn next_event(
        &mut self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Option<TuiEvent>>> + Send + '_>> {
        Box::pin(async move {
            match self.events.recv().await {
                Some(RuntimeEvent::NodeProgress {
                    node,
                    attempt,
                    message,
                    detail,
                    completed,
                    total,
                }) => Ok(Some(TuiEvent::Progress {
                    node,
                    progress: WorkflowProgress {
                        attempt,
                        completed,
                        total,
                        message,
                        detail,
                    },
                })),
                Some(_) => self
                    .load_snapshot()
                    .map(|snapshot| Some(TuiEvent::Snapshot(snapshot))),
                None => {
                    self.finish_worker().await?;
                    Ok(None)
                }
            }
        })
    }

    fn send(
        &mut self,
        action: WorkflowAction,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            match action {
                WorkflowAction::Cancel => {
                    self.runner.cancellation_request(self.run_id).request()?;
                }
                #[cfg(any(test, debug_assertions))]
                WorkflowAction::ConfirmPlan | WorkflowAction::ConfirmResume => {
                    anyhow::bail!("the workflow plan was already confirmed")
                }
            }
            Ok(())
        })
    }

    fn finish(&mut self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move { self.finish_worker().await })
    }

    fn shutdown(&mut self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.runner.cancellation_request(self.run_id).request()?;
            self.finish_worker().await
        })
    }
}

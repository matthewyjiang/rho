//! Separate terminal mode for observing and controlling a workflow run.
//!
//! [`runner::RunnerTuiAdapter`] owns a run and drives it, and the workflow hub
//! watches one it does not own. Each is an
//! [`event_adapter::WorkflowEventAdapter`]: it passes durable snapshots to the
//! screen and applies every action before acknowledging the matching update.
//! This keeps runner policy out of the screen and lets every error path
//! restore the terminal in one place.
//!
//! The caller must select this mode only for interactive input and output
//! with no explicit text or JSONL format. In debug builds it must first try
//! [`show_workflow_matrix`], before store lookup.

mod app;
mod control;
mod dag;
mod dag_pane;
mod details;
mod event_adapter;
mod input;
mod json_outline;
mod output;
mod runner;
pub(super) mod snapshot;
mod state;
mod view;

pub(super) use app::run;
pub(super) use event_adapter::{
    WorkflowAction, WorkflowEvent, WorkflowEventAdapter, WorkflowProgress, WorkflowSession,
    WorkflowSnapshot,
};
pub(crate) use runner::RunnerTuiAdapter;

#[cfg(debug_assertions)]
pub(crate) use event_adapter::MatrixWorkflowStart;
#[cfg(debug_assertions)]
pub(crate) use runner::show_workflow_matrix;

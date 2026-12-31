//! The subagent rows of a daemon session's agent rail: the status of each
//! run the daemon's jobs name (`daemon_jobs`), read from the run's artifact
//! directory, which the daemon writes under the rho home this process
//! shares. `/attach` then opens a run's artifacts from the same directory.
//! The sessions the session started have rows too (`daemon_started`).
//! A finished run's cost there joins the session's subagent cost, as the
//! in-process subagent manager's does (`app_loop.rs`).
//!
//! A run followed up after it finished runs again under the same id, as a
//! new job writing the same artifacts. Its status no longer being terminal
//! says a new attempt began, so what the rail remembered of the last one,
//! its delivery and its cost, no longer holds.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use rho_protocol::{display::NotificationCard, JobSummary};

use super::{
    daemon_job::Waits,
    daemon_jobs::{session_jobs, ENDED_RETENTION},
    App,
};
use rho_other_agents::subagent::{self, RunStatus};
use rho_sessions::{session::SessionPersistence, subagent_storage, tools::agent::SubagentSnapshot};

/// What the agent rail remembers between job lists.
#[derive(Default)]
pub(super) struct SubagentRuns {
    /// Each run's artifact directory, resolved once.
    directories: HashMap<String, PathBuf>,
    /// The finished runs whose result the transcript shows delivered:
    /// their rows left the rail with it.
    delivered: HashSet<String>,
    /// The finished runs whose cost the session's subagent cost counts.
    costed: HashSet<String>,
}

impl SubagentRuns {
    /// The status of `run`, read from its artifact directory.
    fn status(&mut self, run: &str) -> Option<RunStatus> {
        if !self.directories.contains_key(run) {
            let directory = subagent_storage::resolve_run_directory(run).ok()?;
            self.directories.insert(run.to_owned(), directory);
        }
        subagent::read_status(&self.directories[run].join(subagent::RESULT_FILE_NAME))
    }

    /// What `run`, as `status` has it, adds to the session's subagent cost
    /// in USD micros: its cost the first time it is seen finished, else
    /// nothing.
    fn claim_cost(&mut self, run: &str, status: &RunStatus) -> u64 {
        if !status.state.is_terminal() || !self.costed.insert(run.to_owned()) {
            return 0;
        }
        status.total_cost_usd.map_or(0, subagent::usd_to_micros)
    }
}

/// Who each subagent of `session` with an open question waits on, by its
/// run: `jobs` has the question among the session's own requests, since the
/// session's clients answer it, and the run's own status does not say.
pub(super) fn asking_runs(jobs: &[JobSummary], session: &str) -> HashMap<String, Waits> {
    let mut asking = HashMap::new();
    let requests = session_jobs(jobs, session)
        .filter_map(|job| job.live.as_ref())
        .flat_map(|live| &live.inputs);
    for request in requests {
        let Some(subagent) = &request.subagent else {
            continue;
        };
        if request.for_person() {
            asking.insert(subagent.run.clone(), Waits::Person);
        } else {
            asking.entry(subagent.run.clone()).or_insert(Waits::Session);
        }
    }
    asking
}

impl App {
    /// Puts `jobs`, the followed session's subagent jobs worth showing at
    /// `now` (Unix seconds), on the agent rail, those `asking` names as
    /// waiting for an answer. A run whose status cannot be read has no row.
    pub(super) fn show_daemon_subagents(
        &mut self,
        jobs: &[&JobSummary],
        asking: &HashMap<String, Waits>,
        now: u64,
    ) {
        // One row per run: an ended job and the job following it up read
        // the same artifacts.
        let mut listed = HashSet::new();
        let snapshots: Vec<_> = jobs
            .iter()
            .filter_map(|job| job.run.clone())
            .filter(|run| listed.insert(run.clone()))
            .filter_map(|run| {
                let runs = &mut self.daemon_rail.subagents;
                let status = runs.status(&run)?;
                if !status.state.is_terminal() {
                    runs.delivered.remove(&run);
                    runs.costed.remove(&run);
                } else if runs.delivered.contains(&run) {
                    return None;
                }
                let cost = runs.claim_cost(&run, &status);
                self.usage.extra.subagent = self.usage.extra.subagent.saturating_add(cost);
                let done = status.state.is_terminal();
                let ended_long_ago = status.finished_at.is_some_and(|finished| {
                    now.saturating_sub(finished) >= ENDED_RETENTION.as_secs()
                });
                (!done || !ended_long_ago).then(|| SubagentSnapshot {
                    id: run,
                    agent_id: status.agent_id.clone().unwrap_or_else(|| "agent".into()),
                    title: status.title.clone(),
                    elapsed: status.elapsed_duration(now).unwrap_or_default(),
                    done,
                    prior_notices: Vec::new(),
                    // The rail does not show it.
                    persistence: SessionPersistence::Saved,
                    status,
                })
            })
            .collect();
        if self.agent_rail.ingest_runs(snapshots, asking) {
            self.refresh_attach_picker();
        }
    }

    /// The transcript shows `card`, a result or message the model was
    /// given. When it names a finished run, that run's result is delivered,
    /// so its row leaves the rail now, as an in-process row does, instead
    /// of once its retention passed.
    pub(super) fn daemon_result_delivered(&mut self, card: &NotificationCard) {
        let Some(run) = &card.reference else {
            return;
        };
        let runs = &mut self.daemon_rail.subagents;
        // A running subagent's message names its run too; its row stays.
        let Some(status) = runs.status(run).filter(|status| status.state.is_terminal()) else {
            return;
        };
        // Its row leaves before a job list may see it finished.
        let cost = runs.claim_cost(run, &status);
        self.usage.extra.subagent = self.usage.extra.subagent.saturating_add(cost);
        runs.delivered.insert(run.clone());
        if self.agent_rail.remove_run(run) {
            self.refresh_attach_picker();
        }
    }
}

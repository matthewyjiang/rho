//! One follow per live link. A job can arrive before session control saves
//! the start, so join the two again on a start as well as a job change.

use std::{collections::HashMap, sync::Arc};

use rho_protocol::{
    methods::JobListQueried, Client, DaemonFeature, DaemonId, FinishedJobs, JobChangedParams,
    JobKind, JobListQuery, JobSummary, SessionId,
};
use serde::{Serialize, Serializer};
use tokio::{sync::mpsc, task::JoinSet};

use super::{unix_ms, ChildStarter, RemoteChild, RemoteChildren};
use crate::app::mesh::{reach::MeshReach, supervisor::ask};

pub(in crate::app::mesh) fn follow(
    upkeep: &mut JoinSet<()>,
    machine: &DaemonId,
    client: &Arc<Client>,
) -> Option<mpsc::Sender<JobChangedParams>> {
    let reach = MeshReach::get()?;
    if !client
        .daemon_features()
        .contains(&DaemonFeature::LinkedJobChanges)
    {
        return None;
    }
    // Hand off one delta at a time. Persistence never runs on this path.
    let (send, mut changes) = mpsc::channel(1);
    let client = Arc::clone(client);
    let machine = machine.clone();
    upkeep.spawn(async move {
        let query = JobListQuery::following(FinishedJobs::Include).counting_turn_time();
        let Some(Ok(mut list)) = ask::<JobListQueried>(&client, &query).await else {
            tracing::warn!(target: "rho_coding_agent::app::mesh::children::follow", %machine, "could not follow the jobs this machine started");
            return;
        };
        let mut starts = reach.children.0.started.subscribe();
        let here = reach.this.identity().id;
        loop {
            let save = {
                let mut children = reach.children.lock();
                if !reach.links.current(&machine, &client) {
                    return;
                }
                reach
                    .children
                    .refresh(&mut children, &here, &machine, &list.jobs)
            };
            if save {
                reach.children.save_followed();
            }
            tokio::select! {
                change = changes.recv() => match change {
                    Some(change) => list.apply(change),
                    None => return,
                },
                _ = starts.changed() => (),
            }
        }
    });
    Some(send)
}

impl RemoteChildren {
    pub(super) fn refresh(
        &self,
        children: &mut [RemoteChild],
        here: &DaemonId,
        machine: &DaemonId,
        jobs: &[JobSummary],
    ) -> bool {
        let by_session: HashMap<&SessionId, _> = jobs
            .iter()
            .filter_map(|job| Some((job.session.as_ref()?, job)))
            .collect();
        let mut changed = false;
        let mut save = false;
        for child in children
            .iter_mut()
            .filter(|child| child.address.machine == *machine && child.detached_since.is_none())
        {
            let job = by_session
                .get(&child.address.session)
                .copied()
                .filter(|job| child.starter.matches(here, job));
            if job == child.job.as_ref() {
                continue;
            }
            changed = true;
            // A job that disappeared may just have become private or been
            // forgotten on unload. Keep the record, not its live contents.
            if child.job.as_ref().map(Saved::from) != job.map(Saved::from) {
                save = true;
            }
            child.job = job.cloned();
            if let Some(job) = job {
                child.title.clone_from(&job.title);
                child.state = Some(job.state);
                child.updated_at = unix_ms() / 1000;
            }
        }
        if changed {
            self.0.changed.send_replace(());
        }
        save
    }
}

impl ChildStarter {
    fn matches(&self, here: &DaemonId, job: &JobSummary) -> bool {
        if job.kind != JobKind::Session || job.parent.is_some() {
            return false;
        }
        match (self, &job.parent_address, &job.started_by_machine) {
            (Self::Session { parent, .. }, Some(address), None) => {
                address.machine == *here && address.session == *parent
            }
            (Self::Holder { holder }, None, Some(starter)) => {
                starter.machine == *here && starter.via.as_ref() == Some(holder)
            }
            _ => false,
        }
    }
}

/// Only the required identity and times and the fields for a sleeping
/// machine. Never write a question, command, usage or future job field.
#[derive(Serialize, PartialEq)]
struct Saved<'a> {
    id: &'a rho_protocol::JobId,
    kind: &'a JobKind,
    session: &'a Option<SessionId>,
    workspace: &'a std::path::Path,
    created_at: u64,
    updated_at: u64,
    title: &'a Option<String>,
    state: rho_protocol::JobState,
    agent: &'a Option<String>,
    engine: &'a Option<rho_protocol::AgentRuntime>,
}

impl<'a> From<&'a JobSummary> for Saved<'a> {
    fn from(job: &'a JobSummary) -> Self {
        Self {
            id: &job.id,
            kind: &job.kind,
            session: &job.session,
            workspace: &job.workspace,
            created_at: job.created_at,
            updated_at: job.updated_at,
            title: &job.title,
            state: job.state,
            agent: &job.agent,
            engine: &job.engine,
        }
    }
}

pub(super) fn save_job<S: Serializer>(
    job: &Option<JobSummary>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    job.as_ref().map(Saved::from).serialize(serializer)
}

//! `list`: the sessions of this machine, of one linked machine, or of
//! every machine (`machine: "*"`), the most recently changed first.
//!
//! A list of every machine asks each at once and lists those that answer:
//! one that cannot be reached, or does not answer within
//! [`PEER_TIMEOUT`](super::router::PEER_TIMEOUT), is named with its error
//! instead (`ListResult::unreachable`), never holding up the rest.

use std::collections::HashMap;

use futures_util::future::join_all;
use rho_protocol::{JobId, JobKind, JobSummary, SessionId};

use super::{
    canonical, catalog, jobs_of,
    params::{ListFailure, ListParams, ListResult, SessionEntry},
    router::{qualified, Reached, Routed, Target},
    workspaces_of, Caller, ControlError, SessionControl,
};
use crate::app::mesh::{children::Heard, reach::MeshReach};

/// What `list` names every machine with.
const EVERY_MACHINE: &str = "*";

impl SessionControl {
    /// The sessions the grant reaches on the machines `params` names,
    /// whoever opened them. Those a daemon does not have loaded take their
    /// title from its catalog; a catalog it cannot read costs the titles,
    /// not the list.
    pub(super) async fn list(
        &self,
        caller: &Caller,
        params: ListParams,
    ) -> Result<ListResult, ControlError> {
        let limit = params.limit()?;
        let every = params.machine.as_deref() == Some(EVERY_MACHINE);
        let targets: Vec<Result<Target, (String, ControlError)>> = if every {
            let linked = MeshReach::get().map_or_else(Vec::new, |reach| reach.links.machines());
            std::iter::once(Ok(Target::Local))
                .chain(linked.into_iter().map(|machine| {
                    self.machine(caller, Some(&machine.name))
                        .map_err(|error| (machine.name, error))
                }))
                .collect()
        } else {
            vec![Ok(self.machine(caller, params.machine.as_deref())?)]
        };
        let listed = join_all(targets.into_iter().map(|target| async {
            let target = target?;
            let named = match &target {
                Target::Local => None,
                Target::Peer(machine) => Some(machine.name.clone()),
            };
            self.list_on(caller, &target, &params, limit)
                .await
                .map_err(|error| (named.unwrap_or_else(|| "this machine".to_owned()), error))
        }))
        .await;
        let mut result = ListResult::default();
        for listed in listed {
            match listed {
                Ok((sessions, more)) => {
                    result.sessions.extend(sessions);
                    result.more |= more;
                }
                // One machine asked: its error is the call's.
                Err((_, error)) if !every => return Err(error),
                Err((machine, error)) => result.unreachable.push(ListFailure {
                    machine,
                    error: error.to_string(),
                }),
            }
        }
        result
            .sessions
            .sort_by_key(|entry| std::cmp::Reverse(entry.updated_at));
        result.more |= result.sessions.len() > limit;
        result.sessions.truncate(limit);
        Ok(result)
    }

    /// The first `limit` sessions of `target` that `params` keeps, and
    /// whether more matched.
    async fn list_on(
        &self,
        caller: &Caller,
        target: &Target,
        params: &ListParams,
        limit: usize,
    ) -> Result<(Vec<SessionEntry>, bool), ControlError> {
        let reached = self.reached(caller, target)?;
        // Another machine records its own workspaces' canonical paths.
        let workspace = match (&params.workspace, target) {
            (None, _) => None,
            (Some(path), Target::Local) => Some(canonical(path)?),
            (Some(path), Target::Peer(_)) => Some(super::absolute(path)?.to_path_buf()),
        };
        let jobs = jobs_of(&reached).await?;
        let writers: HashMap<JobId, SessionId> = jobs
            .iter()
            .filter_map(|job| Some((job.id.clone(), job.session.clone()?)))
            .collect();
        let mut jobs: Vec<JobSummary> = jobs
            .into_iter()
            .filter(|job| job.kind == JobKind::Session && job.session.is_some())
            .filter(|job| {
                workspaces_of(job)
                    .into_iter()
                    .any(|place| caller.grant.scope.workspaces.allows(place))
            })
            .filter(|job| {
                workspace
                    .as_ref()
                    .is_none_or(|only| workspaces_of(job).into_iter().any(|place| place == only))
            })
            .filter(|job| params.keeps(job))
            .collect();
        jobs.sort_by_key(|job| std::cmp::Reverse(job.updated_at));
        let more = jobs.len() > limit;
        jobs.truncate(limit);
        // A loaded session's title is the saved one already, so only the
        // unloaded ones are looked up.
        let unloaded = jobs
            .iter()
            .filter(|job| job.live.is_none())
            .filter_map(|job| Some((job.session.as_ref()?, job.workspace.as_path())));
        let mut saved = match catalog::titles(&reached, unloaded).await {
            Ok(saved) => saved,
            Err(error) => {
                tracing::warn!(%error, "could not read the saved sessions' titles; listing without them");
                HashMap::new()
            }
        };
        let sessions = jobs
            .into_iter()
            .filter_map(|job| {
                let parent_address = job.parent_address.clone();
                let mut entry = SessionEntry::of_job(job, &writers, &mut saved)?;
                // A parent its machine's own job writes is a session there.
                if let Reached::Peer { machine, .. } = &reached {
                    entry.parent = entry.parent.map(|parent| qualified(&machine.name, &parent));
                }
                if entry.parent.is_none() {
                    entry.parent = parent_address.map(|address| self.shown_address(&address));
                }
                Some(shown_on(&reached, entry))
            })
            .collect();
        Ok((sessions, more))
    }
}

/// `entry`, a session of `reached`, as results name it: a linked machine's
/// qualified, with what it says of a remote child of this machine
/// recorded.
fn shown_on(reached: &Reached<'_>, mut entry: SessionEntry) -> SessionEntry {
    let Reached::Peer { machine, .. } = reached else {
        return entry;
    };
    let at = Routed {
        target: reached.target(),
        session: entry.session.clone(),
    };
    if let (Some(reach), Some(address)) = (MeshReach::get(), at.address()) {
        reach.children.heard(
            &address,
            Heard {
                machine: Some(machine.name.clone()),
                title: entry.title.clone(),
                state: Some(entry.state),
            },
        );
    }
    entry.session = at.shown();
    entry
}

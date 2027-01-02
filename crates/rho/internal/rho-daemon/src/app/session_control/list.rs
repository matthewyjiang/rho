//! `list`: the sessions of this machine, of one linked machine, or of
//! every machine (`machine: "*"`), the most recently changed first.
//!
//! A list of every machine asks each at once and lists those that answer:
//! one that cannot be reached, or does not answer within
//! [`PEER_TIMEOUT`](super::router::PEER_TIMEOUT), is named with its error
//! instead (`ListResult::unreachable`), never holding up the rest.

use std::collections::HashMap;

use futures_util::future::join_all;
use rho_protocol::{
    methods::JobList, JobId, JobKind, JobListParams, JobSummary, SessionId, Starter,
};

use super::{
    canonical, catalog,
    params::{ListFailure, ListParams, ListResult, SessionEntry},
    router::{elsewhere, permit_peer, qualified, MachineError, Reached, Target},
    workspaces_of, Caller, ControlError, SessionControl,
};
use crate::app::mesh::reach::MeshReach;
use rho_bot::is_saved_chat;
use rho_sessions::session::handles::EVERY_MACHINE;

/// The linked machines a caller asks when it asks every one.
pub(super) struct LinkedMachines {
    pub(super) reached: Vec<Target>,
    /// Those it may not reach now, by name, with why.
    pub(super) refused: Vec<(String, ControlError)>,
}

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
        let mut result = ListResult::default();
        let targets = if every {
            let named = "a list of every machine";
            let linked = self.linked_machines(caller, named)?;
            result.unreachable = linked
                .refused
                .into_iter()
                .map(|(machine, error)| ListFailure {
                    machine,
                    error: error.to_string(),
                })
                .collect();
            std::iter::once(Target::Local)
                .chain(linked.reached)
                .collect()
        } else {
            vec![self.machine(caller, params.machine.as_deref())?]
        };
        let listed = join_all(targets.iter().map(|target| async {
            let named = target.machine_name().unwrap_or("this machine").to_owned();
            self.list_on(&target.caller(caller), target, &params, limit)
                .await
                .map_err(|error| (named, error))
        }))
        .await;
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

    /// Every linked machine, as `caller` reaches it. `named` says what asked
    /// for them, for a rho that has no links.
    pub(super) fn linked_machines(
        &self,
        caller: &Caller,
        named: &str,
    ) -> Result<LinkedMachines, ControlError> {
        let Some(reach) = MeshReach::get() else {
            return Err(ControlError::Machine(MachineError::NoLinks {
                named: named.to_owned(),
                machine: EVERY_MACHINE.to_owned(),
            }));
        };
        let mut linked = LinkedMachines {
            reached: Vec::new(),
            refused: Vec::new(),
        };
        // A caller learns no name of a machine its grant does not reach.
        for machine in reach.links.machines() {
            if !super::router::names(&caller.grant, &machine) {
                continue;
            }
            let name = machine.name.clone();
            match permit_peer(reach, caller, machine) {
                Ok(target) => linked.reached.push(target),
                Err(error) => linked.refused.push((name, error)),
            }
        }
        Ok(linked)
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
        let reached = self.reached(target)?;
        // Another machine records its own workspaces' canonical paths.
        let workspace = match (&params.workspace, target) {
            (None, _) => None,
            (Some(path), Target::Local) => Some(canonical(caller, path)?),
            (Some(path), Target::Peer(_)) => Some(elsewhere(path)?.to_path_buf()),
        };
        let jobs = reached
            .read::<JobList>(&JobListParams::default())
            .await?
            .jobs;
        let writers: HashMap<JobId, SessionId> = jobs
            .iter()
            .filter_map(|job| Some((job.id.clone(), job.session.clone()?)))
            .collect();
        let mut jobs: Vec<JobSummary> = jobs
            .into_iter()
            .filter(|job| job.kind == JobKind::Session && job.session.is_some())
            // The bot's chat is its person's alone.
            .filter(|job| {
                let session = job.session.as_ref();
                let is_chat = |id: &SessionId| is_saved_chat(id.as_str(), &job.workspace);
                *target != Target::Local || !session.is_some_and(is_chat)
            })
            .filter(|job| {
                workspaces_of(job)
                    .into_iter()
                    .any(|place| caller.grant.scope.workspaces.allows(place))
            })
            .filter(|job| {
                workspace.as_ref().is_none_or(|only| {
                    workspaces_of(job)
                        .into_iter()
                        .any(|place| rho_other_agents::paths::same(place, only))
                })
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
        let mut saved = catalog::titles(&reached, unloaded).await;
        let sessions = jobs
            .into_iter()
            .filter_map(|job| {
                let linked = job.started_by.as_ref().and_then(Starter::linked_session);
                let mut entry = SessionEntry::of_job(job, &writers, &mut saved)?;
                // A parent its machine's own job writes is a session there.
                if let Reached::Peer { machine, .. } = &reached {
                    entry.parent = entry.parent.map(|parent| qualified(&machine.name, &parent));
                }
                if entry.parent.is_none() {
                    entry.parent = linked.map(|address| self.shown_address(caller, &address));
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
    reached.heard(&entry.session, entry.title.clone(), Some(entry.state));
    entry.session = qualified(&machine.name, &entry.session);
    entry
}

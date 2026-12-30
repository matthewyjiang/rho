//! What says whether a session is Done ([`SessionSeen`]), kept on the job
//! of its turns so it outlives the daemon's restarts and every client of
//! the daemon reads the same: when the session's last turn ended, stamped
//! as each transition moves the job ([`turn_moved`]), and when a person
//! last saw the session after that (`rho/session/seen`).
//!
//! The rule is the one rho-ui kept on its own before: a turn's end makes
//! the session Done, and seeing the session, or a new turn, clears it. A
//! new turn clears both times, so a session at work is never Done and
//! seeing it changes nothing: its turn's end, once it comes, is Done until
//! a person sees it after.
//! A turn of the bot's private chat that completed and told its person
//! nothing ([`JobRegistry::told_nothing`]) is no news: its end counts as
//! seen, and an earlier end that nobody saw stays unseen, with its own time,
//! by which a client knows that it is no new one. One cancelled or cut short by
//! the daemon's end counts as any other, until the next turn starts.
//!
//! Seeing a session that is not Done writes nothing, so a client may say
//! so each time it shows the session, but for the first time after a push
//! about its surfaces, which lets the next one go (`registry_waiting.rs`), and
//! while a turn runs after an end that nobody saw.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use rho_protocol::SessionSeen;

use super::{finished::Work, persist, starter::latest_session_jobs, JobRegistry, Presence};
use crate::app::daemon_host::jobs::{
    unix_now_ms, JobEvent, JobId, JobRecord, JobState, JobSubject, TurnEnd,
};
use rho_sessions::app::session_address::Addressed;

/// Where the worktree was that was added for `record`'s session, if the daemon
/// removed it.
fn removed_from(record: &JobRecord) -> Option<&Path> {
    record.removed_worktree()?;
    Some(&record.worktree.as_ref()?.path)
}

/// Moves a session job's seen state on by `event`, at `now_ms` (unix
/// milliseconds): a turn that ends, however it ends, stamps its end, unless
/// it completed and told its person nothing (see the module docs), and
/// one that starts or queues clears both times, since any seeing so far
/// came before the end to come. Clearing the seeing too keeps a clock that
/// steps back before that end from hiding its Done. A subagent's or
/// workflow's end is for the session that started it to read, so their
/// jobs keep none.
pub(super) fn turn_moved(record: &mut JobRecord, event: &JobEvent, now_ms: u64) {
    match record.subject {
        JobSubject::Session { .. } => {}
        JobSubject::Subagent { .. } | JobSubject::Workflow { .. } => return,
    }
    match event {
        // Nothing to come back to: what came before it is kept.
        JobEvent::TurnEnded(TurnEnd::Interrupted | TurnEnd::Cancelled) if record.told_nothing => {
            record.seen = SessionSeen::new(Some(now_ms), /*seen_at_ms*/ None);
        }
        JobEvent::TurnEnded(_) => {
            let unseen = record.unseen_before_turn.take();
            let (ended, seen) = match (std::mem::take(&mut record.told_nothing), unseen) {
                (true, Some(earlier)) => (earlier, None),
                (true, None) => (now_ms, Some(now_ms)),
                (false, _) => (now_ms, None),
            };
            record.seen = SessionSeen::new(Some(ended), seen);
        }
        JobEvent::TurnStarted | JobEvent::TurnQueued => {
            let told_nothing = std::mem::take(&mut record.told_nothing);
            // A queued turn starts later, with nothing left to keep.
            if record.seen.ended_unseen() && !told_nothing {
                record.unseen_before_turn = record.seen.turn_ended_at_ms;
            }
            record.seen = SessionSeen::default();
        }
        JobEvent::Admitted
        | JobEvent::SlotWanted
        | JobEvent::InputOpened
        | JobEvent::InputSettled
        | JobEvent::ConversationMoved => {}
    }
}

/// The session `record`'s job runs the turns of, if it is a session job.
fn turns_of(record: &JobRecord) -> Option<&rho_sdk::SessionId> {
    match &record.subject {
        JobSubject::Session { session } => Some(session),
        JobSubject::Subagent { .. } | JobSubject::Workflow { .. } => None,
    }
}

impl JobRegistry {
    /// The turn under way of job `id`, which is about to end, told its person
    /// nothing, and how it ends is no news to them either.
    pub(in crate::app::daemon_host) fn told_nothing(&self, id: &JobId) {
        if let Some(record) = self.lock().get_mut(id) {
            record.told_nothing = true;
        }
    }

    /// Records that a person saw `session` now, on the latest job of its
    /// turns, when its last turn ended since they last did, and wakes the
    /// job list's followers. Answers what that job says after; `None` when
    /// no job ran the session's turns, or the session is not there.
    pub(in crate::app::daemon_host) fn see(
        &self,
        session: &rho_sdk::SessionId,
    ) -> Option<SessionSeen> {
        self.see_at(session, unix_now_ms())
    }

    /// [`Self::see`] at `now`, in unix milliseconds.
    pub(super) fn see_at(&self, session: &rho_sdk::SessionId, now: u64) -> Option<SessionSeen> {
        let mut jobs = self.lock();
        let record = jobs
            .values_mut()
            .filter(|record| turns_of(record) == Some(session) && record.presence.is_there())
            .max_by(|a, b| a.order().cmp(&b.order()))?;
        let unseen = record.seen.ended_unseen();
        let ended = record.seen.turn_ended_at_ms;
        // In whole seconds, as the job keeps it.
        let moved_at_ms = record.updated_at * 1_000;
        let came_back = record.waiting.person_saw(moved_at_ms, now);
        let ended = ended.filter(|_| unseen);
        if let Some(ended) = ended {
            // Never before the end it clears, should the clock have gone
            // back since.
            record.seen.seen_at_ms = Some(now.max(ended));
        }
        let saw_earlier = record.unseen_before_turn.take().is_some();
        if ended.is_some() || came_back || saw_earlier {
            persist(&self.store, record);
            self.changed.notify_waiters();
        }
        Some(record.seen)
    }

    /// The workspace of each session whose worktree the daemon removed, by
    /// session id: what a reopen adds back, as the latest job of the
    /// session's turns says ([`Self::session_job`]), or for one without a
    /// worktree of its own the job of the session whose it worked in.
    pub(in crate::app::daemon_host) fn pruned_worktrees(&self) -> HashMap<String, PathBuf> {
        let jobs = self.lock();
        let removed: HashSet<&Path> = jobs.values().filter_map(removed_from).collect();
        latest_session_jobs(jobs.values())
            .into_iter()
            .filter(|(_, record)| match &record.worktree {
                Some(_) => removed_from(record).is_some(),
                None => record.workspace.ancestors().any(|at| removed.contains(at)),
            })
            .map(|(id, record)| (id.to_string(), record.workspace.clone()))
            .collect()
    }

    /// The job, and its session, that says how the worktree `workspace` was in
    /// is added back, if the daemon removed it.
    pub(in crate::app::daemon_host) fn removed_worktree_at(
        &self,
        workspace: &Path,
    ) -> Option<(JobId, rho_sdk::SessionId)> {
        let jobs = self.lock();
        let owner = jobs
            .values()
            .find(|job| removed_from(job).is_some_and(|path| workspace.starts_with(path)))?;
        Some((owner.id.clone(), owner.subject.session()?.clone()))
    }

    /// Whether `path` is in the folder of a job whose worktrees were removed
    /// and aren't all back, and whose session is still there to get them back.
    /// Every open asks this, so it copies no record.
    pub(in crate::app::daemon_host) fn is_half_back(&self, path: &Path) -> bool {
        self.lock().values().any(|job| {
            !job.worktrees_removed.is_empty()
                && job.presence != Presence::Deleted
                && job
                    .worktree
                    .as_ref()
                    .is_some_and(|worktree| path.starts_with(&worktree.path))
        })
    }

    /// What the latest job of the turns of each session `ids` names says
    /// of it for a session list, in order ([`JobListing`]); empty for a
    /// session no job ran the turns of. One pass over the jobs, however
    /// many sessions are asked, which keeps only what is of those.
    pub(in crate::app::daemon_host) fn listing_of<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Vec<JobListing> {
        let ids: Vec<&str> = ids.into_iter().collect();
        if ids.is_empty() {
            return Vec::new();
        }
        let asked: HashSet<&str> = ids.iter().copied().collect();
        let is_asked = |session: &&rho_sdk::SessionId| asked.contains(session.as_str());
        let jobs = self.lock();
        // Those of them that started a job still in progress, and when a
        // daemon's end last cut one off since their last turn.
        let (mut waited_on, mut cut_off) = (HashSet::new(), HashMap::new());
        let each = jobs.values().inspect(|record| {
            let runs = record.state.in_progress();
            if runs || record.state == JobState::Ended(TurnEnd::Interrupted) {
                let parent = record.parent.as_ref().and_then(|id| jobs.get(id));
                let session = parent.and_then(|parent| parent.subject.session());
                if let Some((parent, session)) = parent.zip(session.filter(is_asked)) {
                    if runs {
                        waited_on.insert(session);
                    }
                    let last = cut_off.entry(session).or_default();
                    *last = parent.yet_to_hear_of(record).max(*last);
                }
            }
        });
        let each = each.filter(|record| turns_of(record).is_some_and(|id| is_asked(&id)));
        let latest: HashMap<&str, (&rho_sdk::SessionId, &JobRecord)> = latest_session_jobs(each)
            .into_iter()
            .map(|(id, record)| (id.as_str(), (id, record)))
            .collect();
        ids.into_iter()
            .map(|id| {
                latest
                    .get(id)
                    .map(|(id, record)| JobListing {
                        seen: record.seen,
                        parent_address: record
                            .parent_address
                            .clone()
                            .and_then(Addressed::into_remote),
                        started_by_machine: record.started_by_machine.clone(),
                        work: Work::of(
                            record,
                            waited_on.contains(id),
                            cut_off.get(id).copied().flatten(),
                        ),
                    })
                    .unwrap_or_default()
            })
            .collect()
    }
}

/// What a session's job says of it for a session list
/// ([`JobRegistry::listing_of`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::app::daemon_host) struct JobListing {
    /// When its last turn ended and a person last saw it since.
    pub(in crate::app::daemon_host) seen: SessionSeen,
    /// The linked machine's session that started it, if one did.
    pub(in crate::app::daemon_host) parent_address: Option<rho_protocol::SessionAddress>,
    /// The linked machine that started it with no session of its own, if
    /// one did.
    pub(in crate::app::daemon_host) started_by_machine: Option<rho_protocol::MachineStarter>,
    /// What says whether its work is over.
    pub(in crate::app::daemon_host) work: Work,
}

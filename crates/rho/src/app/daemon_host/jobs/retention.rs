//! Which job records the daemon forgets: a deleted session's
//! ([`of_session`]), and the oldest ended subagent and workflow runs beyond
//! the newest [`ENDED_RUNS_KEPT`]. Without a cap the store, and every
//! `rho/job/list`, grows by each run a session starts. Also which it only
//! hides, with a session that is not there ([`of_absent`]).
//!
//! The cap never takes a session's job, whose record holds the worktree and
//! grant that reopening the session reads, nor a run that a kept job descends
//! from, which `runs_under` walks to find the session it runs under, so it
//! may keep a few more.

use std::collections::{BTreeMap, HashSet};

use super::{JobId, JobRecord, JobSubject, Keeping};

/// How many ended subagent and workflow runs the daemon keeps.
///
/// Measured on a heavy user's daemon (2026-11-30): 508 ended subagent runs
/// over 8 days, 74 a day at the median and 100 on the busiest day, with
/// record files of 358 bytes at the median and 10 KB at most. 1000 keeps at
/// least ten days of runs at that busiest rate, so the runs a
/// session reads back stay listed, while a `rho/job/list` of every job stays
/// near its measured 2.3 ms for 786 jobs.
pub(super) const ENDED_RUNS_KEPT: usize = 1000;

/// The ended subagent and workflow runs in `jobs` beyond the newest
/// `kept`, oldest first, skipping any run a job that stays descends from:
/// one under way, a session's, or a newer run.
pub(super) fn beyond_kept(jobs: &BTreeMap<JobId, JobRecord>, kept: usize) -> Vec<JobId> {
    let mut ended: Vec<&JobRecord> = jobs
        .values()
        .filter(|record| {
            let run = match record.subject {
                JobSubject::Session { .. } => false,
                JobSubject::Subagent { .. } | JobSubject::Workflow { .. } => true,
            };
            // One whose file is being removed goes, or stays, as that ends.
            run && !record.state.in_progress() && record.keeping != Keeping::Removing
        })
        .collect();
    ended.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
    let beyond: HashSet<&JobId> = ended
        .iter()
        .take(ended.len().saturating_sub(kept))
        .map(|record| &record.id)
        .collect();
    // `runs_under` walks a job's parents to the session it runs under, so
    // a job that stays keeps every run it descends from.
    let mut ancestors: HashSet<&JobId> = HashSet::new();
    for record in jobs.values().filter(|record| !beyond.contains(&record.id)) {
        let mut parent = record.parent.as_ref();
        while let Some(id) = parent {
            if !ancestors.insert(id) {
                break;
            }
            parent = jobs.get(id).and_then(|record| record.parent.as_ref());
        }
    }
    ended
        .into_iter()
        .filter(|record| beyond.contains(&record.id) && !ancestors.contains(&record.id))
        .map(|record| record.id.clone())
        .collect()
}

/// The jobs in `jobs` that go with `session`: those that wrote it, and the
/// ended subagent runs under them, whose files the delete takes. The
/// sessions and workflow runs it started stay, naming a parent the daemon no
/// longer knows.
pub(super) fn of_session(
    jobs: &BTreeMap<JobId, JobRecord>,
    session: &rho_sdk::SessionId,
) -> Vec<JobId> {
    let wrote = |record: &&JobRecord| record.subject.session() == Some(session);
    let mut gone: Vec<JobId> = jobs.values().filter(wrote).map(|r| r.id.clone()).collect();
    let mut next = 0;
    while let Some(id) = gone.get(next).cloned() {
        next += 1;
        let run_under = |record: &&JobRecord| {
            matches!(record.subject, JobSubject::Subagent { .. })
                && record.parent.as_ref() == Some(&id)
                && !record.state.in_progress()
                && !gone.contains(&record.id)
        };
        let runs: Vec<_> = jobs
            .values()
            .filter(run_under)
            .map(|r| r.id.clone())
            .collect();
        gone.extend(runs);
    }
    gone
}

/// The jobs in `jobs` that go with a session that is not there: as
/// [`of_session`] says of each, in one pass, but none under way.
pub(super) fn of_absent(jobs: &BTreeMap<JobId, JobRecord>) -> HashSet<JobId> {
    let absent: HashSet<&rho_sdk::SessionId> = jobs
        .values()
        .filter(|record| !record.presence.is_there())
        .filter_map(|record| record.subject.session())
        .collect();
    let goes = |record: &&JobRecord| {
        let mut record = *record;
        loop {
            if record
                .subject
                .session()
                .is_some_and(|id| absent.contains(id))
            {
                return true;
            }
            let parent = match record.subject {
                JobSubject::Subagent { .. } => record.parent.as_ref(),
                JobSubject::Session { .. } | JobSubject::Workflow { .. } => None,
            };
            match parent.and_then(|parent| jobs.get(parent)) {
                Some(parent) => record = parent,
                None => return false,
            }
        }
    };
    let ended = jobs.values().filter(|job| !job.state.in_progress());
    let gone = ended.filter(goes);
    gone.map(|record| record.id.clone()).collect()
}

#[cfg(test)]
#[path = "retention_tests.rs"]
mod tests;

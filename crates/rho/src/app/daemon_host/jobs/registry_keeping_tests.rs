use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::InputRequestId;
use tempfile::TempDir;

use super::*;
use crate::{
    app::daemon_host::jobs::{JobAgent, PersonWaits, TurnRecord},
    caller_context::CallerContext,
};

fn agent(id: &str) -> JobAgent {
    JobAgent {
        id: id.into(),
        engine: rho_protocol::AgentRuntime::Rho,
    }
}

// Covers: a job kept once used goes without ever having had a file while
// nothing changed it, also when told again what it already says, and is
// kept, in memory and on disk, once anything a later reopen or a restarted
// daemon reads is recorded on it, or it started a job.
// Owner: daemon job registry.
#[test]
fn a_job_kept_once_used_is_kept_from_its_first_change_on() {
    type Use = fn(&JobRegistry, &JobId);
    let cases: [(&str, Use, bool); 7] = [
        ("nothing", |_, _| {}, false),
        (
            "the agent it already runs as",
            |jobs, id| jobs.set_agent(id, agent("lead")),
            false,
        ),
        (
            "a turn",
            |jobs, id| {
                let turn = TurnRecord::starting(/*key*/ None);
                jobs.start_turn(id, turn, CallerContext::ROOT).unwrap();
            },
            true,
        ),
        (
            "an agent rebind",
            |jobs, id| jobs.set_agent(id, agent("worker")),
            true,
        ),
        (
            "an input request",
            |jobs, id| jobs.set_next_input_request(id, InputRequestId(1)),
            true,
        ),
        (
            "a person between turns",
            |jobs, id| jobs.person_joined(id, PersonWaits::NextTurn),
            true,
        ),
        (
            "a job it started",
            |jobs, id| {
                let started = JobRecord::new_subagent(
                    id.clone(),
                    PathBuf::from("/work"),
                    /*session*/ None,
                    "run".into(),
                    /*worktree*/ None,
                );
                jobs.register(started).unwrap();
            },
            true,
        ),
    ];
    let mut kept = Vec::new();
    for (name, used, _) in &cases {
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let registry = JobRegistry::open(store.clone());
        let job = JobRecord {
            agent: Some(agent("lead")),
            keeping: Keeping::OnceUsed,
            ..JobRecord::new_session(
                JobId::generate(),
                PathBuf::from("/work"),
                rho_sdk::SessionId::new(),
            )
        };
        let id = job.id.clone();
        registry.register(job).unwrap();
        used(&registry, &id);

        // As a daemon that dies now leaves it.
        let on_disk = store.load().unwrap().iter().any(|record| record.id == id);
        registry.forget_unused(&id);
        kept.push((*name, on_disk, registry.get(&id).is_some()));
    }

    assert_eq!(kept, cases.map(|(name, _, kept)| (name, kept, kept)));
}

use std::{path::PathBuf, sync::Arc, time::Duration};

use pretty_assertions::assert_eq;
use tempfile::TempDir;
use tokio::{sync::watch, time::timeout};

use super::JobFeed;
use crate::app::{
    daemon_host::{
        jobs::{JobAgent, JobId, JobRecord, JobRegistry, JobStore, StoreGate},
        sessions::Sessions,
    },
    pull_requests::ScriptedForge,
};

/// Failure bound for each change a test waits for; the test synchronizes
/// on the changes themselves.
const CHANGE_DEADLINE: Duration = Duration::from_secs(10);

fn ids(receiver: &watch::Receiver<Arc<rho_protocol::BuiltJobs>>) -> Vec<String> {
    let mut ids: Vec<_> = receiver
        .borrow()
        .list
        .jobs
        .iter()
        .map(|job| job.id.to_string())
        .collect();
    ids.sort();
    ids
}

async fn add_session_job(registry: &JobRegistry) -> String {
    let id = JobId::generate();
    let record = JobRecord::new_session(
        id.clone(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    );
    registry.register(record).unwrap();
    id.to_string()
}

// Covers: a followed list publishes a job the registry adds with no turn
// under way, so no tick, and a follower that subscribes after the last
// one left gets a feed that still moves.
// Owner: daemon job feed.
#[tokio::test]
async fn a_followed_list_moves_with_the_registry_across_followers() {
    let home = TempDir::new().unwrap();
    let registry = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(Arc::clone(&registry), home.path(), ScriptedForge::new());
    let feed = JobFeed::new(Arc::clone(&registry), sessions);

    let mut first = feed.subscribe();
    assert_eq!(ids(&first), Vec::<String>::new());
    let added = add_session_job(&registry).await;
    timeout(CHANGE_DEADLINE, first.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ids(&first), vec![added.clone()]);
    drop(first);

    let mut second = feed.subscribe();
    second.borrow_and_update();
    let later = add_session_job(&registry).await;
    timeout(CHANGE_DEADLINE, second.changed())
        .await
        .unwrap()
        .unwrap();
    let mut expected = vec![added, later];
    expected.sort();
    assert_eq!(ids(&second), expected);
}

// Covers: `/agent:` moves a session to another agent with no turn under
// way, so no tick, and a follower still gets the job with its new agent,
// though the disk that keeps it is stuck.
// Owner: daemon job feed.
#[tokio::test]
async fn a_follower_gets_a_job_with_its_new_agent() {
    let home = TempDir::new().unwrap();
    let (gate, store) = StoreGate::before(JobStore::open(home.path()).unwrap());
    let registry = Arc::new(JobRegistry::open(store));
    let sessions = Sessions::new(Arc::clone(&registry), home.path(), ScriptedForge::new());
    let feed = JobFeed::new(Arc::clone(&registry), sessions);
    let agent = |id: &str, engine| JobAgent {
        id: id.into(),
        engine,
    };
    let job = JobId::generate();
    let mut record = JobRecord::new_session(
        job.clone(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    );
    record.agent = Some(agent("default", rho_protocol::AgentRuntime::Rho));

    let mut follower = feed.subscribe();
    registry.register(record).unwrap();
    // The feed's task runs for this change, so it is waiting for the next
    // one when the agent moves and cannot read it early.
    timeout(CHANGE_DEADLINE, follower.changed())
        .await
        .unwrap()
        .unwrap();
    let before = follower.borrow_and_update().list.jobs.clone();
    let _hanging = gate.hang(None);
    registry.set_agent(&job, agent("lead", rho_protocol::AgentRuntime::ClaudeCli));
    timeout(CHANGE_DEADLINE, follower.changed())
        .await
        .unwrap()
        .unwrap();

    let mut expected = before;
    expected[0].agent = Some("lead".into());
    expected[0].engine = Some(rho_protocol::AgentRuntime::ClaudeCli);
    assert_eq!(follower.borrow().list.jobs, expected);
}

use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, SessionAddress, SessionId};

use super::{hand_over_ends, remote_stops, Addressed, Outbox};
use crate::{
    app::daemon_host::jobs::{JobId, JobRecord, JobRegistry, JobStore, TurnRecord},
    caller_context::CallerContext,
};

// Covers: losing the daemon mid-turn must not wake a reporting child's starter twice.
// Owner: daemon handoff to the linked machine's outbox.
#[test]
fn a_reporting_child_interrupted_mid_turn_owes_its_starter_one_notice() {
    let home = tempfile::tempdir().unwrap();
    let open = || JobRegistry::open(JobStore::open(home.path()).unwrap());
    let machine = DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
    let to = SessionAddress::new(machine, SessionId::new("starter"));
    let starter = Addressed::There(to.clone());
    let jobs = open();
    let id = JobId::generate();
    let job = JobRecord::new_session(
        id.clone(),
        home.path().to_owned(),
        rho_sdk::SessionId::new(),
    );
    jobs.register(job).unwrap();
    jobs.owe_word(&id, &starter);
    let turn = TurnRecord::starting(/*key_digest*/ None);
    let started = turn.id.clone();
    jobs.start_turn(&id, turn, CallerContext::ROOT).unwrap();
    jobs.owe_starter(&id, &started, &starter);
    drop(jobs);

    let jobs = Arc::new(open());
    let outbox = Outbox::load(home.path());
    let ends = jobs.all_remote_ends(|_| false);
    let stops = remote_stops(&jobs, |_| false);
    hand_over_ends(&jobs, &outbox, ends, stops);
    let reopened = open();
    assert!(reopened.all_remote_ends(|_| false).is_empty());
    assert!(reopened.stop_words(&starter, |_| false).is_empty());

    let bytes = std::fs::read(home.path().join("mesh-outbox.json")).unwrap();
    let owed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let pending = owed[to.machine.as_str()]["pending"].as_array().unwrap();
    let events: Vec<rho_protocol::MeshNoticeEvent> = pending
        .iter()
        .map(|entry| serde_json::from_value(entry["notice"]["event"].clone()).unwrap())
        .collect();
    assert_eq!(events, vec![rho_protocol::MeshNoticeEvent::Interrupted]);
}

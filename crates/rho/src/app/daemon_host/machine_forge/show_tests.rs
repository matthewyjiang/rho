use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{methods::PullRequestId, ErrorCode};
use tempfile::TempDir;

use super::*;
use crate::app::{
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        machine_test_support::caller,
        sessions::Sessions,
    },
    pull_requests::ScriptedForge,
};

// Covers: a pull request no session has linked is read by its ID, its host
// in any case, and leaves nothing behind: the service keeps no session for it
// and the next poll reads nothing, so looking at one can't watch it or settle
// a session. A failed read answers with a refusal, not an empty detail.
// Owner: daemon host calls.
#[tokio::test]
async fn an_unlinked_pull_request_is_read_and_not_followed() {
    let home = TempDir::new().unwrap();
    let forge = ScriptedForge::new();
    forge.set_open("acme/widgets#12", &["ci"], &[]);
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        forge.clone(),
    );
    let machine = Machine::hosting(home.path(), &sessions);
    let read = |number| {
        let id = PullRequestId::new("GitHub.com", "acme", "widgets", number);
        show(&machine, caller(), ForgeShowParams::new(id))
    };

    let detail = read(12).await.unwrap();
    assert_eq!(
        detail.summary.id,
        PullRequestId::new("github.com", "acme", "widgets", 12)
    );
    forge.take_asked();
    let service = sessions.pull_request_service();
    let a_day_later = unix_ms() + 24 * 60 * 60 * 1000;
    service.tick(a_day_later).await;
    assert_eq!((service.sessions(), forge.take_asked()), (vec![], vec![]));

    forge.time_out_next();
    for number in [12, 99] {
        let refused = read(number).await.map(|detail| detail.summary.id);
        let code = refused.map_err(|error| error.code);
        assert_eq!(code, Err(ErrorCode::HostCallFailed.code()), "#{number}");
    }
}

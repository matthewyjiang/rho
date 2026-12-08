use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, JobState, RemoteSessionSummary, SessionAddress, SessionId};

use super::{Heard, RemoteChild, RemoteChildren};

fn mac() -> DaemonId {
    DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap()
}

fn child(session: &str, parent: &str, parent_workspace: &str, updated_at: u64) -> RemoteChild {
    RemoteChild {
        address: SessionAddress::new(mac(), SessionId::new(session)),
        machine: "mac".to_owned(),
        parent: SessionId::new(parent),
        parent_workspace: PathBuf::from(parent_workspace),
        cwd: PathBuf::from("/Users/matt/rho"),
        title: None,
        state: None,
        updated_at,
        detached_since: None,
    }
}

fn summary(session: &str, parent: &str, updated_at: u64) -> RemoteSessionSummary {
    RemoteSessionSummary::new(
        SessionAddress::new(mac(), SessionId::new(session)),
        "mac",
        SessionId::new(parent),
        PathBuf::from("/Users/matt/rho"),
        updated_at,
    )
}

// Covers: a remote child outlives the daemon that recorded it, with what it
// last heard of it (a rename of its machine included), and a list naming a
// workspace holds only the children of sessions working there, the most
// recently heard of first; hearing of a session that is no remote child
// records nothing.
// Owner: the daemon's record of the sessions its sessions started on other
// machines.
#[test]
fn remote_children_keep_what_was_last_heard_across_a_restart() {
    let state = tempfile::tempdir().unwrap();
    let children = RemoteChildren::load(state.path());
    children.started(child("worker", "lead", "/home/matt/rho", 100));
    children.started(child("other", "lead-2", "/home/matt/notes", 200));
    children.heard(
        &SessionAddress::new(mac(), SessionId::new("worker")),
        Heard {
            machine: Some("macbook".to_owned()),
            title: Some("Port the loader".to_owned()),
            state: Some(JobState::Completed),
        },
    );
    children.heard(
        &SessionAddress::new(mac(), SessionId::new("stranger")),
        Heard {
            title: Some("Not mine".to_owned()),
            ..Heard::default()
        },
    );

    let reloaded = RemoteChildren::load(state.path());
    let mut every = reloaded.listed(/*cwd*/ None);
    // Hearing of it stamps the time it heard.
    assert!(every[0].updated_at > 200, "{every:?}");
    every[0].updated_at = 300;
    let mut worker = summary("worker", "lead", 300).heard(
        Some("Port the loader".to_owned()),
        Some(JobState::Completed),
    );
    worker.machine = "macbook".to_owned();
    assert_eq!(every, vec![worker, summary("other", "lead-2", 200)]);
    assert_eq!(
        reloaded.listed(Some(Path::new("/home/matt/notes"))),
        vec![summary("other", "lead-2", 200)]
    );
    assert!(reloaded.started_by(
        &SessionAddress::new(mac(), SessionId::new("worker")),
        &SessionId::new("lead")
    ));
    assert!(!reloaded.started_by(
        &SessionAddress::new(mac(), SessionId::new("worker")),
        &SessionId::new("lead-2")
    ));
}

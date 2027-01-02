use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, JobState, RemoteSessionSummary, SessionAddress, SessionId, Starter};
use serde_json::json;

use super::{ChildStarter, Heard, RemoteChild, RemoteChildren};

fn mac() -> DaemonId {
    DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap()
}

fn child(session: &str, parent: &str, parent_workspace: &str, updated_at: u64) -> RemoteChild {
    RemoteChild {
        address: SessionAddress::new(mac(), SessionId::new(session)),
        machine: "mac".to_owned(),
        starter: ChildStarter::Session {
            parent: SessionId::new(parent),
            parent_workspace: PathBuf::from(parent_workspace),
        },
        cwd: PathBuf::from("/Users/matt/rho"),
        title: None,
        state: None,
        updated_at,
        job: None,
        detached_since: None,
    }
}

fn summary(session: &str, parent: &str, updated_at: u64) -> RemoteSessionSummary {
    RemoteSessionSummary::new(
        SessionAddress::new(mac(), SessionId::new(session)),
        "mac",
        Starter::Session {
            machine: None,
            session: SessionId::new(parent),
        },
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

// Covers: a session an outside agent started through a token is listed
// under the token, apart from the sessions here started, and only in a list
// naming no workspace, as it works in none here; a record a rho before
// holders wrote still reads as a session's child.
// Owner: the daemon's record of the sessions its callers started on other
// machines.
#[test]
fn a_holders_remote_child_is_listed_under_its_holder() {
    let state = tempfile::tempdir().unwrap();
    std::fs::write(
        state.path().join(super::FILE),
        json!([{
            "address": {"machine": mac(), "session": "worker"},
            "machine": "mac",
            "parent": "lead",
            "parent_workspace": "/home/matt/rho",
            "cwd": "/Users/matt/rho",
            "updated_at": 100,
        }])
        .to_string(),
    )
    .unwrap();
    let children = RemoteChildren::load(state.path());
    children.started(RemoteChild {
        starter: ChildStarter::Holder {
            holder: "grok".to_owned(),
        },
        ..child("bot-run", "", "", 200)
    });

    let reloaded = RemoteChildren::load(state.path());
    assert_eq!(
        reloaded.listed(/*cwd*/ None),
        vec![
            RemoteSessionSummary::new(
                SessionAddress::new(mac(), SessionId::new("bot-run")),
                "mac",
                Starter::OutsideAgent {
                    machine: None,
                    via: Some("grok".to_owned()),
                },
                PathBuf::from("/Users/matt/rho"),
                200,
            ),
            summary("worker", "lead", 100),
        ]
    );
    assert_eq!(
        reloaded.listed(Some(Path::new("/home/matt/rho"))),
        vec![summary("worker", "lead", 100)]
    );
}

// Covers: an approval on another machine must not land in this machine's
// state file, nor reappear when an old job leaves the other machine's list.
// Owner: the starting daemon's remote child record.
#[test]
fn a_restart_retains_only_the_visible_childs_basic_job() {
    let state = tempfile::tempdir().unwrap();
    let children = RemoteChildren::load(state.path());
    let here = DaemonId::new("6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d").unwrap();
    children.started(child("worker", "lead", "/project", 1));
    let job = serde_json::from_value(json!({
        "id":"job", "kind":"session", "session":"worker", "workspace":"/work",
        "started_by":{"kind":"session","machine":here,"session":"lead"},
        "created_at":1, "updated_at":2, "state":"waiting_for_input",
        "title":"reviews", "agent":"worker", "engine":"rho",
        "error":"private command"
    }))
    .unwrap();
    assert!(children.refresh(&mut children.lock(), &here, &mac(), &[job]));
    children.save();
    let reloaded = RemoteChildren::load(state.path());
    let rows = reloaded.listed(/*cwd*/ None);
    let saved = rows[0].job.as_ref().unwrap();
    assert_eq!(
        (saved.agent.as_deref(), saved.state, saved.error.as_ref()),
        (Some("worker"), JobState::WaitingForInput, None)
    );
    assert!(children.refresh(&mut children.lock(), &here, &mac(), &[]));
    children.save();
    let rows = RemoteChildren::load(state.path()).listed(/*cwd*/ None);
    assert_eq!(
        (rows[0].title.as_deref(), rows[0].job.as_ref()),
        (Some("reviews"), None)
    );
}

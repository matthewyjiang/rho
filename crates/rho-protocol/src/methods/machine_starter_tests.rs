use std::path::PathBuf;

use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::methods::{
    SessionId, SessionListDetailedResponse, SessionNewParams, SessionNewQuery, SessionSetup,
};

fn node0() -> DaemonId {
    DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap()
}

// Covers: a linked machine's `new` names it as the session's starter, with
// the label it started it through or none, in its wire form, and a query
// without one, as from a session or an earlier rho, reads as started by no
// machine.
// Owner: protocol wire contract.
#[test]
fn a_new_session_names_the_machine_that_started_it() {
    let params = SessionNewParams {
        cwd: PathBuf::from("/w"),
        environment: Default::default(),
        agent: None,
        setup: SessionSetup::default(),
        parent: None,
        grant: None,
        worktree: false,
    };
    let cases = [
        (
            Some(MachineStarter::new(node0(), Some("grok".to_owned()))),
            Some(json!({"machine": node0(), "via": "grok"})),
        ),
        (
            Some(MachineStarter::new(node0(), None)),
            Some(json!({"machine": node0()})),
        ),
        (None, None),
    ];
    for (starter, wire) in cases {
        let mut query = SessionNewQuery::from(params.clone());
        if let Some(starter) = starter {
            query = query.started_by_machine(starter);
        }
        let sent = serde_json::to_value(&query).unwrap();

        assert_eq!(sent.get("started_by_machine"), wire.as_ref());
        assert_eq!(
            serde_json::from_value::<SessionNewQuery>(sent).unwrap(),
            query
        );
    }
}

// Covers: a session list carries the sessions an outside agent started on
// linked machines under its holder, and one from an earlier rho, without
// them, reads as none.
// Owner: protocol wire contract.
#[test]
fn a_session_list_names_the_holder_of_a_session_started_elsewhere() {
    let address = SessionAddress::new(node0(), SessionId::new("s1"));
    let listed = SessionListDetailedResponse::new(Vec::new(), None).with_remote_by_holder(vec![
        HolderRemoteSession::new(address.clone(), "workstation", "grok", "/w".into(), 7).heard(
            Some("Fix it".to_owned()),
            Some(JobState::Running),
            None,
        ),
    ]);
    let wire = json!({
        "sessions": [],
        "remote_by_holder": [{
            "address": {"machine": node0(), "session": "s1"},
            "machine": "workstation",
            "holder": "grok",
            "cwd": "/w",
            "title": "Fix it",
            "state": "running",
            "updated_at": 7,
        }],
    });

    assert_eq!(serde_json::to_value(&listed).unwrap(), wire);
    assert_eq!(
        serde_json::from_value::<SessionListDetailedResponse>(wire).unwrap(),
        listed
    );
    assert_eq!(
        serde_json::from_value::<SessionListDetailedResponse>(json!({"sessions": []})).unwrap(),
        SessionListDetailedResponse::new(Vec::new(), None)
    );
}

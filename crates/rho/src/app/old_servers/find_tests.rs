use pretty_assertions::assert_eq;
use rho_providers::credentials::CredentialStoreBackend;

use super::*;
use crate::app::{
    daemon_listen::record::{ListenAddress, Serves},
    mcp_server::Settings,
};

fn noted(pid: u32, serves: Serves, port: u16) -> Noted {
    let listen = ListenAddress {
        address: ([127, 0, 0, 1], port).into(),
        serves,
        url: None,
        allowed_hosts: Vec::new(),
        allowed_origins: Vec::new(),
        environment: None,
    };
    let mut note = Note::of_this_process(
        "/usr/bin/rho".into(),
        listen,
        CredentialStoreBackend::Os,
        Settings::default(),
    );
    note.pid = pid;
    Noted {
        note,
        this_rho: true,
    }
}

fn service(name: &str, pid: Option<u32>, set_up_on: Option<u16>) -> KnownService {
    KnownService {
        name: name.to_owned(),
        running: RunningService {
            pid,
            foreign_setting: None,
            linked: false,
            starts_itself: true,
        },
        set_up_on: set_up_on.map(|port| ([127, 0, 0, 1], port).into()),
    }
}

// Covers: a server is a known service's only when its manager says so, by its
// process or, on Windows, by the address setup gave it. One that left no note
// counts as this rho home's only where it recorded itself there, and one no
// service runs is listed under its command.
// Owner: which old servers run (pure).
#[test]
fn each_note_goes_to_the_service_that_runs_its_server() {
    let services = vec![
        service("bridge", Some(10), None),
        service("task", None, Some(9000)),
        service("older", Some(11), None),
        service("of another home", Some(12), None),
    ];
    let notes = vec![
        noted(20, Serves::Mcp, 8000),
        noted(21, Serves::Bridge, 9000),
        noted(10, Serves::Bridge, 8766),
    ];
    let found = pair(services, notes, NoService::Unknown, |service| {
        (service.running.pid == Some(11)).then(|| ([127, 0, 0, 1], 8765).into())
    });
    let found: Vec<_> = found
        .iter()
        .map(|server| {
            let pid = server.noted.as_ref().map(|noted| noted.note.pid);
            let known = server.service.is_ok();
            (server.name.as_str(), server.address.port(), known, pid)
        })
        .collect();
    assert_eq!(
        found,
        [
            ("bridge", 8766, true, Some(10)),
            ("task", 9000, true, Some(21)),
            ("older", 8765, true, None),
            ("rho mcp serve --http", 8000, false, Some(20)),
        ]
    );
}

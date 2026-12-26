use pretty_assertions::assert_eq;
use rho_protocol::ClientEnvironment;

use super::*;
use crate::{app::daemon_listen::record::ListenAddress, daemon::replaced_services::Stage};

fn note(serves: Serves, port: u16) -> Note {
    Note::of_this_process(
        "/usr/bin/rho".into(),
        ListenAddress {
            address: ([127, 0, 0, 1], port).into(),
            serves,
            url: None,
            allowed_hosts: Vec::new(),
            allowed_origins: Vec::new(),
            environment: Some(ClientEnvironment::from_iter([(
                "PATH".to_owned(),
                "/usr/bin".to_owned(),
            )])),
        },
        CredentialStoreBackend::Os,
        Settings::default(),
    )
}

fn server(note: Note) -> OldServer {
    OldServer {
        name: "rho-mcp.service".to_owned(),
        address: note.listen.address,
        service: Ok(RunningService {
            pid: Some(note.pid),
            foreign_setting: None,
            linked: false,
            starts_itself: true,
        }),
        noted: Some(Noted {
            note,
            this_rho: true,
        }),
    }
}

fn machine() -> Machine {
    Machine {
        record: None,
        own_store: CredentialStoreBackend::Os,
        lingers: true,
        standing: Standing::Open,
        other_unit: None,
        replaced: ReplacedServices::default(),
    }
}

/// A record that has the daemon serve `serves` already.
fn listens(serves: Serves, store: Option<CredentialStoreBackend>, mcp: Settings) -> ListenRecord {
    let mut record = ListenRecord::default();
    record.credential_store = store;
    record.mcp = mcp;
    record.addresses = vec![note(serves, 1).listen];
    record
}

fn named(name: &str) -> Settings {
    Settings {
        name: Some(name.to_owned()),
        ..Settings::default()
    }
}

/// Why each is left.
fn left(servers: &[OldServer], machine: &Machine) -> Vec<Option<Reason>> {
    let checked = check(servers, machine).into_iter();
    checked.map(Result::err).collect()
}

// Covers: an old server is taken over only where nobody could notice:
// anything the daemon would serve differently, or that would leave the
// address unserved later, leaves the server alone and says what it is.
// Owner: which old servers rho can take the place of (pure).
#[test]
fn an_old_server_is_left_for_anything_that_would_differ() {
    type Change = fn(&mut OldServer, &mut Machine);
    let cases: [(&str, Change, Option<Reason>); 21] = [
        ("nothing differs", |_, _| {}, None),
        (
            "started by hand",
            |server, _| server.service = Err(NoService::Unknown),
            Some(Reason::NoKnownService),
        ),
        (
            "an older rho",
            |server, _| server.noted = None,
            Some(Reason::OlderRho),
        ),
        (
            "a setting of its own",
            |server, _| {
                server.service.as_mut().unwrap().foreign_setting = Some("MemoryMax".to_owned());
            },
            Some(Reason::Setting("MemoryMax".to_owned())),
        ),
        (
            "its address is in the record",
            |server, machine| {
                let mut record = listens(Serves::Bridge, None, Settings::default());
                record.addresses[0].address = server.address;
                machine.record = Some(record);
            },
            Some(Reason::NotListening(
                ([127, 0, 0, 1], 8765).into(),
                "rho was to listen there already".to_owned(),
            )),
        ),
        (
            "tried by this rho",
            |server, machine| {
                let stage = Stage::failed("the port was taken".to_owned());
                let address = server.address;
                machine.replaced.set("rho-mcp.service", address, stage);
            },
            Some(Reason::Tried("the port was taken".to_owned())),
        ),
        (
            "a link",
            |server, _| {
                let service = server.service.as_mut().unwrap();
                service.linked = true;
                // By way of the link, systemd names another file.
                service.foreign_setting = Some("/etc/rho-mcp.service".to_owned());
            },
            Some(Reason::Linked),
        ),
        (
            "started once",
            |server, _| server.service.as_mut().unwrap().starts_itself = false,
            Some(Reason::NotEnabled),
        ),
        (
            "another rho",
            |server, _| server.noted.as_mut().unwrap().this_rho = false,
            Some(Reason::OtherRho("/usr/bin/rho".into())),
        ),
        (
            "trust",
            |server, _| {
                let trust = ("RHO_TRUST_PROJECT_AGENTS".to_owned(), "1".to_owned());
                server.noted.as_mut().unwrap().note.listen.environment =
                    Some(ClientEnvironment::from_iter([trust]));
            },
            Some(Reason::Trusts("RHO_TRUST_PROJECT_AGENTS")),
        ),
        (
            "a trust variable that trusts nothing",
            |server, _| {
                let trust = ("RHO_TRUST_PROJECT_AGENTS".to_owned(), "0".to_owned());
                server.noted.as_mut().unwrap().note.listen.environment =
                    Some(ClientEnvironment::from_iter([trust]));
            },
            None,
        ),
        (
            "another store than the record names",
            |_, machine| {
                let store = Some(CredentialStoreBackend::File);
                machine.record = Some(listens(Serves::Bridge, store, Settings::default()));
            },
            Some(Reason::OtherStore),
        ),
        (
            "another store than the daemon's, which the record uses",
            |_, machine| {
                machine.own_store = CredentialStoreBackend::File;
                machine.record = Some(listens(Serves::Bridge, None, Settings::default()));
            },
            Some(Reason::OtherStore),
        ),
        (
            "another store than the daemon's, which nothing uses yet",
            |_, machine| machine.own_store = CredentialStoreBackend::File,
            None,
        ),
        (
            "another store than a record without addresses keeps",
            |_, machine| {
                let mut record = ListenRecord::default();
                record.credential_store = Some(CredentialStoreBackend::File);
                machine.record = Some(record);
            },
            Some(Reason::OtherStore),
        ),
        (
            "a record without addresses that names no store",
            |_, machine| {
                machine.own_store = CredentialStoreBackend::File;
                machine.record = Some(ListenRecord::default());
            },
            None,
        ),
        (
            "another name",
            |_, machine| machine.record = Some(listens(Serves::Mcp, None, named("hub"))),
            Some(Reason::OtherTerms),
        ),
        (
            "logout",
            |_, machine| machine.lingers = false,
            Some(Reason::LingeringOff),
        ),
        (
            "declined",
            |_, machine| machine.standing = Standing::Off,
            Some(Reason::ServiceOff),
        ),
        (
            "a rho.service by hand",
            |_, machine| {
                machine.standing = Standing::ByHand {
                    unit: "rho.service".to_owned(),
                };
            },
            Some(Reason::OtherUnit("rho.service".to_owned())),
        ),
        (
            "a daemon in a unit by hand",
            |_, machine| machine.other_unit = Some("mine.service".to_owned()),
            Some(Reason::OtherUnit("mine.service".to_owned())),
        ),
    ];
    for (case, change, expected) in cases {
        let (mut server, mut machine) = (server(note(Serves::Mcp, 8765)), machine());
        change(&mut server, &mut machine);
        assert_eq!(left(&[server], &machine), [expected], "{case}");
    }
}

// Covers: the daemon has one store and one MCP server for every address, so
// of two old servers that differ in either, only the first can move. One
// that is left decides nothing for the next.
// Owner: which old servers rho can take the place of (pure).
#[test]
fn a_second_old_server_must_agree_with_the_first_that_moves() {
    let bridge = |store| {
        let bridge = note(Serves::Bridge, 8766);
        server(Note::of_this_process(
            bridge.program,
            bridge.listen,
            store,
            Settings::default(),
        ))
    };
    let mcp = |name: &str| {
        let mut mcp = note(Serves::Mcp, 8765);
        mcp.mcp = named(name);
        server(mcp)
    };
    let file = CredentialStoreBackend::File;
    let os = CredentialStoreBackend::Os;
    assert_eq!(
        left(&[bridge(file), mcp("hub")], &machine()),
        [None, Some(Reason::OtherStore)]
    );
    assert_eq!(
        left(&[bridge(os), mcp("hub"), mcp("lab")], &machine()),
        [None, None, Some(Reason::OtherTerms)]
    );
    let mut unknown = bridge(file);
    unknown.service = Err(NoService::Unknown);
    assert_eq!(
        left(&[unknown, mcp("hub")], &machine()),
        [Some(Reason::NoKnownService), None]
    );
}

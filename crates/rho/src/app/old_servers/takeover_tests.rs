use pretty_assertions::assert_eq;

use super::*;

const OWN: CredentialStoreBackend = CredentialStoreBackend::Os;

fn ready(serves: Serves, port: u16) -> Ready {
    Ready {
        service: "rho.service".to_owned(),
        listen: ListenAddress {
            address: ([127, 0, 0, 1], port).into(),
            serves,
            url: None,
            allowed_hosts: vec!["box.example".to_owned()],
            allowed_origins: Vec::new(),
            environment: None,
        },
        store: OWN,
        mcp: Settings {
            name: Some("hub".to_owned()),
            ..Settings::default()
        },
    }
}

// Covers: the daemon must serve an address as the old server did, and a move
// that fails must leave the record as it was: a leftover address would keep
// the port from the old service, and a lost store would strand the devices
// that a turned-off service remembers.
// Owner: what a move changes of the listen record (pure).
#[test]
fn a_move_that_is_given_back_leaves_the_record_as_it_was() {
    let file = CredentialStoreBackend::File;
    let mut keeps_store = ListenRecord::default();
    keeps_store.credential_store = Some(file);
    for (before, store, served_from) in [(None, OWN, None), (Some(keeps_store), file, Some(file))] {
        let (mut bridge, mut mcp) = (ready(Serves::Bridge, 8766), ready(Serves::Mcp, 8765));
        bridge.store = store;
        mcp.store = store;
        let mut record = before.clone();

        add(&mut record, &mcp, OWN).unwrap();
        let mcp_alone = record.clone();
        let served = mcp_alone.as_ref().unwrap();
        assert_eq!(served.credential_store, served_from);
        assert_eq!(served.mcp, mcp.mcp);
        assert_eq!(served.addresses, [mcp.listen.clone()]);
        add(&mut record, &bridge, OWN).unwrap();

        remove(&mut record, bridge.listen.address);
        assert_eq!(record, mcp_alone);
        remove(&mut record, mcp.listen.address);
        assert_eq!(record, before);
    }
}

// Covers: an address a person set up in the record is theirs: a move that
// took it for its own would remove it as it is given back.
// Owner: what a move changes of the listen record (pure).
#[test]
fn an_address_the_record_has_already_is_not_moved() {
    let mut record = None;
    add(&mut record, &ready(Serves::Mcp, 8766), OWN).unwrap();

    assert!(add(&mut record, &ready(Serves::Bridge, 8766), OWN).is_err());
}

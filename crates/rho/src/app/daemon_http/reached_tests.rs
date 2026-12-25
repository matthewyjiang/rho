use pretty_assertions::assert_eq;

use super::*;
use crate::app::daemon_listen::record::Serves;

fn at(address: &str) -> SocketAddr {
    address.parse().unwrap()
}

fn entry(address: &str) -> ListenAddress {
    ListenAddress {
        address: at(address),
        serves: Serves::Both,
        url: None,
        allowed_hosts: Vec::new(),
        allowed_origins: Vec::new(),
        environment: None,
    }
}

// Covers: a device is told an address only while a bridge is open there and
// other machines reach it: loopback alone, as an MCP token opens it, is
// nowhere, and behind a named proxy it is somewhere; a bridge run by hand is
// found without a record, unless it ended and is still recorded.
// Owner: daemon_http::reached.
#[test]
fn others_are_sent_where_they_can_connect() {
    let local = "127.0.0.1:8766";
    let named = ListenAddress {
        allowed_hosts: vec!["mac.example".to_owned()],
        ..entry(local)
    };
    let proxied = ListenAddress {
        url: Some("wss://mac.example/ws".parse().unwrap()),
        ..entry(local)
    };
    let mcp = ListenAddress {
        serves: Serves::Mcp,
        ..named.clone()
    };
    let told = |url: &str, listen| {
        Reached::At(PairWith {
            url: url.parse().unwrap(),
            listen: at(listen),
        })
    };
    let far = "100.64.0.9:8766";
    let ended = "100.64.0.9:8765";
    let far_url = "ws://100.64.0.9:8766/ws";
    let cases = [
        (vec![], vec![], Reached::Nowhere),
        (vec![entry(local)], vec![at(local)], Reached::Nowhere),
        (vec![mcp], vec![], Reached::Nowhere),
        (
            vec![named.clone()],
            vec![at(local)],
            told("ws://127.0.0.1:8766/ws", local),
        ),
        (
            vec![proxied],
            vec![at(local)],
            told("wss://mac.example/ws", local),
        ),
        (vec![named], vec![], Reached::NotNow(at(local))),
        (vec![], vec![at(local), at(far)], told(far_url, far)),
        (vec![], vec![at(ended)], Reached::Nowhere),
    ];
    for (addresses, listening, expected) in cases {
        let mut record = ListenRecord::default();
        record.addresses = addresses;
        assert_eq!(
            find(&record, &listening, |address| address != at(ended)).unwrap(),
            expected,
            "{record:?} {listening:?}"
        );
    }
}

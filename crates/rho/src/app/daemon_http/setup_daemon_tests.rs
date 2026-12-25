use pretty_assertions::assert_eq;

use super::*;

fn entry(address: &str, serves: Serves, hosts: &[&str]) -> ListenAddress {
    ListenAddress {
        address: address.parse().unwrap(),
        serves,
        url: None,
        allowed_hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        allowed_origins: Vec::new(),
        environment: None,
    }
}

// Covers: `rho daemon bridge setup` moves the bridge to the address it names
// and takes nothing from MCP clients, neither an address nor a name they come
// by; run again with other flags, it leaves only those of the bridge.
// Owner: daemon_http::setup_daemon.
#[test]
fn setup_moves_the_bridge_alone() {
    use Serves::{Both, Bridge, Mcp};
    let (old, new) = ("100.64.0.9:8766", "127.0.0.1:8766");
    let plan = Plan {
        listen: new.parse().unwrap(),
        allow_hosts: vec!["mac.example".to_owned()],
        url: "wss://mac.example/ws".parse().unwrap(),
    };
    let proxied = |serves, hosts| ListenAddress {
        url: Some(plan.url.clone()),
        ..entry(new, serves, hosts)
    };
    let cases = [
        (vec![], vec![proxied(Bridge, &["mac.example"])]),
        (
            vec![entry(old, Bridge, &[]), entry(new, Bridge, &["before"])],
            vec![proxied(Bridge, &["mac.example"])],
        ),
        (
            vec![entry(old, Both, &["tail"]), entry(new, Mcp, &["before"])],
            vec![
                entry(old, Mcp, &["tail"]),
                proxied(Both, &["before", "mac.example"]),
            ],
        ),
    ];
    for (addresses, expected) in cases {
        let mut record = ListenRecord {
            addresses,
            ..ListenRecord::default()
        };
        let before = record.clone();
        move_bridge(&mut record, &plan, Some(plan.url.clone()));
        assert_eq!(record.addresses, expected, "{before:?}");
    }
}

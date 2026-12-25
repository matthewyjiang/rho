use pretty_assertions::assert_eq;

use super::*;
use Serves::{Both, Bridge, Mcp};

const OVERLAY: &str = "100.64.0.9:8766";
const LOCAL: &str = "127.0.0.1:8766";

fn entry(address: &str, serves: Serves, hosts: &[&str]) -> ListenAddress {
    let hosts = hosts.iter().map(|host| (*host).to_owned()).collect();
    ListenAddress::new(address.parse().unwrap(), serves, hosts)
}

fn record(addresses: Vec<ListenAddress>) -> ListenRecord {
    let mut record = ListenRecord::default();
    record.addresses = addresses;
    record
}

// Covers: pairing opens the overlay's address, and loopback on a machine
// that listened nowhere, unless another program has it there. MCP clients
// come along unless a server or an address of their own is for them; what
// was set stays, an address left to them gets the bridge back, and a port
// another program has refuses.
// Owner: daemon_listen::changes.
#[test]
fn pairing_adds_what_is_missing() {
    let paired = |serves| vec![entry(OVERLAY, serves, &["mac"]), entry(LOCAL, serves, &[])];
    let cases = [
        (vec![], false, vec![], Some(paired(Both))),
        (
            vec![],
            false,
            vec![LOCAL],
            Some(vec![entry(OVERLAY, Both, &["mac"])]),
        ),
        (vec![], true, vec![], Some(paired(Bridge))),
        (vec![], false, vec![OVERLAY], None),
        (
            vec![entry(LOCAL, Both, &[])],
            false,
            vec![LOCAL],
            Some(vec![
                entry(LOCAL, Both, &[]),
                entry(OVERLAY, Both, &["mac"]),
            ]),
        ),
        (
            vec![entry("127.0.0.1:8765", Mcp, &[])],
            false,
            vec![],
            Some(vec![
                entry("127.0.0.1:8765", Mcp, &[]),
                entry(OVERLAY, Bridge, &["mac"]),
            ]),
        ),
        (
            paired(Both),
            false,
            vec![OVERLAY, LOCAL],
            Some(paired(Both)),
        ),
        (
            vec![entry(OVERLAY, Mcp, &["mac"])],
            false,
            vec![OVERLAY],
            Some(vec![entry(OVERLAY, Both, &["mac"])]),
        ),
    ];
    for (there, mcp_apart, taken, expected) in cases {
        let mut opened = record(there.clone());
        let hosts = vec!["mac".to_owned()];
        let answer = opened.open(OVERLAY.parse().unwrap(), hosts, mcp_apart, |address| {
            if taken.contains(&address.to_string().as_str()) {
                Err(io::ErrorKind::AddrInUse.into())
            } else {
                Ok(())
            }
        });
        assert_eq!(
            answer.ok().map(|()| opened.addresses),
            expected,
            "{there:?} {mcp_apart} {taken:?}"
        );
    }
}

// Covers: `rho daemon bridge setup` moves the bridge to the address it names
// and takes nothing from MCP clients, neither an address nor a name they come
// by; run again with other flags, it leaves only those of the bridge.
// Owner: daemon_listen::changes.
#[test]
fn setup_moves_the_bridge_alone() {
    let url: BridgeUrl = "wss://mac.example/ws".parse().unwrap();
    let proxied = |serves, hosts| ListenAddress {
        url: Some(url.clone()),
        ..entry(LOCAL, serves, hosts)
    };
    let cases = [
        (vec![], vec![proxied(Bridge, &["new"])]),
        (
            vec![entry(OVERLAY, Bridge, &[]), entry(LOCAL, Bridge, &["old"])],
            vec![proxied(Bridge, &["new"])],
        ),
        (
            vec![entry(OVERLAY, Both, &["mac"]), entry(LOCAL, Mcp, &["old"])],
            vec![
                entry(OVERLAY, Mcp, &["mac"]),
                proxied(Both, &["old", "new"]),
            ],
        ),
    ];
    for (there, expected) in cases {
        let mut moved = record(there.clone());
        let hosts = ["new".to_owned()];
        moved.move_bridge(LOCAL.parse().unwrap(), &hosts, Some(url.clone()));
        assert_eq!(moved.addresses, expected, "{there:?}");
    }
}

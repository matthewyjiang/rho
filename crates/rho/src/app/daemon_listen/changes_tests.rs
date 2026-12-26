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
// was set stays, and a port another program has refuses.
// Owner: daemon_listen::changes.
#[test]
fn pairing_adds_what_is_missing() {
    let paired = |serves| vec![entry(OVERLAY, serves, &["mac"]), entry(LOCAL, serves, &[])];
    let local = entry(LOCAL, Both, &[]);
    let elsewhere = entry("127.0.0.1:8765", Mcp, &[]);
    let overlay = |serves| entry(OVERLAY, serves, &["mac"]);
    let taken = Err(NotOpened::Taken(OVERLAY.parse().unwrap()));
    let cases = [
        (vec![], false, vec![], Ok(paired(Both))),
        (vec![], false, vec![LOCAL], Ok(vec![overlay(Both)])),
        (vec![], true, vec![], Ok(paired(Bridge))),
        (vec![], false, vec![OVERLAY], taken),
        (
            vec![local.clone()],
            false,
            vec![LOCAL],
            Ok(vec![local, overlay(Both)]),
        ),
        (
            vec![elsewhere.clone()],
            false,
            vec![],
            Ok(vec![elsewhere, overlay(Bridge)]),
        ),
        (paired(Both), false, vec![OVERLAY, LOCAL], Ok(paired(Both))),
    ];
    for (there, mcp_apart, taken, expected) in cases {
        let opened = open(there.clone(), AskedFor::Others, mcp_apart, &taken);
        assert_eq!(opened, expected, "{there:?} {mcp_apart} {taken:?}");
    }
}

// Covers: an address for MCP clients alone gets the bridge only from a person
// who pairs or links, and never where a host or origin allowed there may be
// a public proxy's.
// Owner: daemon_listen::changes.
#[test]
fn a_public_mcp_address_never_gets_the_bridge_unasked() {
    let private = entry(OVERLAY, Mcp, &[]);
    let by_host = entry(OVERLAY, Mcp, &["mcp.example.com"]);
    let by_origin = ListenAddress {
        allowed_origins: vec!["https://example.com".to_owned()],
        ..private.clone()
    };
    let refused = Err(NotOpened::McpOnly(OVERLAY.parse().unwrap()));
    let cases = [
        (
            &private,
            AskedFor::Others,
            Ok(vec![entry(OVERLAY, Both, &["mac"])]),
        ),
        (&by_host, AskedFor::Others, refused.clone()),
        (&by_origin, AskedFor::Others, refused),
        (&private, AskedFor::Mcp, Ok(vec![private.clone()])),
        (&by_host, AskedFor::Mcp, Ok(vec![by_host.clone()])),
    ];
    for (there, asked, expected) in cases {
        // The daemon itself has the port.
        let opened = open(vec![there.clone()], asked, false, &[OVERLAY]);
        assert_eq!(opened, expected, "{there:?} {asked:?}");
    }
}

// Covers: pairing just works after a token opened the address, also where the
// overlay gave this machine a name; once a person took the bridge away it is
// refused, and `rho daemon bridge setup`, which the refusal names, puts it
// back on the same address with MCP's names, so that pairing works again.
// Owner: daemon_listen::changes.
#[test]
fn pairing_works_after_a_token_and_after_setup() {
    let both = vec![entry(OVERLAY, Both, &["mac"]), entry(LOCAL, Both, &[])];
    let pair = |there| open(there, AskedFor::Others, false, &[OVERLAY, LOCAL]);

    let by_token = open(Vec::new(), AskedFor::Mcp, false, &[]).unwrap();
    assert_eq!(by_token, both);
    assert_eq!(pair(by_token.clone()), Ok(both));

    let mut removed = record(by_token);
    removed.drop_bridge();
    let refused = Err(NotOpened::McpOnly(OVERLAY.parse().unwrap()));
    assert_eq!(pair(removed.addresses.clone()), refused);

    removed.move_bridge(OVERLAY.parse().unwrap(), &["mac".to_owned()], None);
    let set_up = vec![entry(OVERLAY, Both, &["mac"]), entry(LOCAL, Mcp, &[])];
    assert_eq!(removed.addresses, set_up);
    assert_eq!(pair(set_up.clone()), Ok(set_up));
}

/// What the record of `there` holds once `OVERLAY`, of the name `mac`, is
/// opened in it, where other programs have `taken`.
fn open(
    there: Vec<ListenAddress>,
    asked: AskedFor,
    mcp_apart: bool,
    taken: &[&str],
) -> Result<Vec<ListenAddress>, NotOpened> {
    let mut opened = record(there);
    let hosts = vec!["mac".to_owned()];
    let taken = |address: SocketAddr| taken.contains(&address.to_string().as_str());
    opened.open(OVERLAY.parse().unwrap(), hosts, asked, mcp_apart, taken)?;
    Ok(opened.addresses)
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

// Covers: the tokens stay in the store they are in, also once the service
// runs the daemon and after listening was off, unless a person chooses
// another as it begins again.
// Owner: daemon_listen::changes.
#[test]
fn the_store_of_the_tokens_is_kept() {
    use CredentialStoreBackend::{File, Os};

    let mut there = Some(record(vec![entry(OVERLAY, Both, &[])]));
    keep_store(&mut there, File);
    keep_store(&mut there, Os);
    assert!(clear(&mut there));
    let again = begun(&mut there, None).credential_store;
    let chosen = begun(&mut there, Some(Os)).credential_store;
    assert_eq!((again, chosen), (Some(File), Some(Os)));
}

// Covers: a person who removes the bridge is told which address stays open
// for MCP clients, and which is gone.
// Owner: daemon_listen::changes.
#[test]
fn a_removed_bridge_leaves_only_mcp_addresses() {
    let bridge = entry(OVERLAY, Bridge, &[]);
    let mut there = record(vec![bridge, entry(LOCAL, Both, &[])]);
    let dropped = |address: &str, mcp_stays| DroppedBridge {
        address: address.parse().unwrap(),
        mcp_stays,
    };

    assert_eq!(
        there.drop_bridge(),
        [dropped(OVERLAY, false), dropped(LOCAL, true)]
    );
    assert_eq!(there.addresses, [entry(LOCAL, Mcp, &[])]);
}

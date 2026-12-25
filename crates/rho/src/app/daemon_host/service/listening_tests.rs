use pretty_assertions::assert_eq;
use rho_protocol::NetworkAddress;

use super::*;

// Covers: MCP clients are sent where they can connect now, to an address
// other machines reach where the machine has one, and never to one that
// serves devices alone.
// Owner: daemon_host::service::listening.
#[test]
fn mcp_clients_are_sent_where_they_can_connect() {
    let at = |address, listening| {
        NetworkAddress::new(
            address,
            vec![NetworkService::Bridge, NetworkService::Mcp],
            listening,
        )
    };
    let bridge = NetworkAddress::new("100.75.19.168:8766", vec![NetworkService::Bridge], true);
    let lost: IpAddr = "100.75.19.4".parse().unwrap();
    let sent = |addresses| {
        mcp_address(&NetworkStatus::new(addresses), |ip| ip != lost)
            .map(|address| address.to_string())
    };
    let local = || at("127.0.0.1:8766", true);
    assert_eq!(
        [
            sent(vec![local(), at("100.75.19.168:8766", true)]),
            sent(vec![at("100.75.19.168:8766", false), local()]),
            sent(vec![at("100.75.19.4:8766", true), local()]),
            sent(vec![bridge]),
        ],
        [
            Some("100.75.19.168:8766".to_owned()),
            Some("127.0.0.1:8766".to_owned()),
            Some("127.0.0.1:8766".to_owned()),
            None,
        ]
    );
}

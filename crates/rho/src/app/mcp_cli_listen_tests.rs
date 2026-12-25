use pretty_assertions::assert_eq;
use rho_protocol::NetworkAddress;

use super::*;

// Covers: the address MCP clients are sent to takes them now, and other
// machines reach it where one does; without one the person reads why.
// Owner: mcp_cli::listen.
#[test]
fn clients_are_sent_where_they_can_connect() {
    let mcp = |address, listening| {
        NetworkAddress::new(
            address,
            vec![NetworkService::Bridge, NetworkService::Mcp],
            listening,
        )
    };
    let bridge = NetworkAddress::new("100.64.0.9:8766", vec![NetworkService::Bridge], true);
    let failing = NetworkAddress {
        problem: Some("the port is taken".to_owned()),
        ..mcp("127.0.0.1:8766", false)
    };
    let sent = |addresses| address(&NetworkStatus::new(addresses)).map_err(|why| why.to_string());
    assert_eq!(
        [
            sent(vec![
                mcp("127.0.0.1:8766", true),
                mcp("100.64.0.9:8766", true)
            ]),
            sent(vec![
                mcp("100.64.0.9:8766", false),
                mcp("127.0.0.1:8766", true)
            ]),
            sent(vec![bridge, failing]),
        ],
        [
            Ok("100.64.0.9:8766".to_owned()),
            Ok("127.0.0.1:8766".to_owned()),
            Err("the port is taken".to_owned()),
        ]
    );
}

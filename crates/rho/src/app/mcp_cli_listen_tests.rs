use pretty_assertions::assert_eq;
use rho_protocol::NetworkAddress;

use super::*;

// Covers: the address MCP clients are sent to takes them now, and other
// machines reach it where one does and the machine still has it; without one the person reads why.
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
    let bridge = NetworkAddress::new("100.75.19.168:8766", vec![NetworkService::Bridge], true);
    let failing = mcp("127.0.0.1:8766", false).with_problem(Some("the port is taken".to_owned()));
    let lost: IpAddr = "100.75.19.4".parse().unwrap();
    let sent = |addresses| {
        address(&NetworkStatus::new(addresses), |here| here != lost).map_err(|why| why.to_string())
    };
    assert_eq!(
        [
            sent(vec![
                mcp("127.0.0.1:8766", true),
                mcp("100.75.19.168:8766", true)
            ]),
            sent(vec![
                mcp("100.75.19.168:8766", false),
                mcp("127.0.0.1:8766", true)
            ]),
            sent(vec![
                mcp("100.75.19.4:8766", true),
                mcp("127.0.0.1:8766", true)
            ]),
            sent(vec![bridge, failing]),
        ],
        [
            Ok("100.75.19.168:8766".to_owned()),
            Ok("127.0.0.1:8766".to_owned()),
            Ok("127.0.0.1:8766".to_owned()),
            Err("the port is taken".to_owned()),
        ]
    );
}

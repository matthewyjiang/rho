use pretty_assertions::assert_eq;

use super::Hosts;

// Covers: the token sent to a host that isn't Discord's, named by an answer
// Owner: pure unit
#[test]
fn only_discords_gateways_are_connected_to() {
    for (said, host) in [
        ("wss://gateway.discord.gg", Some("gateway.discord.gg")),
        (
            "wss://gateway-us-east1-b.discord.gg/?v=9",
            Some("gateway-us-east1-b.discord.gg"),
        ),
        ("ws://gateway.discord.gg", None),
        ("wss://discord.gg.example.com", None),
        ("wss://evildiscord.gg", None),
        ("wss://gateway.discord.gg:8443", None),
        ("wss://me@gateway.discord.gg", None),
        ("wss://example.com/.discord.gg", None),
        ("wss://example.com#.discord.gg", None),
        ("wss://127.0.0.1", None),
        ("", None),
    ] {
        let address = host.map(|host| format!("https://{host}/?v=10&encoding=json"));
        assert_eq!(Hosts::discord().gateway(said), address, "{said}");
    }
}

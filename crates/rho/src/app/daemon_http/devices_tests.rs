use std::collections::BTreeSet;

use pretty_assertions::assert_eq;
use rho_protocol::{BridgeToken, DaemonId, DaemonIdentity, Device, DeviceKind};

use super::{devices, Connected};
use crate::app::{
    daemon_http::{push_registrations::PushRegistrations, tokens::DaemonTokenSet},
    mesh::store::{DialToken, LinkSet, Linked},
};

const MAC: &str = "6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d";
const STUDIO: &str = "0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d";

fn token(digit: char) -> BridgeToken {
    format!("rho_daemon_{}", digit.to_string().repeat(64))
        .parse()
        .unwrap()
}

/// `links`, with a finished link to the machine `id` that calls itself
/// `name`, linked at `at`.
fn link(links: &mut LinkSet, id: &str, name: &str, its_token: char, at: u64) {
    let linked = Linked {
        peer: DaemonIdentity::new(DaemonId::new(id).unwrap(), name),
        url: "ws://100.75.181.167:8766/ws".to_owned(),
        dial_token: DialToken::from(&token('a')),
        its_token: token(its_token),
        may_there: None,
    };
    links.linked(linked, at).unwrap();
}

// Covers: the list shows each token as a device with what its record
// knows, last seen included, sorted by name, connected exactly when a
// bridged connection names it, each an app, and a token an earlier rho
// saved shows with nothing else known; each linked machine shows among
// them as a peer, by the name this machine calls it, paired when it
// linked and connected exactly when a bridged connection names its id.
// Owner: daemon_http::devices.
#[test]
fn the_list_shows_each_tokens_record() {
    let mut tokens: DaemonTokenSet = serde_json::from_value(serde_json::json!({
        "tokens": [{"name": "old-laptop", "sha256": "00"}]
    }))
    .unwrap();
    let phone = tokens.rotate_at("phone", 1_800_000_000).unwrap();
    tokens.set_platform("phone", Some("ios".to_owned()));
    tokens.mark_seen(phone.secret(), 1_800_000_090);
    tokens.rotate_at("desk", 1_700_000_000).unwrap();
    let mut links = LinkSet::default();
    link(&mut links, MAC, "mac", '1', 1_750_000_000);
    link(&mut links, STUDIO, "studio", '2', 1_760_000_000);
    let connected = Connected {
        devices: BTreeSet::from(["phone".to_owned()]),
        machines: BTreeSet::from([DaemonId::new(MAC).unwrap()]),
    };
    assert_eq!(
        devices(&tokens, PushRegistrations::default(), &links, &connected),
        [
            Device::new("desk")
                .with_kind(DeviceKind::App)
                .with_paired_at(Some(1_700_000_000)),
            Device::new("mac")
                .with_kind(DeviceKind::Peer)
                .with_paired_at(Some(1_750_000_000))
                .connected_now(),
            Device::new("old-laptop").with_kind(DeviceKind::App),
            Device::new("phone")
                .with_kind(DeviceKind::App)
                .with_platform(Some("ios".to_owned()))
                .with_paired_at(Some(1_800_000_000))
                .with_last_seen(Some(1_800_000_090))
                .connected_now(),
            Device::new("studio")
                .with_kind(DeviceKind::Peer)
                .with_paired_at(Some(1_760_000_000)),
        ]
    );
}

use std::collections::BTreeSet;

use pretty_assertions::assert_eq;
use rho_protocol::{BridgeToken, DaemonId, DaemonIdentity, Device, DeviceClientId, DeviceKind};

use super::{devices, Connected};
use crate::app::{
    daemon_http::{
        device_origins::{DeviceOrigins, Origin, Vouch},
        push_registrations::PushRegistrations,
        tokens::DaemonTokenSet,
    },
    http_guard::sha256_hex,
    mesh::store::{DialToken, LinkSet, Linked},
};

const MAC: &str = "6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d";
const STUDIO: &str = "0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d";
/// A machine this one is no longer linked with.
const GONE: &str = "1b4e28ba-2fa1-11d2-883f-0016d3cca427";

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
// A device whose client sent its id shows it, with the machine that
// vouched for it, if one did, and the linked machines this one knows the
// client is on too: the one that vouched for it, and those this one
// vouched for it to, but not one no longer linked.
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
    let desk = tokens.rotate_at("desk", 1_700_000_000).unwrap();
    let mut origins = DeviceOrigins::default();
    let client = |id: &str| DeviceClientId::new(id).unwrap();
    origins.record(
        &tokens,
        "desk",
        sha256_hex(desk.secret()),
        Origin::direct(client("desk-ui")),
        1_700_000_000,
    );
    for machine in [STUDIO, GONE] {
        let machine = DaemonId::new(machine).unwrap();
        origins.vouched_to(&tokens, &client("desk-ui"), &machine);
    }
    origins.record(
        &tokens,
        "phone",
        sha256_hex(phone.secret()),
        Origin::from(Vouch {
            client_id: client("phone-app"),
            vouched_by: DaemonId::new(MAC).unwrap(),
        }),
        1_800_000_000,
    );
    let mut links = LinkSet::default();
    link(&mut links, MAC, "mac", '1', 1_750_000_000);
    link(&mut links, STUDIO, "studio", '2', 1_760_000_000);
    let connected = Connected {
        devices: BTreeSet::from(["phone".to_owned()]),
        machines: BTreeSet::from([DaemonId::new(MAC).unwrap()]),
    };
    assert_eq!(
        devices(
            &tokens,
            PushRegistrations::default(),
            origins,
            &links,
            &connected
        ),
        [
            Device::new("desk")
                .with_kind(DeviceKind::App)
                .with_paired_at(Some(1_700_000_000))
                .with_client_id(Some(client("desk-ui")))
                .with_also_on(vec![DaemonId::new(STUDIO).unwrap()]),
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
                .with_client_id(Some(client("phone-app")))
                .with_vouched_by(Some(DaemonId::new(MAC).unwrap()))
                .with_also_on(vec![DaemonId::new(MAC).unwrap()])
                .connected_now(),
            Device::new("studio")
                .with_kind(DeviceKind::Peer)
                .with_paired_at(Some(1_760_000_000)),
        ]
    );
}

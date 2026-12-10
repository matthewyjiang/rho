use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, DeviceClientId, PairingCode};

use super::{DeviceOrigins, NotDirect, Origin, Vouch};
use crate::app::{
    daemon_http::{
        pairing_codes::{DeviceName, PairingCodeSet},
        tokens::DaemonTokenSet,
    },
    http_guard::sha256_hex,
};

const NOW: u64 = 1_800_000_000;

fn client(id: &str) -> DeviceClientId {
    DeviceClientId::new(id).unwrap()
}

fn machine_a() -> DaemonId {
    DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap()
}

/// A fresh code, as a mint makes one.
fn code() -> PairingCode {
    PairingCodeSet::default()
        .mint(DeviceName::FromDevice, NOW)
        .unwrap()
        .code
}

// Covers: a machine vouches for a client only through a live device a
// person paired with it directly. A device vouched for to it never
// vouches on (no chains), even beside a live direct one of another client;
// a device rotated or revoked since it paired leaves its origin dead, so a
// name a later pairing takes inherits nothing; and a client that paired
// both directly and vouched is vouched for through its direct device.
// Owner: daemon_http::device_origins.
#[test]
fn only_a_device_paired_here_directly_is_vouched_for() {
    let mut tokens = DaemonTokenSet::default();
    let mut origins = DeviceOrigins::default();
    let mut pair = |origins: &mut DeviceOrigins, device: &str, origin: Origin| {
        let token = tokens.rotate(device).unwrap();
        origins.record(&tokens, device, sha256_hex(token.secret()), origin, NOW);
    };
    let here = |id: &str| Origin::direct(client(id));
    let vouched = |id: &str| {
        Origin::from(Vouch {
            client_id: client(id),
            vouched_by: machine_a(),
        })
    };
    pair(&mut origins, "laptop", here("laptop-ui"));
    pair(&mut origins, "phone", vouched("phone-app"));
    pair(&mut origins, "old", here("old-ui"));
    pair(&mut origins, "tablet", vouched("tablet-app"));
    pair(&mut origins, "tablet-2", here("tablet-app"));
    tokens.rotate("old").unwrap();

    let direct = |id: &str| origins.clone().direct(&tokens, &client(id));
    assert_eq!(
        [
            direct("laptop-ui"),
            direct("phone-app"),
            direct("old-ui"),
            direct("stranger"),
            direct("tablet-app"),
        ],
        [
            Ok("laptop".to_owned()),
            Err(NotDirect::Vouched(machine_a())),
            Err(NotDirect::Unknown),
            Err(NotDirect::Unknown),
            Ok("tablet-2".to_owned()),
        ]
    );
}

// Covers: a vouched code tells the bridge who it pairs once: taken with
// the code, never again, and not once it expired, as the code would not
// pair then either; a code minted for no vouch carries none.
// Owner: daemon_http::device_origins.
#[test]
fn a_vouched_code_is_taken_once_before_it_expires() {
    let (vouched, expiring, plain) = (code(), code(), code());
    let vouch = Vouch {
        client_id: client("laptop-ui"),
        vouched_by: machine_a(),
    };
    let mut origins = DeviceOrigins::default();
    origins.vouched(&vouched, vouch.clone(), NOW + 600, NOW);
    origins.vouched(&expiring, vouch.clone(), NOW + 600, NOW);
    assert_eq!(
        [
            origins.take_vouch(&vouched, NOW + 1),
            origins.take_vouch(&vouched, NOW + 2),
            origins.take_vouch(&plain, NOW + 3),
            origins.take_vouch(&expiring, NOW + 600),
        ],
        [Some(vouch), None, None, None]
    );
    assert_eq!(origins, DeviceOrigins::default());
}

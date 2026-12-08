use std::path::PathBuf;

use chrono::FixedOffset;
use pretty_assertions::assert_eq;
use rho_protocol::{
    DaemonId, DaemonIdentity, Device, LinkGrant, LinkState, LinkedMachine, PermissionMode,
    PushEnvironment,
};

use super::{listing, Clock, Listing, Reader};

/// 2026-12-07 02:00 UTC.
const NOW: u64 = 1_796_608_800;

fn identity(id: &str, name: &str) -> DaemonIdentity {
    DaemonIdentity::new(DaemonId::new(id).unwrap(), name)
}

fn device(name: &str, platform: &str) -> Device {
    let mut device = Device::new(name);
    device.platform = Some(platform.to_owned());
    device
}

// Covers: `rho machines` prints this machine at the root of a tree, each
// linked machine with its state and one sentence per direction of what
// it may do (folders under this machine's home from `~`, the far half
// marked as set there, or not yet reported), that only it dials when this
// machine knows no bridge of it, then each device with what
// it runs, whether it is connected, and push, aligned in one column.
// Owner: the machines CLI's text, whose format is its contract.
#[test]
fn the_listing_is_a_tree_of_machines_with_both_grants_then_devices() {
    let mac = LinkedMachine::new(
        identity("6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d", "mac"),
        "mac",
        LinkGrant::default()
            .up_to(PermissionMode::AllowEdits)
            .in_folders(vec![
                PathBuf::from("/home/m/src"),
                PathBuf::from("/home/m/work"),
                PathBuf::from("/srv/data"),
            ]),
        NOW - 86_400,
    )
    .with_state(LinkState::Asleep { since: NOW - 2880 })
    .with_may_there(Some(
        LinkGrant::default().in_folders(vec![PathBuf::from("/Users/m/src")]),
    ));
    let vps = LinkedMachine::new(
        identity("0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d", "vps"),
        "vps-2",
        LinkGrant::default().without_sessions(),
        NOW,
    );
    let mut phone = device("Matthew's iPhone", "ios");
    phone.connected = true;
    phone.push = Some(PushEnvironment::Production);
    let mut tablet = device("iPad", "ios");
    tablet.last_seen = Some(NOW - 3 * 86_400);
    let listed = Listing {
        this_machine: identity("67e55044-10b1-426f-9247-bb680e5fe0c8", "workstation"),
        url: Some("ws://100.75.54.239:8766/ws".to_owned()),
        machines: vec![mac, vps],
        devices: Some(vec![phone, tablet]),
    };
    let reader = Reader {
        clock: Clock {
            now: NOW,
            zone: FixedOffset::east_opt(0).unwrap(),
        },
        home: Some(PathBuf::from("/home/m")),
    };

    assert_eq!(
        listing(&listed, &reader),
        "\
workstation (this machine)   reached at ws://100.75.54.239:8766/ws
├─ mac                       asleep since 01:12 · mac dials
│    mac may start sessions here, up to allow_edits, in ~/src, ~/work and /srv/data
│    workstation may start sessions on mac, up to bypass, in /Users/m/src (set on mac)
├─ vps-2                     not connected · vps-2 dials
│    vps-2 may only list, read and wait for sessions here
│    what workstation may do on vps-2 is set on vps-2, which has not said yet
├─ Matthew's iPhone          device · ios · connected · push
└─ iPad                      device · ios · last seen 3 days ago
"
    );
}

use std::path::PathBuf;

use chrono::FixedOffset;
use pretty_assertions::assert_eq;
use rho_protocol::{
    AwayReason, DaemonId, DaemonIdentity, Device, DeviceClientId, DeviceKind, LinkGrant, LinkPath,
    LinkState, LinkedMachine, PendingRemoval, PendingRevoke, PendingRevokeState, PermissionMode,
    PushEnvironment, RevokePendingOn,
};

use super::{listing, Listing, Reader, SyncState};
use rho_daemon_link::machines_client::labels::Clock;
use rho_daemon_link::machines_sync::Counts;

/// 2026-12-07 02:00 UTC.
const NOW: u64 = 1_796_608_800;

fn identity(id: &str, name: &str) -> DaemonIdentity {
    DaemonIdentity::new(DaemonId::new(id).unwrap(), name)
}

/// A reader in UTC at [`NOW`], whose home is `/home/m`.
fn reader() -> Reader {
    Reader {
        clock: Clock {
            now: NOW,
            zone: FixedOffset::east_opt(0).unwrap(),
        },
        home: Some(PathBuf::from("/home/m")),
    }
}

fn device(name: &str, platform: &str) -> Device {
    let mut device = Device::new(name, DeviceKind::App);
    device.platform = Some(platform.to_owned());
    device
}

// Covers: `rho machines` prints this machine at the root of a tree, each
// linked machine with its state and one sentence per direction of what
// it may do (folders under this machine's home from `~`, the far half
// marked as set there, or not yet reported), that only it dials when this
// machine knows no bridge of it, then each device with what
// it runs, whether it is connected, push, and the linked machines it is
// on too, aligned in one column; under this machine, whether it takes
// the others' vouches and what of its synced settings needs a person;
// under each machine that syncs, that it does.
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
    .with_url(Some("ws://100.101.102.103:8766/ws".to_owned()))
    .with_state(LinkState::Asleep {
        since: NOW - 2880,
        reason: AwayReason::Sleep,
    })
    .with_path(Some(LinkPath::Relayed))
    .with_may_there(Some(
        LinkGrant::default().in_folders(vec![PathBuf::from("/Users/m/src")]),
    ));
    let vps = LinkedMachine::new(
        identity("0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d", "vps"),
        "vps-2",
        LinkGrant::default().without_sessions(),
        NOW,
    );
    let lab = LinkedMachine::new(
        identity("1b4e28ba-2fa1-11d2-883f-0016d3cca427", "lab"),
        "lab",
        LinkGrant::default(),
        NOW,
    )
    .with_url(Some("ws://100.75.19.168:8766/ws".to_owned()))
    .with_state(LinkState::Asleep {
        since: NOW - 2880,
        reason: AwayReason::Stopping,
    })
    .with_path(Some(LinkPath::Direct));
    let mut phone = device("Matthew's iPhone", "ios");
    phone.connected = true;
    phone.push = Some(PushEnvironment::Production);
    phone.also_on = vec![mac.identity.id.clone(), lab.identity.id.clone()];
    let mut tablet = device("iPad", "ios");
    tablet.last_seen = Some(NOW - 3 * 86_400);
    let this = identity("67e55044-10b1-426f-9247-bb680e5fe0c8", "workstation");
    let sync = SyncState::On {
        machines: vec![this.id.clone(), mac.identity.id.clone()],
        counts: Some(Counts {
            approvals: 1,
            conflicts: 2,
            ..Counts::default()
        }),
    };
    let listed = Listing {
        this_machine: this,
        url: Some("ws://100.75.54.239:8766/ws".to_owned()),
        vouch_accepted: Some(true),
        sync: Some(sync),
        machines: vec![lab, mac, vps],
        devices: Some(vec![phone, tablet]),
        revokes: Vec::new(),
        removals: Vec::new(),
    };
    let reader = reader();

    assert_eq!(
        listing(&listed, &reader),
        "\
workstation (this machine)   reached at ws://100.75.54.239:8766/ws
  accepts devices vouched for by linked machines
  syncing settings: 1 approval required, 2 conflicts
├─ lab                       rho stopped there since 01:12 · direct
│    lab may start sessions here, up to bypass, in any folder
│    what workstation may do on lab is set on lab, which has not said yet
├─ mac                       asleep since 01:12 · relayed
│    mac may start sessions here, up to allow_edits, in ~/src, ~/work and /srv/data
│    workstation may start sessions on mac, up to bypass, in /Users/m/src (set on mac)
│    syncing settings
├─ vps-2                     connecting · vps-2 dials
│    vps-2 may only list, read and wait for sessions here
│    what workstation may do on vps-2 is set on vps-2, which has not said yet
├─ Matthew's iPhone          device · ios · connected · push · also on mac and lab
└─ iPad                      device · ios · last seen 3 days ago
"
    );
}

// Covers: what this machine revoked or removed everywhere that some
// machines have yet to is listed after the tree, one line per machine
// with how it stands and what a person does: waiting on its link's state,
// needing an update, refused with why, or unlinked before it took a
// revoke, with the dismiss command to run once it is revoked there; a
// removal pending on a machine online whose rho can't take it needs an
// update. Turning vouches off says how to turn them on. A machine that syncs
// is told while this one doesn't.
// Owner: the machines CLI's text, whose format is its contract.
#[test]
fn what_is_still_pending_everywhere_is_listed_with_what_to_do() {
    let mac = identity("6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d", "mac");
    let lab = identity("1b4e28ba-2fa1-11d2-883f-0016d3cca427", "lab");
    let vps = identity("0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d", "vps");
    let asleep = LinkState::Asleep {
        since: NOW - 2880,
        reason: AwayReason::Sleep,
    };
    let linked = |who: &DaemonIdentity, state: LinkState| {
        LinkedMachine::new(who.clone(), &who.name, LinkGrant::default(), NOW)
            .with_url(Some(format!("ws://{}.example:8766/ws", who.name)))
            .with_state(state)
    };
    let online = LinkState::Online {
        rtt_ms: Some(4),
        since: NOW - 60,
    };
    let phone = PendingRevoke::new(
        DeviceClientId::new("matts-iphone-0001").unwrap(),
        NOW - 600,
        vec![
            RevokePendingOn::new(
                mac.clone(),
                PendingRevokeState::Waiting {
                    link: asleep.clone(),
                },
            ),
            RevokePendingOn::new(
                lab.clone(),
                PendingRevokeState::Refused {
                    message: "the keyring is locked".to_owned(),
                },
            ),
            RevokePendingOn::new(vps.clone(), PendingRevokeState::NeedsUpdate),
        ],
    )
    .with_device(Some("Matt's iPhone".to_owned()));
    let tablet = PendingRevoke::new(
        DeviceClientId::new("tablet-7").unwrap(),
        NOW - 300,
        vec![RevokePendingOn::new(
            identity("9f8e7d6c-5b4a-4392-8170-6f5e4d3c2b1a", "old-nas"),
            PendingRevokeState::Unlinked { since: NOW - 240 },
        )],
    );
    let listed = Listing {
        this_machine: identity("67e55044-10b1-426f-9247-bb680e5fe0c8", "workstation"),
        url: Some("ws://100.75.54.239:8766/ws".to_owned()),
        vouch_accepted: Some(false),
        sync: Some(SyncState::Off {
            machines: vec![lab.id.clone()],
        }),
        machines: vec![linked(&lab, online), linked(&mac, asleep)],
        devices: Some(Vec::new()),
        revokes: vec![phone, tablet],
        removals: vec![PendingRemoval::new(
            identity("2c5d8e1f-3a4b-4c6d-9e7f-8a9b0c1d2e3f", "nas"),
            vec![mac.id.clone(), lab.id.clone()],
        )],
    };

    assert_eq!(
        listing(&listed, &reader()),
        "\
workstation (this machine)   reached at ws://100.75.54.239:8766/ws
  doesn't accept devices vouched for by linked machines; turn it on with `rho machines allow-vouched on`
  not syncing settings; see `rho machines sync` (experimental)
├─ lab                       online · 4 ms
│    lab may start sessions here, up to bypass, in any folder
│    what workstation may do on lab is set on lab, which has not said yet
│    syncing settings
└─ mac                       asleep since 01:12
     mac may start sessions here, up to bypass, in any folder
     what workstation may do on mac is set on mac, which has not said yet

revoking Matt's iPhone everywhere
  waiting for mac, asleep since 01:12
  lab refused it: the keyring is locked; it is sent again after a wait
  vps needs Rho 3.19 to take it; update Rho there
revoking tablet-7 everywhere
  old-nas was unlinked at 01:56 before it revoked tablet-7; revoke it on old-nas directly, then dismiss this with `rho machines dismiss tablet-7 old-nas`
removing nas from every machine
  waiting for mac, asleep since 01:12
  lab has not said yet whether it can take it; if this stays, lab needs Rho 3.19 to take it; update Rho there
"
    );
}

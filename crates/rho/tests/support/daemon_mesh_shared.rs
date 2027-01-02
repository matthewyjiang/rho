//! Shared settings passed on between linked machines
//! (`rho/mesh/shared/exchange`), through real daemons in sandboxed homes,
//! each a link away over a real bridge on loopback. What one machine does
//! with its shared settings alone is tested beside `SharedStore`.

use std::collections::BTreeSet;

use pretty_assertions::assert_eq;

use rho_protocol::{
    methods::{
        MeshGrantUpdate, MeshSharedExchange, MeshUnlink, SharedCount, SharedExchange, SharedGet,
        SharedGetParams, SharedItem, SharedRecord, SharedSet, SharedSetParams, SharedSetup,
        SharedStart, SharedStartParams, SharedStatus, SharedStop, SharedStopParams, SharedValue,
        SharedWriter,
    },
    Client, DaemonId, DaemonIdentity, ErrorCode, MeshGrantUpdateParams, MeshUnlinkParams,
    PermissionMode, SettingChange, SettingKey, SettingValue,
};
use rho_providers::credentials::{CredentialStore, FileCredentialStore};

use super::{
    devices::connect_over_bridge,
    mesh_join::{link, Machine},
};

const OUTPUT: &str = "output.max_output_bytes";
const RETRIES: &str = "behavior.provider_max_retries";
const DEPTH: &str = "behavior.max_session_depth";

fn number(key: &str, value: u64) -> SettingChange {
    SettingChange::Set {
        key: SettingKey::new(key),
        value: SettingValue::Integer(value),
    }
}

async fn setup(machine: &Machine) -> SharedSetup {
    machine
        .client
        .request::<SharedGet>(&SharedGetParams::default())
        .await
        .unwrap()
}

async fn item(machine: &Machine, key: &str) -> SharedItem {
    setup(machine)
        .await
        .items()
        .expect("config.toml can be read")
        .iter()
        .find(|item| item.item == SettingKey::new(key))
        .cloned()
        .expect("the machine knows the setting")
}

/// What it holds of `key`, and whether it follows what it was given.
async fn held(machine: &Machine, key: &str) -> (Vec<SettingChange>, SharedStatus) {
    let item = item(machine, key).await;
    (item.local.unwrap().value, item.status)
}

async fn share(machines: &[&Machine]) {
    for machine in machines {
        machine
            .client
            .request::<SharedStart>(&SharedStartParams::default())
            .await
            .unwrap();
    }
}

/// Sets `value` for all machines on `machine`, as a person would there.
async fn set(machine: &Machine, value: SharedValue) {
    let key = value[0].key().clone();
    let current = item(machine, key.as_str()).await;
    machine
        .client
        .request::<SharedSet>(&SharedSetParams::Edit {
            writer: setup(machine).await.writer.expect("it shares"),
            item: key,
            seen: (current.records.into_iter())
                .flat_map(|record| record.counts)
                .collect(),
            value,
            local: None,
            replaces: None,
        })
        .await
        .unwrap();
}

/// Has `others` follow `machine`'s value of `key`, which all of them hold.
async fn agree(key: &str, machine: &Machine, others: &[&Machine]) {
    let same = item(machine, key).await.local.unwrap().value;
    set(machine, same.clone()).await;
    for other in others {
        wait_for(other, same[0].clone(), SharedStatus::Following).await;
    }
}

/// Waits until `machine` lists `other` as sharing and has its settings, or
/// has yet to get them.
async fn wait_received(machine: &Machine, other: &Machine, received: bool) {
    let other = setup(other).await.writer.expect("it shares");
    machine
        .sandbox
        .poll_until("the other machine to be listed", async || {
            let machines = setup(machine).await.machines;
            machines
                .iter()
                .any(|m| m.writer == other && m.received == received)
                .then_some(())
        })
        .await;
}

/// Waits until `machine` holds `value` of its key as `status` says.
async fn wait_for(machine: &Machine, value: SettingChange, status: SharedStatus) {
    let key = value.key().clone();
    let expected = (vec![value], status);
    machine
        .sandbox
        .poll_until("the shared setting to arrive", async || {
            (held(machine, key.as_str()).await == expected).then_some(())
        })
        .await;
}

/// Lets `peer` do on `machine` only what `mode` allows, or all again.
async fn allow(machine: &Machine, peer: &DaemonIdentity, mode: PermissionMode) {
    machine
        .client
        .request::<MeshGrantUpdate>(
            &MeshGrantUpdateParams::new(peer.id.as_str()).with_max_permission_mode(mode),
        )
        .await
        .unwrap();
}

// Covers: a change made on workstation while node is off reaches node from
// mac, though workstation is off by then, and no client is connected to
// either: node lets both do all a new link may. lab, which mac alone is
// linked with, takes what a person changed on mac but not what mac had
// from workstation, a machine lab never let do anything.
// Owner: daemon mesh, passing shared settings on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_reaches_a_machine_that_slept_by_way_of_another() {
    let (mut workstation, mac) = tokio::join!(Machine::serving(), Machine::serving());
    let (mut node, lab) = tokio::join!(Machine::start(), Machine::start());
    link(&node, &workstation).await;
    link(&node, &mac).await;
    link(&lab, &mac).await;
    link(&mac, &workstation).await;
    share(&[&workstation, &mac, &node, &lab]).await;
    agree(OUTPUT, &workstation, &[&mac, &node]).await;
    agree(DEPTH, &mac, &[&lab]).await;
    let labs = item(&lab, OUTPUT).await;

    node.stop().await;
    set(&workstation, vec![number(OUTPUT, 12_345)]).await;
    wait_for(&mac, number(OUTPUT, 12_345), SharedStatus::Following).await;
    workstation.sleep().await;
    workstation.stop().await;
    node.restart().await;
    wait_for(&node, number(OUTPUT, 12_345), SharedStatus::Following).await;

    // mac offers all it holds in one call, and lab refuses by route before it
    // takes any of it, so once lab took this one it refused workstation's.
    set(&mac, vec![number(DEPTH, 3)]).await;
    wait_for(&lab, number(DEPTH, 3), SharedStatus::Following).await;
    assert_eq!(item(&lab, OUTPUT).await, labs);
}

// Covers: two changes to one setting made while the machines are apart are
// both kept on both once they connect, and neither machine's value moves.
// Owner: daemon mesh, passing shared settings on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changes_made_apart_meet_as_a_conflict_that_moves_nothing() {
    let (mut there, here) = tokio::join!(Machine::serving(), Machine::start());
    link(&here, &there).await;
    share(&[&here, &there]).await;
    agree(OUTPUT, &here, &[&there]).await;

    there.sleep().await;
    set(&here, vec![number(OUTPUT, 11_111)]).await;
    set(&there, vec![number(OUTPUT, 22_222)]).await;
    there.wake().await;

    wait_for(&here, number(OUTPUT, 11_111), SharedStatus::Conflict).await;
    wait_for(&there, number(OUTPUT, 22_222), SharedStatus::Conflict).await;
}

// Covers: a change refused while its sender's access was lowered is taken
// once a person here gives it full access again, with no new change and no
// reconnect.
// Owner: daemon mesh, passing shared settings on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_refused_from_a_limited_machine_is_taken_once_it_may_do_all() {
    let (there, here) = tokio::join!(Machine::serving(), Machine::start());
    link(&here, &there).await;
    share(&[&here, &there]).await;
    agree(OUTPUT, &here, &[&there]).await;
    agree(RETRIES, &here, &[&there]).await;
    allow(&there, &here.identity(), PermissionMode::Plan).await;
    let before = item(&there, OUTPUT).await;

    set(&here, vec![number(OUTPUT, 12_345)]).await;
    // The way back stays open: here limits there in nothing.
    set(&there, vec![number(RETRIES, 7)]).await;
    wait_for(&here, number(RETRIES, 7), SharedStatus::Following).await;
    assert_eq!(item(&there, OUTPUT).await, before);

    allow(&there, &here.identity(), PermissionMode::Bypass).await;
    wait_for(&there, number(OUTPUT, 12_345), SharedStatus::Following).await;
}

// Covers: a machine is listed as soon as it says it shares, and counts as
// having given its settings though it has none, but not while it sleeps
// through this one's new start.
// Owner: daemon mesh, passing shared settings on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_machine_with_nothing_to_share_is_told_from_one_that_sleeps() {
    let (mut there, here) = tokio::join!(Machine::serving(), Machine::start());
    link(&here, &there).await;
    share(&[&here]).await;
    share(&[&there]).await;
    wait_received(&here, &there, /*received*/ true).await;
    wait_received(&there, &here, /*received*/ true).await;

    // It starts anew while the two stay connected.
    start_anew(&there).await;
    wait_received(&here, &there, /*received*/ true).await;

    there.sleep().await;
    start_anew(&here).await;
    wait_received(&here, &there, /*received*/ false).await;
    there.wake().await;
    wait_received(&here, &there, /*received*/ true).await;
}

/// Has a person stop sharing on `machine`, then start again.
async fn start_anew(machine: &Machine) {
    let writer = setup(machine).await.writer.expect("it shares");
    machine
        .client
        .request::<SharedStop>(&SharedStopParams::new(writer))
        .await
        .unwrap();
    share(&[machine]).await;
}

/// A connection to `there`'s bridge as linked machine `here` opens it,
/// which sends what a test writes.
async fn as_linked(here: &Machine, there: &Machine) -> Client {
    let store = FileCredentialStore::with_rho_home(here.sandbox.isolated.rho_home()).unwrap();
    let links: serde_json::Value =
        serde_json::from_str(&store.get_secret_fresh("mesh-links").unwrap().unwrap()).unwrap();
    let there_id = there.identity().id;
    let token = links["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|link| link["peer"]["id"] == there_id.as_str())
        .expect("here is linked with there")["dial_token"]
        .as_str()
        .unwrap()
        .to_owned();
    connect_over_bridge(there.address(), &token, "forged")
        .await
        .0
}

// Covers: a change the other machine could not take, as its config did not
// parse, is offered again until it can, with no new change and no
// reconnect. Repairing the file changes nothing that machine offers, so only
// another try brings the change.
// Owner: daemon mesh, passing shared settings on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_a_machine_could_not_take_is_offered_again() {
    let (there, here) = tokio::join!(Machine::serving(), Machine::start());
    link(&here, &there).await;
    share(&[&here, &there]).await;
    // Once this arrived, each knows that the other shares.
    agree(OUTPUT, &here, &[&there]).await;

    let config = there.sandbox.isolated.rho_home().join("config.toml");
    let sound = std::fs::read(&config).unwrap();
    std::fs::write(&config, "[").unwrap();
    set(&here, vec![number(OUTPUT, 12_345)]).await;
    let mut offered = SharedExchange::default();
    offered.writer = setup(&here).await.writer;
    offered.records = item(&here, OUTPUT).await.records;
    let from_here = as_linked(&here, &there).await;
    assert!(from_here
        .request::<MeshSharedExchange>(&offered)
        .await
        .is_err());

    std::fs::write(&config, sound).unwrap();
    wait_for(&there, number(OUTPUT, 12_345), SharedStatus::Following).await;
}

/// A writer no machine of the test is, whose first change to `value`'s key
/// came through `through`, as a message says.
fn first_change(writer: &str, value: SettingChange, through: &[&DaemonId]) -> SharedExchange {
    let writer = SharedWriter::new(DaemonId::new(writer).unwrap(), writer.to_owned());
    let count = SharedCount::new(writer.clone(), std::num::NonZeroU64::MIN);
    let item = value.key().clone();
    let mut record = SharedRecord::new(item, vec![value], writer, vec![count]);
    record.through = through
        .iter()
        .map(|id| (*id).clone())
        .collect::<BTreeSet<_>>();
    let mut offered = SharedExchange::default();
    offered.records = vec![record];
    offered
}

// Covers: what decides whether a change a linked machine passes on is
// taken is this machine's own word on every machine it came through, the
// sender read off its connection: a limited sender's is refused whatever
// route its message claims, as is one by way of a machine not linked here,
// and one from a machine unlinked meanwhile. Nobody but a linked machine may
// exchange, and a machine that does not share gives and takes nothing.
// Owner: daemon mesh, `rho/mesh/shared/exchange`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_is_taken_only_by_way_of_machines_that_may_do_all() {
    const WRITER: &str = "0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d";
    let there = Machine::serving().await;
    let (full, limited) = tokio::join!(Machine::start(), Machine::start());
    link(&full, &there).await;
    link(&limited, &there).await;
    allow(&there, &limited.identity(), PermissionMode::AllowEdits).await;
    let from_full = as_linked(&full, &there).await;
    let from_limited = as_linked(&limited, &there).await;
    let full_id = full.identity().id;
    let stranger = DaemonId::new(WRITER).unwrap();
    let exchange = async |from: &Client, offered: SharedExchange| {
        from.request::<MeshSharedExchange>(&offered).await
    };

    let unshared = exchange(&from_full, first_change(WRITER, number(OUTPUT, 1_000), &[]))
        .await
        .unwrap();
    assert_eq!(unshared, SharedExchange::default());
    share(&[&there]).await;
    assert_eq!(item(&there, OUTPUT).await.records, Vec::new());

    let routes: [(&str, &Client, &[&DaemonId]); 3] = [
        ("limited, silent on itself", &from_limited, &[]),
        ("limited, naming another", &from_limited, &[&full_id]),
        ("by way of one not linked", &from_full, &[&stranger]),
    ];
    for (what, from, through) in routes {
        exchange(from, first_change(WRITER, number(OUTPUT, 2_000), through))
            .await
            .unwrap();
        assert_eq!(item(&there, OUTPUT).await.records, Vec::new(), "{what}");
    }

    exchange(&from_full, first_change(WRITER, number(OUTPUT, 3_000), &[]))
        .await
        .unwrap();
    let taken: Vec<_> = item(&there, OUTPUT)
        .await
        .records
        .into_iter()
        .map(|record| (record.value, record.through))
        .collect();
    assert_eq!(
        taken,
        [(vec![number(OUTPUT, 3_000)], BTreeSet::from([full_id]))]
    );

    let person = there
        .client
        .request::<MeshSharedExchange>(&SharedExchange::default())
        .await
        .unwrap_err();
    there
        .client
        .request::<MeshUnlink>(&MeshUnlinkParams::new(full.identity().id.as_str()))
        .await
        .unwrap();
    let unlinked = exchange(&from_full, first_change(WRITER, number(RETRIES, 9), &[])).await;
    assert_eq!(
        (person.error_code(), unlinked.is_err()),
        (Some(ErrorCode::MachineNotLinked), true)
    );
    assert_eq!(item(&there, RETRIES).await.records, Vec::new());
}

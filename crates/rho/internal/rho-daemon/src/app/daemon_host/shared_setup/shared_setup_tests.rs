use std::fs;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use rho_sessions::app::agent_concurrency::AgentConcurrency;

pub(super) const TIMEOUT: &str = "questionnaire.timeout_seconds";

pub(super) fn id() -> DaemonId {
    DaemonId::new(Uuid::new_v4().to_string()).unwrap()
}

pub(super) fn store(home: &Path) -> SharedStore {
    let config = ConfigStore::new(home, AgentConcurrency::from_config(None));
    let mut store = SharedStore::new(home, id(), Arc::new(config));
    store.linked = Ok;
    store.authorize = Ok;
    store
}

/// `store` as a daemon started again on the same home has it.
pub(super) fn restarted(store: &SharedStore) -> SharedStore {
    let mut again = self::store(store.path.parent().unwrap());
    again.machine = store.machine.clone();
    again.authorize = store.authorize;
    again
}

/// Another machine that shares.
pub(super) fn writer() -> SharedWriter {
    SharedWriter::new(id(), Uuid::new_v4().to_string())
}

pub(super) fn change(key: &str, n: u64) -> SettingChange {
    SettingChange::Set {
        key: SettingKey::new(key),
        value: SettingValue::Integer(n),
    }
}

pub(super) fn timeout(seconds: u64) -> SharedValue {
    vec![change(TIMEOUT, seconds)]
}

pub(super) fn reset(key: &str) -> SettingChange {
    SettingChange::Reset {
        key: SettingKey::new(key),
    }
}

/// Has `store` take a call of `sender`'s that brings this.
pub(super) async fn call(
    store: &SharedStore,
    sender: &DaemonId,
    brought: SharedExchange,
) -> Result<incoming::Exchanged, RpcError> {
    store.exchange(sender, Came::AsCall, brought).await
}

/// Has `store` take `records` from `sender`: how many it refused.
pub(super) async fn bring(
    store: &SharedStore,
    sender: &DaemonId,
    records: Vec<SharedRecord>,
) -> usize {
    let mut brought = SharedExchange::default();
    brought.records = records;
    call(store, sender, brought).await.unwrap().refused
}

/// What `writer` brings to say it shares, and nothing else.
pub(super) fn sharing(writer: &SharedWriter) -> SharedExchange {
    let mut brought = SharedExchange::default();
    brought.writer = Some(writer.clone());
    brought
}

pub(super) fn stopping(target: SharedWriter) -> SharedExchange {
    let mut brought = SharedExchange::default();
    brought.stops = vec![SharedStopRequest::new(target)];
    brought
}

/// Every change `store` holds.
pub(super) fn held(store: &SharedStore) -> Vec<SharedRecord> {
    let items = store.load().unwrap().active.unwrap().items;
    items.into_values().flat_map(|item| item.records).collect()
}

/// A linked machine that [`all_but_limited`] gives less than full access.
pub(super) fn limited() -> DaemonId {
    DaemonId::new("00000000-0000-4000-8000-000000000000").unwrap()
}

pub(super) fn all_but_limited(
    mut machines: BTreeSet<DaemonId>,
) -> Result<BTreeSet<DaemonId>, RpcError> {
    machines.remove(&limited());
    Ok(machines)
}

pub(super) async fn get(store: &SharedStore, key: &str) -> SharedItem {
    store
        .get()
        .await
        .unwrap()
        .items()
        .unwrap()
        .iter()
        .find(|i| i.item.as_str() == key)
        .cloned()
        .unwrap()
}

pub(super) fn edit(
    writer: &SharedWriter,
    item: &SharedItem,
    value: SharedValue,
) -> SharedSetParams {
    SharedSetParams::Edit {
        writer: writer.clone(),
        item: item.item.clone(),
        value,
        seen: item.records.iter().flat_map(|r| r.counts.clone()).collect(),
        local: None,
    }
}

pub(super) async fn start(store: &SharedStore) -> SharedWriter {
    let writer = store.start().await.unwrap().writer.unwrap();
    let initial = get(store, TIMEOUT).await;
    let current = initial.local.as_ref().unwrap().value.clone();
    store.set(edit(&writer, &initial, current)).await.unwrap();
    writer
}

#[tokio::test]
async fn a_hand_edit_survives_a_shared_change_and_a_stale_apply_to_all() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let writer = start(&store).await;
    let previous = get(&store, TIMEOUT).await;
    let file = dir.path().join("config.toml");
    fs::write(&file, "[questionnaire]\ntimeout_seconds = 40\n").unwrap();
    let seen = get(&store, TIMEOUT).await;
    assert_eq!(seen.status, SharedStatus::Override);
    let mut params = edit(&writer, &previous, timeout(40));
    if let SharedSetParams::Edit { local, .. } = &mut params {
        *local = seen.local;
    }
    let text = "[questionnaire]\ntimeout_seconds = 41\n";
    fs::write(&file, text).unwrap();
    assert_eq!(
        store.set(params).await.unwrap_err().error_code(),
        Some(ErrorCode::ConfigConflict)
    );
    assert_eq!(held(&store), previous.records);
    let result = store
        .set(edit(&writer, &previous, timeout(90)))
        .await
        .unwrap();
    assert_eq!(result.status, SharedStatus::Override);
    assert_eq!(fs::read_to_string(file).unwrap(), text);
    let stale = store
        .set(edit(&writer, &previous, timeout(55)))
        .await
        .unwrap_err();
    assert_eq!(stale.error_code(), Some(ErrorCode::ConfigConflict));
    assert_eq!(get(&store, TIMEOUT).await, result);
}

#[tokio::test]
async fn independent_edits_are_kept_even_when_one_resets_to_not_set() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let writer = start(&store).await;
    let base = get(&store, TIMEOUT).await;
    let changed = store.set(edit(&writer, &base, timeout(30))).await.unwrap();
    let peer = SharedWriter::new(id(), "another".into());
    let reset = records::stamp(
        &base.records,
        peer.clone(),
        base.item,
        base.records[0].counts.clone(),
        vec![reset(TIMEOUT)],
    )
    .unwrap();
    assert_eq!(bring(&store, &peer.machine, vec![reset.clone()]).await, 0);
    let conflict = get(&store, TIMEOUT).await;
    assert_eq!(conflict.status, SharedStatus::Conflict);
    assert_eq!(conflict.local, changed.local);
    let changes = store.changed();
    assert_eq!(bring(&store, &peer.machine, vec![reset]).await, 0);
    assert!(!changes.has_changed().unwrap());
    assert_eq!(held(&store).len(), 2);
    let resolve = edit(&writer, &conflict, vec![self::reset(TIMEOUT)]);
    let result = store.set(resolve).await.unwrap();
    assert_eq!(result.status, SharedStatus::Following);
    assert_eq!(result.local.unwrap().value, vec![self::reset(TIMEOUT)]);
    assert_eq!(
        bring(&store, &id(), vec![changed.records[0].clone()]).await,
        0
    );
    assert_eq!(get(&store, TIMEOUT).await.records, result.records);
}

#[tokio::test]
async fn pinning_the_shared_value_keeps_it_local_even_when_the_next_change_arrives() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let writer = start(&store).await;
    let base = get(&store, TIMEOUT).await;
    let local = base.local.clone().unwrap();
    let params = SharedOnlyHereParams::new(
        writer.clone(),
        base.item.clone(),
        base.records[0].counts.clone(),
        local.clone(),
        local.value.clone(),
    );
    store.only_here(params).await.unwrap();
    let result = store.set(edit(&writer, &base, timeout(45))).await.unwrap();
    assert_eq!(result.status, SharedStatus::Override);
    assert_eq!(result.local.unwrap().value, local.value);
}

#[tokio::test]
async fn a_linked_machine_that_shares_stays_listed_until_it_stops_or_is_unlinked() {
    let dir = TempDir::new().unwrap();
    let mut store = store(dir.path());
    let peer = writer();
    let says = async |store: &SharedStore, brought| {
        let taken = call(store, &peer.machine, brought).await;
        taken.unwrap();
    };
    // Before this machine shares, so that a person sees who does.
    says(&store, sharing(&peer)).await;
    let listed = SharedMachine::new(peer.clone(), /*received*/ false);
    assert_eq!(store.get().await.unwrap().machines, vec![listed.clone()]);
    let joined = store.start().await.unwrap();
    let this = SharedMachine::new(joined.writer.unwrap(), /*received*/ true);
    let both = vec![this.clone(), listed.clone()];
    assert_eq!(joined.machines, both);
    assert!(joined.can_undo);
    let changes = store.changed();
    says(&store, sharing(&peer)).await;
    assert!(!changes.has_changed().unwrap());
    // Whatever the links say, or if they can't be read.
    store.authorize = |_| Err(invalid("links unavailable"));
    store.linked = store.authorize;
    assert_eq!(store.get().await.unwrap().machines, both);
    let mut store = restarted(&store);
    store.authorize = Ok;
    assert_eq!(store.get().await.unwrap().machines, both);

    says(&store, SharedExchange::default()).await;
    let view = store.get().await.unwrap();
    assert_eq!(view.machines, vec![this.clone()]);
    assert_eq!(view.not_syncing, vec![peer.machine.clone()]);
    // What it said before the two connected anew may be over.
    store.connected(&peer.machine).await;
    assert!(store.get().await.unwrap().not_syncing.is_empty());

    // It comes back with an older rho, over a connection that a second one
    // replaces, then with a newer one that says no before the last ended.
    let outdated = async || store.get().await.unwrap().needs_update;
    let (first, second) = (store.outdated(&peer.machine), store.outdated(&peer.machine));
    drop(first);
    assert_eq!(outdated().await, vec![peer.machine.clone()]);
    says(&store, SharedExchange::default()).await;
    assert_eq!(outdated().await, vec![]);
    store.connected(&peer.machine).await;
    let changes = store.changed();
    drop(second);
    assert!(changes.has_changed().unwrap());
    assert_eq!(outdated().await, vec![]);

    says(&store, sharing(&peer)).await;
    // One that shared before it went back to an older rho stays only in
    // `machines`.
    let older = store.outdated(&peer.machine);
    let view = store.get().await.unwrap();
    assert_eq!((view.machines, view.needs_update), (both, vec![]));
    drop(older);
    store.unlinked(&peer.machine).await.unwrap();
    assert_eq!(store.get().await.unwrap().machines, vec![this.clone()]);
    says(&store, sharing(&peer)).await;
    // Unlinked while no daemon ran to note it.
    store.linked = |_| Ok(BTreeSet::new());
    store.keep_linked().await.unwrap();
    assert_eq!(store.get().await.unwrap().machines, vec![this]);
}

#[tokio::test]
async fn undo_ends_after_seven_days() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let local = store.start().await.unwrap().writer.unwrap();
    let mut state = store.load().unwrap();
    state.active(&local).unwrap().started = 0;
    store.save(&state).unwrap();
    assert!(!store.get().await.unwrap().can_undo);
    let mut undo = SharedStopParams::new(local);
    undo.undo = true;
    assert!(store.stop(undo).await.is_err());
}

#[tokio::test]
async fn an_old_stop_and_a_copied_home_cannot_act_for_the_current_writer() {
    let dir = TempDir::new().unwrap();
    let original = store(dir.path());
    let first = start(&original).await;
    assert!(store(dir.path()).get().await.unwrap().writer.is_none());
    original
        .stop(SharedStopParams::new(first.clone()))
        .await
        .unwrap();
    let current = start(&original).await;
    assert_ne!(current, first);
    call(&original, &id(), stopping(first)).await.unwrap();
    assert_eq!(original.get().await.unwrap().writer, Some(current));
}

#[tokio::test]
async fn a_full_copy_cannot_supersede_the_original_or_apply_one_side_of_a_conflict() {
    let home = TempDir::new().unwrap();
    let original = store(home.path());
    let writer = start(&original).await;
    let old = get(&original, TIMEOUT).await;
    let clone = TempDir::new().unwrap();
    let mut copy = store(clone.path());
    copy.machine = original.machine.clone();
    fs::copy(&original.path, &copy.path).unwrap();
    let left = original
        .set(edit(&writer, &old, timeout(40)))
        .await
        .unwrap();
    let right = copy.set(edit(&writer, &old, timeout(50))).await.unwrap();
    let right = copy.set(edit(&writer, &right, timeout(60))).await.unwrap();
    assert_eq!(bring(&original, &id(), right.records.clone()).await, 0);
    let conflict = get(&original, TIMEOUT).await;
    assert_eq!(conflict.status, SharedStatus::Conflict);
    assert_eq!(conflict.local, left.local);
    let mut batch = conflict.records;
    for _ in 0..2 {
        let other = TempDir::new().unwrap();
        let receiver = store(other.path());
        receiver.start().await.unwrap();
        assert_eq!(bring(&receiver, &id(), old.records.clone()).await, 0);
        assert_eq!(bring(&receiver, &id(), batch.clone()).await, 0);
        let result = get(&receiver, TIMEOUT).await;
        assert_eq!(result.status, SharedStatus::Conflict);
        assert_eq!(result.local.unwrap().value, vec![reset(TIMEOUT)]);
        batch.reverse();
    }
}

#[tokio::test]
async fn a_per_machine_key_is_never_shared_even_under_a_different_leader() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let writer = store.start().await.unwrap().writer.unwrap();
    let key = "behavior.inline_shell";
    let mut record =
        records::stamp(&[], writer, SettingKey::new(key), vec![], vec![reset(key)]).unwrap();
    assert_eq!(bring(&store, &id(), vec![record.clone()]).await, 1);
    record.item = SettingKey::new(TIMEOUT);
    assert_eq!(bring(&store, &id(), vec![record]).await, 1);
    assert!(held(&store).is_empty());
}

#[tokio::test]
async fn partial_agents_and_classifier_options_stay_local() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("config.toml");
    let text = "[internal_agents.advisor]\nreasoning = \"high\"\n[internal_agents.permission-classifier]\nprovider = \"openai\"\nmodel = \"gpt-5.5-mini\"\nauth = \"api-key\"\nkind = \"text\"\nallow_threshold_percent = 80\n";
    fs::write(&file, text).unwrap();
    let store = store(dir.path());
    let writer = store.start().await.unwrap().writer.unwrap();
    let policy = get(&store, "behavior.permission_mode").await;
    let local = policy.local.clone().unwrap();
    let reset = local
        .value
        .iter()
        .map(|member| reset(member.key().as_str()))
        .collect();
    let result = store.set(edit(&writer, &policy, reset)).await.unwrap();
    assert_eq!(result.choices[0].allows, None);
    let err = store
        .follow(SharedFollowParams::new(
            writer,
            policy.item,
            result.records,
            local,
            vec![],
        ))
        .await
        .unwrap_err();
    assert!(matches!(
        serde_json::from_value::<SharedStatus>(err.data.unwrap()).unwrap(),
        SharedStatus::Invalid { .. }
    ));
    assert_eq!(fs::read_to_string(file).unwrap(), text);
}

// Covers: compaction numbers cleared on one machine, one by one in either
// order, clear on a machine that follows at every step, and one with an
// override keeps its own.
// Owner: shared setup.
#[tokio::test]
async fn clearing_the_compaction_numbers_reaches_machines_that_follow() {
    const THRESHOLD: &str = "compaction.compact_threshold_percent";
    const TARGET: &str = "compaction.compact_target_percent";
    let pair = |threshold, target| vec![change(TARGET, target), change(THRESHOLD, threshold)];
    let cleared = vec![reset(TARGET), reset(THRESHOLD)];
    for halfway in [
        vec![reset(TARGET), change(THRESHOLD, 40)],
        vec![change(TARGET, 6), reset(THRESHOLD)],
    ] {
        let homes = [40, 40, 70].map(|threshold| {
            let home = TempDir::new().unwrap();
            let text = format!(
                "[compaction]\ncompact_threshold_percent = {threshold}\ncompact_target_percent = 6\n"
            );
            fs::write(home.path().join("config.toml"), text).unwrap();
            home
        });
        let [here, follows, apart] = [0, 1, 2].map(|at: usize| store(homes[at].path()));
        let writer = here.start().await.unwrap().writer.unwrap();
        follows.start().await.unwrap();
        apart.start().await.unwrap();
        for value in [pair(40, 6), halfway, cleared.clone()] {
            let item = get(&here, THRESHOLD).await;
            let records = (here.set(edit(&writer, &item, value.clone())).await.unwrap()).records;
            assert_eq!(bring(&follows, &here.machine, records.clone()).await, 0);
            assert_eq!(bring(&apart, &here.machine, records).await, 0);
            let there = get(&follows, THRESHOLD).await;
            assert_eq!(
                (there.local.unwrap().value, there.status),
                (value, SharedStatus::Following)
            );
            assert_eq!(
                get(&apart, THRESHOLD).await.local.unwrap().value,
                pair(70, 6)
            );
        }
    }
}

#[tokio::test]
async fn impossible_edits_never_leave_the_machine() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let writer = store.start().await.unwrap().writer.unwrap();
    let threshold = "compaction.compact_threshold_percent";
    let policy = "behavior.permission_mode";
    for (key, value) in [
        ("future.setting", vec![change("future.setting", 1)]),
        (
            threshold,
            vec![
                change("compaction.compact_target_percent", 60),
                change(threshold, 50),
            ],
        ),
        (
            policy,
            vec![
                SettingChange::Set {
                    key: SettingKey::new(policy),
                    value: SettingValue::Text("auto".into()),
                },
                reset("internal_agents.permission-classifier"),
                reset("internal_agents.permission-classifier.reasoning"),
            ],
        ),
    ] {
        let params = SharedSetParams::Edit {
            writer: writer.clone(),
            item: SettingKey::new(key),
            value,
            seen: vec![],
            local: None,
        };
        let error = store.set(params).await.unwrap_err();
        assert_eq!(error.error_code(), Some(ErrorCode::InvalidParams));
        assert!(matches!(
            serde_json::from_value(error.data.unwrap()).unwrap(),
            SharedStatus::Invalid { .. }
        ));
        assert!(held(&store).is_empty());
    }
    assert!(!dir.path().join("config.toml").exists());
}

#[tokio::test]
async fn a_restricted_route_cannot_block_a_trusted_change_in_the_same_exchange() {
    let dir = TempDir::new().unwrap();
    let mut store = store(dir.path());
    store.authorize = all_but_limited;
    start(&store).await;
    let base = get(&store, TIMEOUT).await;
    let remote = |seconds| {
        records::stamp(
            &base.records,
            SharedWriter::new(id(), "remote".into()),
            base.item.clone(),
            base.records[0].counts.clone(),
            timeout(seconds),
        )
        .unwrap()
    };
    let mut restricted = remote(20);
    restricted.through.insert(limited());
    assert_eq!(bring(&store, &id(), vec![restricted, remote(30)]).await, 1);
    let item = get(&store, TIMEOUT).await;
    assert_eq!(item.status, SharedStatus::Following);
    assert_eq!(item.local.unwrap().value, timeout(30));
}

#[tokio::test]
async fn a_link_cannot_skip_a_restricted_hop_or_loosen_permissions() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("config.toml");
    fs::write(&file, "[behavior]\npermission_mode = \"supervised\"\n").unwrap();
    let mut store = store(dir.path());
    store.authorize = all_but_limited;
    let writer = store.start().await.unwrap().writer.unwrap();
    let policy = "behavior.permission_mode";
    let initial = get(&store, policy).await;
    let current = initial.local.unwrap().value;
    let peer = SharedWriter::new(id(), "other".into());
    let mut record = records::stamp(&[], peer.clone(), initial.item, Vec::new(), current).unwrap();
    record.through.insert(limited());
    assert_eq!(bring(&store, &peer.machine, vec![record.clone()]).await, 1);
    assert!(held(&store).is_empty());
    record.through.clear();
    assert_eq!(bring(&store, &peer.machine, vec![record.clone()]).await, 0);
    // Resetting the mode restores Bypass, also a loosening.
    record.counts[0].count = std::num::NonZeroU64::new(2).unwrap();
    record.value[0] = reset(policy);
    let before = fs::read(&file).unwrap();
    assert_eq!(bring(&store, &peer.machine, vec![record.clone()]).await, 0);
    assert_eq!(
        get(&store, policy).await.status,
        SharedStatus::ApprovalRequired
    );
    assert_eq!(fs::read(&file).unwrap(), before);
    let waiting = get(&store, policy).await;
    let approved = store
        .follow(SharedFollowParams::new(
            writer,
            waiting.item,
            waiting.records,
            waiting.local.unwrap(),
            waiting.choices[0].allows.clone().unwrap(),
        ))
        .await
        .unwrap();
    assert_eq!(approved.status, SharedStatus::Following);
    assert_eq!(
        get(&store, policy).await.local.unwrap().value[0],
        reset(policy)
    );
}

#[tokio::test]
async fn an_edit_racing_the_write_is_reported_as_pending_not_rejected() {
    for (text, expected) in [
        ("[questionnaire]\ntimeout_seconds = 30\n", Some(timeout(30))),
        ("[", None),
    ] {
        let dir = TempDir::new().unwrap();
        let store = store(dir.path());
        let writer = start(&store).await;
        let before = get(&store, TIMEOUT).await;
        let (state, snapshot) = store.read().await.unwrap();
        let next = records::stamp(
            &before.records,
            writer,
            before.item.clone(),
            before.records[0].counts.clone(),
            timeout(20),
        )
        .unwrap();
        fs::write(dir.path().join("config.toml"), text).unwrap();
        let result = store
            .accept(
                state,
                snapshot,
                before.item,
                vec![next],
                apply::Source::Edit,
            )
            .await
            .unwrap();
        assert!(matches!(result.status, SharedStatus::Invalid { .. }));
        assert_eq!(result.local.map(|l| l.value), expected);
        assert_eq!(result.records, held(&store));
    }
}

#[tokio::test]
async fn recovery_recognizes_only_the_intended_write() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let writer = start(&store).await;
    let mut state = store.load().unwrap();
    let item = state
        .active(&writer)
        .unwrap()
        .items
        .get_mut(&SettingKey::new(TIMEOUT))
        .unwrap();
    item.records[0].value = timeout(30);
    item.intent = Some(Applied {
        value: timeout(30),
        lines: Lines::default(),
        revision: "after".into(),
        pinned: false,
    });
    store.save(&state).unwrap();
    let file = dir.path().join("config.toml");
    fs::write(&file, "[questionnaire]\ntimeout_seconds = 30\n").unwrap();
    let recovered = get(&store, TIMEOUT).await;
    assert_eq!(recovered.status, SharedStatus::Following);
    fs::write(&file, "").unwrap();
    let next = store
        .set(edit(&writer, &recovered, timeout(60)))
        .await
        .unwrap();
    assert_eq!(next.local.unwrap().value, vec![reset(TIMEOUT)]);
}

#[tokio::test]
async fn equal_independent_changes_apply_once_and_keep_both_histories() {
    let home = TempDir::new().unwrap();
    let receiver = store(home.path());
    let writer = start(&receiver).await;
    let base = get(&receiver, TIMEOUT).await;
    let next = || {
        records::stamp(
            &base.records,
            SharedWriter::new(id(), "peer".into()),
            base.item.clone(),
            base.records[0].counts.clone(),
            timeout(70),
        )
        .unwrap()
    };
    let batch = vec![next(), next()];
    assert_eq!(bring(&receiver, &id(), batch.clone()).await, 0);
    let item = get(&receiver, TIMEOUT).await;
    assert_eq!(item.status, SharedStatus::Following);
    assert_eq!(item.local.as_ref().unwrap().value, timeout(70));
    assert_eq!(item.choices.len(), 1);
    assert_eq!(item.records.len(), 2);
    let next = receiver
        .set(edit(&writer, &item, timeout(80)))
        .await
        .unwrap();
    assert!(batch.iter().all(|r| next.records[0].covers(r)));
}

#[tokio::test]
async fn a_difference_is_not_resolved_by_the_shared_value_passing_through_it() {
    let home = TempDir::new().unwrap();
    fs::write(
        home.path().join("config.toml"),
        "[questionnaire]\ntimeout_seconds = 40\n",
    )
    .unwrap();
    let first = store(home.path());
    let writer = first.start().await.unwrap().writer.unwrap();
    let restarted = restarted(&first);
    let peer = SharedWriter::new(id(), "other".into());
    for (daemon, seconds) in [(&first, 60), (&restarted, 40), (&restarted, 80)] {
        let view = get(daemon, TIMEOUT).await;
        let counts = view.records.iter().flat_map(|r| r.counts.clone()).collect();
        let record = records::stamp(
            &view.records,
            peer.clone(),
            view.item,
            counts,
            timeout(seconds),
        )
        .unwrap();
        assert_eq!(bring(daemon, &peer.machine, vec![record]).await, 0);
        let held = get(daemon, TIMEOUT).await;
        assert!(held.unanswered);
        assert_eq!(held.local.unwrap().value, timeout(40));
    }
    let held = get(&restarted, TIMEOUT).await;
    let answered = restarted
        .follow(SharedFollowParams::new(
            writer,
            held.item,
            held.records,
            held.local.unwrap(),
            vec![],
        ))
        .await
        .unwrap();
    assert!(!answered.unanswered);
    assert_eq!(answered.status, SharedStatus::Following);
    assert_eq!(answered.local.unwrap().value, timeout(80));
}

// Covers: a host only some machines have must not stop a value from being
// shared. Owner: validation of a published group.
#[allow(clippy::await_holding_lock)]
#[tokio::test]
async fn a_model_on_a_custom_host_can_be_published() {
    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    let home = TempDir::new().unwrap();
    let host = "provider = 'shared-setup-host'\nmodel = 'own'\nauth = 'none'\n";
    fs::write(
        home.path().join("config.toml"),
        format!("[providers.custom.shared-setup-host]\nbase_url = 'http://127.0.0.1:9/v1'\n[model]\n{host}[internal_agents.permission-classifier]\n{host}"),
    )
    .unwrap();
    let store = store(home.path());
    let writer = store.start().await.unwrap().writer.unwrap();
    for key in [CONVERSATION_MODEL, "behavior.permission_mode"] {
        let item = get(&store, key).await;
        let value = item.local.clone().unwrap().value;
        let shared = store
            .set(edit(&writer, &item, value.clone()))
            .await
            .unwrap();
        assert_eq!(shared.status, SharedStatus::Following);
        assert_eq!(shared.records[0].value, value);
    }
}

// Covers: a machine must take later changes to the value it shared itself,
// and undo must restore that value, not an older one. Owner: publication.
#[tokio::test]
async fn publishing_a_hand_edit_follows_it_unless_it_is_pinned() {
    for pin in [false, true] {
        let home = TempDir::new().unwrap();
        let file = home.path().join("config.toml");
        let write = |n| fs::write(&file, format!("[questionnaire]\ntimeout_seconds = {n}\n"));
        write(40).unwrap();
        let store = store(home.path());
        let writer = start(&store).await;
        let base = get(&store, TIMEOUT).await;
        store.set(edit(&writer, &base, timeout(60))).await.unwrap();
        write(70).unwrap();
        let mut own = get(&store, TIMEOUT).await;
        assert_eq!(own.status, SharedStatus::Override);
        if pin {
            own = store
                .only_here(SharedOnlyHereParams::new(
                    writer.clone(),
                    own.item.clone(),
                    own.records[0].counts.clone(),
                    own.local.clone().unwrap(),
                    timeout(70),
                ))
                .await
                .unwrap();
        }
        let shared = store.set(edit(&writer, &own, timeout(70))).await.unwrap();
        let next = store
            .set(edit(&writer, &shared, timeout(80)))
            .await
            .unwrap();
        let (status, value) = if pin {
            (SharedStatus::Override, 70)
        } else {
            (SharedStatus::Following, 80)
        };
        assert_eq!((shared.status, next.status), (status.clone(), status));
        assert_eq!(next.local.unwrap().value, timeout(value));
        let mut undo = SharedStopParams::new(writer);
        undo.undo = true;
        store.stop(undo).await.unwrap();
        assert_eq!(get(&store, TIMEOUT).await.local.unwrap().value, timeout(70));
    }
}

// Covers: a value that arrives before this machine can read its own is not a
// difference to ask about. Owner: joining.
#[tokio::test]
async fn a_setting_that_becomes_readable_with_the_shared_value_follows() {
    let home = TempDir::new().unwrap();
    let file = home.path().join("config.toml");
    let advisor = "internal_agents.advisor";
    fs::write(&file, format!("[{advisor}]\nreasoning = 'high'\n")).unwrap();
    let store = store(home.path());
    store.start().await.unwrap();
    let peer = SharedWriter::new(id(), "peer".into());
    let value = vec![
        SettingChange::Set {
            key: SettingKey::new(advisor),
            value: SettingValue::Model(ModelSelection::Rho {
                provider: "openai".into(),
                model: "gpt-5.5".into(),
            }),
        },
        reset(&format!("{advisor}.reasoning")),
    ];
    let record =
        records::stamp(&[], peer.clone(), SettingKey::new(advisor), vec![], value).unwrap();
    assert_eq!(bring(&store, &peer.machine, vec![record]).await, 0);
    let unknown = get(&store, advisor).await;
    assert_eq!(unknown.status, SharedStatus::UpdateRequired);
    assert!(!unknown.unanswered);
    fs::write(
        &file,
        format!("[{advisor}]\nprovider = 'openai'\nmodel = 'gpt-5.5'\nauth = 'api-key'\n"),
    )
    .unwrap();
    let known = get(&store, advisor).await;
    assert_eq!(known.status, SharedStatus::Following);
    assert!(!known.unanswered);
}

// Covers: Auto without a classifier loads from a file but may not be shared,
// so the refusal must name the setting that is missing.
// Owner: validation of a published group.
#[tokio::test]
async fn sharing_auto_without_a_classifier_names_the_missing_setting() {
    let home = TempDir::new().unwrap();
    let file = home.path().join("config.toml");
    let text = "[behavior]\npermission_mode = 'auto'\n";
    fs::write(&file, text).unwrap();
    let store = store(home.path());
    let writer = store.start().await.unwrap().writer.unwrap();
    let own = get(&store, "behavior.permission_mode").await;
    let value = own.local.clone().unwrap().value;
    let error = store.set(edit(&writer, &own, value)).await.unwrap_err();
    let reason = serde_json::from_value(error.data.unwrap()).unwrap();
    let SharedStatus::Invalid { message } = reason else {
        panic!("expected a reason, got {reason:?}");
    };
    assert!(
        message.contains("internal_agents.permission-classifier"),
        "{message}"
    );
    assert!(held(&store).is_empty());
    assert_eq!(fs::read_to_string(file).unwrap(), text);
}

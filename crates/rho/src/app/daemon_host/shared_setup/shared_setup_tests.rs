use std::fs;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::app::agent_concurrency::AgentConcurrency;

pub(super) const TIMEOUT: &str = "questionnaire.timeout_seconds";

pub(super) fn id() -> DaemonId {
    DaemonId::new(Uuid::new_v4().to_string()).unwrap()
}

pub(super) fn store(home: &Path) -> SharedStore {
    let config = ConfigStore::new(home, AgentConcurrency::from_config(None));
    let mut store = SharedStore::new(home, id(), Arc::new(config));
    store.authorize = Ok;
    store
}

fn change(key: &str, n: u64) -> SettingChange {
    SettingChange::Set {
        key: SettingKey::new(key),
        value: SettingValue::Integer(n),
    }
}

pub(super) fn timeout(seconds: u64) -> SharedValue {
    vec![change(TIMEOUT, seconds)]
}

fn reset(key: &str) -> SettingChange {
    SettingChange::Reset {
        key: SettingKey::new(key),
    }
}

pub(super) async fn get(store: &SharedStore, key: &str) -> SharedItem {
    store
        .get()
        .await
        .unwrap()
        .items
        .into_iter()
        .find(|i| i.item.as_str() == key)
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
        overrides: Vec::new(),
    }
}

async fn start(store: &SharedStore) -> SharedWriter {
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
    let mut params = edit(&writer, &previous, timeout(90));
    if let SharedSetParams::Edit { overrides, .. } = &mut params {
        overrides.push(SharedOverride::new(writer.clone(), seen.local.unwrap()));
    }
    let text = "[questionnaire]\ntimeout_seconds = 41\n";
    fs::write(&file, text).unwrap();
    let result = store.set(params).await.unwrap();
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
        Vec::new(),
    )
    .unwrap();
    store
        .receive(&peer.machine, vec![reset.clone()])
        .await
        .unwrap();
    let conflict = get(&store, TIMEOUT).await;
    assert_eq!(conflict.status, SharedStatus::Conflict);
    assert_eq!(conflict.local, changed.local);
    let changes = store.changed();
    store.receive(&peer.machine, vec![reset]).await.unwrap();
    assert!(!changes.has_changed().unwrap());
    assert_eq!(store.offer().await.unwrap().records.len(), 2);
    let resolve = edit(&writer, &conflict, vec![self::reset(TIMEOUT)]);
    let result = store.set(resolve).await.unwrap();
    assert_eq!(result.status, SharedStatus::Following);
    assert_eq!(result.local.unwrap().value, vec![self::reset(TIMEOUT)]);
    store
        .receive(&id(), vec![changed.records[0].clone()])
        .await
        .unwrap();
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
async fn offline_peers_stay_listed_until_they_stop_or_lose_access() {
    let dir = TempDir::new().unwrap();
    let mut store = store(dir.path());
    let peer = SharedWriter::new(id(), "peer".into());
    store
        .note_peer(&peer.machine, Some(peer.clone()))
        .await
        .unwrap();
    let joined = store.start().await.unwrap();
    let local = joined.writer.unwrap();
    assert_eq!(joined.machines, vec![local.clone()]);
    assert!(joined.can_undo);
    store
        .note_peer(&peer.machine, Some(peer.clone()))
        .await
        .unwrap();
    let changes = store.changed();
    store
        .note_peer(&peer.machine, Some(peer.clone()))
        .await
        .unwrap();
    assert!(!changes.has_changed().unwrap());
    assert_eq!(
        store.get().await.unwrap().machines,
        vec![local.clone(), peer.clone()]
    );
    store.authorize = |_| Err(invalid("links unavailable"));
    assert!(store.get().await.is_err());
    store.authorize = |_| Ok(Default::default());
    assert_eq!(store.get().await.unwrap().machines, vec![local.clone()]);
    store.note_peer(&peer.machine, None).await.unwrap();
    store.authorize = Ok;
    let mut state = store.load().unwrap();
    state.active(&local).unwrap().started = 0;
    store.save(&state).unwrap();
    let after = store.get().await.unwrap();
    assert_eq!(after.machines, vec![local.clone()]);
    assert!(!after.can_undo);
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
    original
        .receive_stop(&id(), SharedStopRequest::new(first))
        .await
        .unwrap();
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
    original
        .receive(&id(), right.records.clone())
        .await
        .unwrap();
    let conflict = get(&original, TIMEOUT).await;
    assert_eq!(conflict.status, SharedStatus::Conflict);
    assert_eq!(conflict.local, left.local);
    let mut batch = conflict.records;
    for _ in 0..2 {
        let other = TempDir::new().unwrap();
        let receiver = store(other.path());
        receiver.start().await.unwrap();
        receiver.receive(&id(), old.records.clone()).await.unwrap();
        receiver.receive(&id(), batch.clone()).await.unwrap();
        let result = get(&receiver, TIMEOUT).await;
        assert_eq!(result.status, SharedStatus::Conflict);
        assert_eq!(result.local.unwrap().value, vec![reset(TIMEOUT)]);
        batch.reverse();
    }
}

#[tokio::test]
async fn a_per_machine_key_is_never_an_item_or_an_override_sent_to_peers() {
    let dir = TempDir::new().unwrap();
    let store = store(dir.path());
    let writer = store.start().await.unwrap().writer.unwrap();
    let key = "behavior.inline_shell";
    let mut record = records::stamp(
        &[],
        writer.clone(),
        SettingKey::new(key),
        vec![],
        vec![reset(key)],
        vec![],
    )
    .unwrap();
    assert!(store.receive(&id(), vec![record.clone()]).await.is_err());
    record.item = SettingKey::new(TIMEOUT);
    record.overrides.push(SharedOverride::new(
        writer,
        SharedLocal::new(record.value, None),
    ));
    record.value = timeout(55);
    assert!(store.receive(&id(), vec![record]).await.is_err());
    assert!(store.offer().await.unwrap().records.is_empty());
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
    let mut params = edit(&writer, &policy, reset);
    if let SharedSetParams::Edit { overrides, .. } = &mut params {
        overrides.push(SharedOverride::new(writer, local));
    }
    let result = store.set(params).await.unwrap();
    assert!(matches!(result.status, SharedStatus::Invalid { .. }));
    assert_eq!(fs::read_to_string(file).unwrap(), text);
}

#[tokio::test]
async fn rejected_values_wait_outside_config() {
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
        let overrides = store
            .get()
            .await
            .unwrap()
            .items
            .into_iter()
            .find(|i| i.item.as_str() == key)
            .and_then(|i| i.local)
            .map(|local| SharedOverride::new(writer.clone(), local))
            .into_iter()
            .collect();
        let params = SharedSetParams::Edit {
            writer: writer.clone(),
            item: SettingKey::new(key),
            value: value.clone(),
            seen: Vec::new(),
            overrides,
        };
        store.set(params).await.unwrap();
        let result = get(&store, key).await;
        assert!(matches!(
            result.status,
            SharedStatus::UpdateRequired | SharedStatus::Invalid { .. }
        ));
        assert_eq!(result.records[0].value, value);
    }
    assert!(!dir.path().join("config.toml").exists());
}

#[tokio::test]
async fn a_restricted_route_cannot_block_a_trusted_change_in_the_same_exchange() {
    let dir = TempDir::new().unwrap();
    let mut store = store(dir.path());
    store.authorize = |route| {
        if route.len() == 1 {
            Ok(route)
        } else {
            Err(invalid("untrusted route"))
        }
    };
    start(&store).await;
    let base = get(&store, TIMEOUT).await;
    let remote = |seconds| {
        records::stamp(
            &base.records,
            SharedWriter::new(id(), "remote".into()),
            base.item.clone(),
            base.records[0].counts.clone(),
            timeout(seconds),
            Vec::new(),
        )
        .unwrap()
    };
    let mut restricted = remote(20);
    restricted.through.insert(id());
    assert!(store
        .receive(&id(), vec![restricted, remote(30)])
        .await
        .is_err());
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
    store.authorize = |route| {
        if route.len() == 1 {
            Ok(route)
        } else {
            Err(invalid("untrusted route"))
        }
    };
    let writer = store.start().await.unwrap().writer.unwrap();
    let policy = "behavior.permission_mode";
    let initial = get(&store, policy).await;
    let current = initial.local.unwrap().value;
    let peer = SharedWriter::new(id(), "other".into());
    let mut record = records::stamp(
        &[],
        peer.clone(),
        initial.item,
        Vec::new(),
        current,
        Vec::new(),
    )
    .unwrap();
    record.through.insert(id());
    assert!(store
        .receive(&peer.machine, vec![record.clone()])
        .await
        .is_err());
    assert!(store.offer().await.unwrap().records.is_empty());
    record.through.clear();
    store
        .receive(&peer.machine, vec![record.clone()])
        .await
        .unwrap();
    // Resetting the mode restores Bypass, also a loosening.
    record.counts[0].count = std::num::NonZeroU64::new(2).unwrap();
    record.value[0] = reset(policy);
    let before = fs::read(&file).unwrap();
    store
        .receive(&peer.machine, vec![record.clone()])
        .await
        .unwrap();
    assert_eq!(
        get(&store, policy).await.status,
        SharedStatus::ApprovalRequired
    );
    assert_eq!(fs::read(&file).unwrap(), before);
    let approved = store
        .set(SharedSetParams::Deliver { writer, record })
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
            Vec::new(),
        )
        .unwrap();
        fs::write(dir.path().join("config.toml"), text).unwrap();
        let result = store
            .accept(
                state,
                snapshot,
                before.item,
                vec![next],
                apply::Source::Approved,
            )
            .await
            .unwrap();
        assert!(matches!(result.status, SharedStatus::Invalid { .. }));
        assert_eq!(result.local.map(|l| l.value), expected);
        assert_eq!(result.records, store.offer().await.unwrap().records);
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

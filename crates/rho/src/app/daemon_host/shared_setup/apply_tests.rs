use super::super::tests::{edit, get, id, store, timeout, TIMEOUT};
use super::*;
use pretty_assertions::assert_eq;

#[tokio::test]
async fn a_retry_reports_only_a_write_that_failed_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path());
    let writer = store.start().await.unwrap().writer.unwrap();
    let key = SettingKey::new("model");
    let next = vec![SettingChange::Set {
        key: key.clone(),
        value: SettingValue::Model(ModelSelection::Rho {
            provider: "openai".into(),
            model: "gpt-5.5".into(),
        }),
    }];
    let (mut state, snapshot) = store.read().await.unwrap();
    let item = state
        .active(&writer)
        .unwrap()
        .items
        .entry(key.clone())
        .or_default();
    let consent = SharedOverride::new(writer.clone(), item.local(&snapshot.values[&key]));
    item.records
        .push(records::stamp(&[], writer, key.clone(), vec![], next, vec![consent]).unwrap());
    item.interrupted();
    store.save(&state).unwrap();
    snapshot.auths.set(vec!["api-key".into()]).unwrap();
    std::fs::write(dir.path().join("config.toml"), "# a competing change\n").unwrap();
    assert!(store
        .reconsider(state, snapshot, key.clone())
        .await
        .unwrap());
    let (state, snapshot) = store.read().await.unwrap();
    snapshot.auths.set(Vec::new()).unwrap();
    assert!(!store
        .reconsider(state, snapshot, key.clone())
        .await
        .unwrap());
    let (state, snapshot) = store.read().await.unwrap();
    let item = &state.active.as_ref().unwrap().items[&key];
    assert!(!item.unfinished);
    assert_eq!(
        item.pending,
        Some(SharedStatus::SignInRequired {
            provider: "openai".into()
        })
    );
    let changes = store.changed();
    snapshot.auths.set(Vec::new()).unwrap();
    assert!(!store.reconsider(state, snapshot, key).await.unwrap());
    assert!(!changes.has_changed().unwrap());
}

#[tokio::test]
async fn when_a_save_finishes_only_unpinned_items_resume_following() {
    for pin in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let prefix = "[output]\nmax_output_bytes = 48000\n";
        std::fs::write(
            &path,
            format!("{prefix}[questionnaire]\ntimeout_seconds = 40\n"),
        )
        .unwrap();
        let store = store(dir.path());
        let writer = store.start().await.unwrap().writer.unwrap();
        let initial = get(&store, TIMEOUT).await;
        let base = store
            .set(edit(&writer, &initial, timeout(40)))
            .await
            .unwrap();
        if pin {
            store
                .only_here(SharedOnlyHereParams::new(
                    writer,
                    base.item.clone(),
                    base.records[0].counts.clone(),
                    base.local.clone().unwrap(),
                    timeout(40),
                ))
                .await
                .unwrap();
        }
        let complete = std::fs::read(&path).unwrap();
        let peer = SharedWriter::new(id(), "peer".into());
        let record = records::stamp(
            &base.records,
            peer.clone(),
            base.item.clone(),
            base.records[0].counts.clone(),
            timeout(70),
            vec![],
        )
        .unwrap();
        std::fs::write(&path, prefix).unwrap();
        let (state, snapshot) = store.read().await.unwrap();
        let kept = store
            .accept(state, snapshot, base.item, vec![record], Source::Link)
            .await
            .unwrap();
        assert_eq!(kept.status, SharedStatus::Override);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), prefix);
        std::fs::write(&path, complete).unwrap();
        let result = get(&store, TIMEOUT).await;
        let expected = if pin {
            (SharedStatus::Override, timeout(40))
        } else {
            (SharedStatus::Following, timeout(70))
        };
        assert_eq!((result.status, result.local.unwrap().value), expected);
    }
}

#[tokio::test]
async fn approval_is_only_for_a_change_that_can_replace_the_override() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path());
    let setup = store.start().await.unwrap();
    let writer = setup.writer.unwrap();
    let key = SettingKey::new("behavior.permission_mode");
    let item = setup
        .items
        .into_iter()
        .find(|item| item.item == key)
        .unwrap();
    let local = item.local.unwrap();
    let bypass = local.value.clone();
    let mut supervised = bypass.clone();
    supervised[0] = SettingChange::Set {
        key: key.clone(),
        value: SettingValue::Text("supervised".into()),
    };
    let pinned = store
        .only_here(SharedOnlyHereParams::new(
            writer.clone(),
            key.clone(),
            vec![],
            local,
            supervised.clone(),
        ))
        .await
        .unwrap()
        .local
        .unwrap();
    let peer = SharedWriter::new(id(), "remote".into());
    let mut record = records::stamp(
        &[],
        peer.clone(),
        key.clone(),
        vec![],
        bypass.clone(),
        vec![],
    )
    .unwrap();
    record.through.insert(peer.machine.clone());
    let (state, snapshot) = store.read().await.unwrap();
    let kept = store
        .accept(
            state,
            snapshot,
            key.clone(),
            vec![record.clone()],
            Source::Link,
        )
        .await
        .unwrap();
    assert_eq!(kept.status, SharedStatus::Override);
    assert_eq!(kept.local.as_ref(), Some(&pinned));

    record.counts[0].count = std::num::NonZeroU64::new(2).unwrap();
    record
        .overrides
        .push(SharedOverride::new(writer.clone(), pinned.clone()));
    let (state, snapshot) = store.read().await.unwrap();
    let allowed = store
        .accept(state, snapshot, key, vec![record.clone()], Source::Link)
        .await
        .unwrap();
    assert_eq!(allowed.status, SharedStatus::ApprovalRequired);
    assert_eq!(allowed.local, Some(pinned));
    let file = dir.path().join("config.toml");
    let original = std::fs::read(&file).unwrap();
    std::fs::write(&file, "[behavior]\npermission_mode = \"plan\"\n").unwrap();
    assert_eq!(
        get(&store, "behavior.permission_mode").await.status,
        SharedStatus::Override
    );
    std::fs::write(&file, original).unwrap();
    let approved = store
        .set(SharedSetParams::Deliver { writer, record })
        .await
        .unwrap();
    assert_eq!(approved.status, SharedStatus::Following);
    assert_eq!(approved.local.unwrap().value, bypass);
}

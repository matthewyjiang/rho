//! An edit to a classifier carries the entire permission group. It is not
//! approval to loosen the mode on the machine making the edit.

use pretty_assertions::assert_eq;

use super::{tests::{edit, get, id, store}, *};

const MODE: &str = "behavior.permission_mode";
const MODEL: &str = "internal_agents.permission-classifier";
const SUPERVISED: &str = "[behavior]\npermission_mode = 'supervised'\n";

fn bypass(model: Option<&str>) -> SharedValue {
    let key = SettingKey::new(MODEL);
    vec![
        SettingChange::Reset { key: SettingKey::new(MODE) },
        match model {
            Some(model) => SettingChange::Set { key, value: SettingValue::Model(ModelSelection::Rho {
                provider: "openai".into(), model: model.into(),
            }) },
            None => SettingChange::Reset { key },
        },
        SettingChange::Reset { key: SettingKey::new(format!("{MODEL}.reasoning")) },
    ]
}

async fn following(home: &Path) -> (SharedStore, SharedWriter, SharedItem) {
    std::fs::write(home.join("config.toml"), SUPERVISED).unwrap();
    let mut store = store(home);
    store.test_auths = Some(Vec::new());
    let writer = store.start().await.unwrap().writer.unwrap();
    let item = get(&store, MODE).await;
    let current = item.local.as_ref().unwrap().value.clone();
    let base = store.set(edit(&writer, &item, current)).await.unwrap();
    assert_eq!(base.status, SharedStatus::Following);
    (store, writer, base)
}

async fn linked(store: &SharedStore, base: &SharedItem, model: &str) -> SharedItem {
    let peer = SharedWriter::new(id(), "peer".into());
    let mut next = records::stamp(&base.records, peer.clone(), base.item.clone(), base.records[0].counts.clone(), bypass(Some(model)), vec![]).unwrap();
    next.through.insert(peer.machine);
    let (state, snapshot) = store.read().await.unwrap();
    store.accept(state, snapshot, base.item.clone(), vec![next], apply::Source::Link).await.unwrap()
}

fn approve(writer: &SharedWriter, item: &SharedItem, value: SharedValue) -> SharedSetParams {
    let mut params = edit(writer, item, value);
    if let SharedSetParams::Edit { overrides, .. } = &mut params {
        overrides.push(SharedOverride::new(writer.clone(), item.local.clone().unwrap()));
    }
    params
}

#[tokio::test]
async fn editing_only_the_model_does_not_approve_a_pending_looser_mode() {
    let home = tempfile::tempdir().unwrap();
    let (store, writer, base) = following(home.path()).await;
    let waiting = linked(&store, &base, "gpt-5.5").await;
    let edited = store.set(edit(&writer, &waiting, bypass(None))).await.unwrap();
    assert_eq!(edited.status, SharedStatus::ApprovalRequired);
    assert_eq!(waiting.status, SharedStatus::ApprovalRequired);
    assert_eq!(get(&store, MODE).await, edited);
    assert_eq!(std::fs::read_to_string(home.path().join("config.toml")).unwrap(), SUPERVISED);
    let allowed = store.set(approve(&writer, &edited, bypass(None))).await.unwrap();
    assert_eq!(allowed.status, SharedStatus::Following);
}

#[tokio::test]
async fn signing_in_does_not_approve_an_edit_with_an_empty_route() {
    let home = tempfile::tempdir().unwrap();
    let (mut store, writer, base) = following(home.path()).await;
    let waiting = linked(&store, &base, "gpt-5.5").await;
    let edited = store.set(edit(&writer, &waiting, bypass(Some("gpt-5.4")))).await.unwrap();
    assert!(edited.records[0].through.is_empty());
    store.test_auths = Some(vec!["api-key".into()]);
    let retried = get(&store, MODE).await;
    assert_eq!(retried.status, SharedStatus::ApprovalRequired);
    assert_eq!(retried.local, base.local);
    assert_eq!(edited.status, SharedStatus::ApprovalRequired);
}

#[tokio::test]
async fn resolving_a_conflict_requires_a_choice_of_the_looser_mode_here() {
    let home = tempfile::tempdir().unwrap();
    let (store, writer, base) = following(home.path()).await;
    linked(&store, &base, "gpt-5.5").await;
    let conflict = linked(&store, &base, "gpt-5.4").await;
    assert_eq!(conflict.status, SharedStatus::Conflict);
    let settled = store.set(edit(&writer, &conflict, bypass(None))).await.unwrap();
    assert_eq!(settled.status, SharedStatus::ApprovalRequired);
    assert_eq!(settled.local, base.local);
}

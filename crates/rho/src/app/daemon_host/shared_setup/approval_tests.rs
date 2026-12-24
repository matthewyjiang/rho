//! An edit to a classifier carries the entire permission group. It is not
//! approval to loosen the mode on the machine making the edit.

use pretty_assertions::assert_eq;

use super::{
    tests::{edit, get, id, store},
    *,
};

const MODE: &str = "behavior.permission_mode";
const MODEL: &str = "internal_agents.permission-classifier";
const SUPERVISED: &str = "[behavior]\npermission_mode = 'supervised'\n";

fn bypass(model: Option<&str>) -> SharedValue {
    let key = SettingKey::new(MODEL);
    vec![
        SettingChange::Reset {
            key: SettingKey::new(MODE),
        },
        match model {
            Some(model) => SettingChange::Set {
                key,
                value: SettingValue::Model(ModelSelection::Rho {
                    provider: "openai".into(),
                    model: model.into(),
                }),
            },
            None => SettingChange::Reset { key },
        },
        SettingChange::Reset {
            key: SettingKey::new(format!("{MODEL}.reasoning")),
        },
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
    let mut next = records::stamp(
        &base.records,
        peer.clone(),
        base.item.clone(),
        base.records[0].counts.clone(),
        bypass(Some(model)),
        vec![],
    )
    .unwrap();
    next.through.insert(peer.machine);
    let (state, snapshot) = store.read().await.unwrap();
    store
        .accept(
            state,
            snapshot,
            base.item.clone(),
            vec![next],
            apply::Source::Link,
        )
        .await
        .unwrap()
}

fn approve(writer: &SharedWriter, item: &SharedItem, value: SharedValue) -> SharedSetParams {
    let mut params = edit(writer, item, value);
    if let SharedSetParams::Edit { overrides, .. } = &mut params {
        overrides.push(SharedOverride::new(
            writer.clone(),
            item.local.clone().unwrap(),
        ));
    }
    params
}

#[tokio::test]
async fn editing_only_the_model_does_not_approve_a_pending_looser_mode() {
    let home = tempfile::tempdir().unwrap();
    let (store, writer, base) = following(home.path()).await;
    let waiting = linked(&store, &base, "gpt-5.5").await;
    let edited = store
        .set(edit(&writer, &waiting, bypass(None)))
        .await
        .unwrap();
    assert_eq!(edited.status, SharedStatus::ApprovalRequired);
    assert_eq!(waiting.status, SharedStatus::ApprovalRequired);
    assert_eq!(get(&store, MODE).await, edited);
    assert_eq!(
        std::fs::read_to_string(home.path().join("config.toml")).unwrap(),
        SUPERVISED
    );
    let allowed = store
        .set(approve(&writer, &edited, bypass(None)))
        .await
        .unwrap();
    assert_eq!(allowed.status, SharedStatus::Following);
}

#[tokio::test]
async fn signing_in_does_not_approve_an_edit_with_an_empty_route() {
    let home = tempfile::tempdir().unwrap();
    let (mut store, writer, base) = following(home.path()).await;
    let waiting = linked(&store, &base, "gpt-5.5").await;
    let edited = store
        .set(edit(&writer, &waiting, bypass(Some("gpt-5.4"))))
        .await
        .unwrap();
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
    let settled = store
        .set(edit(&writer, &conflict, bypass(None)))
        .await
        .unwrap();
    assert_eq!(settled.status, SharedStatus::ApprovalRequired);
    assert_eq!(settled.local, base.local);
}

#[tokio::test]
async fn an_explicit_choice_approves_even_while_settling_a_conflict() {
    for conflict in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let (store, writer, base) = following(home.path()).await;
        let item = if conflict {
            linked(&store, &base, "gpt-5.5").await;
            linked(&store, &base, "gpt-5.4").await
        } else {
            base
        };
        let result = store
            .set(approve(&writer, &item, bypass(None)))
            .await
            .unwrap();
        assert_eq!(result.status, SharedStatus::Following);
        assert_eq!(result.local.unwrap().value, bypass(None));
    }
}

#[tokio::test]
async fn approval_survives_a_restart_but_not_a_new_record_or_local_edit() {
    enum Change {
        Restart,
        NewRecord,
        LocalEdit,
        MatchingEdit,
    }
    for change in [
        Change::Restart,
        Change::NewRecord,
        Change::LocalEdit,
        Change::MatchingEdit,
    ] {
        let home = tempfile::tempdir().unwrap();
        let (first, writer, base) = following(home.path()).await;
        let waiting = linked(&first, &base, "gpt-5.5").await;
        assert_eq!(waiting.status, SharedStatus::ApprovalRequired);
        let approved = first
            .set(SharedSetParams::Deliver {
                writer,
                record: waiting.records[0].clone(),
            })
            .await
            .unwrap();
        assert!(matches!(
            approved.status,
            SharedStatus::SignInRequired { .. }
        ));
        let mut restarted = store(home.path());
        restarted.machine = first.machine;
        restarted.test_auths = Some(vec!["api-key".into()]);
        let expected = match change {
            Change::Restart => SharedStatus::Following,
            Change::MatchingEdit => {
                std::fs::write(home.path().join("config.toml"), "[internal_agents.permission-classifier]\nprovider = 'openai'\nmodel = 'gpt-5.5'\n").unwrap();
                SharedStatus::Following
            }
            Change::NewRecord => {
                linked(&restarted, &approved, "gpt-5.5").await;
                SharedStatus::ApprovalRequired
            }
            Change::LocalEdit => {
                let file = home.path().join("config.toml");
                std::fs::write(&file, "[behavior]\npermission_mode = 'plan'\n").unwrap();
                let view = restarted.start().await.unwrap();
                let status = view
                    .items
                    .iter()
                    .find(|item| item.item.as_str() == MODE)
                    .unwrap();
                assert_eq!(status.status, SharedStatus::Override);
                std::fs::write(file, SUPERVISED).unwrap();
                SharedStatus::ApprovalRequired
            }
        };
        let actual = get(&restarted, MODE).await;
        assert_eq!(actual.status, expected);
        let value = if expected == SharedStatus::Following {
            bypass(Some("gpt-5.5"))
        } else {
            base.local.unwrap().value
        };
        assert_eq!(actual.local.unwrap().value, value);
    }
}

#[tokio::test]
async fn an_inherited_override_does_not_approve_the_next_edit() {
    let home = tempfile::tempdir().unwrap();
    let (store, writer, base) = following(home.path()).await;
    let signed_out = store
        .set(approve(&writer, &base, bypass(Some("gpt-5.5"))))
        .await
        .unwrap();
    assert!(matches!(
        signed_out.status,
        SharedStatus::SignInRequired { .. }
    ));
    let next = store
        .set(edit(&writer, &signed_out, bypass(None)))
        .await
        .unwrap();
    assert_eq!(next.status, SharedStatus::ApprovalRequired);
    let (state, snapshot) = store.read().await.unwrap();
    store
        .reconsider(state, snapshot, next.item.clone())
        .await
        .unwrap();
    assert_eq!(get(&store, MODE).await, next);
}

#[tokio::test]
async fn a_stale_delivery_needs_a_fresh_local_choice() {
    let home = tempfile::tempdir().unwrap();
    let (store, writer, base) = following(home.path()).await;
    let file = home.path().join("config.toml");
    std::fs::write(&file, "[behavior]\npermission_mode = 'plan'\n").unwrap();
    let seen = get(&store, MODE).await.local.unwrap();
    let peer = SharedWriter::new(id(), "peer".into());
    let mut next = records::stamp(
        &base.records,
        peer.clone(),
        base.item.clone(),
        base.records[0].counts.clone(),
        bypass(None),
        vec![SharedOverride::new(writer.clone(), seen)],
    )
    .unwrap();
    next.through.insert(peer.machine);
    let (state, snapshot) = store.read().await.unwrap();
    let pending = store
        .accept(
            state,
            snapshot,
            base.item,
            vec![next.clone()],
            apply::Source::Link,
        )
        .await
        .unwrap();
    assert_eq!(pending.status, SharedStatus::ApprovalRequired);
    std::fs::write(&file, SUPERVISED).unwrap();
    let delivered = store
        .set(SharedSetParams::Deliver {
            writer: writer.clone(),
            record: next,
        })
        .await
        .unwrap();
    assert_eq!(delivered.status, SharedStatus::ApprovalRequired);
    assert_eq!(delivered.local, base.local);
    assert_eq!(get(&store, MODE).await, delivered);
    let accepted = store
        .set(approve(&writer, &delivered, bypass(None)))
        .await
        .unwrap();
    assert_eq!(accepted.status, SharedStatus::Following);
    assert_eq!(accepted.local.unwrap().value, bypass(None));
}

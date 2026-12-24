//! An edit to a classifier carries the entire permission group. It is not
//! approval to loosen the mode on the machine making the edit.

use pretty_assertions::assert_eq;

use super::{
    tests::{bring, edit, get, id, store},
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

async fn following(home: &Path, config: &str) -> (SharedStore, SharedWriter, SharedItem) {
    std::fs::write(home.join("config.toml"), config).unwrap();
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
    let peer = SharedWriter::new(id(), Uuid::new_v4().to_string());
    let mut next = records::stamp(
        &base.records,
        peer.clone(),
        base.item.clone(),
        base.records[0].counts.clone(),
        bypass(Some(model)),
    )
    .unwrap();
    next.through.insert(peer.machine);
    next.through.insert(id());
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

fn follow(writer: &SharedWriter, item: &SharedItem) -> SharedFollowParams {
    SharedFollowParams::new(
        writer.clone(),
        item.item.clone(),
        item.records.clone(),
        item.local.clone().unwrap(),
        item.choices[0].allows.clone().unwrap(),
    )
}

#[tokio::test]
async fn neither_delivery_nor_editing_the_classifier_approves_a_looser_mode() {
    let home = tempfile::tempdir().unwrap();
    let (mut store, writer, base) = following(home.path(), SUPERVISED).await;
    store.test_auths = Some(vec!["api-key".into()]);
    let waiting = linked(&store, &base, "gpt-5.5").await;
    assert_eq!(waiting.status, SharedStatus::ApprovalRequired);
    assert_eq!(waiting.local, base.local);
    let delivered = store
        .set(SharedSetParams::Deliver {
            writer: writer.clone(),
            record: waiting.records[0].clone(),
        })
        .await
        .unwrap();
    assert_eq!(delivered.status, SharedStatus::ApprovalRequired);
    assert_eq!(delivered.local, base.local);
    let edited = store
        .set(edit(&writer, &delivered, bypass(Some("gpt-5.4"))))
        .await
        .unwrap();
    assert_eq!(edited.status, SharedStatus::ApprovalRequired);
    assert_eq!(get(&store, MODE).await.local, base.local);
    let accepted = store.follow(follow(&writer, &edited)).await.unwrap();
    assert_eq!(accepted.status, SharedStatus::Following);
    assert_eq!(accepted.local.unwrap().value, bypass(Some("gpt-5.4")));
}

// Covers: a stale yes must identify which observation needs refreshing.
// Owner: shared setup's follow RPC.
#[tokio::test]
async fn follow_rejects_changed_records_local_value_revision_or_effects() {
    let home = tempfile::tempdir().unwrap();
    let (store, writer, base) = following(home.path(), SUPERVISED).await;
    let waiting = linked(&store, &base, "gpt-5.5").await;
    let shown = follow(&writer, &waiting);
    assert!(shown.allows.iter().any(|effect| matches!(
        effect,
        SharedEffect::Mode { key, from, .. } if key.as_str() == MODE && from == "supervised"
    )));
    assert!(shown.allows.iter().any(|effect| matches!(
        effect,
        SharedEffect::Classifier { key, from: None, to: Some(target) }
            if key.as_str() == MODEL
                && matches!(&target.model, ModelSelection::Rho { model, .. } if model == "gpt-5.5")
    )));
    let mut record = shown.clone();
    record.seen[0].value = bypass(None);
    let mut local = shown.clone();
    local.local.value = bypass(None);
    let mut revision = shown.clone();
    revision.local.revision = Some(Uuid::new_v4().to_string());
    let mut unknown = shown.clone();
    unknown
        .allows
        .push(serde_json::from_value(serde_json::json!({"kind":"future_effect"})).unwrap());
    let mut effects = shown;
    effects.allows.pop();
    for (params, moved) in [
        (record, SharedMoved::Shared),
        (local, SharedMoved::Local),
        (revision, SharedMoved::Local),
        (effects, SharedMoved::Allows),
        (unknown, SharedMoved::Allows),
    ] {
        let error = store.follow(params).await.unwrap_err();
        assert_eq!(error.error_code(), Some(ErrorCode::ConfigConflict));
        assert_eq!(error.data, Some(serde_json::json!(moved)));
    }
    assert_eq!(get(&store, MODE).await, waiting);
}

#[tokio::test]
async fn a_pinned_follow_survives_restart_and_a_shorter_route_until_sign_in() {
    let home = tempfile::tempdir().unwrap();
    let (first, writer, base) = following(home.path(), SUPERVISED).await;
    let local = base.local.clone().unwrap();
    let pinned = first
        .only_here(SharedOnlyHereParams::new(
            writer.clone(),
            base.item.clone(),
            base.records[0].counts.clone(),
            local.clone(),
            local.value,
        ))
        .await
        .unwrap();
    let waiting = linked(&first, &pinned, "gpt-5.5").await;
    assert_eq!(waiting.status, SharedStatus::Override);
    let pending = first.follow(follow(&writer, &waiting)).await.unwrap();
    assert!(matches!(
        pending.status,
        SharedStatus::SignInRequired { .. }
    ));
    assert_eq!(pending.local, pinned.local);
    let direct = first
        .set(SharedSetParams::Deliver {
            writer,
            record: pending.records[0].clone(),
        })
        .await
        .unwrap();
    assert!(direct.records[0].through.len() < pending.records[0].through.len());
    let mut restarted = store(home.path());
    restarted.machine = first.machine;
    restarted.test_auths = Some(vec!["api-key".into()]);
    let applied = get(&restarted, MODE).await;
    assert_eq!(applied.status, SharedStatus::Following);
    assert_eq!(applied.local.unwrap().value, bypass(Some("gpt-5.5")));
}

// Covers: even a temporary change invalidates an outstanding yes.
// Owner: shared setup retry after sign-in.
#[tokio::test]
async fn a_new_record_or_local_edit_revokes_consent_while_signed_out() {
    for newer_record in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let (mut store, writer, base) = following(home.path(), SUPERVISED).await;
        let waiting = linked(&store, &base, "gpt-5.5").await;
        let pending = store.follow(follow(&writer, &waiting)).await.unwrap();
        assert!(matches!(
            pending.status,
            SharedStatus::SignInRequired { .. }
        ));
        if newer_record {
            linked(&store, &pending, "gpt-5.5").await;
        } else {
            let file = home.path().join("config.toml");
            std::fs::write(&file, "[behavior]\npermission_mode = 'plan'\n").unwrap();
            assert_eq!(get(&store, MODE).await.status, SharedStatus::Override);
            std::fs::write(file, SUPERVISED).unwrap();
        }
        store.test_auths = Some(vec!["api-key".into()]);
        let actual = get(&store, MODE).await;
        assert_eq!(actual.status, SharedStatus::ApprovalRequired);
        assert_eq!(actual.local, base.local);
    }
}

#[tokio::test]
async fn changing_only_the_effective_classifier_revokes_consent_during_sign_in() {
    let home = tempfile::tempdir().unwrap();
    let config = format!("{SUPERVISED}[{MODEL}]\nprovider = 'openai'\nmodel = 'gpt-5.4'\nauth = 'api-key'\nkind = 'text'\nallow_threshold_percent = 80\n");
    let (mut store, writer, base) = following(home.path(), &config).await;
    let waiting = linked(&store, &base, "gpt-5.5").await;
    let pending = store.follow(follow(&writer, &waiting)).await.unwrap();
    assert!(matches!(
        pending.status,
        SharedStatus::SignInRequired { .. }
    ));
    std::fs::write(home.path().join("config.toml"), config.replace("80", "90")).unwrap();
    store.test_auths = Some(vec!["api-key".into()]);
    let changed = get(&store, MODE).await;
    assert_eq!(changed.local, waiting.local);
    assert_eq!(changed.records, waiting.records);
    assert_ne!(changed.choices, waiting.choices);
    assert_eq!(changed.status, SharedStatus::ApprovalRequired);
}

#[tokio::test]
async fn a_conversation_model_approval_cannot_survive_changed_classifier_inheritance() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("config.toml");
    let text = format!("[model]\nprovider = 'openai'\nmodel = 'gpt-5.4'\nauth = 'api-key'\n[{MODEL}]\nreasoning = 'high'\n[{MODEL}-screen]\nallow_threshold_percent = 80\n");
    std::fs::write(&file, &text).unwrap();
    let mut daemon = store(home.path());
    daemon.test_auths = Some(Vec::new());
    let writer = daemon.start().await.unwrap().writer.unwrap();
    let current = get(&daemon, CONVERSATION_MODEL).await;
    let value = vec![SettingChange::Set {
        key: current.item.clone(),
        value: SettingValue::Model(ModelSelection::Rho {
            provider: "openai".into(),
            model: "gpt-5.5".into(),
        }),
    }];
    let proposal = daemon.set(edit(&writer, &current, value)).await.unwrap();
    let yes = follow(&writer, &proposal);
    let changed: Vec<_> = yes
        .allows
        .iter()
        .map(|effect| match effect {
            SharedEffect::Classifier { key, .. } => key.as_str(),
            other => panic!("unexpected effect {other:?}"),
        })
        .collect();
    assert_eq!(changed, [MODEL, &format!("{MODEL}-screen")]);
    let pending = daemon.follow(yes).await.unwrap();
    assert!(matches!(
        pending.status,
        SharedStatus::SignInRequired { .. }
    ));
    assert!(!pending.unanswered);
    std::fs::write(&file, text.replace("high", "low")).unwrap();
    daemon.test_auths = Some(vec!["api-key".into()]);
    let changed = get(&daemon, CONVERSATION_MODEL).await;
    assert_eq!(changed.local, proposal.local);
    assert_ne!(changed.choices, proposal.choices);
    assert_eq!(changed.status, SharedStatus::Override);
    assert!(changed.unanswered);

    // The yes lapsed, so the shared value may still pass through the local
    // one without taking this machine along.
    let peer = SharedWriter::new(id(), "peer".into());
    let mut held = changed;
    for value in [
        held.local.clone().unwrap().value,
        held.records[0].value.clone(),
    ] {
        let counts = held.records[0].counts.clone();
        let record = records::stamp(&held.records, peer.clone(), held.item, counts, value).unwrap();
        assert_eq!(bring(&daemon, &peer.machine, vec![record]).await, 0);
        held = get(&daemon, CONVERSATION_MODEL).await;
        assert!(held.unanswered);
        assert_eq!(held.local, proposal.local);
    }
}

// Covers: a classifier written by hand without its sign-in refuses even a
// stricter mode, so the refusal must name the line that lets it through.
// Owner: shared setup's local assessment.
#[tokio::test]
async fn a_classifier_without_auth_says_which_line_to_add() {
    let home = tempfile::tempdir().unwrap();
    let classifier = format!("[{MODEL}]\nprovider = 'openai'\nmodel = 'gpt-5.4'\n");
    let config = format!("{SUPERVISED}{classifier}");
    let (mut store, writer, base) = following(home.path(), &config).await;
    store.test_auths = Some(vec!["api-key".into()]);
    let mut stricter = base.local.clone().unwrap().value;
    stricter[0] = SettingChange::Set {
        key: SettingKey::new(MODE),
        value: SettingValue::Text("plan".into()),
    };
    let record = records::stamp(
        &base.records,
        SharedWriter::new(id(), "peer".into()),
        base.item.clone(),
        base.records[0].counts.clone(),
        stricter.clone(),
    )
    .unwrap();
    let refused = store
        .set(SharedSetParams::Deliver { writer, record })
        .await
        .unwrap();
    let SharedStatus::Invalid { message } = refused.status else {
        panic!("expected a refusal, got {:?}", refused.status);
    };
    let line = "auth = \"api-key\"";
    assert!(message.contains(&format!("[{MODEL}]")), "{message}");
    assert!(message.contains(line), "{message}");
    let file = home.path().join("config.toml");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), config);

    std::fs::write(&file, format!("{config}{line}\n")).unwrap();
    let applied = get(&store, MODE).await;
    assert_eq!(applied.status, SharedStatus::Following);
    assert_eq!(applied.local.unwrap().value, stricter);
}

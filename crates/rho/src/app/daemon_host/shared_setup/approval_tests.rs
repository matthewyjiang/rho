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

// Covers: the sign-in check passes an agent on another auth of its provider
// than the one it will run on: the one chosen for the conversation.
// Owner: shared setup sign-in check.
#[tokio::test]
async fn the_sign_in_check_asks_for_the_auth_the_agent_runs_on() {
    let mut change = bypass(None);
    change[1] = SettingChange::Set {
        key: SettingKey::new(MODEL),
        value: SettingValue::Model(ModelSelection::Rho {
            provider: "xai".into(),
            model: "grok-4.7".into(),
        }),
    };
    let missing = SharedStatus::SignInRequired {
        provider: "xai".into(),
    };
    for (chosen, expected) in [("auth = 'xai-api-key'\n", Err(missing)), ("", Ok(()))] {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("config.toml"),
            format!("[model]\nprovider = 'xai'\nmodel = 'grok-4.7'\n{chosen}{SUPERVISED}"),
        )
        .unwrap();
        let mut store = store(home.path());
        store.test_auths = Some(vec!["xai-oauth".into()]);
        let (_, snapshot) = store.read().await.unwrap();
        let checked = snapshot.usable(&SettingKey::new(MODE), &change).await;
        assert_eq!(checked, expected, "{chosen:?}");
    }
}
